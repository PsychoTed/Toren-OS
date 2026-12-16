// SPDX-License-Identifier: MIT OR Apache-2.0
//! The block service protocol (protocol 4, version 1), shared by the block drivers
//! (`virtio-blk-driver`, `ahci-driver`) and their one client (`tfs-server`). It mirrors TFS's `BlockDevice`:
//! 4 KiB blocks, and a write is durable only after a successful `FLUSH`.
//! See docs/STORAGE_DRIVERS.md, "Block service".
//!
//! Data never travels in messages: the client creates a shared memory object (the window),
//! passes it in `OPEN`, and requests name block ranges and window offsets.

use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 4;
pub const VERSION: u16 = 1;

/// Block size of the protocol (TFS's block size).
pub const BLOCK: u64 = 4096;
/// The window: 64 KiB.
pub const WINDOW_PAGES: u64 = 16;
pub const WINDOW_BYTES: u64 = WINDOW_PAGES * 4096;

/// One capability: the window (READ | WRITE | MAP). Reply: `u64 blocks`, `u32 block_size`,
/// `u32 flags` (`FLAG_*`). One client at a time.
pub const OPEN: u32 = 1;
/// `u64 block`, `u32 count`, `u32 window_offset`. The driver fills the window. Reply: empty.
pub const READ: u32 = 2;
/// `u64 block`, `u32 count`, `u32 window_offset`. The driver writes from the window. Reply:
/// empty.
pub const WRITE: u32 = 3;
/// Empty. Reply: empty, once every earlier write is durable.
pub const FLUSH: u32 = 4;
/// `u64 block`, `u64 count`. Advisory (TRIM): `OK` also when the device cannot discard.
pub const DISCARD: u32 = 5;
/// Reply to a successful request.
pub const OK: u32 = 0;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;

pub const FLAG_READ_ONLY: u32 = 1;
pub const FLAG_FLUSH: u32 = 2;
pub const FLAG_DISCARD: u32 = 4;
/// The disk is a virtual test disk (virtio-blk): the file service may format it when it is
/// blank or carries the scratch marker. Real disks (AHCI, NVMe) never set it and are formatted
/// only by the installer, after the user has confirmed (docs/STORAGE_DRIVERS.md).
pub const FLAG_AUTO_FORMAT: u32 = 8;

pub const ERR_MALFORMED: u32 = 1;
/// The range is outside the disk or the window.
pub const ERR_RANGE: u32 = 2;
pub const ERR_READ_ONLY: u32 = 3;
/// The device failed. The driver refuses every later request (fail closed) until it has been
/// restarted.
pub const ERR_IO: u32 = 4;
/// `OPEN` while another client has the device, or a request before `OPEN`.
pub const ERR_BUSY: u32 = 5;

/// The range check of `READ` and `WRITE`, shared by both ends: `count` blocks from `block` lie
/// on a disk of `blocks` blocks, and `count` blocks from `offset` lie in the window.
pub fn check(blocks: u64, block: u64, count: u32, offset: u32) -> Result<(), u32> {
    let bytes = u64::from(count) * BLOCK;
    let on_disk = block
        .checked_add(u64::from(count))
        .is_some_and(|end| end <= blocks);
    let in_window = u64::from(offset)
        .checked_add(bytes)
        .is_some_and(|end| end <= WINDOW_BYTES);
    if count == 0 || !u64::from(offset).is_multiple_of(BLOCK) {
        Err(ERR_MALFORMED)
    } else if !on_disk || !in_window {
        Err(ERR_RANGE)
    } else {
        Ok(())
    }
}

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

pub fn encode(buf: &mut [u8], op: u32, length: usize) -> Result<usize, DecodeError> {
    header(buf, PROTOCOL, VERSION, op, 0, length)
}
