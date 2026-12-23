// SPDX-License-Identifier: MIT OR Apache-2.0
//! The block service of the partition server (`part-server`, DOS-180): one client, requests
//! over the `block` endpoint, data through the client's shared window (`block-protocol.rs`,
//! docs/STORAGE_DRIVERS.md "Partition layer"). The disk itself is the block driver's raw disk
//! service (`disk-protocol.rs`), reached through [`Device`]: the client's window is passed on to
//! the driver, so data is copied once, between the device and the window. This process parses
//! the untrusted partition table and holds no DMA grant; the driver parses nothing. Fails
//! closed: after one device error every later request gets `ERR_IO`.
//!
//! The partition layer runs here, before serving (`gpt.rs`): the client sees only the disk's
//! Toren TFS partition, with block numbers relative to it, and every request is range-checked
//! against that partition before the offset is added. Other partitions are listed
//! (`DESCRIBE`), never served. A partition table is written only to a blank virtual test disk
//! (`Device::auto_format`); a real disk gets one only from the installer.
//!
//! Foreign partitions (docs/FOREIGN_FS.md): when the server also has a `block-ro` endpoint,
//! the same loop serves it, read-only, for `fsread`: any one partition other than the Toren
//! one, opened by number and read in disk sectors (`block-protocol.rs`). Both endpoints wake
//! one notification; a device error on either fails the whole disk closed.
//!
//! Install mode (the partition server's `install` argument, which the kernel gives only when booted from
//! the "Install Toren OS" entry, docs/INSTALLER.md): nothing is served until the client erases
//! the partition table (`ERASE`); it then writes the mode A layout's two partitions (`OPEN` with
//! the partition) and finally the new table (`TABLE`).
//!
//! Update mode (`update`, only in the "Update Toren OS" boot, ADR-0058 step 1): the client may
//! open the EFI system partition for reading and writing and the Toren partition for reading,
//! and only on a disk with exactly the layout the installer makes and an intact table
//! (`gpt::installed_layout`). Nothing else is served, and the table is never written.

use crate::disk_protocol::{SLOT_FAT, SLOT_FOREIGN, SLOT_MAIN};
use crate::gpt::{self, Kind, Layout, Table};
use crate::protocol::{
    self, BLOCK, DISCARD, ERASE, ERR_BUSY, ERR_DENIED, ERR_IO, ERR_MALFORMED, ERR_NO_VOLUME,
    ERR_RANGE, ERR_READ_ONLY, FAILURE, FLAG_AUTO_FORMAT, FLAG_FLUSH, FLAG_READ_ONLY, FLUSH, OK,
    OPEN, PART_ESP, PART_TOREN, READ, TABLE, WINDOW_BYTES, WRITE,
};
use crate::target::report;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, ReplyToken};

/// What the partition server was started for (its argument).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Serve,
    Install,
    Update,
}

/// The disk as the partition server reaches it: the driver's raw disk service
/// (`disk-protocol.rs`), in disk sectors, with data in the windows attached to the driver.
pub trait Device {
    /// Logical sector size in bytes: 512 or 4096.
    fn sector_size(&self) -> u64;
    fn sectors(&self) -> u64;
    fn is_read_only(&self) -> bool;
    fn can_flush(&self) -> bool;
    /// Only a virtual test disk (virtio-blk) may get a partition table, and its Toren partition
    /// a file system, without the installer. Real disks never do (docs/STORAGE_DRIVERS.md).
    fn auto_format(&self) -> bool;
    /// The disk's model, or "" when the device does not report one.
    fn model(&self) -> &str;
    /// Pass a client's window on to the driver, into `slot` (`disk-protocol.rs` `SLOT_*`). The
    /// handle is consumed. `Err`: a block protocol `ERR_*` code (`ERR_MALFORMED` for a window
    /// the driver refuses, `ERR_IO` when the driver is gone).
    fn attach(&mut self, slot: u32, window: Handle) -> Result<(), u32>;
    /// Read `count` sectors from `sector` into window `slot` at byte `offset`.
    fn read(&mut self, sector: u64, count: u64, slot: u32, offset: u64)
    -> Result<(), &'static str>;
    /// Write `count` sectors from window `slot` at byte `offset`.
    fn write(
        &mut self,
        sector: u64,
        count: u64,
        slot: u32,
        offset: u64,
    ) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
    /// Read whole sectors from `sector` into `buf`, through the partition server's own window.
    fn read_buf(&mut self, sector: u64, buf: &mut [u8]) -> Result<(), &'static str>;
    /// Write whole sectors from `buf` to `sector`, through the partition server's own window.
    fn write_buf(&mut self, sector: u64, buf: &[u8]) -> Result<(), &'static str>;
}

/// The partition the foreign endpoint serves (after its `OPEN`).
#[derive(Clone, Copy, Default)]
struct Foreign {
    /// First disk sector and size in sectors.
    first: u64,
    sectors: u64,
    open: bool,
}

struct State {
    /// The disk's partition table.
    table: Table,
    /// The served partition: its first sector, and its size in protocol blocks (whole 4 KiB
    /// blocks only). 0 blocks: nothing is served.
    first: u64,
    blocks: u64,
    /// GPT slot of the served partition.
    slot: u32,
    /// The partition is served read-only (the device is, or the table is not intact).
    read_only: bool,
    sectors_per_block: u64,
    open: bool,
    failed: bool,
    mode: Mode,
    /// The two partitions the installer may open: in install mode set by a successful `ERASE`,
    /// in update mode by `probe` when the disk has exactly these.
    layout: Option<Layout>,
    foreign: Foreign,
    /// The partition the FAT/exFAT write endpoint serves.
    fat: Foreign,
}

/// Serve until the client is gone (`Ok`) or the endpoint fails. `name` prefixes console lines.
/// `mode`: see the module documentation. `foreign`: the read-only endpoint
/// for the disk's other partitions, if the kernel gave one; `fat`: the FAT/exFAT write
/// endpoint, likewise (both only in `Mode::Serve`).
pub fn serve(
    disk: &mut impl Device,
    endpoint: Endpoint,
    foreign: Option<Endpoint>,
    fat: Option<Endpoint>,
    name: &str,
    mode: Mode,
) -> Result<(), &'static str> {
    let sector = disk.sector_size();
    if sector == 0 || !BLOCK.is_multiple_of(sector) || sector > gpt::MAX_SECTOR as u64 {
        return Err("sector size does not divide the 4 KiB block");
    }
    let mut state = State {
        table: Table::none(),
        first: 0,
        blocks: 0,
        slot: 0,
        read_only: true,
        sectors_per_block: BLOCK / sector,
        open: false,
        failed: false,
        mode,
        layout: None,
        foreign: Foreign::default(),
        fat: Foreign::default(),
    };
    let buffers = take_buffers().ok_or("serve buffers in use")?;
    // A device error while reading the table: fail closed, but keep answering (with ERR_IO).
    if let Err(error) = probe(disk, &mut state, &mut buffers[0], name) {
        state.failed = true;
        state.blocks = 0;
        report(format_args!(
            "{name}: FAIL {error} while reading the partition table; refusing further requests\n"
        ));
    }
    let others = [
        foreign
            .filter(|_| mode == Mode::Serve)
            .map(|e| (Source::Foreign, e)),
        fat.filter(|_| mode == Mode::Serve)
            .map(|e| (Source::Fat, e)),
    ];
    serve_loop(disk, &mut state, buffers, endpoint, others, name)
}

/// The scratch marker at the start of a virtual test disk (tests/run.sh); the same as
/// `tfs-server`'s `SCRATCH_MAGIC`.
const SCRATCH_MAGIC: &[u8] = b"TOREN-SCRATCH-DISK";
/// A disk counts as blank when its first and last MiB are zero.
const PROBE_BYTES: u64 = 1 << 20;

/// The disk as the partition table parser sees it.
struct Raw<'a, D: Device>(&'a mut D);

impl<D: Device> Raw<'_, D> {
    /// Whole sectors in `len` bytes from `lba`, all on the disk.
    fn count(&self, lba: u64, len: usize) -> Result<u64, &'static str> {
        let size = self.0.sector_size();
        let count = len as u64 / size;
        let inside = lba
            .checked_add(count)
            .is_some_and(|end| end <= self.0.sectors());
        if count == 0 || !(len as u64).is_multiple_of(size) || !inside {
            return Err("request beyond disk end");
        }
        Ok(count)
    }
}

impl<D: Device> gpt::Sectors for Raw<'_, D> {
    fn sector_size(&self) -> u64 {
        self.0.sector_size()
    }
    fn sectors(&self) -> u64 {
        self.0.sectors()
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let count = self.count(lba, buf.len())?;
        debug_assert_eq!(count * self.0.sector_size(), buf.len() as u64);
        self.0.read_buf(lba, buf)
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
        let count = self.count(lba, buf.len())?;
        if self.0.is_read_only() {
            return Err("device is read-only");
        }
        debug_assert_eq!(count * self.0.sector_size(), buf.len() as u64);
        self.0.write_buf(lba, buf)
    }
}

/// Read the partition table, write one first if this is a blank virtual test disk, and choose
/// the partition to serve. `Err`: the device failed.
#[inline(never)]
fn probe(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), &'static str> {
    let mut table = gpt::read_with(&mut Raw(disk), scratch)?;
    if state.mode == Mode::Update {
        state.table = table;
        state.layout = gpt::installed_layout(&mut Raw(disk), &table, scratch)?;
        report(format_args!(
            "{name}: update mode: {}\n",
            if state.layout.is_some() {
                "the system partition is written only after the installer's confirmation"
            } else {
                "not a complete Toren installation, nothing on the disk is served"
            }
        ));
        return Ok(());
    }
    if state.mode == Mode::Install {
        state.table = table;
        report(format_args!(
            "{name}: install mode: the disk is listed, and written only after the installer's \
             confirmation\n"
        ));
        return Ok(());
    }
    if table.kind == Kind::None && disk.auto_format() && !disk.is_read_only() && blank(disk)? {
        let size = disk.sector_size();
        match gpt::new_partition(size, disk.sectors()) {
            Some((first, last)) => {
                report(format_args!(
                    "{name}: blank virtual test disk: writing a GPT with one Toren partition\n"
                ));
                // The file service formats the partition only when its ends are zero: clear
                // what a scratch disk may hold there.
                let end = (last + 1) * size;
                zero(disk, first * size, PROBE_BYTES)?;
                zero(
                    disk,
                    end.saturating_sub(PROBE_BYTES).max(first * size),
                    PROBE_BYTES,
                )?;
                gpt::create(&mut Raw(disk), random_guid(), random_guid())?;
                if disk.can_flush() {
                    disk.flush()?;
                }
                table = gpt::read_with(&mut Raw(disk), scratch)?;
            }
            None => report(format_args!(
                "{name}: the disk is too small for a Toren partition: not serving it\n"
            )),
        }
    }
    state.table = table;
    let used = table.used;
    match (table.kind, table.toren) {
        (Kind::Gpt, Some((slot, first, last))) => {
            let size = disk.sector_size();
            let start = first.checked_mul(size).ok_or("partition start overflows")?;
            let end = last
                .checked_add(1)
                .and_then(|end| end.checked_mul(size))
                .ok_or("partition end overflows")?;
            if !start.is_multiple_of(BLOCK) || end - start < BLOCK {
                report(format_args!(
                    "{name}: WARNING Toren partition {} does not start on a 4 KiB boundary \
                     or is too small: not serving it\n",
                    slot + 1
                ));
                return Ok(());
            }
            state.first = first;
            state.blocks = (end - start) / BLOCK;
            state.slot = slot;
            state.read_only = disk.is_read_only() || !table.writable();
            report(format_args!(
                "{name}: GPT with {used} partition(s); serving partition {} (Toren TFS, {} \
                 blocks of 4 KiB{})\n",
                slot + 1,
                state.blocks,
                if state.read_only { ", read-only" } else { "" }
            ));
            if table.status == gpt::BACKUP_MOVED {
                report(format_args!(
                    "{name}: the partition table was made for a smaller disk; the space after it \
                     is not used\n"
                ));
            } else if table.status != 0 {
                report(format_args!(
                    "{name}: WARNING the partition table is not intact ({}): the Toren \
                     partition is served read-only until it is repaired\n",
                    Problems(table.status)
                ));
            }
            if table.toren_count > 1 {
                report(format_args!(
                    "{name}: WARNING {} Toren partitions; only the first is served\n",
                    table.toren_count
                ));
            }
        }
        (Kind::Gpt, None) => report(format_args!(
            "{name}: GPT with {used} partition(s), none of them Toren's: not serving the disk\n"
        )),
        (Kind::Mbr, _) => {
            report(format_args!(
                "{name}: MBR partition table without GPT ({used} partition(s)): listed read-only, \
                 not served\n"
            ));
            for (bit, text) in gpt::MBR_PROBLEMS {
                if table.status & bit != 0 {
                    report(format_args!("{name}: WARNING {text}\n"));
                }
            }
        }
        (Kind::Damaged(why), _) => report(format_args!(
            "{name}: WARNING damaged partition table ({why}): not serving the disk\n"
        )),
        (Kind::None, _) if disk.auto_format() => report(format_args!(
            "{name}: no partition table, and the disk is not blank: not serving it\n"
        )),
        (Kind::None, _) => report(format_args!(
            "{name}: no partition table; Toren never writes one to a real disk on its own \
             (only the installer, after confirmation): not serving it\n"
        )),
    }
    Ok(())
}

/// The table status bits, as text.
struct Problems(u8);

impl core::fmt::Display for Problems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut first = true;
        for (bit, text) in [
            (gpt::PRIMARY_BAD, "primary GPT damaged, using the backup"),
            (gpt::BACKUP_BAD, "backup GPT damaged"),
            (gpt::MISMATCH, "primary and backup GPT differ"),
            (gpt::NO_PROTECTIVE_MBR, "no protective MBR"),
            (gpt::BACKUP_MOVED, "backup GPT not at the end of the disk"),
            (gpt::NONSTANDARD, "table outside the standard GPT areas"),
        ] {
            if self.0 & bit != 0 {
                if !first {
                    f.write_str("; ")?;
                }
                f.write_str(text)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// The first and last `PROBE_BYTES` of the disk are zero, or sector 0 starts with the scratch
/// marker.
#[inline(never)] // its sector buffer must not sit in `probe`'s frame (16 KiB stack)
fn blank(disk: &mut impl Device) -> Result<bool, &'static str> {
    let size = disk.sector_size();
    let total = disk
        .sectors()
        .checked_mul(size)
        .ok_or("disk size overflows")?;
    let mut buf = [0u8; gpt::MAX_SECTOR];
    let step = gpt::MAX_SECTOR as u64;
    let head = 0..PROBE_BYTES.min(total) / step;
    let tail = total.saturating_sub(PROBE_BYTES) / step..total / step;
    for chunk in head.chain(tail) {
        gpt::Sectors::read(&mut Raw(disk), chunk * step / size, &mut buf)?;
        if chunk == 0 && buf.starts_with(SCRATCH_MAGIC) {
            return Ok(true);
        }
        if buf.iter().any(|&b| b != 0) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Write zeros over `len` bytes from byte `at` (both 4 KiB multiples; clipped to the disk).
#[inline(never)] // its sector buffer must not sit in `probe`'s frame (16 KiB stack)
fn zero(disk: &mut impl Device, at: u64, len: u64) -> Result<(), &'static str> {
    let size = disk.sector_size();
    let buf = [0u8; gpt::MAX_SECTOR];
    let step = gpt::MAX_SECTOR as u64;
    let end = at
        .saturating_add(len)
        .min(disk.sectors().saturating_mul(size));
    let mut pos = at;
    while pos + step <= end {
        gpt::Sectors::write(&mut Raw(disk), pos / size, &buf)?;
        pos += step;
    }
    Ok(())
}

/// A random (version 4) GUID for a new table. Not secret; it only has to differ between disks.
fn random_guid() -> gpt::Guid {
    let mut out = [0u8; 16];
    // Cannot fail: a mapped buffer of 16 bytes.
    let _ = libtoren::random_fill(&mut out);
    out[7] = (out[7] & 0x0f) | 0x40;
    out[8] = (out[8] & 0x3f) | 0x80;
    out
}

/// The request and reply buffers. Not on the stack: the driver's stack is 16 KiB, and the
/// install requests read and write the partition table with a sector buffer of their own below
/// the loop's frame (with both buffers on the stack that overflowed it).
struct Buffers(
    core::cell::UnsafeCell<[[u8; MAX_MESSAGE]; 2]>,
    core::sync::atomic::AtomicBool,
);
// SAFETY: handed out at most once (`take`), to the one serving thread.
unsafe impl Sync for Buffers {}
static BUFFERS: Buffers = Buffers(
    core::cell::UnsafeCell::new([[0; MAX_MESSAGE]; 2]),
    core::sync::atomic::AtomicBool::new(false),
);

/// The buffers, at most once per process.
fn take_buffers() -> Option<&'static mut [[u8; MAX_MESSAGE]; 2]> {
    let taken = BUFFERS.1.swap(true, core::sync::atomic::Ordering::AcqRel);
    // SAFETY: the flag gives out the buffers only once.
    (!taken).then(|| unsafe { &mut *BUFFERS.0.get() })
}

/// The request loop. The request buffer doubles as the sector buffer of `DESCRIBE`, `ERASE`,
/// `TABLE` and the foreign `OPEN` once the request is decoded.
#[inline(never)]
fn serve_loop(
    disk: &mut impl Device,
    state: &mut State,
    buffers: &mut [[u8; MAX_MESSAGE]; 2],
    endpoint: Endpoint,
    others: [Option<(Source, Endpoint)>; 2],
    name: &str,
) -> Result<(), &'static str> {
    let [request, reply] = buffers;
    let mut sources = Sources::new(endpoint, others, name);
    loop {
        let mut message = Message::new(request).map_err(|_| "message buffer")?;
        let Some((source, mut token)) = sources.next(&mut message)? else {
            return Ok(());
        };
        let mut window = None;
        let mut extra = false;
        for handle in message.caps() {
            if window.is_none() {
                window = Some(handle);
            } else {
                extra = true;
                let _ = handle.close();
            }
        }
        // Every request payload is at most 16 bytes: copy it out, which frees `request`.
        let decoded = match protocol::decode(message.bytes()) {
            Ok(packet) if packet.payload.len() <= 16 => {
                let mut payload = [0u8; 16];
                payload[..packet.payload.len()].copy_from_slice(packet.payload);
                Some((packet.op, payload, packet.payload.len()))
            }
            _ => None,
        };
        let capacity = token.capacity().max(HEADER_SIZE);
        let out = &mut reply[HEADER_SIZE..capacity];
        let result = match (source, decoded) {
            (Source::Foreign | Source::Fat, decoded) => match decoded {
                Some((OPEN, payload, len)) if !extra => foreign_open(
                    disk,
                    state,
                    source,
                    window.take(),
                    &payload[..len],
                    request,
                    out,
                    name,
                ),
                Some((protocol::DESCRIBE, payload, len)) if window.is_none() => {
                    describe(disk, state, &payload[..len], request, out, name)
                }
                Some((op @ (READ | WRITE), payload, len)) if window.is_none() => {
                    if op == WRITE && source == Source::Foreign {
                        Err(ERR_READ_ONLY)
                    } else {
                        foreign_io(disk, state, source, op, &payload[..len], name)
                    }
                }
                Some((FLUSH | DISCARD, _, _)) if source == Source::Foreign => Err(ERR_READ_ONLY),
                Some((FLUSH, _, 0)) if window.is_none() => {
                    if !state.fat.open {
                        Err(ERR_BUSY)
                    } else if state.failed {
                        Err(ERR_IO)
                    } else {
                        let done = flush(disk);
                        device(state, done, name)
                    }
                }
                Some((DISCARD, payload, 16)) if window.is_none() => {
                    // Advisory, as on the main endpoint: range-checked, nothing discarded.
                    match (u64_at(&payload, 0), u64_at(&payload, 8)) {
                        (Some(at), Some(count))
                            if state.fat.open
                                && count > 0
                                && at
                                    .checked_add(count)
                                    .is_some_and(|e| e <= state.fat.sectors) =>
                        {
                            Ok(0)
                        }
                        _ => Err(ERR_RANGE),
                    }
                }
                Some((ERASE | TABLE, _, _)) => Err(ERR_DENIED),
                _ => Err(ERR_MALFORMED),
            },
            (Source::Main, decoded) => match decoded {
                Some((OPEN, payload, len)) if !extra => {
                    open(disk, state, window.take(), &payload[..len], out)
                }
                Some((protocol::DESCRIBE, payload, len)) if window.is_none() => {
                    describe(disk, state, &payload[..len], request, out, name)
                }
                Some((ERASE, payload, len)) if window.is_none() => {
                    erase(disk, state, &payload[..len], request, name)
                }
                Some((TABLE, payload, len)) if window.is_none() => {
                    table(disk, state, &payload[..len], request, name)
                }
                Some((op, payload, len)) if window.is_none() => {
                    request_op(disk, state, op, &payload[..len], name)
                }
                _ => Err(ERR_MALFORMED),
            },
        };
        if let Some(handle) = window {
            let _ = handle.close();
        }
        let (op, len) = match result {
            Ok(len) => (OK, len),
            Err(code) if out.len() >= 4 => {
                out[..4].copy_from_slice(&code.to_le_bytes());
                (FAILURE, 4)
            }
            Err(_) => (FAILURE, 0),
        };
        let mut answer = Message::new(reply).map_err(|_| "message buffer")?;
        if HEADER_SIZE + len <= token.capacity() {
            let size =
                protocol::encode(answer.buffer_mut(), op, len).map_err(|_| "reply encoding")?;
            answer.set_len(size).map_err(|_| "reply length")?;
        }
        match token.reply(answer) {
            Ok(()) | Err(Error::PeerDead) => {}
            Err(_) => return Err("reply failed"),
        }
    }
}

/// `OPEN`: pass the client's window (exactly `WINDOW_PAGES`, writable) on to the driver and
/// describe the served partition.
fn open(
    disk: &mut impl Device,
    state: &mut State,
    window: Option<Handle>,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, u32> {
    let window = window.ok_or(ERR_MALFORMED)?;
    if state.mode != Mode::Serve {
        // One of the two partitions of the installer's layout (install mode: after `ERASE`).
        // The installer opens them in turn: a new window replaces the old one.
        let update = state.mode == Mode::Update;
        let chosen = match (state.layout, u32_at(payload, 0), payload.len()) {
            _ if state.failed => Err(ERR_IO),
            (None, _, _) if update => Err(ERR_NO_VOLUME),
            (None, _, _) => Err(ERR_DENIED),
            (Some(l), Some(PART_ESP), 4) => Ok((l.esp, false)),
            // An update only looks at the user's files.
            (Some(l), Some(PART_TOREN), 4) => Ok((l.toren, update)),
            _ => Err(ERR_MALFORMED),
        };
        let ((first, last), read_only) = match chosen.and_then(|range| {
            if out.len() >= 16 {
                Ok(range)
            } else {
                Err(ERR_MALFORMED)
            }
        }) {
            Ok(range) => range,
            Err(e) => {
                let _ = window.close();
                return Err(e);
            }
        };
        // The new window replaces the previous `OPEN`'s in the driver.
        state.open = false;
        state.first = first;
        state.blocks = (last + 1 - first) / state.sectors_per_block;
        state.read_only = read_only || disk.is_read_only();
    } else if state.blocks == 0 {
        let _ = window.close();
        return Err(if state.failed { ERR_IO } else { ERR_NO_VOLUME });
    } else if state.open {
        let _ = window.close();
        return Err(ERR_BUSY);
    } else if !payload.is_empty() || out.len() < 16 {
        let _ = window.close();
        return Err(ERR_MALFORMED);
    }
    attach(disk, state, SLOT_MAIN, window)?;
    state.open = true;
    let mut flags = 0;
    if state.read_only {
        flags |= FLAG_READ_ONLY;
    }
    if disk.can_flush() {
        flags |= FLAG_FLUSH;
    }
    if disk.auto_format() {
        flags |= FLAG_AUTO_FORMAT;
    }
    out[..8].copy_from_slice(&state.blocks.to_le_bytes());
    out[8..12].copy_from_slice(&(BLOCK as u32).to_le_bytes());
    out[12..16].copy_from_slice(&flags.to_le_bytes());
    Ok(16)
}

/// Which endpoint a request came through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Main,
    /// `block-ro`: the other partitions, read-only.
    Foreign,
    /// `block-fat`: one FAT or exFAT partition, read and write.
    Fat,
}

/// The endpoints the loop receives from. With only the main one it blocks in `recv` there, as
/// before. With more, each raises its own bit of one notification when a call is queued or its
/// last sender leaves; the loop takes calls from them in turn and waits on the notification
/// when all are empty.
struct Sources<'a> {
    /// `(source, endpoint)`; the main endpoint first. `None` once an endpoint has no sender.
    all: [Option<(Source, Endpoint)>; 3],
    notify: Option<Notification>,
    /// Where the next round starts (fairness: no client starves another).
    next: usize,
    /// Keeps the notification alive while it is bound.
    _notify: Option<libtoren::OwnedHandle>,
    name: &'a str,
}

impl<'a> Sources<'a> {
    fn new(main: Endpoint, others: [Option<(Source, Endpoint)>; 2], name: &'a str) -> Self {
        let [a, b] = others;
        let mut sources = Sources {
            all: [Some((Source::Main, main)), a, b],
            notify: None,
            next: 0,
            _notify: None,
            name,
        };
        if a.is_none() && b.is_none() {
            return sources;
        }
        let bound = Notification::create().ok().and_then(|owned| {
            let notify = Notification(owned.handle());
            let ok = sources
                .all
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.map(|(_, e)| (i, e)))
                .all(|(i, e)| e.bind(Some((notify, 1 << i))).is_ok());
            ok.then_some((notify, owned))
        });
        match bound {
            Some((notify, owned)) => {
                sources.notify = Some(notify);
                sources._notify = Some(owned);
            }
            None => {
                for (_, e) in sources.all.iter().flatten() {
                    let _ = e.bind(None);
                }
                sources.all[1] = None;
                sources.all[2] = None;
                report(format_args!(
                    "{name}: WARNING cannot wait on several endpoints: foreign partitions are \
                     not served\n"
                ));
            }
        }
        sources
    }

    /// The next call. `None`: the main client is gone (the server's work is done).
    fn next(
        &mut self,
        message: &mut Message<'_>,
    ) -> Result<Option<(Source, ReplyToken)>, &'static str> {
        loop {
            let Some(notify) = self.notify else {
                return match self.main().recv(message, Deadline::Never) {
                    Ok(token) => Ok(Some((Source::Main, token))),
                    Err(Error::PeerDead) => Ok(None),
                    Err(_) => Err("receive failed"),
                };
            };
            let start = self.next;
            self.next = (self.next + 1) % self.all.len();
            for k in 0..self.all.len() {
                let i = (start + k) % self.all.len();
                let Some((source, endpoint)) = self.all[i] else {
                    continue;
                };
                match endpoint.recv(message, Deadline::Now) {
                    Ok(token) => return Ok(Some((source, token))),
                    Err(Error::WouldBlock | Error::TimedOut) => {}
                    Err(Error::PeerDead) if source == Source::Main => return Ok(None),
                    Err(Error::PeerDead) => {
                        // Nobody can reach this endpoint any more: stop waiting on it.
                        let _ = endpoint.bind(None);
                        self.all[i] = None;
                        report(format_args!(
                            "{}: a partition endpoint has no sender any more\n",
                            self.name
                        ));
                    }
                    Err(_) => return Err("receive failed"),
                }
            }
            if self.all[1].is_none() && self.all[2].is_none() {
                // Only the main endpoint is left: block in `recv` again.
                let _ = self.main().bind(None);
                self.notify = None;
                continue;
            }
            notify.wait(Deadline::Never).map_err(|_| "wait failed")?;
        }
    }

    fn main(&self) -> Endpoint {
        match self.all[0] {
            Some((_, endpoint)) => endpoint,
            None => unreachable!("the main endpoint is never dropped"),
        }
    }
}

/// `OPEN` on the foreign (`block-ro`) or FAT (`block-fat`) endpoint: pass the window on and
/// serve partition `u32 number`, in disk sectors. Replaces that endpoint's earlier `OPEN`.
/// `block-fat` opens only a FAT or exFAT partition it may write ([`fat_writable`]).
#[allow(clippy::too_many_arguments)]
fn foreign_open(
    disk: &mut impl Device,
    state: &mut State,
    source: Source,
    window: Option<Handle>,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    let window = window.ok_or(ERR_MALFORMED)?;
    let fat = source == Source::Fat;
    let chosen = match (u32_at(payload, 0), payload.len()) {
        (Some(number), 4) if out.len() >= 16 => {
            foreign_partition(disk, state, number, scratch, name).and_then(|(first, n, kind)| {
                if fat {
                    fat_writable(disk, state, first, n, kind, scratch, name)?;
                }
                Ok((first, n))
            })
        }
        _ => Err(ERR_MALFORMED),
    };
    let (first, sectors) = match chosen {
        Ok(range) => range,
        Err(e) => {
            let _ = window.close();
            return Err(e);
        }
    };
    // The new window replaces the endpoint's previous one in the driver.
    let slot = if fat { SLOT_FAT } else { SLOT_FOREIGN };
    let target = if fat {
        &mut state.fat
    } else {
        &mut state.foreign
    };
    target.open = false;
    attach(disk, state, slot, window)?;
    let opened = Foreign {
        first,
        sectors,
        open: true,
    };
    if fat {
        state.fat = opened;
    } else {
        state.foreign = opened;
    }
    let flags = if fat {
        if disk.can_flush() { FLAG_FLUSH } else { 0 }
    } else {
        FLAG_READ_ONLY
    };
    out[..8].copy_from_slice(&sectors.to_le_bytes());
    out[8..12].copy_from_slice(&(disk.sector_size() as u32).to_le_bytes());
    out[12..16].copy_from_slice(&flags.to_le_bytes());
    Ok(16)
}

/// Whether the FAT endpoint may write the partition at `first`, `sectors` long, of type
/// `kind`: a writable disk and table, a FAT or exFAT type ([`gpt::fat_type`], never the EFI
/// system partition), a FAT or exFAT boot sector ([`gpt::fat_boot_sector`]), and nothing of it
/// in the partition table's zones (the driver would refuse those writes).
fn fat_writable(
    disk: &mut impl Device,
    state: &mut State,
    first: u64,
    sectors: u64,
    kind: PartKind,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), u32> {
    if disk.is_read_only() {
        return Err(ERR_READ_ONLY);
    }
    let table = state.table;
    let allowed = match kind {
        PartKind::Gpt(guid) => table.writable() && gpt::fat_type(Some(&guid), 0),
        PartKind::Mbr(byte) => table.kind == Kind::Mbr && gpt::fat_type(None, byte),
        PartKind::Whole => false,
    };
    let (head_end, tail_start) = gpt::metadata_zones(disk.sector_size(), disk.sectors());
    let in_zones = first < head_end || first.saturating_add(sectors) > tail_start;
    if !allowed || in_zones {
        return Err(ERR_DENIED);
    }
    let size = disk.sector_size() as usize;
    let boot = &mut scratch[..size];
    let read = disk.read_buf(first, boot);
    device(state, read, name)?;
    if !gpt::fat_boot_sector(boot) {
        return Err(ERR_DENIED);
    }
    Ok(())
}

/// What a partition's type says, for the FAT endpoint.
#[derive(Clone, Copy)]
enum PartKind {
    Gpt(gpt::Guid),
    Mbr(u8),
    /// A disk without a table, served whole.
    Whole,
}

/// The first sector, size and type of partition `number` as `DESCRIBE` numbers it, if the
/// foreign endpoints may serve it: never the Toren partition (nor anything overlapping it), an extended
/// MBR container, a partition of a damaged table, or anything past the disk's end.
fn foreign_partition(
    disk: &mut impl Device,
    state: &mut State,
    number: u32,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(u64, u64, PartKind), u32> {
    if state.mode != Mode::Serve {
        return Err(ERR_DENIED);
    }
    if state.failed {
        return Err(ERR_IO);
    }
    let total = disk.sectors();
    let table = state.table;
    let (first, sectors, kind) = match table.kind {
        Kind::None if number == 0 => (0, total, PartKind::Whole),
        Kind::Mbr => {
            let index = (number as usize).checked_sub(1).ok_or(ERR_NO_VOLUME)?;
            let m = table.mbr.get(index).copied().ok_or(ERR_NO_VOLUME)?;
            if m.kind == 0 || gpt::mbr_extended(m.kind) || m.kind == 0xee {
                return Err(ERR_NO_VOLUME);
            }
            (m.first, m.sectors, PartKind::Mbr(m.kind))
        }
        Kind::Gpt => {
            let slot = number.checked_sub(1).ok_or(ERR_NO_VOLUME)?;
            let mut found = None;
            let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
                if e.slot == slot {
                    found = Some(*e);
                }
                e.slot < slot
            });
            device(state, listed, name)?;
            let e = found.ok_or(ERR_NO_VOLUME)?;
            let toren = table
                .toren
                .is_some_and(|(_, f, l)| e.first <= l && f <= e.last);
            if e.kind == gpt::TOREN_TFS || toren {
                return Err(ERR_DENIED);
            }
            let sectors = e.last.checked_sub(e.first).and_then(|n| n.checked_add(1));
            (
                e.first,
                sectors.ok_or(ERR_NO_VOLUME)?,
                PartKind::Gpt(e.kind),
            )
        }
        Kind::Damaged(_) => return Err(ERR_DENIED),
        Kind::None => return Err(ERR_NO_VOLUME),
    };
    match first.checked_add(sectors) {
        Some(end) if sectors > 0 && end <= total && (first > 0 || table.kind == Kind::None) => {
            Ok((first, sectors, kind))
        }
        _ => Err(ERR_NO_VOLUME),
    }
}

/// `READ` on the foreign endpoint, `READ` and `WRITE` on the FAT endpoint: `u64 sector`, `u32
/// count` (sectors), `u32 window_offset`, relative to the opened partition.
fn foreign_io(
    disk: &mut impl Device,
    state: &mut State,
    source: Source,
    op: u32,
    payload: &[u8],
    name: &str,
) -> Result<usize, u32> {
    let (f, slot) = match source {
        Source::Fat => (state.fat, SLOT_FAT),
        _ => (state.foreign, SLOT_FOREIGN),
    };
    if !f.open {
        return Err(ERR_BUSY);
    }
    let (Some(sector), Some(count), Some(offset), 16) = (
        u64_at(payload, 0),
        u32_at(payload, 8),
        u32_at(payload, 12),
        payload.len(),
    ) else {
        return Err(ERR_MALFORMED);
    };
    let size = disk.sector_size();
    let (count, offset) = (u64::from(count), u64::from(offset));
    let in_window = offset
        .checked_add(count * size)
        .is_some_and(|end| end <= WINDOW_BYTES);
    let in_partition = sector
        .checked_add(count)
        .is_some_and(|end| end <= f.sectors);
    if count == 0 || !offset.is_multiple_of(size) || !in_window || !in_partition {
        return Err(ERR_RANGE);
    }
    if state.failed {
        return Err(ERR_IO);
    }
    // `in_partition` and `foreign_partition` keep this inside the partition and the disk.
    let at = f.first.checked_add(sector).ok_or(ERR_RANGE)?;
    let done = if op == WRITE {
        disk.write(at, count, slot, offset)
    } else {
        disk.read(at, count, slot, offset)
    };
    device(state, done, name)
}

/// `READ`, `WRITE`, `FLUSH` and `DISCARD` after `OPEN`.
fn request_op(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    name: &str,
) -> Result<usize, u32> {
    if !state.open {
        return Err(ERR_BUSY);
    }
    match op {
        READ | WRITE => {
            let (Some(block), Some(count), Some(offset), 16) = (
                u64_at(payload, 0),
                u32_at(payload, 8),
                u32_at(payload, 12),
                payload.len(),
            ) else {
                return Err(ERR_MALFORMED);
            };
            protocol::check(state.blocks, block, count, offset)?;
            if op == WRITE && state.read_only {
                return Err(ERR_READ_ONLY);
            }
            if state.failed {
                return Err(ERR_IO);
            }
            let sectors = u64::from(count) * state.sectors_per_block;
            let sector = partition_sector(state, block, sectors).ok_or(ERR_RANGE)?;
            let offset = u64::from(offset);
            debug_assert!(offset + u64::from(count) * BLOCK <= WINDOW_BYTES);
            // `check` keeps the range inside the window; the driver checks it again.
            let done = if op == READ {
                disk.read(sector, sectors, SLOT_MAIN, offset)
            } else {
                disk.write(sector, sectors, SLOT_MAIN, offset)
            };
            device(state, done, name)
        }
        FLUSH if payload.is_empty() => {
            if state.failed {
                return Err(ERR_IO);
            }
            let done = disk.flush();
            device(state, done, name)
        }
        DISCARD => {
            let (Some(block), Some(count), 16) =
                (u64_at(payload, 0), u64_at(payload, 8), payload.len())
            else {
                return Err(ERR_MALFORMED);
            };
            match block.checked_add(count) {
                Some(end) if count > 0 && end <= state.blocks => Ok(0),
                _ => Err(ERR_RANGE),
            }
        }
        _ => Err(ERR_MALFORMED),
    }
}

/// The disk sector of partition block `block`, for a request of `sectors` sectors: `None`
/// unless the whole request lies inside the served partition. `protocol::check` has already
/// bounded the request by the partition's size; this checks again, with checked arithmetic,
/// after adding the partition's offset, so a request can never reach another partition.
fn partition_sector(state: &State, block: u64, sectors: u64) -> Option<u64> {
    let size = state.blocks.checked_mul(state.sectors_per_block)?;
    let end = state.first.checked_add(size)?;
    let sector = block
        .checked_mul(state.sectors_per_block)
        .and_then(|s| s.checked_add(state.first))?;
    (sector.checked_add(sectors)? <= end).then_some(sector)
}

/// `DESCRIBE`: the disk and its partitions from the `from`th on. `scratch` is the sector
/// buffer for reading the GPT entry array again.
fn describe(
    disk: &mut impl Device,
    state: &mut State,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    use crate::protocol::*;
    let (Some(from), 4) = (u32_at(payload, 0), payload.len()) else {
        return Err(ERR_MALFORMED);
    };
    if out.len() < DESCRIBE_HEADER {
        return Err(ERR_MALFORMED);
    }
    let table = state.table;
    let head = &mut out[..DESCRIBE_HEADER];
    head.fill(0);
    head[D_SECTORS..D_SECTORS + 8].copy_from_slice(&disk.sectors().to_le_bytes());
    head[D_SECTOR_SIZE..D_SECTOR_SIZE + 4]
        .copy_from_slice(&(disk.sector_size() as u32).to_le_bytes());
    head[D_TABLE] = match table.kind {
        Kind::None => TABLE_NONE,
        Kind::Gpt => TABLE_GPT,
        Kind::Mbr => TABLE_MBR,
        Kind::Damaged(_) => TABLE_DAMAGED,
    };
    head[D_STATUS] = table.status;
    if state.blocks > 0 {
        let served = (state.slot + 1) as u16;
        head[D_SERVED..D_SERVED + 2].copy_from_slice(&served.to_le_bytes());
        head[D_READ_ONLY] = u8::from(state.read_only);
    }
    head[D_FAILED] = u8::from(state.failed);
    head[D_TOTAL..D_TOTAL + 4].copy_from_slice(&table.used.to_le_bytes());
    let text = |to: &mut [u8], text: &str| {
        for (d, s) in to.iter_mut().zip(text.bytes().filter(u8::is_ascii)) {
            *d = s;
        }
    };
    text(&mut head[D_MODEL..D_MODEL + 40], disk.model());
    text(&mut head[D_DRIVER..D_DRIVER + 12], name);
    if let Kind::Damaged(why) = table.kind {
        text(&mut head[D_REASON..D_REASON + 48], why);
    }
    let room = ((out.len() - DESCRIBE_HEADER) / RECORD).min(RECORDS_MAX);
    let mut count = 0usize;
    let records = &mut out[DESCRIBE_HEADER..];
    match table.kind {
        Kind::Mbr => {
            for (i, m) in table
                .mbr
                .iter()
                .enumerate()
                .filter(|(_, m)| m.kind != 0)
                .skip(from as usize)
            {
                if count == room {
                    break;
                }
                let r = &mut records[count * RECORD..(count + 1) * RECORD];
                r.fill(0);
                r[R_NUMBER..R_NUMBER + 4].copy_from_slice(&(i as u32 + 1).to_le_bytes());
                r[R_MBR_TYPE] = m.kind;
                r[R_FIRST..R_FIRST + 8].copy_from_slice(&m.first.to_le_bytes());
                let last = (m.first + m.sectors).saturating_sub(1);
                r[R_LAST..R_LAST + 8].copy_from_slice(&last.to_le_bytes());
                count += 1;
            }
        }
        Kind::Gpt if !state.failed && room > 0 => {
            let listed = gpt::entries(&mut Raw(disk), &table, from, scratch, |e| {
                let r = &mut records[count * RECORD..(count + 1) * RECORD];
                r.fill(0);
                r[R_NUMBER..R_NUMBER + 4].copy_from_slice(&(e.slot + 1).to_le_bytes());
                r[R_TYPE..R_TYPE + 16].copy_from_slice(&e.kind);
                r[R_FIRST..R_FIRST + 8].copy_from_slice(&e.first.to_le_bytes());
                r[R_LAST..R_LAST + 8].copy_from_slice(&e.last.to_le_bytes());
                r[R_ATTRIBUTES..R_ATTRIBUTES + 8].copy_from_slice(&e.attributes.to_le_bytes());
                r[R_NAME..R_NAME + 72].copy_from_slice(&e.name);
                count += 1;
                count < room
            });
            device(state, listed, name)?;
        }
        _ => {}
    }
    out[D_COUNT..D_COUNT + 4].copy_from_slice(&(count as u32).to_le_bytes());
    Ok(DESCRIBE_HEADER + count * RECORD)
}

/// Pass a client's window on to the driver. A dead driver fails the disk closed.
fn attach(disk: &mut impl Device, state: &mut State, slot: u32, window: Handle) -> Result<(), u32> {
    let attached = disk.attach(slot, window);
    if attached == Err(ERR_IO) {
        state.failed = true;
    }
    attached
}

/// A device result: the first error stops the device for good.
fn device(state: &mut State, done: Result<(), &'static str>, name: &str) -> Result<usize, u32> {
    match done {
        Ok(()) => Ok(0),
        Err(error) => {
            state.failed = true;
            report(format_args!(
                "{name}: FAIL {error}; refusing further requests\n"
            ));
            Err(ERR_IO)
        }
    }
}

/// `ERASE` (install mode only): `u64` sectors, the disk size the installer showed the user. The
/// disk must still have that size and room for the mode A layout. Overwrites the partition
/// table with zeros and flushes: from here on the disk has no table (docs/INSTALLER.md, "Write
/// order and crash safety", step 1).
#[inline(never)]
fn erase(
    disk: &mut impl Device,
    state: &mut State,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<usize, u32> {
    let (Some(sectors), 8) = (u64_at(payload, 0), payload.len()) else {
        return Err(ERR_MALFORMED);
    };
    if state.mode != Mode::Install {
        return Err(ERR_DENIED);
    }
    if state.failed {
        return Err(ERR_IO);
    }
    if disk.is_read_only() {
        return Err(ERR_READ_ONLY);
    }
    if sectors != disk.sectors() {
        report(format_args!(
            "{name}: install: the disk's size changed since it was shown; nothing written\n"
        ));
        return Err(ERR_RANGE);
    }
    let layout = gpt::install_layout(disk.sector_size(), sectors).ok_or(ERR_RANGE)?;
    report(format_args!(
        "{name}: install: erasing the partition table\n"
    ));
    let done = gpt::erase(&mut Raw(disk)).and_then(|()| flush(disk));
    device(state, done, name)?;
    let read = gpt::read_with(&mut Raw(disk), scratch);
    device(state, read.map(|_| ()), name)?;
    state.table = read.unwrap_or(Table::none());
    state.layout = Some(layout);
    Ok(0)
}

/// `TABLE` (install mode only, after `ERASE`): write the new GPT with the EFI system partition
/// and the Toren partition, flush, and read it back. The installer has written and checked both
/// partitions' contents before (step 4 of the write order).
#[inline(never)]
fn table(
    disk: &mut impl Device,
    state: &mut State,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<usize, u32> {
    if !payload.is_empty() {
        return Err(ERR_MALFORMED);
    }
    let Some(layout) = state.layout.filter(|_| state.mode == Mode::Install) else {
        return Err(ERR_DENIED);
    };
    if state.failed {
        return Err(ERR_IO);
    }
    let entries = [
        gpt::NewEntry {
            kind: gpt::EFI_SYSTEM,
            guid: random_guid(),
            first: layout.esp.0,
            last: layout.esp.1,
            name: "EFI system partition",
        },
        gpt::NewEntry {
            kind: gpt::TOREN_TFS,
            guid: random_guid(),
            first: layout.toren.0,
            last: layout.toren.1,
            name: "Toren TFS",
        },
    ];
    report(format_args!(
        "{name}: install: writing the new partition table\n"
    ));
    let done = gpt::write_table(&mut Raw(disk), random_guid(), &entries).and_then(|()| flush(disk));
    device(state, done, name)?;
    let read = gpt::read_with(&mut Raw(disk), scratch);
    device(state, read.map(|_| ()), name)?;
    let table = read.unwrap_or(Table::none());
    state.table = table;
    if !table.writable()
        || table.status != 0
        || table.used != 2
        || table.toren != Some((1, layout.toren.0, layout.toren.1))
    {
        report(format_args!(
            "{name}: install: FAIL the new partition table does not read back as written\n"
        ));
        return Err(ERR_IO);
    }
    Ok(0)
}

/// Flush the disk's write cache, if it has one.
fn flush(disk: &mut impl Device) -> Result<(), &'static str> {
    if disk.can_flush() {
        disk.flush()
    } else {
        Ok(())
    }
}
