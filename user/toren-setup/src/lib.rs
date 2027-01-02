// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the window that installs Toren (`apps/install-toren`) asks the installer (`user/installer`), which alone reaches the
//! disks: protocol 19 on the endpoint `setup`, which the kernel gives the window (send) and the installer (receive) in the
//! boot that installs. In a normal boot it is the way from the disk manager's window to the same program, which then changes
//! partitions and nothing else, after the person has allowed it in the view behind Ctrl+Alt+Del (ADR-0078, `toren-ask`).
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `COMPUTER` | | [`Computer`] |
//! | 2 `DISK` | `u8` which, from 0 | [`Disk`] |
//! | 3 `SECRETS` | | [`Secrets`]: new ones each time. The installer keeps the key of the last ones |
//! | 4 `START` | [`Order`] | `u8` a [`Refusal`]. [`Refusal::None`]: it has begun |
//! | 5 `STATE` | | [`State`] |
//! | 6 `FINISH` | `u8` which disk, and the code | as for `START`: the last write of an installation that was cut off ([`Room::CutOff`]) |
//! | 7 `RESTART` | | as for `START`: the computer restarts now. Only after an installation, and [`Refusal::Busy`] otherwise |
//! | 8 `CANCEL` | | [`State`]: what was to be allowed is not asked for any more |
//!
//! Nothing is written to a disk before `START` or `FINISH`, and they carry the code that the person typed. The window plans
//! with [`plan`], on what `DISK` said; the installer looks at the disk again before it writes, and stops if the
//! partition table is not the one that the plan was made for.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod plan;
mod wire;

use alloc::string::String;
use alloc::vec::Vec;
pub use libtoren::wire::DecodeError;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header};
use wire::{Reader, Writer};
use zeroize::Zeroizing;

pub const PROTOCOL: u16 = 19;
pub const VERSION: u16 = 1;

const COMPUTER: u32 = 1;
const DISK: u32 = 2;
const SECRETS: u32 = 3;
const START: u32 = 4;
const STATE: u32 = 5;
const FINISH: u32 = 6;
const RESTART: u32 = 7;
const CANCEL: u32 = 8;

/// More partitions than this are counted and not listed, and such a disk is not changed one by one.
pub const PARTS_MAX: usize = 40;
/// The most changes in one order.
pub const CHANGES_MAX: usize = 24;
/// The most in one order for the disk manager: each has a line of its own where the person allows it.
pub const ASKED_MAX: usize = 7;
/// The longest password, in bytes.
pub const PASSWORD_MAX: usize = 255;
/// What Windows games need.
pub const GAMES: u8 = 1;
/// A web browser.
pub const BROWSER: u8 = 2;
/// The driver packages for this computer's devices (ADR-0071), or not. Neither: there is no such device, so nobody was asked.
pub const DRIVERS: u8 = 4;
pub const NO_DRIVERS: u8 = 8;
/// The longest network: a name and a password.
pub const NETWORK_MAX: usize = 255;

macro_rules! numbered {
    ($(#[$doc:meta])* $name:ident { $($(#[$line:meta])* $case:ident = $number:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
        #[repr(u8)]
        pub enum $name {
            $($(#[$line])* $case = $number,)*
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$case,)*];

            fn read(from: &mut Reader<'_>) -> Result<Self, DecodeError> {
                let number = from.u8()?;
                let known = Self::ALL.iter().find(|known| **known as u8 == number);
                known.copied().ok_or(DecodeError::Value)
            }
        }
    };
}

numbered! {
    /// What a partition is for, as the table says.
    Use {
        #[default]
        Other = 0,
        /// The start partition (EFI system partition).
        Start = 1,
        /// Microsoft's reserved partition: nothing in it.
        Reserved = 2,
        /// Ordinary files.
        Data = 3,
        Linux = 4,
        /// Toren's files.
        Toren = 5,
        /// One of Toren's two copies of the system.
        System = 6,
        /// Windows' recovery tools.
        Recovery = 7,
        /// What programs have in memory and do not use (ADR-0039).
        Swap = 8,
    }
}

numbered! {
    /// Whether Toren can be beside what is on the disk.
    Room {
        /// In the largest free space.
        #[default]
        Free = 0,
        /// No partitions at all: there is nothing to be beside.
        Empty = 1,
        /// No GPT, the kind of partition table that Toren starts from.
        NoTable = 2,
        Damaged = 3,
        /// It has Toren already.
        Installed = 4,
        /// The partition table has no places left.
        Full = 5,
        /// No free space that is large enough.
        Small = 6,
        /// An installation was cut off at its last step, and can be finished.
        CutOff = 7,
    }
}

numbered! {
    /// A file system that the installer makes, or leaves to another system to make.
    Format {
        #[default]
        ExFat = 0,
        Fat32 = 1,
        /// Left empty for Windows.
        Windows = 2,
        /// Left empty for Linux.
        Linux = 3,
        /// No files: Toren's swap partition ([`Disk::swap`]).
        Swap = 4,
    }
}

numbered! {
    /// Whether a network card can reach what it should not (ADR-0067).
    Card {
        #[default]
        Shielded = 0,
        /// Another part of the computer.
        Part = 1,
        /// All memory.
        All = 2,
    }
}

numbered! {
    /// Why an installation did not begin. Nothing was written.
    Refusal {
        #[default]
        None = 0,
        /// One is already going on.
        Busy = 1,
        Code = 2,
        /// The disk is not as it was when the plan was made.
        Changed = 3,
        /// Too little free memory to protect a password.
        Memory = 4,
        /// No hardware random number generator.
        Random = 5,
        /// The order cannot be carried out on this disk.
        Order = 6,
        /// The disk does not answer.
        Disk = 7,
        /// The installer itself is not complete.
        Image = 8,
        /// Toren runs from what would be changed.
        Runs = 9,
    }
}

numbered! {
    /// What the installer does.
    Phase {
        #[default]
        Waits = 0,
        /// Changes partitions, or takes the space for Toren.
        Partitions = 1,
        WritesSystem = 2,
        Formats = 3,
        /// Installs the apps that come with Toren.
        Apps = 4,
        WritesTable = 5,
        Checks = 6,
        Done = 7,
        /// It could not go on.
        Failed = 8,
        /// Waits until the person allows it behind Ctrl+Alt+Del. Nothing is written yet.
        Asks = 9,
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Computer {
    /// Toren runs, and only partitions can be changed. There is no code here: the person sees it behind Ctrl+Alt+Del.
    pub manages: bool,
    pub disks: u8,
    /// The one disk is the stick that the computer was started from.
    pub stick: bool,
    /// The one disk is a USB disk.
    pub usb: bool,
    pub card: Card,
    /// What the person types to begin.
    pub code: String,
}

/// Sectors, both ends included.
pub type Range = (u64, u64);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Part {
    /// In the partition table, from 1.
    pub number: u32,
    pub area: Range,
    pub usage: Use,
    /// The file system in it, "" for an unknown one or none.
    pub system: String,
    /// What its user named it.
    pub name: String,
    /// Toren runs from it, so it stays as it is.
    pub runs: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Disk {
    pub model: String,
    pub driver: String,
    pub sectors: u64,
    pub sector_size: u32,
    pub room: Room,
    /// It has a whole GPT, so single partitions can be changed.
    pub editable: bool,
    /// Windows has made partitions on it.
    pub windows: bool,
    /// The partition table's checksum. 0 if it is not [`Disk::editable`].
    pub table: u32,
    /// How many there are, also of those that are not in `parts`.
    pub partitions: u32,
    pub parts: Vec<Part>,
    /// In the disk's order, whole MiB.
    pub free: Vec<Range>,
    /// What is free after [`Change::Empty`].
    pub whole: Range,
    /// How large a swap partition suits the computer, in MiB. 0: there cannot be a new one. It is for the disk inside the computer that
    /// Toren runs from, when that has none.
    pub swap: u32,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Secrets {
    /// The 24 words with a space between.
    pub words: Zeroizing<String>,
    /// A password to suggest.
    pub password: Zeroizing<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change {
    /// Takes away every partition, and makes a new table.
    Empty,
    Delete(u32),
    New {
        area: Range,
        format: Format,
        name: String,
    },
    Format {
        number: u32,
        format: Format,
        name: String,
    },
    /// Makes the table's two copies the same again, after a change that was cut off.
    Repair,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Order {
    pub disk: u8,
    /// As [`Disk::table`] was.
    pub table: u32,
    /// As [`Disk::sectors`] was.
    pub sectors: u64,
    /// In this order, before Toren.
    pub changes: Vec<Change>,
    /// Toren's part, in what is free after the changes. `None`: only the changes are made, and nothing of what follows but the
    /// code matters.
    pub area: Option<Range>,
    /// With the key of the last [`Secrets`], and this password. `None`: not encrypted.
    pub password: Option<Zeroizing<String>>,
    /// Use a network card that is not shielded.
    pub card: bool,
    pub language: String,
    pub keyboard: String,
    /// As `toren-time` names it.
    pub zone: String,
    /// The Wi-Fi network for the installed Toren, as a request to join it (`user/wifi-protocol.rs`). Empty: none.
    pub network: Zeroizing<Vec<u8>>,
    /// To fetch when the installed Toren has a network: [`GAMES`], [`BROWSER`], and [`DRIVERS`] or [`NO_DRIVERS`].
    pub programs: u8,
    /// The installed Toren looks for a newer version by itself (ADR-0058 section 8).
    pub updates: bool,
    pub code: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub phase: Phase,
    /// Only partitions are changed, without Toren ([`Order::area`]).
    pub only_disk: bool,
    /// Of the phase. 255: not known.
    pub percent: u8,
    /// Why it failed, in English, for the log and for someone who helps. With [`Phase::Done`]: what did not go well.
    pub why: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Request {
    Computer,
    Disk(u8),
    Secrets,
    Start(Order),
    Finish { disk: u8, code: String },
    State,
    Restart,
    Cancel,
}

fn message(op: u32, write: impl FnOnce(&mut Writer)) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
    // Never moved while it grows, so that no copy of a secret is left behind.
    let mut out = Writer {
        bytes: Vec::with_capacity(MAX_MESSAGE),
    };
    out.bytes.resize(HEADER_SIZE, 0);
    write(&mut out);
    let mut bytes = Zeroizing::new(out.bytes);
    let len = bytes.len().checked_sub(HEADER_SIZE);
    let len = len.ok_or(DecodeError::Length)?;
    header(&mut bytes, PROTOCOL, VERSION, op, 0, len)?;
    Ok(bytes)
}

fn open(bytes: &[u8]) -> Result<(u32, Reader<'_>), DecodeError> {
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
    Ok((packet.op, Reader(packet.payload)))
}

fn answer<T>(
    op: u32,
    bytes: &[u8],
    read: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    let (found, mut from) = open(bytes)?;
    if found != op {
        return Err(DecodeError::Operation);
    }
    let value = read(&mut from)?;
    from.end()?;
    Ok(value)
}

fn write_range(out: &mut Writer, range: Range) {
    out.u64(range.0);
    out.u64(range.1);
}

fn read_range(from: &mut Reader<'_>) -> Result<Range, DecodeError> {
    let range = (from.u64()?, from.u64()?);
    // The length of a range is always a number too.
    if range.0 > range.1 || range.1 == u64::MAX {
        return Err(DecodeError::Value);
    }
    Ok(range)
}

/// As many as the first byte says.
fn read_list<T>(
    from: &mut Reader<'_>,
    max: usize,
    read: impl Fn(&mut Reader<'_>) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    let count = usize::from(from.u8()?);
    if count > max {
        return Err(DecodeError::Length);
    }
    (0..count).map(|_| read(from)).collect()
}

impl Change {
    fn write(&self, out: &mut Writer) {
        match self {
            Change::Empty => out.u8(0),
            Change::Delete(number) => {
                out.u8(1);
                out.u32(*number);
            }
            Change::New { area, format, name } => {
                out.u8(2);
                write_range(out, *area);
                out.u8(*format as u8);
                out.text(name);
            }
            Change::Format {
                number,
                format,
                name,
            } => {
                out.u8(3);
                out.u32(*number);
                out.u8(*format as u8);
                out.text(name);
            }
            Change::Repair => out.u8(4),
        }
    }

    fn read(from: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match from.u8()? {
            0 => Change::Empty,
            1 => Change::Delete(from.u32()?),
            2 => Change::New {
                area: read_range(from)?,
                format: Format::read(from)?,
                name: from.text()?,
            },
            3 => Change::Format {
                number: from.u32()?,
                format: Format::read(from)?,
                name: from.text()?,
            },
            4 => Change::Repair,
            _ => return Err(DecodeError::Value),
        })
    }
}

impl Order {
    fn write(&self, out: &mut Writer) {
        out.u8(self.disk);
        out.u32(self.table);
        out.u64(self.sectors);
        out.u8(self.changes.len().min(CHANGES_MAX + 1) as u8);
        for change in &self.changes {
            change.write(out);
        }
        out.flag(self.area.is_some());
        if let Some(area) = self.area {
            write_range(out, area);
        }
        out.flag(self.password.is_some());
        out.text(self.password.as_deref().map_or("", String::as_str));
        out.flag(self.card);
        for text in [&self.language, &self.keyboard, &self.zone] {
            out.text(text);
        }
        out.short(&self.network);
        out.u8(self.programs);
        out.flag(self.updates);
        out.text(&self.code);
    }

    fn read(from: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Order {
            disk: from.u8()?,
            table: from.u32()?,
            sectors: from.u64()?,
            changes: read_list(from, CHANGES_MAX, Change::read)?,
            area: match from.flag()? {
                true => Some(read_range(from)?),
                false => None,
            },
            password: {
                let encrypted = from.flag()?;
                let password = Zeroizing::new(from.text()?);
                if encrypted == password.is_empty() {
                    return Err(DecodeError::Value);
                }
                encrypted.then_some(password)
            },
            card: from.flag()?,
            language: from.text()?,
            keyboard: from.text()?,
            zone: from.text()?,
            network: Zeroizing::new(from.short()?.into()),
            programs: from.u8()?,
            updates: from.flag()?,
            code: from.text()?,
        })
    }
}

impl Request {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
        match self {
            Request::Computer => message(COMPUTER, |_| {}),
            Request::Disk(which) => message(DISK, |out| out.u8(*which)),
            Request::Secrets => message(SECRETS, |_| {}),
            Request::Start(order) => {
                if order.changes.len() > CHANGES_MAX
                    || order.network.len() > NETWORK_MAX
                    || (order.password.as_ref()).is_some_and(|text| text.len() > PASSWORD_MAX)
                {
                    return Err(DecodeError::Length);
                }
                message(START, |out| order.write(out))
            }
            Request::Finish { disk, code } => message(FINISH, |out| {
                out.u8(*disk);
                out.text(code);
            }),
            Request::State => message(STATE, |_| {}),
            Request::Restart => message(RESTART, |_| {}),
            Request::Cancel => message(CANCEL, |_| {}),
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (op, mut from) = open(bytes)?;
        let request = match op {
            COMPUTER => Request::Computer,
            DISK => Request::Disk(from.u8()?),
            SECRETS => Request::Secrets,
            START => Request::Start(Order::read(&mut from)?),
            FINISH => Request::Finish {
                disk: from.u8()?,
                code: from.text()?,
            },
            STATE => Request::State,
            RESTART => Request::Restart,
            CANCEL => Request::Cancel,
            _ => return Err(DecodeError::Operation),
        };
        from.end()?;
        Ok(request)
    }
}

impl Computer {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
        message(COMPUTER, |out| {
            out.flag(self.manages);
            out.u8(self.disks);
            out.flag(self.stick);
            out.flag(self.usb);
            out.u8(self.card as u8);
            out.text(&self.code);
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        answer(COMPUTER, bytes, |from| {
            Ok(Computer {
                manages: from.flag()?,
                disks: from.u8()?,
                stick: from.flag()?,
                usb: from.flag()?,
                card: Card::read(from)?,
                code: from.text()?,
            })
        })
    }
}

impl Disk {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
        if self.parts.len() > PARTS_MAX {
            return Err(DecodeError::Length);
        }
        message(DISK, |out| {
            out.text(&self.model);
            out.text(&self.driver);
            out.u64(self.sectors);
            out.u32(self.sector_size);
            out.u8(self.room as u8);
            out.flag(self.editable);
            out.flag(self.windows);
            out.u32(self.table);
            out.u32(self.partitions);
            out.u8(self.parts.len() as u8);
            for part in &self.parts {
                out.u32(part.number);
                write_range(out, part.area);
                out.u8(part.usage as u8);
                out.text(&part.system);
                out.text(&part.name);
                out.flag(part.runs);
            }
            // There is at most one before each partition and one after the last.
            out.u8(self.free.len().min(PARTS_MAX + 1) as u8);
            for free in self.free.iter().take(PARTS_MAX + 1) {
                write_range(out, *free);
            }
            write_range(out, self.whole);
            out.u32(self.swap);
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        answer(DISK, bytes, |from| {
            Ok(Disk {
                model: from.text()?,
                driver: from.text()?,
                sectors: from.u64()?,
                sector_size: match from.u32()? {
                    size @ (512 | 4096) => size,
                    _ => return Err(DecodeError::Value),
                },
                room: Room::read(from)?,
                editable: from.flag()?,
                windows: from.flag()?,
                table: from.u32()?,
                partitions: from.u32()?,
                parts: read_list(from, PARTS_MAX, |from| {
                    Ok(Part {
                        number: from.u32()?,
                        area: read_range(from)?,
                        usage: Use::read(from)?,
                        system: from.text()?,
                        name: from.text()?,
                        runs: from.flag()?,
                    })
                })?,
                free: read_list(from, PARTS_MAX + 1, read_range)?,
                whole: read_range(from)?,
                swap: from.u32()?,
            })
        })
    }

    pub fn bytes(&self, area: Range) -> u64 {
        (area.1 + 1 - area.0).saturating_mul(self.sector_size.into())
    }

    pub fn size(&self) -> u64 {
        self.sectors.saturating_mul(self.sector_size.into())
    }

    /// Every partition is in `parts`.
    pub fn listed(&self) -> bool {
        self.partitions as usize == self.parts.len()
    }
}

impl Secrets {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
        message(SECRETS, |out| {
            out.text(&self.words);
            out.text(&self.password);
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        answer(SECRETS, bytes, |from| {
            Ok(Secrets {
                words: Zeroizing::new(from.text()?),
                password: Zeroizing::new(from.text()?),
            })
        })
    }
}

impl Refusal {
    pub fn encode(self) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
        message(START, |out| out.u8(self as u8))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        answer(START, bytes, Self::read)
    }
}

impl State {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, DecodeError> {
        message(STATE, |out| {
            out.u8(self.phase as u8);
            out.flag(self.only_disk);
            out.u8(self.percent);
            out.text(&self.why);
        })
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        answer(STATE, bytes, |from| {
            Ok(State {
                phase: Phase::read(from)?,
                only_disk: from.flag()?,
                percent: from.u8()?,
                why: from.text()?,
            })
        })
    }
}

#[cfg(test)]
mod tests;
