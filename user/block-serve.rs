// SPDX-License-Identifier: MIT OR Apache-2.0
//! The block service of the partition server (`part-server`, DOS-180): one client, requests
//! over the `block` endpoint, data through the client's shared window (`block-protocol.rs`,
//! docs/STORAGE_DRIVERS.md "Partition layer"). The disk itself is the block driver's raw disk
//! service (`disk-protocol.rs`), reached through [`Device`]: the client's window is passed on to
//! the driver, so data is copied once, between the device and the window. This process parses
//! the untrusted partition table and holds no DMA grant; the driver parses nothing. Fails
//! closed: after one device error every later request gets `ERR_IO`. Blocks that the disk cannot read are no such error (`ERR_UNREADABLE`), but
//! where the partition table is they are.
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
//! the partition table (`ERASE`), or chooses the free space beside other partitions (`PLACE`); it
//! then writes the contents of the new partitions (`OPEN` with the partition) and finally the
//! table (`TABLE`): a new one, or the old one with Toren's entries added (`gpt::add`).
//!
//! Update mode (`update`, only in the "Update Toren OS" boot, ADR-0058): only on a disk with
//! exactly a layout the installer makes or made (`gpt::installed_layout`), the client may open the
//! system partitions for writing and the Toren partition for reading. While the disk's menu can be
//! read, the slot it starts is read-only, so an update cannot damage the version that works. On a
//! disk with the old layout the client may also have the table converted (`TABLE`), which changes
//! nothing but the old system partition's space (`gpt::convert`). Nothing else is served.
//!
//! A new version on trial (serve mode, `boot=<GUID>`: the partition the system was started from):
//! once the disk is mounted (`MOUNTED`) and the kernel says that the shell or desktop has run for a
//! while ([`BOOT_WORKS`]), the one sector that chooses the slot is written: the new version becomes
//! the usual one (`boot-slots.rs`). No client asks for that by name or gives it any bytes.
//!
//! The other slot (serve mode, the `block-slot` endpoint, ADR-0058 step 3): `updater` may write the
//! slot that the running system was not started from, between `BEGIN` and `OFFER`. This server
//! changes the menu for it, so that at every moment the menu starts a whole version. It serves
//! neither the running slot nor the start partition, and nothing at all when it is not certain which
//! slot is running.
//!
//! The disk manager (ADR-0078, docs/INSTALLER.md "Disks in the running system"): its engine changes single partitions with
//! the operations of install mode, on the `block-manage` endpoint of the disk that Toren runs from, or on the main endpoint
//! of another disk (`manage` argument: nothing else is served there). Each change of the table comes with the driver's table
//! key, which is used for that change and closed. This server refuses the partitions that Toren runs from, whatever the
//! engine asks.

use crate::boot_slots::{
    CUT_OFF, LOCATOR_AT, Locator, Menu, Other, SECTOR, Slot, conf_get, conf_set,
};
use crate::disk_protocol::{
    SLOT_FAT, SLOT_FOREIGN, SLOT_MAIN, SLOT_MANAGE, SLOT_SWAP, SLOT_SYSTEM, SLOTS,
};
use crate::gpt::{self, Kind, Layout, Table};
use crate::protocol::{
    self, AWAIT, BEGIN, BLOCK, CONF_GET, CONF_SET, CREATE, DATA_BASIC, DATA_LINUX, DATA_SWAP,
    DELETE, DISCARD, EMPTY, ERASE, ERR_BUSY, ERR_DENIED, ERR_IO, ERR_MALFORMED, ERR_NO_VOLUME,
    ERR_RANGE, ERR_READ_ONLY, ERR_UNREADABLE, FAILURE, FLAG_AUTO_FORMAT, FLAG_FLUSH,
    FLAG_READ_ONLY, FLUSH, FREE, LABEL, MEND, MOUNTED, OFFER, OK, OPEN, PART_DATA, PART_ESP,
    PART_OLD_ESP, PART_SLOT_A, PART_SLOT_B, PART_TOREN, PLACE, READ, SPACE, START, TABLE,
    UPDATE_CONVERT, UPDATE_NONE, UPDATE_REPAIR, UPDATE_SLOTS, WINDOW_BYTES, WRITE,
};
use crate::target::report;
use crate::volume_label;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, ReplyToken, when_there_is_memory,
};

/// What the partition server was started for (its argument).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Serve,
    Install,
    Update,
    /// A disk that Toren does not run from, for the disk manager alone.
    Manage,
}

/// The kernel's bit in the `boot` notification: the shell or desktop has run for a minute. The
/// bits below it are the endpoints' (`Sources`).
pub const BOOT_WORKS: u64 = 1 << 8;

/// The bits in the `found` notification, raised together: the server has looked at the disk;
pub const FOUND_LOOKED: u64 = 1;
/// the disk has a place for the user's files: a Toren partition, or it is a blank virtual test disk;
pub const FOUND_FILES: u64 = 2;
/// the running system was started from one of its partitions.
pub const FOUND_START: u64 = 4;

/// What the kernel gives in serve mode to a system that was started from a GPT partition.
#[derive(Clone, Copy)]
pub struct Boot {
    /// The GUID of the partition the kernel was read from.
    pub partition: gpt::Guid,
    /// Raised with [`BOOT_WORKS`]; the server also waits on it for its endpoints.
    pub works: Notification,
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
    /// The bytes that the device gets at once.
    fn most(&self) -> u32;
    /// The disk's model, or "" when the device does not report one.
    fn model(&self) -> &str;
    /// Pass a client's window on to the driver, into `slot` (`disk-protocol.rs` `SLOT_*`). The
    /// handle is consumed. `Ok`: how many bytes of it requests can use. `Err`: a block protocol `ERR_*` code (`ERR_MALFORMED` for a window
    /// the driver refuses, `ERR_IO` when the driver is gone).
    fn attach(&mut self, slot: u32, window: Handle) -> Result<u64, u32>;
    /// Read `count` sectors from `sector` into window `slot` at byte `offset`.
    fn read(&mut self, sector: u64, count: u64, slot: u32, offset: u64)
    -> Result<(), &'static str>;
    /// Asked after a read that failed: whether the disk only cannot read some of the sectors, and takes more requests.
    fn goes_on(&self) -> bool;
    /// Write `count` sectors from window `slot` at byte `offset`.
    fn write(
        &mut self,
        sector: u64,
        count: u64,
        slot: u32,
        offset: u64,
    ) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
    /// Use the table key for what [`Device::write_buf`] writes, until [`Device::lock_table`]. The handle is consumed. `false`:
    /// it is not this disk's key.
    fn unlock_table(&mut self, key: Handle) -> bool;
    /// Close the key.
    fn lock_table(&mut self);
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
    /// A blank virtual test disk, which gets a partition table when the file service opens it.
    blank: bool,
    mode: Mode,
    /// The partitions the installer may open, always with slots: in install mode set by a
    /// successful `ERASE`, in update mode by `probe` when the disk is an installed one.
    layout: Option<Layout>,
    /// Install mode, after `PLACE`: where Toren's entries go in the disk's own table. `None` after
    /// `ERASE`: the table is a new one.
    beside: Option<gpt::Room>,
    update: Update,
    trial: Option<Trial>,
    idle: Option<Idle>,
    /// How many bytes of the window in each of the driver's slots requests can use. 0: there is none.
    windows: [u64; SLOTS as usize],
    foreign: Foreign,
    /// The partition the FAT/exFAT write endpoint serves.
    fat: Foreign,
    /// The partition that the disk manager writes a new file system in.
    managed: Foreign,
    /// The swap partition, after its `OPEN`: its first sector and its size in protocol blocks.
    swap: Option<(u64, u64)>,
    /// The partition that the kernel was read from.
    started: Option<gpt::Guid>,
    /// The disk manager's change is being made: the table key is there.
    has_key: bool,
}

/// What `probe` found in update mode.
#[derive(Clone, Copy)]
struct Update {
    /// `UPDATE_*`.
    kind: u8,
    /// The old layout's system partition, for reading its `boot.conf`.
    old_esp: Option<gpt::Range>,
    /// The slot the menu starts: read-only.
    usual: Option<Slot>,
}

/// A new version that was started and is not the usual one yet.
#[derive(Clone, Copy)]
struct Trial {
    running: Slot,
    esp: gpt::Range,
    mounted: bool,
    works: bool,
}

/// The system slot that the running system was not started from, for the `block-slot` endpoint.
#[derive(Clone, Copy)]
struct Idle {
    running: Slot,
    esp: gpt::Range,
    /// The number of `esp` among the disk's partitions.
    start: u32,
    /// Its first sector, and its size in protocol blocks.
    first: u64,
    blocks: u64,
    open: bool,
    /// Between `BEGIN` and `OFFER`: the menu does not start it, so it may be written.
    begun: bool,
}

/// The partition server's endpoints besides the main one, those the kernel gave (only in
/// `Mode::Serve`, as [`Boot`] is).
#[derive(Clone, Copy)]
pub struct Others {
    /// `block-ro`: the disk's other partitions, read-only.
    pub foreign: Option<Endpoint>,
    /// `block-fat`: one FAT or exFAT partition, read and write.
    pub fat: Option<Endpoint>,
    /// `block-slot`: the system slot that is not running.
    pub slot: Option<Endpoint>,
    /// `block-conf`: some of the settings in `toren/boot.conf`.
    pub conf: Option<Endpoint>,
    /// `block-manage`: the disk manager's.
    pub manage: Option<Endpoint>,
    /// `block-swap`: the swap partition.
    pub swap: Option<Endpoint>,
}

/// Serve until the client is gone (`Ok`) or the endpoint fails. `name` prefixes console lines.
/// `mode`: see the module documentation.
pub fn serve(
    disk: &mut impl Device,
    endpoint: Endpoint,
    others: Others,
    name: &str,
    mode: Mode,
    boot: Option<Boot>,
    found: Option<Notification>,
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
        blank: false,
        mode,
        layout: None,
        beside: None,
        update: Update {
            kind: UPDATE_NONE,
            old_esp: None,
            usual: None,
        },
        trial: None,
        idle: None,
        windows: [0; SLOTS as usize],
        foreign: Foreign::default(),
        fat: Foreign::default(),
        managed: Foreign::default(),
        swap: None,
        started: boot.map(|boot| boot.partition),
        has_key: false,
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
    let boot = boot.filter(|_| mode == Mode::Serve);
    if let Some(boot) = boot.filter(|_| !state.failed) {
        let found = find_slots(disk, &mut state, &boot.partition, &mut buffers[0], name);
        let _ = device(&mut state, found, name);
    }
    if let Some(found) = found {
        let mut bits = FOUND_LOOKED;
        if state.blocks > 0 || state.blank {
            bits |= FOUND_FILES;
        }
        if let Some(boot) = boot.filter(|_| !state.failed) {
            let table = state.table;
            let listed = gpt::entries(&mut Raw(disk), &table, 0, &mut buffers[0], |e| {
                if e.guid == boot.partition {
                    bits |= FOUND_START;
                }
                bits & FOUND_START == 0
            });
            let _ = device(&mut state, listed, name);
        }
        found
            .signal(bits)
            .map_err(|_| "the kernel does not listen")?;
    }
    let others = [
        (Source::Foreign, others.foreign),
        (Source::Fat, others.fat),
        (Source::Slot, others.slot),
        (Source::Conf, others.conf),
        (Source::Manage, others.manage),
        (Source::Swap, others.swap),
    ]
    .map(|(source, endpoint)| Some((source, endpoint.filter(|_| mode == Mode::Serve)?)));
    let works = boot.map(|b| b.works);
    serve_loop(disk, &mut state, buffers, endpoint, others, works, name)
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

/// Read the partition table and choose the partition to serve. `Err`: the device failed.
#[inline(never)]
fn probe(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), &'static str> {
    let table = gpt::read_with(&mut Raw(disk), scratch)?;
    if state.mode == Mode::Update {
        state.table = table;
        return probe_update(disk, state, scratch, name);
    }
    if state.mode == Mode::Install {
        state.table = table;
        report(format_args!(
            "{name}: install mode: the disk is listed, and written only after the installer's \
             confirmation\n"
        ));
        return Ok(());
    }
    state.table = table;
    if state.mode == Mode::Manage {
        report(format_args!("{name}: only for the disk manager\n"));
        return Ok(());
    }
    if table.kind == Kind::None && disk.auto_format() && !disk.is_read_only() && blank(disk)? {
        state.blank = gpt::new_partition(disk.sector_size(), disk.sectors()).is_some();
        if state.blank {
            // Not before it is the disk that is used (`prepare`).
            report(format_args!("{name}: blank virtual test disk\n"));
        } else {
            report(format_args!(
                "{name}: the disk is too small for a Toren partition: not serving it\n"
            ));
        }
        return Ok(());
    }
    choose(disk, state, name)
}

/// The file service opens a blank virtual test disk: write its partition table.
#[inline(never)]
fn prepare(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), &'static str> {
    state.blank = false;
    let size = disk.sector_size();
    let Some((first, last)) = gpt::new_partition(size, disk.sectors()) else {
        return Ok(());
    };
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
    state.table = gpt::read_with(&mut Raw(disk), scratch)?;
    choose(disk, state, name)
}

/// The partition that the file service gets, from the table that was read.
fn choose(disk: &mut impl Device, state: &mut State, name: &str) -> Result<(), &'static str> {
    let table = state.table;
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

/// Update mode: is this a disk the installer made, and how can it be updated?
#[inline(never)]
fn probe_update(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), &'static str> {
    let table = state.table;
    let size = disk.sector_size();
    let mut found = gpt::installed_layout(&mut Raw(disk), &table, scratch)?;
    if let Some(layout) = found {
        let first = &mut scratch[..size as usize];
        disk.read_buf(layout.esp.0, first)?;
        let cut_off = first.starts_with(CUT_OFF.as_bytes());
        if table.status != 0 && !cut_off {
            // Damaged by something else than an interrupted conversion.
            found = None;
        } else if layout.slots.is_none() || table.status != 0 {
            state.layout = gpt::converted_layout(size, disk.sectors());
            state.update.old_esp = layout.slots.is_none().then_some(layout.esp);
            state.update.kind = UPDATE_CONVERT;
        } else {
            state.layout = found;
            let menu = if cut_off {
                None
            } else {
                read_menu(disk, layout.esp, scratch)?
            };
            state.update.usual = menu.map(|(_, menu)| menu.usual);
            state.update.kind = if menu.is_some() {
                UPDATE_SLOTS
            } else {
                UPDATE_REPAIR
            };
        }
    }
    report(format_args!(
        "{name}: update mode: {}\n",
        match (found, state.update.kind) {
            (None, _) => "not a complete Toren installation, nothing on the disk is served",
            (_, UPDATE_SLOTS) =>
                "two system slots; only the one that is not started may be written, after the \
                 installer's confirmation",
            (_, UPDATE_CONVERT) =>
                "one system partition; it is converted to two slots only after the installer's \
                 confirmation",
            _ =>
                "two system slots, but no readable start menu; they are written only after the \
                 installer's confirmation",
        }
    ));
    Ok(())
}

/// The selector's menu: where it is (bytes from the partition's start) and what it says. `None`
/// when the selector is not one, or is damaged.
fn read_menu(
    disk: &mut impl Device,
    esp: gpt::Range,
    scratch: &mut [u8; MAX_MESSAGE],
) -> Result<Option<(u64, Menu)>, &'static str> {
    let found = read_selector(disk, esp, scratch, |locator| locator.menu)?;
    Ok(found.and_then(|(at, file)| Some((at, Menu::parse(&file)?))))
}

/// One of the selector's two files, and where it is. `None` when the selector is not one.
fn read_selector(
    disk: &mut impl Device,
    esp: gpt::Range,
    scratch: &mut [u8; MAX_MESSAGE],
    which: impl FnOnce(&Locator) -> u64,
) -> Result<Option<(u64, [u8; SECTOR])>, &'static str> {
    let size = disk.sector_size();
    let bytes = (esp.1 + 1 - esp.0) * size;
    let buf = &mut scratch[..size as usize];
    let mut read = |at: u64| -> Result<[u8; SECTOR], &'static str> {
        disk.read_buf(esp.0 + at / size, buf)?;
        let mut sector = [0u8; SECTOR];
        sector.copy_from_slice(&buf[(at % size) as usize..][..SECTOR]);
        Ok(sector)
    };
    if read(0)?[510..] != [0x55, 0xAA] {
        return Ok(None);
    }
    let Some(locator) = Locator::parse(&read(LOCATOR_AT)?, bytes) else {
        return Ok(None);
    };
    let at = which(&locator);
    Ok(Some((at, read(at)?)))
}

/// Serve mode: was the running system (read from `partition`) started from a slot on this disk?
/// Then the other one may be updated, and if the running one is on trial there is something to do
/// when it has worked.
#[inline(never)]
fn find_slots(
    disk: &mut impl Device,
    state: &mut State,
    partition: &gpt::Guid,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), &'static str> {
    let table = state.table;
    if disk.is_read_only() || table.status != 0 {
        return Ok(());
    }
    let layout = gpt::installed_layout(&mut Raw(disk), &table, scratch)?;
    let Some((esp, slots)) = layout.and_then(|l| Some((l.esp, l.slots?))) else {
        return Ok(());
    };
    let (mut running, mut start) = (None, 0);
    gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
        if (e.first, e.last) == esp {
            start = e.slot + 1;
        }
        if e.kind == gpt::TOREN_SLOT && e.guid == *partition {
            running = [Slot::A, Slot::B]
                .into_iter()
                .find(|slot| slots[slot.index()] == (e.first, e.last));
        }
        true
    })?;
    let Some(running) = running else {
        return Ok(());
    };
    let (first, last) = slots[running.other().index()];
    state.idle = Some(Idle {
        running,
        esp,
        start,
        first,
        blocks: (last + 1 - first) / state.sectors_per_block,
        open: false,
        begun: false,
    });
    let Some((_, menu)) = read_menu(disk, esp, scratch)? else {
        return Ok(());
    };
    if menu.worked(running).is_some() {
        report(format_args!(
            "{name}: this is a new version of Toren OS, started for a try; it becomes the usual \
             one when it has worked for a minute\n"
        ));
        state.trial = Some(Trial {
            running,
            esp,
            mounted: false,
            works: false,
        });
    }
    Ok(())
}

/// The new version on trial is mounted and has run for a while: let the menu start it from now
/// on. When that fails the old version stays the usual one, and the disk is used as before (a
/// device error stops it at the next request).
fn trial_worked(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) {
    let Some(trial) = state.trial.filter(|t| t.mounted && t.works) else {
        return;
    };
    state.trial = None;
    // With the old version as the previous one. `None`: it is not on trial any more.
    match change_menu(disk, trial.esp, scratch, |menu| menu.worked(trial.running)) {
        Ok(true) => report(format_args!(
            "{name}: the new version works and is the usual one from now on; the old one is in \
             the start menu as the previous version\n"
        )),
        Ok(false) => {}
        Err(error) => report(format_args!(
            "{name}: WARNING {error} while making the new version the usual one\n"
        )),
    }
}

/// Change the start menu. One 512-byte sector changes, and the disk sector around it is written
/// once, so a power cut leaves the old or the new menu. `false`: the menu cannot be read, or
/// `change` says that nothing is to be done.
#[inline(never)]
fn change_menu(
    disk: &mut impl Device,
    esp: gpt::Range,
    scratch: &mut [u8; MAX_MESSAGE],
    change: impl FnOnce(Menu) -> Option<Menu>,
) -> Result<bool, &'static str> {
    // As it is now, not as it was at the start.
    let now = read_menu(disk, esp, scratch)?;
    let Some((at, new)) = now.and_then(|(at, menu)| Some((at, change(menu)?))) else {
        return Ok(false);
    };
    change_sector(disk, esp, at, &new.file(), scratch)?;
    Ok(true)
}

/// Write one of the selector's 512-byte files, `at` bytes from the partition's start. The disk sector around it is
/// written once, so a power cut leaves the old file or the new one.
fn change_sector(
    disk: &mut impl Device,
    esp: gpt::Range,
    at: u64,
    new: &[u8; SECTOR],
    scratch: &mut [u8; MAX_MESSAGE],
) -> Result<(), &'static str> {
    let size = disk.sector_size();
    let sector = esp.0 + at / size;
    let place = (at % size) as usize..(at % size) as usize + SECTOR;
    let buf = &mut scratch[..size as usize];
    disk.read_buf(sector, buf)?;
    buf[place.clone()].copy_from_slice(new);
    disk.write_buf(sector, buf)?;
    flush(disk)?;
    disk.read_buf(sector, buf)?;
    if buf[place] != *new {
        return Err("a boot file does not read back as written");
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
    others: [Option<(Source, Endpoint)>; 6],
    works: Option<Notification>,
    name: &str,
) -> Result<(), &'static str> {
    let [request, reply] = buffers;
    let mut sources = Sources::new(endpoint, others, works, name);
    // Waits for a swap partition (`AWAIT`).
    let mut waits: Option<ReplyToken> = None;
    loop {
        let mut message = Message::new(request).map_err(|_| "message buffer")?;
        let (source, token) = match sources.next(&mut message)? {
            Event::Call(Source::Main, token) if state.mode == Mode::Manage => {
                (Source::Manage, token)
            }
            Event::Call(source, token) => (source, token),
            Event::Gone => return Ok(()),
            Event::Works => {
                if let Some(trial) = &mut state.trial {
                    trial.works = true;
                    trial_worked(disk, state, request, name);
                }
                continue;
            }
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
        // Every request payload is at most 24 bytes: copy it out, which frees `request`.
        let decoded = match protocol::decode(message.bytes()) {
            Ok(packet) if packet.payload.len() <= 24 => {
                let mut payload = [0u8; 24];
                payload[..packet.payload.len()].copy_from_slice(packet.payload);
                Some((packet.op, payload, packet.payload.len()))
            }
            _ => None,
        };
        if let (Source::Swap, Some((AWAIT, _, 0)), false, None) =
            (source, decoded, window.is_some(), &waits)
            && !state.failed
            && swap_partition(disk, state, request, name) == Err(ERR_NO_VOLUME)
        {
            report(format_args!(
                "{name}: no swap partition: programs share the memory there is\n"
            ));
            waits = Some(token);
            continue;
        }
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
                Some((LABEL, payload, 4)) if window.is_none() => {
                    label(disk, state, &payload, request, out, name)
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
            (Source::Slot, Some((op, payload, len))) if !extra => slot_request(
                disk,
                state,
                op,
                &payload[..len],
                &mut window,
                request,
                out,
                name,
            ),
            (Source::Slot, _) => Err(ERR_MALFORMED),
            (Source::Conf, Some((op, payload, len))) if window.is_none() => {
                boot_conf(disk, state, op, &payload[..len], request, out, name)
            }
            (Source::Conf, _) => Err(ERR_MALFORMED),
            (Source::Manage, Some((op, payload, len))) if !extra => manage_request(
                disk,
                state,
                op,
                &payload[..len],
                &mut window,
                request,
                out,
                name,
            ),
            (Source::Manage, _) => Err(ERR_MALFORMED),
            (Source::Swap, Some((op, payload, len))) if !extra => swap_request(
                disk,
                state,
                op,
                &payload[..len],
                &mut window,
                request,
                out,
                name,
            ),
            (Source::Swap, _) => Err(ERR_MALFORMED),
            (Source::Main, decoded) => match decoded {
                Some((OPEN, payload, len)) if !extra => {
                    if state.blank {
                        let prepared = prepare(disk, state, request, name);
                        let _ = device(state, prepared, name);
                    }
                    open(
                        disk,
                        state,
                        window.take(),
                        &payload[..len],
                        request,
                        out,
                        name,
                    )
                }
                Some((LABEL, payload, 4)) if window.is_none() => {
                    label(disk, state, &payload, request, out, name)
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
                Some((SPACE, _, 0)) if window.is_none() => space(disk, state, request, out, name),
                Some((PLACE, payload, len @ (16 | 24))) if window.is_none() => {
                    place(disk, state, &payload[..len], request, name)
                }
                Some((op @ (FREE | CREATE | DELETE | EMPTY | MEND), payload, len))
                    if window.is_none() =>
                {
                    partitions(disk, state, op, &payload[..len], request, out, name)
                }
                Some((MOUNTED, _, 0)) if window.is_none() => {
                    if !state.open || state.mode != Mode::Serve {
                        Err(ERR_DENIED)
                    } else {
                        if let Some(trial) = &mut state.trial {
                            trial.mounted = true;
                            trial_worked(disk, state, request, name);
                        }
                        Ok(0)
                    }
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
        send(token, reply, op, len)?;
        let changed = source == Source::Manage
            && matches!(decoded, Some((CREATE | DELETE | EMPTY | MEND, _, _)));
        if changed
            && op == OK
            && waits.is_some()
            && swap_partition(disk, state, request, name).is_ok()
            && let Some(token) = waits.take()
        {
            send(token, reply, OK, 0)?;
        }
    }
}

/// The reply whose `len` bytes after the header are in the buffer.
fn send(
    mut token: ReplyToken,
    reply: &mut [u8; MAX_MESSAGE],
    op: u32,
    len: usize,
) -> Result<(), &'static str> {
    let mut answer = Message::new(reply).map_err(|_| "message buffer")?;
    if HEADER_SIZE + len <= token.capacity() {
        let size = protocol::encode(answer.buffer_mut(), op, len).map_err(|_| "reply encoding")?;
        answer.set_len(size).map_err(|_| "reply length")?;
    }
    match token.reply_in_time(answer) {
        Ok(()) | Err(Error::PeerDead) => Ok(()),
        Err(_) => Err("reply failed"),
    }
}

/// `OPEN`: pass the client's window (writable) on to the driver and
/// describe the served partition.
fn open(
    disk: &mut impl Device,
    state: &mut State,
    window: Option<Handle>,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    let window = window.ok_or(ERR_MALFORMED)?;
    if state.mode != Mode::Serve {
        // One of the partitions of the installer's layout (install mode: after `ERASE`).
        // The installer opens them in turn: a new window replaces the old one.
        let update = state.mode == Mode::Update;
        let chosen = match (state.layout, u32_at(payload, 0), payload.len()) {
            _ if state.failed => Err(ERR_IO),
            (_, Some(PART_DATA), 12) if !update => {
                data_partition(disk, state, payload, scratch, name).map(|range| (range, false))
            }
            (None, _, _) if update => Err(ERR_NO_VOLUME),
            (None, _, _) => Err(ERR_DENIED),
            (Some(l), Some(PART_ESP), 4) => Ok((l.esp, false)),
            // An update only looks at the user's files.
            (Some(l), Some(PART_TOREN), 4) => Ok((l.toren, update)),
            (Some(l), Some(part @ (PART_SLOT_A | PART_SLOT_B)), 4) => {
                let slot = if part == PART_SLOT_A {
                    Slot::A
                } else {
                    Slot::B
                };
                l.slots
                    .map(|slots| (slots[slot.index()], state.update.usual == Some(slot)))
                    .ok_or(ERR_NO_VOLUME)
            }
            (Some(_), Some(PART_OLD_ESP), 4) => state
                .update
                .old_esp
                .map(|esp| (esp, true))
                .ok_or(ERR_NO_VOLUME),
            _ => Err(ERR_MALFORMED),
        };
        let ((first, last), read_only) = match chosen.and_then(|range| {
            if out.len() >= OPENED {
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
    } else if !payload.is_empty() || out.len() < OPENED {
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
    let window = state.windows[SLOT_MAIN as usize];
    Ok(opened(out, state.blocks, flags, disk.most(), window))
}

/// Bytes of the reply to `OPEN`.
const OPENED: usize = 24;

/// The reply to `OPEN`, into `out`, which has room for it.
fn opened(out: &mut [u8], blocks: u64, flags: u32, most: u32, window: u64) -> usize {
    out[..8].copy_from_slice(&blocks.to_le_bytes());
    out[8..12].copy_from_slice(&(BLOCK as u32).to_le_bytes());
    out[12..16].copy_from_slice(&flags.to_le_bytes());
    out[16..20].copy_from_slice(&most.to_le_bytes());
    out[20..OPENED].copy_from_slice(&(window as u32).to_le_bytes());
    OPENED
}

/// `PART_DATA`: where the partition is that gets a new file system. Nothing but one that is for people's
/// files, in the table that the person was shown.
fn data_partition(
    disk: &mut impl Device,
    state: &mut State,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<gpt::Range, u32> {
    let (Some(number), Some(crc)) = (u32_at(payload, 4), u32_at(payload, 8)) else {
        return Err(ERR_MALFORMED);
    };
    whole_table(disk, state, Some(crc))?;
    let table = state.table;
    let mut found = None;
    let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
        if e.slot + 1 == number && e.kind == gpt::MS_BASIC_DATA {
            found = Some((e.first, e.last));
        }
        e.slot + 1 < number
    });
    device(state, listed, name)?;
    found.ok_or(ERR_NO_VOLUME)
}

/// Whether the installer may change the disk's table: an intact GPT, and still the one with the checksum
/// `crc`.
fn changeable(disk: &impl Device, state: &State, crc: Option<u32>) -> Result<(), u32> {
    installing(disk, state)?;
    whole_table(disk, state, crc)
}

/// Whether the table is an intact GPT, on a disk that can be written, and still the one with the checksum `crc`.
fn whole_table(disk: &impl Device, state: &State, crc: Option<u32>) -> Result<(), u32> {
    if state.failed {
        return Err(ERR_IO);
    }
    if disk.is_read_only() {
        return Err(ERR_READ_ONLY);
    }
    let serves = matches!(state.mode, Mode::Install | Mode::Serve | Mode::Manage);
    if !serves || state.table.kind != Kind::Gpt || state.table.status != 0 {
        return Err(ERR_DENIED);
    }
    match crc {
        Some(crc) if crc != state.table.crc => Err(ERR_RANGE),
        _ => Ok(()),
    }
}

/// `FREE`, `CREATE`, `DELETE`, `EMPTY` and `MEND` (`block-protocol.rs`): single partitions, that a person asked for.
#[inline(never)]
fn partitions(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    let out = out.get_mut(..20).ok_or(ERR_MALFORMED)?;
    let table = state.table;
    if op == FREE {
        let (Some(wanted), 4) = (u32_at(payload, 0), payload.len()) else {
            return Err(ERR_MALFORMED);
        };
        whole_table(disk, state, None)?;
        out[..4].copy_from_slice(&table.crc.to_le_bytes());
        let (mut n, mut len) = (0, 4);
        let listed = gpt::free(&mut Raw(disk), &table, scratch, |(first, last)| {
            if n == wanted {
                out[4..12].copy_from_slice(&first.to_le_bytes());
                out[12..20].copy_from_slice(&last.to_le_bytes());
                len = 20;
            }
            n += 1;
        });
        device(state, listed, name)?;
        return Ok(len);
    }
    installing(disk, state)?;
    if state.mode == Mode::Install {
        // What an installation had begun is not valid any more.
        (state.layout, state.beside, state.open) = (None, None, false);
    }
    let mut number = 0;
    let done = match (op, payload.len()) {
        (CREATE, 24) => {
            let (Some(crc), Some(first), Some(last), Some(kind)) = (
                u32_at(payload, 0),
                u64_at(payload, 4),
                u64_at(payload, 12),
                u32_at(payload, 20),
            ) else {
                return Err(ERR_MALFORMED);
            };
            changeable(disk, state, Some(crc))?;
            let (kind, called) = match kind {
                DATA_BASIC => (gpt::MS_BASIC_DATA, "Basic data partition"),
                DATA_LINUX => (gpt::LINUX_FS, "Linux filesystem"),
                // One, on the disk that Toren runs from, where `swap_partition` finds it.
                DATA_SWAP if state.mode == Mode::Serve && state.blocks > 0 => {
                    let mut has = false;
                    let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
                        has |= e.kind == gpt::TOREN_SWAP;
                        !has
                    });
                    device(state, listed, name)?;
                    if has {
                        return Err(ERR_DENIED);
                    }
                    (gpt::TOREN_SWAP, gpt::SWAP_NAME)
                }
                DATA_SWAP => return Err(ERR_DENIED),
                _ => return Err(ERR_MALFORMED),
            };
            let mut inside = false;
            let listed = gpt::free(&mut Raw(disk), &table, scratch, |space| {
                inside |= space.0 <= first && first <= last && last <= space.1;
            });
            device(state, listed, name)?;
            if !inside {
                return Err(ERR_RANGE);
            }
            report(format_args!(
                "{name}: install: a new partition in sectors {first} to {last}\n"
            ));
            let new = gpt::NewEntry {
                kind,
                guid: random_guid(),
                first,
                last,
                name: called,
            };
            clear_ends(disk, first, last)
                .and_then(|()| flush(disk))
                .and_then(|()| change_table(disk, &table, &gpt::Edit::Create(new), scratch))
                .map(|slot| number = slot + 1)
        }
        (DELETE, 8) => {
            let (Some(crc), Some(wanted)) = (u32_at(payload, 0), u32_at(payload, 4)) else {
                return Err(ERR_MALFORMED);
            };
            changeable(disk, state, Some(crc))?;
            let (_, guid) = partition(disk, state, wanted, scratch, name)?;
            report(format_args!(
                "{name}: install: partition {wanted} is taken out of the table\n"
            ));
            change_table(disk, &table, &gpt::Edit::Delete(wanted - 1, guid), scratch).map(|_| ())
        }
        (EMPTY, 8) => {
            if u64_at(payload, 0) != Some(disk.sectors())
                || gpt::new_partition(disk.sector_size(), disk.sectors()).is_none()
            {
                return Err(ERR_RANGE);
            }
            report(format_args!(
                "{name}: install: a new partition table without partitions\n"
            ));
            gpt::erase(&mut Raw(disk))
                .and_then(|()| flush(disk))
                .and_then(|()| empty_table(disk))
                .and_then(|()| flush(disk))
        }
        (MEND, 0) => {
            let half = match gpt::half_edited(&mut Raw(disk), &table, scratch) {
                Ok(half) => half.ok_or(ERR_NO_VOLUME)?,
                Err(error) => return device(state, Err(error), name),
            };
            report(format_args!(
                "{name}: install: the partition table's {} copy is made like the other\n",
                match half {
                    gpt::Half::Back => "second",
                    gpt::Half::Forward => "first",
                }
            ));
            gpt::mend(&mut Raw(disk), half, |raw| flush(raw.0))
        }
        _ => return Err(ERR_MALFORMED),
    };
    device(state, done, name)?;
    let read = gpt::read_with(&mut Raw(disk), scratch);
    device(state, read.map(|_| ()), name)?;
    state.table = read.unwrap_or(Table::none());
    if state.table.kind != Kind::Gpt || state.table.status != 0 {
        report(format_args!(
            "{name}: install: the partition table does not read back as written\n"
        ));
        return Err(ERR_IO);
    }
    if op != CREATE {
        return Ok(0);
    }
    out[..4].copy_from_slice(&number.to_le_bytes());
    out[4..8].copy_from_slice(&state.table.crc.to_le_bytes());
    Ok(8)
}

/// Clear both ends of what becomes a partition, where every file system has what it is recognized by.
#[inline(never)] // its sector buffer must not sit in the caller's frame
fn clear_ends(disk: &mut impl Device, first: u64, last: u64) -> Result<(), &'static str> {
    let size = disk.sector_size();
    let (start, end) = (first * size, (last + 1) * size);
    zero(disk, start, PROBE_BYTES.min(end - start))?;
    zero(
        disk,
        end.saturating_sub(PROBE_BYTES).max(start),
        PROBE_BYTES,
    )
}

#[inline(never)] // apart from the frame of `clear_ends`
fn change_table(
    disk: &mut impl Device,
    table: &Table,
    edit: &gpt::Edit<'_>,
    scratch: &mut [u8; MAX_MESSAGE],
) -> Result<u32, &'static str> {
    gpt::edit(&mut Raw(disk), table, edit, scratch, |raw| flush(raw.0))
}

#[inline(never)] // as above
fn empty_table(disk: &mut impl Device) -> Result<(), &'static str> {
    gpt::write_table(&mut Raw(disk), random_guid(), &[])
}

/// The disk manager's requests (ADR-0078): the operations of install mode for single partitions, with the table key beside
/// each that changes the table. `window`: the one capability that came. `scratch` is the request's buffer, free by now.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn manage_request(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    window: &mut Option<Handle>,
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    let brings = matches!(op, OPEN | CREATE | DELETE | EMPTY | MEND);
    if window.is_some() != brings {
        return Err(ERR_MALFORMED);
    }
    match (op, payload.len()) {
        (protocol::DESCRIBE, _) => describe(disk, state, payload, scratch, out, name),
        (LABEL, 4) => label(disk, state, payload, scratch, out, name),
        (FREE, _) => partitions(disk, state, op, payload, scratch, out, name),
        (CREATE | DELETE | EMPTY | MEND, _) => {
            let area = match op {
                DELETE => {
                    let number = u32_at(payload, 4).ok_or(ERR_MALFORMED)?;
                    Some(partition(disk, state, number, scratch, name)?.0)
                }
                EMPTY => Some((0, disk.sectors() - 1)),
                CREATE => {
                    let (first, last) = (u64_at(payload, 4), u64_at(payload, 12));
                    Some((first.ok_or(ERR_MALFORMED)?, last.ok_or(ERR_MALFORMED)?))
                }
                // It changes no partition.
                _ => None,
            };
            if let Some(area) = area {
                let_go(disk, state, area, scratch, name)?;
            }
            let key = window.take().ok_or(ERR_MALFORMED)?;
            if !disk.unlock_table(key) {
                return Err(ERR_DENIED);
            }
            // From here on nothing returns before the key is closed.
            state.has_key = true;
            let done = partitions(disk, state, op, payload, scratch, out, name);
            state.has_key = false;
            disk.lock_table();
            done
        }
        (OPEN, 12) if u32_at(payload, 0) == Some(PART_DATA) && out.len() >= OPENED => {
            state.managed.open = false;
            let (first, last) = data_partition(disk, state, payload, scratch, name)?;
            let_go(disk, state, (first, last), scratch, name)?;
            attach(
                disk,
                state,
                SLOT_MANAGE,
                window.take().ok_or(ERR_MALFORMED)?,
            )?;
            state.managed = Foreign {
                first,
                sectors: last + 1 - first,
                open: true,
            };
            let flags = if disk.can_flush() { FLAG_FLUSH } else { 0 };
            let blocks = state.managed.sectors / state.sectors_per_block;
            let window = state.windows[SLOT_MANAGE as usize];
            Ok(opened(out, blocks, flags, disk.most(), window))
        }
        _ if !state.managed.open => Err(ERR_BUSY),
        (READ | WRITE, 16) => {
            let Foreign { first, sectors, .. } = state.managed;
            let blocks = sectors / state.sectors_per_block;
            block_io(disk, state, op, payload, (first, blocks), SLOT_MANAGE, name)
        }
        (FLUSH, 0) if !state.failed => {
            let done = flush(disk);
            device(state, done, name)
        }
        (FLUSH, 0) => Err(ERR_IO),
        // Advisory: nothing is discarded.
        (DISCARD, 16) => Ok(0),
        _ => Err(ERR_MALFORMED),
    }
}

/// `READ` and `WRITE` in a whole partition of `blocks` blocks from sector `first`, through window `slot`.
fn block_io(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    (first, blocks): (u64, u64),
    slot: u32,
    name: &str,
) -> Result<usize, u32> {
    let (Some(block), Some(count), Some(offset)) =
        (u64_at(payload, 0), u32_at(payload, 8), u32_at(payload, 12))
    else {
        return Err(ERR_MALFORMED);
    };
    protocol::check(blocks, block, count, state.windows[slot as usize], offset)?;
    if state.failed {
        return Err(ERR_IO);
    }
    let sector = first + block * state.sectors_per_block;
    let (count, offset) = (
        u64::from(count) * state.sectors_per_block,
        u64::from(offset),
    );
    let done = if op == READ {
        disk.read(sector, count, slot, offset)
    } else {
        disk.write(sector, count, slot, offset)
    };
    moved(disk, state, op, done, name)
}

/// Where the partition with this number is, and its GUID.
fn partition(
    disk: &mut impl Device,
    state: &mut State,
    number: u32,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(gpt::Range, gpt::Guid), u32> {
    let table = state.table;
    let mut found = None;
    let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
        if e.slot + 1 == number {
            found = Some(((e.first, e.last), e.guid));
        }
        e.slot + 1 < number
    });
    device(state, listed, name)?;
    found.ok_or(ERR_NO_VOLUME)
}

/// Where Toren runs from, on the disk that it runs from: its files, the start partition, both copies of the system,
/// what the kernel was read from, and the swap partition.
type Runs = [Option<gpt::Range>; 7];

fn runs_from(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<Runs, u32> {
    let mut runs = Runs::default();
    if state.mode != Mode::Serve {
        return Ok(runs);
    }
    // What the file service has, though there may be no such entry any more.
    let sectors = state.blocks * state.sectors_per_block;
    runs[0] = (sectors > 0).then(|| (state.first, state.first + sectors - 1));
    // And what the memory of programs is written to.
    runs[6] = state
        .swap
        .map(|(first, blocks)| (first, first + blocks * state.sectors_per_block - 1));
    let table = state.table;
    let layout = gpt::installed_layout(&mut Raw(disk), &table, scratch);
    device(state, layout.map(|_| ()), name)?;
    if let Ok(Some(layout)) = layout {
        let [a, b] = layout.slots.map_or([None; 2], |slots| slots.map(Some));
        runs[1..5].copy_from_slice(&[Some(layout.esp), Some(layout.toren), a, b]);
    }
    let started = state.started;
    let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
        if started == Some(e.guid) {
            runs[5] = Some((e.first, e.last));
        }
        true
    });
    device(state, listed, name)?;
    Ok(runs)
}

fn meet(a: gpt::Range, b: gpt::Range) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

/// Before something in `area` goes: `ERR_BUSY` if Toren runs from any of it. A program that reads or writes files there
/// (`foreign`) is cut off, so that nothing of it is written afterwards.
fn let_go(
    disk: &mut impl Device,
    state: &mut State,
    area: gpt::Range,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(), u32> {
    let runs = runs_from(disk, state, scratch, name)?;
    if runs.into_iter().flatten().any(|run| meet(run, area)) {
        report(format_args!(
            "{name}: refused: Toren runs from what would be changed\n"
        ));
        return Err(ERR_BUSY);
    }
    for user in [&mut state.foreign, &mut state.fat, &mut state.managed] {
        user.open &= user.sectors == 0 || !meet((user.first, user.first + user.sectors - 1), area);
    }
    Ok(())
}

/// The slot endpoint (`block-protocol.rs`). `scratch` is the request's buffer, free by now.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn slot_request(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    window: &mut Option<Handle>,
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    if state.failed {
        return Err(ERR_IO);
    }
    let mut idle = state.idle.ok_or(ERR_NO_VOLUME)?;
    if window.is_some() != (op == OPEN) {
        return Err(ERR_MALFORMED);
    }
    if op != OPEN && !idle.open {
        return Err(ERR_BUSY);
    }
    match (op, payload.len()) {
        (OPEN, 0) if out.len() >= OPENED => {
            let window = window.take().ok_or(ERR_MALFORMED)?;
            // A client that is gone may have left it half-written: the next one begins again.
            (idle.open, idle.begun) = (false, false);
            state.idle = Some(idle);
            attach(disk, state, SLOT_SYSTEM, window)?;
            idle.open = true;
            state.idle = Some(idle);
            let flags = if disk.can_flush() { FLAG_FLUSH } else { 0 };
            let window = state.windows[SLOT_SYSTEM as usize];
            Ok(opened(out, idle.blocks, flags, disk.most(), window))
        }
        (READ | WRITE, 16) => {
            if op == WRITE && !idle.begun {
                return Err(ERR_DENIED);
            }
            let place = (idle.first, idle.blocks);
            block_io(disk, state, op, payload, place, SLOT_SYSTEM, name)
        }
        (FLUSH, 0) => {
            let done = flush(disk);
            device(state, done, name)
        }
        (START, 0) if out.len() >= 4 => {
            out[..4].copy_from_slice(&idle.start.to_le_bytes());
            Ok(4)
        }
        (BEGIN, 0) if state.trial.is_some() => Err(ERR_BUSY),
        (BEGIN | OFFER, 0) => {
            if op == OFFER && !idle.begun {
                return Err(ERR_DENIED);
            }
            let other = if op == BEGIN {
                Other::Nothing
            } else {
                Other::Trial
            };
            // What is in the slot is on the disk before the menu says so.
            let changed = flush(disk).and_then(|()| {
                change_menu(disk, idle.esp, scratch, |menu| {
                    menu.worked(idle.running).is_none().then_some(Menu {
                        usual: idle.running,
                        other,
                        ..menu
                    })
                })
            });
            let changed = match changed {
                Ok(changed) => changed,
                Err(error) => return device(state, Err(error), name),
            };
            if !changed {
                return Err(ERR_DENIED);
            }
            idle.begun = op == BEGIN;
            state.idle = Some(idle);
            report(format_args!(
                "{name}: {}\n",
                if idle.begun {
                    "the system slot that is not running is written over"
                } else {
                    "the start menu offers the new version for a try"
                }
            ));
            Ok(0)
        }
        _ => Err(ERR_MALFORMED),
    }
}

/// The swap endpoint (`block-protocol.rs`): the disk's swap partition, and nothing else. `scratch` is the request's buffer, free by now.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn swap_request(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    window: &mut Option<Handle>,
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    if state.failed {
        return Err(ERR_IO);
    }
    match (op, payload.len(), window.take()) {
        (AWAIT, 0, None) => match swap_partition(disk, state, scratch, name) {
            Ok(_) => Ok(0),
            // `serve_loop` keeps the first one that waits.
            Err(ERR_NO_VOLUME) => Err(ERR_BUSY),
            Err(why) => Err(why),
        },
        (OPEN, 0, Some(window)) if out.len() >= OPENED => {
            state.swap = None;
            let (first, blocks) = match swap_partition(disk, state, scratch, name) {
                Ok(place) => place,
                Err(why) => {
                    let _ = window.close();
                    return Err(why);
                }
            };
            attach(disk, state, SLOT_SWAP, window)?;
            state.swap = Some((first, blocks));
            let window = state.windows[SLOT_SWAP as usize];
            Ok(opened(out, blocks, 0, disk.most(), window))
        }
        (READ | WRITE, 16, None) => {
            let place = state.swap.ok_or(ERR_BUSY)?;
            block_io(disk, state, op, payload, place, SLOT_SWAP, name)
        }
        (_, _, left) => {
            *window = left;
            Err(ERR_MALFORMED)
        }
    }
}

/// The first sector of the swap partition, and its size in protocol blocks: the only one of its type, in an intact table that can be
/// written.
fn swap_partition(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<(u64, u64), u32> {
    let table = state.table;
    if disk.is_read_only() {
        return Err(ERR_READ_ONLY);
    }
    if table.kind != Kind::Gpt || !table.writable() {
        return Err(ERR_NO_VOLUME);
    }
    let (mut found, mut count) = (None, 0);
    let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
        if e.kind == gpt::TOREN_SWAP {
            found = Some((e.first, e.last));
            count += 1;
        }
        true
    });
    device(state, listed, name)?;
    let (first, last) = found.filter(|_| count == 1).ok_or(ERR_NO_VOLUME)?;
    let free = table
        .toren
        .is_none_or(|(_, f, l)| !meet((f, l), (first, last)));
    let blocks = (last + 1 - first) / state.sectors_per_block;
    (free && blocks > 0)
        .then_some((first, blocks))
        .ok_or(ERR_DENIED)
}

/// The boot settings endpoint (`block-protocol.rs`): reads or changes one line of `toren/boot.conf`. `scratch` is the
/// request's buffer, free by now.
#[inline(never)]
fn boot_conf(
    disk: &mut impl Device,
    state: &mut State,
    op: u32,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    if state.failed {
        return Err(ERR_IO);
    }
    let esp = state.idle.ok_or(ERR_NO_VOLUME)?.esp;
    let text = core::str::from_utf8(payload).map_err(|_| ERR_MALFORMED)?;
    let found = read_selector(disk, esp, scratch, |locator| locator.boot_conf);
    let (at, file) = match found {
        Ok(found) => found.ok_or(ERR_DENIED)?,
        Err(error) => return device(state, Err(error), name),
    };
    match op {
        CONF_GET => {
            let value = conf_get(&file, text).unwrap_or("");
            let out = out.get_mut(..value.len()).ok_or(ERR_MALFORMED)?;
            out.copy_from_slice(value.as_bytes());
            Ok(value.len())
        }
        CONF_SET => {
            let (key, value) = text.split_once('=').ok_or(ERR_MALFORMED)?;
            if conf_get(&file, key) == Some(value) {
                return Ok(0);
            }
            let new = conf_set(&file, key, value).ok_or(ERR_DENIED)?;
            let done = change_sector(disk, esp, at, &new, scratch);
            device(state, done, name)?;
            report(format_args!("{name}: boot setting {key} is now {value}\n"));
            Ok(0)
        }
        _ => Err(ERR_MALFORMED),
    }
}

/// Which endpoint a request came through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Main,
    /// `block-ro`: the other partitions, read-only.
    Foreign,
    /// `block-fat`: one FAT or exFAT partition, read and write.
    Fat,
    /// `block-slot`: the system slot that is not running.
    Slot,
    /// `block-conf`: some of the settings in `toren/boot.conf`.
    Conf,
    /// `block-manage`: the disk manager's changes.
    Manage,
    /// `block-swap`: the swap partition.
    Swap,
}

/// The endpoints the loop receives from. With only the main one it blocks in `recv` there, as
/// before. With more, each raises its own bit of one notification when a call is queued or its
/// last sender leaves; the loop takes calls from them in turn and waits on the notification
/// when all are empty.
struct Sources {
    /// `(source, endpoint)`; the main endpoint first. `None` once an endpoint has no sender.
    all: [Option<(Source, Endpoint)>; 7],
    notify: Option<Notification>,
    /// Where the next round starts (fairness: no client starves another).
    next: usize,
    /// Keeps the notification alive while it is bound.
    _notify: Option<libtoren::OwnedHandle>,
    /// The notification is the kernel's, which raises [`BOOT_WORKS`] in it.
    works: bool,
}

/// What the loop has to do next.
enum Event {
    Call(Source, ReplyToken),
    /// The kernel raised [`BOOT_WORKS`].
    Works,
    /// The main client is gone: the server's work is done.
    Gone,
}

impl Sources {
    fn new(
        main: Endpoint,
        others: [Option<(Source, Endpoint)>; 6],
        works: Option<Notification>,
        name: &str,
    ) -> Self {
        let [a, b, c, d, e, f] = others;
        let mut sources = Sources {
            all: [Some((Source::Main, main)), a, b, c, d, e, f],
            notify: None,
            next: 0,
            _notify: None,
            works: works.is_some(),
        };
        if others.iter().all(Option::is_none) && works.is_none() {
            return sources;
        }
        let owned = match works {
            Some(_) => None,
            None => Notification::create().ok(),
        };
        let notify = works.or(owned.as_ref().map(|owned| Notification(owned.handle())));
        let bound = notify.and_then(|notify| {
            let ok = sources
                .all
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.map(|(_, e)| (i, e)))
                .all(|(i, e)| e.bind(Some((notify, 1 << i))).is_ok());
            ok.then_some(notify)
        });
        match bound {
            Some(notify) => {
                sources.notify = Some(notify);
                sources._notify = owned;
            }
            None => {
                for (_, e) in sources.all.iter().flatten() {
                    let _ = e.bind(None);
                }
                sources.all[1..].fill(None);
                sources.works = false;
                report(format_args!(
                    "{name}: WARNING cannot wait on several endpoints: foreign partitions are \
                     not served\n"
                ));
            }
        }
        sources
    }

    /// The next call, or what else happened.
    fn next(&mut self, message: &mut Message<'_>) -> Result<Event, &'static str> {
        loop {
            let Some(notify) = self.notify else {
                return match when_there_is_memory(|| self.main().recv(message, Deadline::Never)) {
                    Ok(token) => Ok(Event::Call(Source::Main, token)),
                    Err(Error::PeerDead) => Ok(Event::Gone),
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
                match when_there_is_memory(|| endpoint.recv(message, Deadline::Now)) {
                    Ok(token) => return Ok(Event::Call(source, token)),
                    Err(Error::WouldBlock | Error::TimedOut) => {}
                    Err(Error::PeerDead) if source == Source::Main => return Ok(Event::Gone),
                    Err(Error::PeerDead) => {
                        // Nobody can reach this endpoint any more: stop waiting on it.
                        let _ = endpoint.bind(None);
                        self.all[i] = None;
                    }
                    Err(_) => return Err("receive failed"),
                }
            }
            if self.all[1..].iter().all(Option::is_none) && !self.works {
                // Only the main endpoint is left: block in `recv` again.
                let _ = self.main().bind(None);
                self.notify = None;
                continue;
            }
            let bits = notify.wait(Deadline::Never).map_err(|_| "wait failed")?;
            // Raised once. The endpoints are looked at again in any case.
            if self.works && bits & BOOT_WORKS != 0 {
                return Ok(Event::Works);
            }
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
    moved(disk, state, READ, read, name)?;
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
            if e.kind == gpt::TOREN_TFS || e.kind == gpt::TOREN_SWAP || toren {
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
    moved(disk, state, op, done, name)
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
            protocol::check(
                state.blocks,
                block,
                count,
                state.windows[SLOT_MAIN as usize],
                offset,
            )?;
            if op == WRITE && state.read_only {
                return Err(ERR_READ_ONLY);
            }
            if state.failed {
                return Err(ERR_IO);
            }
            let sectors = u64::from(count) * state.sectors_per_block;
            let sector = partition_sector(state, block, sectors).ok_or(ERR_RANGE)?;
            let offset = u64::from(offset);
            // `check` keeps the range inside the window; the driver checks it again.
            let done = if op == READ {
                disk.read(sector, sectors, SLOT_MAIN, offset)
            } else {
                disk.write(sector, sectors, SLOT_MAIN, offset)
            };
            moved(disk, state, op, done, name)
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
    head[D_UPDATE] = state.update.kind;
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
            let runs = runs_from(disk, state, scratch, name)?;
            let listed = gpt::entries(&mut Raw(disk), &table, from, scratch, |e| {
                let r = &mut records[count * RECORD..(count + 1) * RECORD];
                r.fill(0);
                r[R_NUMBER..R_NUMBER + 4].copy_from_slice(&(e.slot + 1).to_le_bytes());
                let area = (e.first, e.last);
                r[R_RUNS] = u8::from(runs.iter().flatten().any(|run| meet(*run, area)));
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

/// `LABEL`: the kind of file system in a partition, and its name.
#[inline(never)]
fn label(
    disk: &mut impl Device,
    state: &mut State,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    let number = u32_at(payload, 0).ok_or(ERR_MALFORMED)?;
    if state.failed {
        return Err(ERR_IO);
    }
    let table = state.table;
    let mut range = None;
    match (table.kind, number) {
        // The first sector of a FAT or exFAT is often taken for an MBR without partitions.
        (Kind::None | Kind::Mbr, 0) if table.used == 0 => range = Some((0, disk.sectors())),
        (_, 0) => {}
        (Kind::Mbr, number) => {
            let entry = table.mbr.get(number as usize - 1);
            range = entry
                .filter(|m| m.kind != 0)
                .map(|m| (m.first, m.first.saturating_add(m.sectors)));
        }
        (Kind::Gpt, number) => {
            let listed = gpt::entries(&mut Raw(disk), &table, 0, scratch, |e| {
                if e.slot + 1 == number {
                    range = Some((e.first, e.last.saturating_add(1)));
                }
                range.is_none()
            });
            device(state, listed, name)?;
        }
        _ => {}
    }
    let (first, end) = range.ok_or(ERR_NO_VOLUME)?;
    let size = disk.sector_size();
    let looked = volume_label::look(|at, buf| {
        let sector = first.saturating_add(at / size);
        if sector >= end.min(disk.sectors()) {
            return Ok(false);
        }
        let whole = &mut scratch[..size as usize];
        disk.read_buf(sector, whole)?;
        let from = (at % size) as usize;
        buf.copy_from_slice(&whole[from..from + volume_label::PIECE]);
        Ok(true)
    });
    let (kind, label) = match looked {
        Ok(found) => found,
        Err(error) => {
            moved(disk, state, READ, Err(error), name)?;
            return Err(ERR_IO);
        }
    };
    let text = label.as_str().as_bytes();
    let to = out.get_mut(..1 + text.len()).ok_or(ERR_MALFORMED)?;
    to[0] = kind as u8;
    to[1..].copy_from_slice(text);
    Ok(to.len())
}

/// Pass a client's window on to the driver. A dead driver fails the disk closed.
fn attach(disk: &mut impl Device, state: &mut State, slot: u32, window: Handle) -> Result<(), u32> {
    state.windows[slot as usize] = 0;
    let attached = disk.attach(slot, window);
    if attached == Err(ERR_IO) {
        state.failed = true;
    }
    state.windows[slot as usize] = attached?;
    Ok(())
}

/// The result of a `READ` or `WRITE` of what a partition holds, not of the partition table. Blocks that cannot be read do not stop the disk.
fn moved(
    disk: &impl Device,
    state: &mut State,
    op: u32,
    done: Result<(), &'static str>,
    name: &str,
) -> Result<usize, u32> {
    if op == READ && done.is_err() && disk.goes_on() {
        return Err(ERR_UNREADABLE);
    }
    device(state, done, name)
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

/// What `SPACE` found.
enum Space {
    Room(gpt::Room, Option<gpt::Half>),
    /// `SPACE_*`.
    None(u32),
}

/// Read the table again and look for free space beside the partitions, from sector `from` on or the
/// largest there is. Nothing is written.
#[inline(never)]
fn find_space(
    disk: &mut impl Device,
    state: &mut State,
    from: Option<u64>,
    scratch: &mut [u8; MAX_MESSAGE],
) -> Result<Space, &'static str> {
    use crate::protocol::*;
    let table = gpt::read_with(&mut Raw(disk), scratch)?;
    state.table = table;
    let half = gpt::half_added(&mut Raw(disk), &table, scratch)?;
    if half == Some(gpt::Half::Forward) {
        return Ok(Space::None(SPACE_FINISH));
    }
    let room = gpt::room(&mut Raw(disk), &table, half.is_some(), from, scratch)?;
    Ok(match room {
        Ok(room) => Space::Room(room, half),
        Err(why) => Space::None(match why {
            gpt::NoRoom::NoGpt => SPACE_NO_GPT,
            gpt::NoRoom::NotIntact => SPACE_NOT_INTACT,
            gpt::NoRoom::Installed => SPACE_INSTALLED,
            gpt::NoRoom::Full => SPACE_FULL,
            gpt::NoRoom::Small => SPACE_SMALL,
        }),
    })
}

/// Whether the installer may ask for changes to this disk now.
fn installing(disk: &impl Device, state: &State) -> Result<(), u32> {
    if state.mode != Mode::Install && !state.has_key {
        Err(ERR_DENIED)
    } else if state.failed {
        Err(ERR_IO)
    } else if disk.is_read_only() {
        Err(ERR_READ_ONLY)
    } else {
        Ok(())
    }
}

/// `SPACE` (`block-protocol.rs`).
fn space(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    use crate::protocol::{SPACE_REPLY, SPACE_ROOM};
    installing(disk, state)?;
    let out = out.get_mut(..SPACE_REPLY).ok_or(ERR_MALFORMED)?;
    out.fill(0);
    let found = match find_space(disk, state, None, scratch) {
        Ok(found) => found,
        Err(error) => return device(state, Err(error), name),
    };
    match found {
        Space::None(why) => out[..4].copy_from_slice(&why.to_le_bytes()),
        Space::Room(room, _) => {
            out[..4].copy_from_slice(&SPACE_ROOM.to_le_bytes());
            out[4..8].copy_from_slice(&state.table.crc.to_le_bytes());
            out[8..16].copy_from_slice(&room.area.0.to_le_bytes());
            out[16..24].copy_from_slice(&room.area.1.to_le_bytes());
            // Who asks does not use the swap partition's number.
            for (to, slot) in out[24..]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(room.entries)
            {
                *to = (slot + 1).to_le_bytes();
            }
        }
    }
    Ok(SPACE_REPLY)
}

/// `PLACE` (`block-protocol.rs`): from here on the installer may write in the free space.
fn place(
    disk: &mut impl Device,
    state: &mut State,
    payload: &[u8],
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<usize, u32> {
    installing(disk, state)?;
    let (Some(last), Some(crc), Some(swap)) =
        (u64_at(payload, 0), u32_at(payload, 8), u32_at(payload, 12))
    else {
        return Err(ERR_MALFORMED);
    };
    let from = u64_at(payload, 16);
    (state.layout, state.beside, state.open) = (None, None, false);
    let found = match find_space(disk, state, from, scratch) {
        Ok(found) => found,
        Err(error) => return device(state, Err(error), name),
    };
    let Space::Room(room, half) = found else {
        return Err(ERR_RANGE);
    };
    let layout = gpt::layout_in(disk.sector_size(), (room.area.0, last))
        .filter(|_| last <= room.area.1 && state.table.crc == crc)
        .ok_or(ERR_RANGE)?
        .with_swap(disk.sector_size(), u64::from(swap) << 20);
    if let Some(half) = half {
        report(format_args!(
            "{name}: install: an earlier installation was cut off; the table's second copy is made \
             like the first again\n"
        ));
        let done = gpt::mend(&mut Raw(disk), half, |raw| flush(raw.0));
        device(state, done, name)?;
        let read = gpt::read_with(&mut Raw(disk), scratch);
        device(state, read.map(|_| ()), name)?;
        state.table = read.unwrap_or(Table::none());
        if state.table.status != 0 || state.table.crc != crc {
            return Err(ERR_IO);
        }
    }
    report(format_args!(
        "{name}: install: beside the {} partition(s) on the disk, in sectors {} to {last}\n",
        state.table.used, room.area.0
    ));
    state.layout = Some(layout);
    state.beside = Some(room);
    Ok(0)
}

/// `ERASE` (install mode only): `u64` sectors, the disk size the installer showed the user, and
/// optionally `u64` the last sector for Toren. The disk must still have that size and room for the
/// mode A layout. Overwrites the partition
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
    let (Some(sectors), 8 | 16 | 24) = (u64_at(payload, 0), payload.len()) else {
        return Err(ERR_MALFORMED);
    };
    installing(disk, state)?;
    if sectors != disk.sectors() {
        report(format_args!(
            "{name}: install: the disk's size changed since it was shown; nothing written\n"
        ));
        return Err(ERR_RANGE);
    }
    let size = disk.sector_size();
    let (first, end) = gpt::new_partition(size, sectors).ok_or(ERR_RANGE)?;
    let last = u64_at(payload, 8).unwrap_or(end);
    let swap = u64_at(payload, 16).unwrap_or(0).saturating_mul(1 << 20);
    let layout = gpt::layout_in(size, (first, last))
        .filter(|_| last <= end)
        .ok_or(ERR_RANGE)?
        .with_swap(size, swap);
    report(format_args!(
        "{name}: install: erasing the partition table\n"
    ));
    let done = gpt::erase(&mut Raw(disk)).and_then(|()| flush(disk));
    device(state, done, name)?;
    let read = gpt::read_with(&mut Raw(disk), scratch);
    device(state, read.map(|_| ()), name)?;
    state.table = read.unwrap_or(Table::none());
    state.layout = Some(layout);
    state.beside = None;
    Ok(0)
}

/// `TABLE`: write the partition table, flush, and read it back. In install mode, after `ERASE`: a
/// new GPT with the selector, the Toren partition and the two slots; the installer has written and
/// checked the partitions' contents before (step 4 of the write order). After `PLACE`: the same
/// four are added to the disk's own table (`gpt::add`). Without either: the second half of such an
/// addition, when that was cut off (`gpt::half_added`). In update mode, on a disk
/// with the old layout: the conversion of its table (`gpt::convert`).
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
    let convert = state.mode == Mode::Update;
    if state.mode == Mode::Install && state.layout.is_none() {
        return finish_table(disk, state, scratch, name);
    }
    let allowed = match state.mode {
        Mode::Install => true,
        Mode::Update => state.update.kind == UPDATE_CONVERT,
        Mode::Serve | Mode::Manage => false,
    };
    let Some(layout) = state.layout.filter(|_| allowed) else {
        return Err(ERR_DENIED);
    };
    if state.failed {
        return Err(ERR_IO);
    }
    if disk.is_read_only() {
        return Err(ERR_READ_ONLY);
    }
    let done = if convert {
        report(format_args!(
            "{name}: update: converting the partition table; the Toren partition stays as it is\n"
        ));
        convert_table(disk)
    } else if let Some(room) = state.beside {
        report(format_args!(
            "{name}: install: adding Toren's partitions to the table; the others stay as they are\n"
        ));
        add_to_table(disk, &state.table, &room, &layout)
    } else {
        report(format_args!(
            "{name}: install: writing the new partition table\n"
        ));
        new_table(disk, &layout)
    };
    device(state, done, name)?;
    let read = gpt::read_with(&mut Raw(disk), scratch);
    device(state, read.map(|_| ()), name)?;
    let table = read.unwrap_or(Table::none());
    state.table = table;
    let found = gpt::installed_layout(&mut Raw(disk), &table, scratch);
    device(state, found.map(|_| ()), name)?;
    if table.status != 0 || found != Ok(Some(layout)) {
        report(format_args!(
            "{name}: FAIL the new partition table does not read back as written\n"
        ));
        return Err(ERR_IO);
    }
    Ok(0)
}

/// `TABLE` without `ERASE` or `PLACE`: the partitions of a cut-off installation are complete, and
/// one copy of the table has them. Write the other one.
fn finish_table(
    disk: &mut impl Device,
    state: &mut State,
    scratch: &mut [u8; MAX_MESSAGE],
    name: &str,
) -> Result<usize, u32> {
    installing(disk, state)?;
    match find_space(disk, state, None, scratch) {
        Ok(Space::None(crate::protocol::SPACE_FINISH)) => {}
        Ok(_) => return Err(ERR_DENIED),
        Err(error) => return device(state, Err(error), name),
    }
    report(format_args!(
        "{name}: install: finishing the partition table of a cut-off installation\n"
    ));
    let done = gpt::mend(&mut Raw(disk), gpt::Half::Forward, |raw| flush(raw.0));
    device(state, done, name)?;
    let read = gpt::read_with(&mut Raw(disk), scratch);
    device(state, read.map(|_| ()), name)?;
    state.table = read.unwrap_or(Table::none());
    let found = gpt::installed_layout(&mut Raw(disk), &state.table, scratch);
    device(state, found.map(|_| ()), name)?;
    if state.table.status != 0 || found == Ok(None) {
        return Err(ERR_IO);
    }
    Ok(0)
}

fn add_to_table(
    disk: &mut impl Device,
    table: &Table,
    room: &gpt::Room,
    layout: &Layout,
) -> Result<(), &'static str> {
    let guids = [(); gpt::PARTS].map(|()| random_guid());
    gpt::add(&mut Raw(disk), table, room, layout, guids, |raw| {
        flush(raw.0)
    })
}

#[inline(never)] // its sector buffer must not sit in `table`'s frame (16 KiB stack)
fn convert_table(disk: &mut impl Device) -> Result<(), &'static str> {
    gpt::convert(&mut Raw(disk), [random_guid(), random_guid()], |raw| {
        flush(raw.0)
    })
}

#[inline(never)] // as above
fn new_table(disk: &mut impl Device, layout: &Layout) -> Result<(), &'static str> {
    let entry = |kind, (first, last), name| gpt::NewEntry {
        kind,
        guid: random_guid(),
        first,
        last,
        name,
    };
    let [a, b] = layout.slots.ok_or("no system slots")?;
    let entries = [
        entry(gpt::EFI_SYSTEM, layout.esp, "EFI system partition"),
        entry(gpt::TOREN_TFS, layout.toren, "Toren TFS"),
        entry(gpt::TOREN_SLOT, a, gpt::SLOT_NAMES[0]),
        entry(gpt::TOREN_SLOT, b, gpt::SLOT_NAMES[1]),
        entry(
            gpt::TOREN_SWAP,
            layout.swap.unwrap_or_default(),
            gpt::SWAP_NAME,
        ),
    ];
    let count = entries.len() - usize::from(layout.swap.is_none());
    gpt::write_table(&mut Raw(disk), random_guid(), &entries[..count])?;
    flush(disk)
}

/// Flush the disk's write cache, if it has one.
fn flush(disk: &mut impl Device) -> Result<(), &'static str> {
    if disk.can_flush() {
        disk.flush()
    } else {
        Ok(())
    }
}
