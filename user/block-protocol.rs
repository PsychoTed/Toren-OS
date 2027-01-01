// SPDX-License-Identifier: MIT OR Apache-2.0
//! The block service protocol (protocol 4), between the partition server (`part-server`) and
//! its clients (`tfs-server`, `installer`, `fsread`). It mirrors TFS's `BlockDevice`:
//! 4 KiB blocks, and a write is durable only after a successful `FLUSH`.
//! See docs/STORAGE_DRIVERS.md, "Block service" and "Partition layer".
//!
//! Version 2: block numbers are relative to the one partition the server serves (the disk's
//! Toren TFS partition, `../gpt.rs`), never to the whole disk, and `DESCRIBE` lists the disk.
//!
//! Data never travels in messages: the client creates a shared memory object (the window),
//! passes it in `OPEN`, and requests name block ranges and window offsets.
//!
//! The foreign endpoint (`block-ro`, docs/FOREIGN_FS.md): a second endpoint of the same server,
//! for reading the disk's other partitions (FAT, exFAT, ext4, NTFS) and never writing them. Its
//! `OPEN` takes the window and a `u32` partition number as `DESCRIBE` lists it (GPT slot + 1;
//! MBR 1-4 primary, 5 on logical; 0 = the whole disk, only when it has no partition table) and
//! replies with the partition's size in disk sectors and `block_size` = the disk's sector size
//! (512 or 4096), so partitions that do not start or end on 4 KiB are read whole. `READ` then
//! counts in sectors, with a window offset that is a multiple of the sector size. Another
//! `OPEN` replaces the partition and the window. The Toren partition, MBR extended containers
//! and the partitions of a damaged table are refused (`ERR_DENIED`, `ERR_NO_VOLUME`); `WRITE`,
//! `FLUSH`, `DISCARD`, `ERASE` and `TABLE` always fail (`ERR_READ_ONLY`, `ERR_DENIED`).
//! `DESCRIBE` works as on the main endpoint.
//!
//! The FAT endpoint (`block-fat`, docs/STORAGE_DRIVERS.md "Partition layer"): as `block-ro`, on
//! one FAT or exFAT partition at a time, but `READ` and `WRITE` both work, `FLUSH` makes the
//! writes durable, `DISCARD` is a range-checked no-op, and `OPEN` replies with `FLAG_FLUSH` (if
//! the disk has a cache) instead of `FLAG_READ_ONLY`. `OPEN` refuses (`ERR_DENIED`) every
//! partition that is not FAT or exFAT by type and boot sector, the EFI system partition, a
//! partition of a table that is not intact, and anything in the table's zones; on a read-only
//! disk it answers `ERR_READ_ONLY`. `ERASE` and `TABLE` always fail.
//!
//! The slot endpoint (`block-slot`, ADR-0058 step 3), for `updater`: the system slot that the
//! running system was not started from, and nothing else. `OPEN` takes the window; `READ`, `WRITE`
//! and `FLUSH` are as on the main endpoint, but `WRITE` only works between `BEGIN` and `OFFER`,
//! with which the server itself changes the start menu.
//!
//! The swap endpoint (`block-swap`, ADR-0039), for `swap-service`: the swap partition, and nothing else. `OPEN` takes the window;
//! `READ` and `WRITE` are as on the main endpoint. Nothing there means anything after a restart, so there is no `FLUSH`.

use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 4;
pub const VERSION: u16 = 3;

/// Block size of the protocol (TFS's block size).
pub const BLOCK: u64 = 4096;
/// The window: 64 KiB.
pub const WINDOW_PAGES: u64 = 16;
pub const WINDOW_BYTES: u64 = WINDOW_PAGES * 4096;
/// The window of who opens the Toren partition or a system slot can be this large instead: two requests of 448 KiB, so that one can be
/// under way while the other's data is used.
pub const LARGE_WINDOW_PAGES: u64 = 224;

/// One capability: the window (READ | WRITE | MAP); empty payload, or in install mode a `u32`
/// `PART_*`. Reply: `u64 blocks`, `u32 block_size`,
/// `u32 flags` (`FLAG_*`), `u32` the bytes that the disk is given at once (more is allowed, but gains nothing)
/// and `u32` the bytes of the window that requests can use, which can be fewer than it has, for the served partition. One client at a time. `ERR_NO_VOLUME`
/// when the disk has no partition the driver may serve.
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
/// `u32 from`: the disk and its partitions, from the `from`th partition on. Allowed before and
/// without `OPEN`. Reply: a `DESCRIBE_HEADER`-byte header (`D_*` offsets), then up to
/// `RECORDS_MAX` records of `RECORD` bytes (`R_*` offsets).
pub const DESCRIBE: u32 = 6;
/// Install mode only (the driver's `install` argument, docs/INSTALLER.md): `u64` sectors, the
/// disk size the user confirmed, and optionally `u64` the last sector that Toren may use (else it
/// gets the whole disk), and then `u64` how many MiB of that are for swapping. Overwrites the partition table with zeros and flushes. Only after it, or
/// after `PLACE`, may `OPEN` (with a `PART_*` payload) serve one of the new partitions.
pub const ERASE: u32 = 7;
/// Install mode, after `ERASE`: write the new GPT with the EFI system partition, the Toren
/// partition and the two system slots, flush, and check that it reads back. After `PLACE`: add
/// those four to the table that is there. Without either, when `SPACE` says `SPACE_FINISH`: finish
/// the table that a cut-off installation left. Update mode, only
/// with `UPDATE_CONVERT`: convert the old layout's table to one with two slots, without changing
/// the Toren partition's entry. Empty payload and reply.
pub const TABLE: u32 = 8;
/// Serve mode, after `OPEN`: the client has mounted the file system on the partition (an encrypted
/// one is unlocked). One of the two signs that a new version of the system works (ADR-0058; the
/// other comes from the kernel). Empty payload and reply; allowed at any time and more than once.
pub const MOUNTED: u32 = 9;
/// Slot endpoint, after `OPEN`: the slot is about to be written over. The start menu now starts the
/// running version and offers no other. `ERR_BUSY` while the running version is itself on trial;
/// `ERR_DENIED` when the menu cannot be read. Empty payload and reply.
pub const BEGIN: u32 = 10;
/// Slot endpoint, after `BEGIN`: a whole new version is in the slot, and the start menu offers it
/// for a try. Empty payload and reply.
pub const OFFER: u32 = 11;
/// Boot settings endpoint, without `OPEN`: one setting in `toren/boot.conf` of the disk that Toren was started from.
/// Payload: `lang`, `keymap` or `cards`. Reply: its value, empty when the file does not have it. `ERR_NO_VOLUME`
/// without such a disk.
pub const CONF_GET: u32 = 12;
/// Boot settings endpoint: set one. Payload: `key=value`, the value 1 to 8 lower case letters and digits. Empty
/// reply, when it is on the disk. `ERR_DENIED` when the file is not as the installer writes it.
pub const CONF_SET: u32 = 13;
/// Install mode: is there room beside the partitions on the disk? Empty payload; nothing is written.
/// Reply: `SPACE_REPLY` bytes, `u32` one of `SPACE_*`; with `SPACE_ROOM` also `u32` checksum of the
/// partition table, `u64` first and `u64` last sector of the largest free space (1 MiB aligned), and
/// four `u32` partition numbers that the new partitions will get: start partition, Toren partition,
/// slot A, slot B.
pub const SPACE: u32 = 14;
/// Install mode: install beside what is there (docs/INSTALLER.md, mode B), from the free space's
/// first sector to the `u64` last one, on the disk whose table still has the `u32` checksum that
/// `SPACE` gave; then `u32` how many MiB of it are for swapping, and optionally `u64` another first sector, whole MiB and in any free space. No
/// partition table entry changes before `TABLE`. If an earlier
/// installation was cut off while it wrote the table's second copy, that copy is first made like the
/// valid one. Empty reply. `ERR_RANGE` when the table changed or the space is too small.
pub const PLACE: u32 = 15;
/// Slot endpoint, after `OPEN`: the number of the start partition, which the menu of the system in the
/// slot names. Empty payload. Reply: `u32`.
pub const START: u32 = 16;
/// Main and foreign endpoint, in every mode and without `OPEN`: what is in the partition with the `u32`
/// number that `DESCRIBE` gives (0: the whole disk, only when it has no partitions), for a person to
/// recognize it. Nothing is written. Reply: `u8` kind of file system (`../volume-label.rs`, 0: not known),
/// then the name that its user gave it, UTF-8 without anything that controls a screen, up to the reply's
/// end; empty without one. `ERR_NO_VOLUME`: there is no such partition.
pub const LABEL: u32 = 17;
/// Install mode, with an intact GPT (`ERR_DENIED` otherwise): the table's checksum, which `CREATE`, `DELETE` and
/// `PART_DATA` want, and the free space with the `u32` number, from 0 on in the disk's order. Reply: `u32` checksum,
/// and if there is such a space `u64` first and `u64` last sector, 1 MiB aligned.
pub const FREE: u32 = 18;
/// Install mode: a new partition. `u32` checksum, `u64` first and `u64` last sector, whole MiB inside a free space,
/// `u32` one of `DATA_*`. Its ends are cleared before it is in the table, so nothing that was there once is
/// taken for its contents. Reply: `u32` partition number, `u32` the new checksum.
pub const CREATE: u32 = 19;
/// Install mode: take a partition out of the table. `u32` checksum, `u32` partition number. Empty reply.
pub const DELETE: u32 = 20;
/// Install mode: `u64` sectors, the disk size the user confirmed. Whatever is on the disk goes; it gets a GPT
/// without partitions. Empty reply.
pub const EMPTY: u32 = 21;
/// Install mode: make a GPT whole of which one copy is damaged, or whose copies differ (`gpt::half_edited`).
/// Empty payload and reply. `ERR_NO_VOLUME`: there is nothing that can be mended.
///
/// The disk manager's endpoint (`block-manage`, or `block` of a server that was started for it, ADR-0078) has `FREE`, `CREATE`,
/// `DELETE`, `EMPTY`, `MEND` and `OPEN` with `PART_DATA` too. There the four that change the table take one capability, the
/// driver's table key (`disk-protocol.rs`), which is closed before the reply; `ERR_DENIED`: it is not this disk's.
/// `ERR_BUSY`: Toren runs from what would be changed.
pub const MEND: u32 = 22;
/// For files that Windows and most others read: FAT, exFAT, NTFS.
pub const DATA_BASIC: u32 = 0;
/// For Linux' own file systems.
pub const DATA_LINUX: u32 = 1;
/// For memory that programs do not use (ADR-0039): the swap partition of the Toren that runs. `ERR_DENIED`: Toren does not run from the
/// disk, or it has one already. `block-swap` serves it from then on.
pub const DATA_SWAP: u32 = 2;
/// Swap endpoint, before `OPEN`: wait until the disk has a swap partition. Empty payload; the reply, also empty, comes when it has one,
/// which can be never. `ERR_BUSY`: somebody waits already.
pub const AWAIT: u32 = 23;
pub const SPACE_REPLY: usize = 40;
pub const SPACE_ROOM: u32 = 0;
/// No partition table that can be added to: none, or an MBR.
pub const SPACE_NO_GPT: u32 = 1;
/// The table is damaged, or not where it is usually.
pub const SPACE_NOT_INTACT: u32 = 2;
/// Toren is on the disk already.
pub const SPACE_INSTALLED: u32 = 3;
/// The table has no places left.
pub const SPACE_FULL: u32 = 4;
pub const SPACE_SMALL: u32 = 5;
/// An earlier installation beside another system was complete but for the table's first copy:
/// `TABLE` finishes it.
pub const SPACE_FINISH: u32 = 6;
/// `OPEN` payload in install mode: which new partition to serve. Another `OPEN` replaces it.
/// Also in update mode (`part-server`'s `update` argument, ADR-0058), on a disk with exactly one
/// of the installer's layouts: the EFI system partition, the Toren partition read-only, and the
/// two system slots, of which the one that the start menu starts is read-only (`UPDATE_SLOTS`).
pub const PART_ESP: u32 = 1;
pub const PART_TOREN: u32 = 2;
pub const PART_SLOT_A: u32 = 3;
pub const PART_SLOT_B: u32 = 4;
/// `OPEN` payload in install mode and for the disk manager, followed by the `u32` partition number and the `u32` checksum of the table: a
/// partition of the kind `DATA_BASIC`, to make a file system in it.
pub const PART_DATA: u32 = 6;
/// Update mode, on a disk that still has the old layout: its whole system partition, read-only.
/// `PART_ESP` and the slots are parts of the same space.
pub const PART_OLD_ESP: u32 = 5;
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
/// `OPEN` on a disk without a partition the driver may serve (no Toren partition, an MBR or a
/// damaged table, a disk without a table). The driver's console line says which.
pub const ERR_NO_VOLUME: u32 = 6;
/// The request is not allowed in the driver's mode or state (install requests outside install
/// mode, or before `ERASE`).
pub const ERR_DENIED: u32 = 7;
/// A `READ`: the disk cannot read some of these blocks. Nothing of the window is good, and the disk goes on: others can be read.
pub const ERR_UNREADABLE: u32 = 8;

/// `DESCRIBE` reply header: `u64` sectors, `u32` sector size, `u8` table (`TABLE_*`), `u8` table
/// status (`../gpt.rs` status bits), `u16` served partition number (0: none), `u8` 1 when it is
/// served read-only, `u8` 1 after a device error, `u8` `UPDATE_*`, `u8` 0, `u32` partitions in
/// all, `u32`
/// records in this reply, model (40 bytes), driver name (12 bytes), a reason when the table is
/// damaged (48 bytes); text is ASCII, zero-padded.
pub const DESCRIBE_HEADER: usize = 128;
pub const D_SECTORS: usize = 0;
pub const D_SECTOR_SIZE: usize = 8;
pub const D_TABLE: usize = 12;
pub const D_STATUS: usize = 13;
pub const D_SERVED: usize = 14;
pub const D_READ_ONLY: usize = 16;
pub const D_FAILED: usize = 17;
pub const D_UPDATE: usize = 18;
pub const D_TOTAL: usize = 20;
pub const D_COUNT: usize = 24;
pub const D_MODEL: usize = 28;
pub const D_DRIVER: usize = 68;
pub const D_REASON: usize = 80;
/// Not in update mode, or not a disk with a layout of the installer's and an intact table:
/// nothing is served in update mode.
pub const UPDATE_NONE: u8 = 0;
/// One system partition (the layout before ADR-0058's step 2), or an unfinished conversion of it.
pub const UPDATE_CONVERT: u8 = 1;
/// Two system slots and a readable start menu: the usual slot is served read-only.
pub const UPDATE_SLOTS: u8 = 2;
/// Two system slots, but the start menu cannot be read, or an update of the whole system was cut
/// off: every system partition may be written.
pub const UPDATE_REPAIR: u8 = 3;
pub const TABLE_NONE: u8 = 0;
pub const TABLE_GPT: u8 = 1;
pub const TABLE_MBR: u8 = 2;
pub const TABLE_DAMAGED: u8 = 3;
/// One partition: `u32` number (GPT slot + 1, MBR entry 1-4), `u8` MBR type byte (0 for GPT),
/// `u8` 1 when Toren runs from it (never in the installer's boots), 2 bytes 0, GPT type GUID (16 bytes, zero for MBR), `u64` first LBA, `u64` last LBA, `u64` GPT
/// attributes, GPT name (72 bytes UTF-16LE).
pub const RECORD: usize = 120;
pub const R_NUMBER: usize = 0;
pub const R_MBR_TYPE: usize = 4;
pub const R_RUNS: usize = 5;
pub const R_TYPE: usize = 8;
pub const R_FIRST: usize = 24;
pub const R_LAST: usize = 32;
pub const R_ATTRIBUTES: usize = 40;
pub const R_NAME: usize = 48;
/// Records per reply: they and the header fit in one message.
pub const RECORDS_MAX: usize = 32;

/// The range check of `READ` and `WRITE`, shared by both ends: `count` blocks from `block` lie
/// on a disk of `blocks` blocks, and `count` blocks from `offset` lie in a window of `window` bytes.
pub fn check(blocks: u64, block: u64, count: u32, window: u64, offset: u32) -> Result<(), u32> {
    let bytes = u64::from(count) * BLOCK;
    let on_disk = block
        .checked_add(u64::from(count))
        .is_some_and(|end| end <= blocks);
    let in_window = u64::from(offset)
        .checked_add(bytes)
        .is_some_and(|end| end <= window);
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
