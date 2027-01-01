// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the installer's window and the disk manager have in common (docs/INSTALLER.md): what a disk looks like, and the
//! changes to its partitions, one after the other. The partition server checks every step against the table that was shown.
//!
//! For `user/installer` and `user/disk-manager`, by `#[path]`.

use crate::block::{BlockClient, call};
use crate::blockproto::{
    self, BLOCK, CREATE, D_DRIVER, D_MODEL, D_SECTOR_SIZE, D_SECTORS, D_STATUS, D_TABLE, D_TOTAL,
    D_UPDATE, DATA_BASIC, DATA_LINUX, DATA_SWAP, DELETE, DESCRIBE_HEADER, EMPTY, ERR_DENIED,
    ERR_NO_VOLUME, FREE, LABEL, MEND, PART_DATA, R_FIRST, R_LAST, R_MBR_TYPE, R_NUMBER, R_RUNS,
    R_TYPE, RECORD, TABLE_GPT,
};
use crate::{gpt, volume_label};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use fat_format::Kind;
use libtoren::wire::MAX_MESSAGE;
use libtoren::{Endpoint, Handle, OwnedHandle, flags, random_fill, rights};
use tfs::dev::BlockDevice;
use toren_setup::{Change, Disk as Shown, Format, Order, PARTS_MAX, Part, Refusal, Room, Use};

/// Names are cut here, so that every disk fits in an answer.
const NAME: usize = 44;
const SILENT: &str = "the disk driver does not answer";

/// A disk, and what allows changes to its partitions besides the disk's own endpoint.
#[derive(Clone, Copy)]
pub struct Way {
    pub block: Handle,
    /// The driver's key to the partition table (ADR-0078). The boots that install need none.
    pub key: Option<Handle>,
}

impl Way {
    /// A request that changes the table. The key is lent for this one.
    fn change(self, op: u32, payload: &[u8], out: &mut [u8]) -> Result<usize, u32> {
        let lent = self
            .key
            .map(|key| key.derive(rights::SEND, flags::TRANSFERABLE));
        let lent: Option<OwnedHandle> = lent.transpose().map_err(|_| ERR_DENIED)?;
        call(
            &Endpoint(self.block),
            op,
            payload,
            lent.as_ref().map(OwnedHandle::handle),
            out,
        )
    }
}

/// The disk as `DESCRIBE` shows it.
pub struct Disk {
    pub sectors: u64,
    pub sector_size: u64,
    pub table: u8,
    pub status: u8,
    pub partitions: u32,
    pub model: String,
    pub driver: String,
    /// Update mode: what the partition server found and will serve (`UPDATE_*`).
    pub update: u8,
    /// Windows made partitions on it.
    pub windows: bool,
}

impl Disk {
    pub fn bytes(&self) -> u64 {
        self.sectors.saturating_mul(self.sector_size)
    }
    /// What the disk is called on screen: the model, or the driver's name without one.
    pub fn name(&self) -> &str {
        if self.model.is_empty() {
            &self.driver
        } else {
            &self.model
        }
    }
}

fn text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect::<String>()
        .trim()
        .into()
}

pub fn u64_at(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

pub fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .and_then(|s| s.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// The disk, and the whole answer to `DESCRIBE`, with its first partitions.
pub fn describe(block: Handle) -> Result<(Disk, Vec<u8>), u32> {
    let mut head = vec![0u8; MAX_MESSAGE];
    let len = crate::block::describe(block, 0, &mut head)?;
    head.truncate(len);
    if head.len() < DESCRIBE_HEADER {
        return Err(blockproto::ERR_MALFORMED);
    }
    let (records, _) = head[DESCRIBE_HEADER..].as_chunks::<RECORD>();
    let disk = Disk {
        sectors: u64_at(&head, D_SECTORS),
        sector_size: u64::from(u32_at(&head, D_SECTOR_SIZE)),
        table: head[D_TABLE],
        status: head[D_STATUS],
        partitions: u32_at(&head, D_TOTAL),
        model: text(&head[D_MODEL..D_MODEL + 40]),
        driver: text(&head[D_DRIVER..D_DRIVER + 12]),
        update: head[D_UPDATE],
        windows: records
            .iter()
            .any(|r| r[R_TYPE..R_TYPE + 16] == gpt::MS_RESERVED),
    };
    Ok((disk, head))
}

/// A partition, as `DESCRIBE` tells about it.
#[derive(Clone, Copy)]
pub struct Entry {
    pub number: u32,
    pub area: gpt::Range,
    pub kind: gpt::Guid,
    /// From an old partition table, whose kinds are something else.
    pub is_mbr: bool,
    pub runs: bool,
}

impl Entry {
    pub fn sectors(&self) -> u64 {
        self.area.1 + 1 - self.area.0
    }
}

/// At most the first `most` partitions.
pub fn entries(block: Handle, most: usize) -> Option<Vec<Entry>> {
    let mut all = Vec::new();
    let mut out = vec![0u8; MAX_MESSAGE];
    while all.len() < most {
        let len = crate::block::describe(block, all.len() as u32, &mut out).ok()?;
        let records = out.get(DESCRIBE_HEADER..len)?.as_chunks::<RECORD>().0;
        if records.is_empty() {
            break;
        }
        all.extend(records.iter().take(most - all.len()).map(|r| {
            let mut kind = [0u8; 16];
            kind.copy_from_slice(&r[R_TYPE..R_TYPE + 16]);
            let (first, last) = (u64_at(r, R_FIRST), u64_at(r, R_LAST));
            Entry {
                number: u32_at(r, R_NUMBER),
                area: (first, last.max(first)),
                kind,
                is_mbr: r[R_MBR_TYPE] != 0,
                runs: r[R_RUNS] != 0,
            }
        }));
    }
    Some(all)
}

pub fn partition(block: Handle, wanted: u32) -> Option<Entry> {
    let all = entries(block, usize::MAX)?;
    all.into_iter()
        .find(|entry| entry.number == wanted && !entry.is_mbr)
}

/// The file system in partition `number`, and the name that its user gave it. Both are "" if not known.
pub fn volume_parts(block: Handle, number: u32) -> (&'static str, String) {
    let none = ("", String::new());
    let mut out = [0u8; 1 + volume_label::NAME_MAX];
    let payload = number.to_le_bytes();
    let Ok(len) = call(&Endpoint(block), LABEL, &payload, None, &mut out) else {
        return none;
    };
    let Some((&kind, name)) = out.get(..len).and_then(<[u8]>::split_first) else {
        return none;
    };
    // The partition server lets nothing through that controls the screen.
    let name = core::str::from_utf8(name).unwrap_or("");
    (volume_label::Kind::from_byte(kind).name(), name.into())
}

/// A size in MiB or GiB with one decimal.
pub struct Size(pub u64);

impl core::fmt::Display for Size {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        const MIB: u64 = 1 << 20;
        if self.0 >= 1 << 30 {
            let tenths = self.0 / ((1 << 30) / 10);
            write!(f, "{}.{} GiB", tenths / 10, tenths % 10)
        } else {
            write!(f, "{} MiB", self.0 / MIB)
        }
    }
}

/// The table's checksum and its free space number `n`, if there is one.
pub fn free(block: Handle, n: u32) -> Result<(u32, Option<gpt::Range>), u32> {
    let mut out = [0u8; 20];
    let len = call(&Endpoint(block), FREE, &n.to_le_bytes(), None, &mut out)?;
    let space = (len == out.len()).then(|| (u64_at(&out, 4), u64_at(&out, 12)));
    Ok((u32_at(&out, 0), space))
}

/// Why this file system cannot be made here, before anything is written.
pub fn unfit(disk: &Disk, kind: Kind, name: &str, sectors: u64) -> Option<&'static str> {
    if !fat_format::name_fits(kind, name) {
        return Some(match kind {
            Kind::Fat32 => "a FAT32 name has at most 11 letters, digits and spaces, from A to Z",
            Kind::ExFat => {
                "an exFAT name has at most 11 characters, and none of \" * / : < > ? \\ |"
            }
        });
    }
    match fat_format::size_fits(kind, sectors, disk.sector_size as u32) {
        Ok(()) => None,
        Err(fat_format::Error::TooSmall) => Some(match kind {
            Kind::Fat32 => "the partition is too small for FAT32 (exFAT can be smaller)",
            Kind::ExFat => "the partition is too small: exFAT needs 8 MiB",
        }),
        Err(_) => Some("the partition is too large for FAT32: use exFAT"),
    }
}

/// One change, checked.
pub enum Step<'a> {
    New {
        crc: u32,
        area: gpt::Range,
        format: Format,
        name: &'a str,
    },
    Format {
        crc: u32,
        number: u32,
        kind: Kind,
        name: &'a str,
    },
    Delete {
        crc: u32,
        number: u32,
    },
    Empty,
    Repair,
}

/// The file system that is made for it. `None`: another system makes one.
pub fn kind(format: Format) -> Option<Kind> {
    match format {
        Format::ExFat => Some(Kind::ExFat),
        Format::Fat32 => Some(Kind::Fat32),
        Format::Windows | Format::Linux | Format::Swap => None,
    }
}

struct Target(BlockClient);

impl fat_format::Device for Target {
    type Error = &'static str;

    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), &'static str> {
        self.0
            .write(offset / BLOCK, data)
            .map_err(|_| "a write failed")
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.0.flush().map_err(|_| "a write failed")
    }
}

fn format(
    block: Handle,
    disk: &Disk,
    number: u32,
    crc: u32,
    kind: Kind,
    name: &str,
) -> Result<(), &'static str> {
    let mut payload = [0u8; 12];
    payload[..4].copy_from_slice(&PART_DATA.to_le_bytes());
    payload[4..8].copy_from_slice(&number.to_le_bytes());
    payload[8..].copy_from_slice(&crc.to_le_bytes());
    let found = partition(block, number).ok_or(SILENT)?;
    let client = BlockClient::open_with(block, &payload)?;
    let sectors = client.block_count() * (BLOCK / disk.sector_size);
    let mut serial = [0u8; 4];
    let _ = random_fill(&mut serial);
    let volume = fat_format::Partition {
        first: found.area.0,
        sectors,
        sector_size: disk.sector_size as u32,
        serial: u32::from_le_bytes(serial),
        name,
    };
    let mut buf = vec![0u8; 16 * BLOCK as usize];
    fat_format::format(&mut Target(client), kind, &volume, &mut buf).map_err(|e| match e {
        fat_format::Error::Device(why) => why,
        _ => "the file system does not fit in the partition",
    })
}

/// Do it.
pub fn carry_out(way: Way, disk: &Disk, step: &Step<'_>) -> Result<(), &'static str> {
    match *step {
        Step::New {
            crc,
            area,
            format: new,
            name,
        } => {
            let mut payload = [0u8; 24];
            payload[..4].copy_from_slice(&crc.to_le_bytes());
            payload[4..12].copy_from_slice(&area.0.to_le_bytes());
            payload[12..20].copy_from_slice(&area.1.to_le_bytes());
            let purpose = match new {
                Format::ExFat | Format::Fat32 | Format::Windows => DATA_BASIC,
                Format::Linux => DATA_LINUX,
                Format::Swap => DATA_SWAP,
            };
            payload[20..].copy_from_slice(&purpose.to_le_bytes());
            let mut out = [0u8; 8];
            way.change(CREATE, &payload, &mut out)
                .map_err(|_| "the partition was not created")?;
            let (number, crc) = (u32_at(&out, 0), u32_at(&out, 4));
            match kind(new) {
                Some(kind) => format(way.block, disk, number, crc, kind, name),
                None => Ok(()),
            }
        }
        Step::Format {
            crc,
            number,
            kind,
            name,
        } => format(way.block, disk, number, crc, kind, name),
        Step::Delete { crc, number } => {
            let mut payload = [0u8; 8];
            payload[..4].copy_from_slice(&crc.to_le_bytes());
            payload[4..].copy_from_slice(&number.to_le_bytes());
            way.change(DELETE, &payload, &mut [])
                .map(|_| ())
                .map_err(|_| "the partition was not deleted")
        }
        Step::Empty => way
            .change(EMPTY, &disk.sectors.to_le_bytes(), &mut [])
            .map(|_| ())
            .map_err(|_| "the partition table was not written"),
        Step::Repair => match way.change(MEND, &[], &mut []) {
            Ok(_) => Ok(()),
            Err(ERR_NO_VOLUME) => {
                Err("this damage is not from a change that was cut off, so nothing was written")
            }
            Err(_) => Err("the partition table was not written"),
        },
    }
}

fn short(name: &str) -> String {
    let mut end = name.len().min(NAME);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].into()
}

fn usage(kind: &[u8; 16]) -> Use {
    match *kind {
        gpt::EFI_SYSTEM => Use::Start,
        gpt::MS_RESERVED => Use::Reserved,
        gpt::MS_BASIC_DATA => Use::Data,
        gpt::LINUX_FS => Use::Linux,
        gpt::TOREN_TFS => Use::Toren,
        gpt::TOREN_SLOT => Use::System,
        gpt::TOREN_SWAP => Use::Swap,
        gpt::MS_RECOVERY => Use::Recovery,
        _ => Use::Other,
    }
}

/// The table's checksum, and the free spaces. `None` for a disk whose partitions cannot be changed one by one.
fn spaces(block: Handle) -> Option<(u32, Vec<gpt::Range>)> {
    let mut spaces = Vec::new();
    loop {
        let (crc, space) = free(block, spaces.len() as u32).ok()?;
        match space {
            Some(space) if spaces.len() <= PARTS_MAX => spaces.push(space),
            _ => return Some((crc, spaces)),
        }
    }
}

/// The disk as the window shows it. `room`: whether Toren can be put on it, of a disk that is not empty.
pub fn look(block: Handle, room: impl FnOnce(&Disk) -> Option<Room>) -> Option<Shown> {
    let (disk, _) = describe(block).ok()?;
    let parts = entries(block, PARTS_MAX)?.into_iter().map(|entry| {
        let (system, name) = volume_parts(block, entry.number);
        Part {
            number: entry.number,
            area: entry.area,
            usage: if entry.is_mbr {
                Use::Other
            } else {
                usage(&entry.kind)
            },
            system: system.into(),
            name: short(&name),
            runs: entry.runs,
        }
    });
    let parts = parts.collect();
    let room = room(&disk)?;
    let table = spaces(block).filter(|_| disk.table == TABLE_GPT && disk.status == 0);
    Some(Shown {
        model: short(disk.name()),
        driver: short(&disk.driver),
        sectors: disk.sectors,
        sector_size: disk.sector_size as u32,
        room,
        editable: table.is_some(),
        windows: disk.windows,
        table: table.as_ref().map_or(0, |(crc, _)| *crc),
        partitions: disk.partitions,
        parts,
        free: table.map_or_else(Default::default, |(_, spaces)| spaces),
        whole: gpt::new_partition(disk.sector_size, disk.sectors).unwrap_or((0, 0)),
        swap: 0,
    })
}

/// A swap partition is made or asked for.
pub fn is_swap(change: &Change) -> bool {
    matches!(change, Change::New { format, .. } | Change::Format { format, .. } if *format == Format::Swap)
}

/// Every reason not to begin with the order's changes, before anything is written. The partition server checks the rest,
/// against the table.
pub fn check(block: Handle, order: &Order) -> Result<Disk, Refusal> {
    let (disk, _) = describe(block).map_err(|_| Refusal::Disk)?;
    let table = free(block, 0).map_or(0, |(crc, _)| crc);
    if disk.sectors != order.sectors || table != order.table {
        return Err(Refusal::Changed);
    }
    let swaps = order
        .changes
        .iter()
        .filter(|change| is_swap(change))
        .count();
    if swaps > 0 {
        let all = entries(block, usize::MAX).ok_or(Refusal::Disk)?;
        let has = |entry: &Entry| !entry.is_mbr && entry.kind == gpt::TOREN_SWAP;
        if swaps > 1 || all.iter().any(has) || !all.iter().any(|entry| entry.runs) {
            return Err(Refusal::Order);
        }
    }
    let is_empty = order.changes.contains(&Change::Empty);
    if is_empty
        && entries(block, usize::MAX)
            .ok_or(Refusal::Disk)?
            .iter()
            .any(|entry| entry.runs)
    {
        return Err(Refusal::Runs);
    }
    for change in &order.changes {
        let find = |number| partition(block, number).ok_or(Refusal::Order);
        let (sectors, format, name) = match change {
            Change::Empty | Change::Repair => continue,
            Change::Delete(number) => {
                if find(*number)?.runs {
                    return Err(Refusal::Runs);
                }
                continue;
            }
            Change::New { area, format, name } => {
                ((area.1 + 1).saturating_sub(area.0), format, name)
            }
            Change::Format {
                number,
                format,
                name,
            } => {
                if *format == Format::Swap {
                    return Err(Refusal::Order);
                }
                let found = find(*number)?;
                if found.runs {
                    return Err(Refusal::Runs);
                }
                (found.sectors(), format, name)
            }
        };
        if kind(*format).is_some_and(|kind| unfit(&disk, kind, name, sectors).is_some()) {
            return Err(Refusal::Order);
        }
    }
    Ok(disk)
}

/// Carries the changes out. `phase` hears how far it is, in percent.
pub fn change(way: Way, order: &Order, phase: impl Fn(u8)) -> Result<(), &'static str> {
    for (at, change) in order.changes.iter().enumerate() {
        phase((at * 100 / order.changes.len()) as u8);
        let (disk, _) = describe(way.block).map_err(|_| SILENT)?;
        // The table is this program's own work from the second change on; the first was compared in `check`,
        // and the partition server compares it again.
        let crc = match free(way.block, 0) {
            Ok((crc, _)) => crc,
            // There is no table, or not a whole one.
            Err(ERR_DENIED) if matches!(change, Change::Empty | Change::Repair) => 0,
            Err(_) => return Err(SILENT),
        };
        if at == 0 && *change != Change::Empty && crc != order.table {
            return Err("the disk changed since it was shown");
        }
        let step = match change {
            Change::Empty => Step::Empty,
            Change::Repair => Step::Repair,
            Change::Delete(number) => Step::Delete {
                crc,
                number: *number,
            },
            Change::New { area, format, name } => Step::New {
                crc,
                area: *area,
                format: *format,
                name,
            },
            Change::Format {
                number,
                format,
                name,
            } => Step::Format {
                crc,
                number: *number,
                kind: kind(*format).ok_or("not a file system that is made here")?,
                name,
            },
        };
        carry_out(way, &disk, &step)?;
    }
    Ok(())
}
