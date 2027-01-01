// SPDX-License-Identifier: MIT OR Apache-2.0
//! The raw disk protocol (protocol 6, version 1) between a block driver (`virtio-blk-driver`,
//! `ahci-driver`, `nvme-driver`; server side `../disk-serve.rs`) and its one client, the
//! partition server (`part-server`). See docs/STORAGE_DRIVERS.md, "Partition layer".
//!
//! The driver knows sectors, never partitions: it does not read the partition table or any
//! other block contents, so the process holding the DMA grant parses no on-disk data (DOS-180).
//! Every request is range-checked against the whole disk only; which partition a request may
//! reach is the partition server's job.
//!
//! Data never travels in messages. The client attaches up to `SLOTS` windows (shared memory
//! objects of exactly `WINDOW_PAGES` pages, READ | WRITE | MAP): slot `SLOT_SCRATCH` is the
//! partition server's own, for the partition table; the others are the windows of the partition
//! server's clients (`tfs-server`, `fsread`, `installer`, `updater`), passed on unchanged, so a block is
//! copied once, between the device's DMA buffer and the window that will use it.

#[cfg(target_os = "none")]
use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 6;
pub const VERSION: u16 = 2;

/// The two sizes that a window can have, the same as the block protocol's. `ATTACH` maps the larger one if the object has so
/// many pages.
pub const WINDOW_PAGES: u64 = 16;
pub const WINDOW_BYTES: u64 = WINDOW_PAGES * 4096;
pub const LARGE_WINDOW_PAGES: u64 = 224;
/// Window slots. 0: the partition server's scratch window; 1: the Toren partition's client
/// (`tfs-server` or `installer`); 2: the read-only foreign endpoint's client (`fsread`); 3:
/// the FAT/exFAT write endpoint's client (`block-fat`); 4: the system slot's client (`updater`); 5: the disk
/// manager's (`block-manage`).
pub const SLOTS: u32 = 7;
pub const SLOT_SCRATCH: u32 = 0;
pub const SLOT_MAIN: u32 = 1;
pub const SLOT_FOREIGN: u32 = 2;
pub const SLOT_FAT: u32 = 3;
pub const SLOT_SYSTEM: u32 = 4;
pub const SLOT_MANAGE: u32 = 5;
pub const SLOT_SWAP: u32 = 6;

/// A call's badge is the number of the disk, from 1 (0: the first). With this bit too it may write the GPT metadata zones
/// of that disk, whatever the boot: the *table key* (ADR-0078). The kernel gives it to the disk manager's engine alone,
/// which lends it to the partition server for each change that the person confirmed.
pub const TABLE_KEY: u64 = 1 << 8;

/// Empty. Reply: `u64` sectors, `u32` sector size (512 or 4096), `u32` flags (`FLAG_*`),
/// the model (`MODEL` bytes, ASCII, zero-padded), the driver's name (`NAME` bytes) and `u32` the bytes that the driver gives
/// the device at once: a longer request is allowed, but it is several for the device, one after the other.
/// Allowed at any time, also after a device error (then with `FLAG_FAILED`).
pub const INFO: u32 = 1;
/// One capability (the window), `u32 slot`. Maps the window into that slot, replacing the one
/// there. Reply: `u32`, how many bytes of it requests can use.
pub const ATTACH: u32 = 2;
/// `u64 sector`, `u32 count` (sectors), `u32 slot`, `u32 window_offset` (a multiple of the
/// sector size). The driver fills the window. Reply: empty.
pub const READ: u32 = 3;
/// As `READ`; the driver writes from the window. Reply: empty.
pub const WRITE: u32 = 4;
/// Empty. Reply: empty, once every earlier write is durable.
pub const FLUSH: u32 = 5;
/// Only with the table key; empty. Reply: the first `PROOF_BYTES` bytes of the window in `SLOT_SCRATCH`. The partition server
/// has put a random number there, so it knows from the answer that the key is its own disk's.
pub const PROOF: u32 = 6;
pub const PROOF_BYTES: usize = 16;

/// Bytes of an `INFO` reply.
pub const INFO_BYTES: usize = INFO_MOST + 4;
/// Where the last number in it is.
pub const INFO_MOST: usize = 16 + MODEL + NAME;
pub const MODEL: usize = 40;
pub const NAME: usize = 12;

pub const FLAG_READ_ONLY: u32 = 1;
pub const FLAG_FLUSH: u32 = 2;
/// A virtual test disk (virtio-blk): the partition server may write a partition table to it
/// when it is blank, and the file service may format its Toren partition. Real disks never set
/// it (docs/STORAGE_DRIVERS.md).
pub const FLAG_AUTO_FORMAT: u32 = 4;
/// The device failed: every later `READ`, `WRITE` and `FLUSH` gets `ERR_IO`.
pub const FLAG_FAILED: u32 = 8;
/// The GPT metadata zones may be written: install mode (the kernel's install boot) or a
/// virtual test disk, or the caller has the table key. Without it every write that touches them gets `ERR_DENIED`.
pub const FLAG_TABLE_WRITES: u32 = 16;

/// Reply to a successful request.
pub const OK: u32 = 0;
/// Reply only: `u32` error code, the block protocol's `ERR_*` values (`MALFORMED` 1, `RANGE`
/// 2, `READ_ONLY` 3, `IO` 4, `BUSY` 5 for a request on an empty slot, `DENIED` 7 for a write
/// to the partition table outside install mode, `UNREADABLE` 8).
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
pub const ERR_RANGE: u32 = 2;
pub const ERR_READ_ONLY: u32 = 3;
pub const ERR_IO: u32 = 4;
pub const ERR_BUSY: u32 = 5;
/// A write to the partition table's zones outside install mode, without the table key.
pub const ERR_DENIED: u32 = 7;
/// A `READ`: the disk answers that it cannot read some of the sectors. Nothing of the window is good, and the disk goes on: others can be
/// read.
pub const ERR_UNREADABLE: u32 = 8;

/// The GPT metadata zones of a disk of `sectors` sectors of `size` bytes: sectors
/// `0..head_end` (protective MBR, primary header, a standard 16 KiB entry array) and
/// `tail_start..sectors` (the backup entry array and header). The same as `gpt.rs`'s
/// `metadata_zones`, which the partition server uses to serve a table whose parts lie
/// elsewhere read-only (the drivers do not include `gpt.rs`: they parse nothing).
pub fn metadata_zones(size: u64, sectors: u64) -> (u64, u64) {
    let array = 16384u64.div_ceil(size.max(1));
    (2 + array, sectors.saturating_sub(1 + array))
}

/// Whether `count` sectors from `sector` (inside the disk) touch a GPT metadata zone: such a
/// write is refused outside install mode.
pub fn touches_table(size: u64, sectors: u64, sector: u64, count: u64) -> bool {
    let (head_end, tail_start) = metadata_zones(size, sectors);
    sector < head_end || sector.saturating_add(count) > tail_start
}

/// The range check of `READ` and `WRITE`, shared by both ends: `count` sectors from `sector`
/// lie on a disk of `sectors` sectors, and `count` sectors of `size` bytes from `offset` lie in
/// a window of `window` bytes.
pub fn check(
    sectors: u64,
    size: u64,
    sector: u64,
    count: u32,
    window: u64,
    offset: u32,
) -> Result<(), u32> {
    let count = u64::from(count);
    let offset = u64::from(offset);
    let on_disk = sector.checked_add(count).is_some_and(|end| end <= sectors);
    let in_window = count
        .checked_mul(size)
        .and_then(|bytes| offset.checked_add(bytes))
        .is_some_and(|end| end <= window);
    if count == 0 || size == 0 || !offset.is_multiple_of(size) {
        Err(ERR_MALFORMED)
    } else if !on_disk || !in_window {
        Err(ERR_RANGE)
    } else {
        Ok(())
    }
}

#[cfg(target_os = "none")]
pub fn decode(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL {
        return Err(DecodeError::Protocol);
    }
    if packet.version != VERSION {
        return Err(DecodeError::Version);
    }
    if packet.flags != 0 {
        return Err(DecodeError::Flags);
    }
    Ok(packet)
}

#[cfg(target_os = "none")]
pub fn encode(buf: &mut [u8], op: u32, length: usize) -> Result<usize, DecodeError> {
    header(buf, PROTOCOL, VERSION, op, 0, length)
}
