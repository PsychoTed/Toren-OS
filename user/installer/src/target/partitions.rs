// SPDX-License-Identifier: MIT OR Apache-2.0
//! Single partitions (docs/INSTALLER.md, "Partitions"): make one, format it, or take it away, before Toren is
//! installed or without installing it. The partition server checks every step against the table that was shown.

use super::*;
use crate::blockproto::{
    CREATE, DATA_BASIC, DATA_LINUX, DELETE, EMPTY, ERR_DENIED, ERR_NO_VOLUME, FREE, MEND, PART_DATA,
};
use crate::commands::{Change, Contents, HELP};
use fat_format::Kind;

const MIB: u64 = 1 << 20;

/// The table's checksum and its free space number `n`, if there is one.
pub fn free(block: Handle, n: u32) -> Result<(u32, Option<gpt::Range>), u32> {
    let mut out = [0u8; 20];
    let len = call(&Endpoint(block), FREE, &n.to_le_bytes(), None, &mut out)?;
    let space = (len == out.len()).then(|| (u64_at(&out, 4), u64_at(&out, 12)));
    Ok((u32_at(&out, 0), space))
}

/// The free spaces, below the partitions. Nothing for a disk whose table cannot be changed, and when updating.
pub fn list_free(block: Handle, sector_size: u64) {
    for n in 0.. {
        let Ok((_, Some((first, last)))) = free(block, n) else {
            return;
        };
        let bytes = (last + 1 - first) * sector_size;
        // What alignment leaves between partitions is of no use to anyone.
        if bytes >= 8 * MIB {
            say!("    free space: {}\n", Size(bytes));
        }
    }
}

fn largest(block: Handle) -> Result<(u32, Option<gpt::Range>), u32> {
    let mut best: Option<gpt::Range> = None;
    for n in 0.. {
        match free(block, n)? {
            (_, Some(space)) => {
                if best.is_none_or(|(f, l)| space.1 - space.0 > l - f) {
                    best = Some(space);
                }
            }
            (crc, None) => return Ok((crc, best)),
        }
    }
    Err(blockproto::ERR_MALFORMED)
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Fat32 => "FAT32",
        Kind::ExFat => "exFAT",
    }
}

struct Named<'a>(&'a str);

impl core::fmt::Display for Named<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            "" => f.write_str("without a name"),
            name => write!(f, "named \"{name}\""),
        }
    }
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

/// A partition's sectors, and a line about it for the plan.
pub fn partition(block: Handle, disk: &Disk, wanted: u32) -> Option<(u64, [u8; 16], String)> {
    let mut out = vec![0u8; MAX_MESSAGE];
    let mut from = 0;
    while from < disk.partitions {
        let len = crate::block::describe(block, from, &mut out).ok()?;
        let records = out.get(DESCRIBE_HEADER..len)?.as_chunks::<RECORD>().0;
        if records.is_empty() {
            return None;
        }
        for r in records {
            if u32_at(r, R_NUMBER) != wanted || r[R_MBR_TYPE] != 0 {
                continue;
            }
            let mut kind = [0u8; 16];
            kind.copy_from_slice(&r[R_TYPE..R_TYPE + 16]);
            let sectors = (u64_at(r, R_LAST) + 1).saturating_sub(u64_at(r, R_FIRST));
            let mut text = String::new();
            let _ = write!(
                text,
                "partition {wanted}, {}, {}{}",
                gpt::type_name(&kind).unwrap_or("unknown type"),
                Size(sectors.saturating_mul(disk.sector_size)),
                volume(block, wanted)
            );
            return Some((sectors, kind, text));
        }
        from += records.len() as u32;
    }
    None
}

/// What was asked for, checked, with the plan for the screen.
pub enum Step<'a> {
    New {
        crc: u32,
        area: gpt::Range,
        contents: Contents<'a>,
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

fn prepare<'a>(
    block: Handle,
    disk: &Disk,
    change: Change<'a>,
    plan: &mut String,
) -> Result<Step<'a>, &'static str> {
    const NONE: &str = "there is no such partition on this disk";
    let code = |code| match code {
        ERR_DENIED if disk.partitions == 0 => {
            "the disk has no partition table that can be used. `install empty` makes a new one, and everything \
             on the disk goes"
        }
        ERR_DENIED => {
            "the disk has no intact GPT, the kind of partition table that Toren changes. If a change was cut off, \
             `install repair` finishes or undoes it. `install empty` makes a new one, and everything on the \
             disk goes"
        }
        _ => "the disk driver does not answer",
    };
    let _ = writeln!(
        plan,
        "  {}: {} ({})",
        disks::Heading,
        disk.name(),
        Size(disk.bytes())
    );
    match change {
        Change::Help => Err("not understood"),
        Change::New(mib, contents) => {
            let (crc, space) = largest(block).map_err(code)?;
            let mut area = space.ok_or("the disk has no free space")?;
            if let Some(mib) = mib {
                let wanted = mib.checked_mul(MIB / disk.sector_size);
                let last = wanted.and_then(|sectors| area.0.checked_add(sectors - 1));
                area.1 = last
                    .filter(|&last| last <= area.1)
                    .ok_or("no free space on the disk is that large")?;
            }
            let sectors = area.1 + 1 - area.0;
            let size = Size(sectors * disk.sector_size);
            let _ = match contents {
                Contents::New(kind, name) => {
                    if let Some(why) = unfit(disk, kind, name, sectors) {
                        return Err(why);
                    }
                    writeln!(
                        plan,
                        "  Created: a partition of {size}, {}, {}",
                        kind_name(kind),
                        Named(name)
                    )
                }
                Contents::Windows => writeln!(
                    plan,
                    "  Created: an empty partition of {size}. Windows asks to format it when it sees it"
                ),
                Contents::Linux => writeln!(
                    plan,
                    "  Created: an empty partition of {size}, for Linux to format"
                ),
            };
            let _ = writeln!(
                plan,
                "  Not changed: the {} partition(s) that are on the disk\n  Erased: nothing",
                disk.partitions
            );
            Ok(Step::New {
                crc,
                area,
                contents,
            })
        }
        Change::Format(number, kind, name) => {
            let (crc, _) = free(block, 0).map_err(code)?;
            let (sectors, gpt_kind, what) = partition(block, disk, number).ok_or(NONE)?;
            if gpt_kind != gpt::MS_BASIC_DATA {
                return Err(
                    "only a partition for ordinary files can be formatted. Another one can be deleted, and a \
                            new one made in its place",
                );
            }
            if let Some(why) = unfit(disk, kind, name, sectors) {
                return Err(why);
            }
            let _ = writeln!(
                plan,
                "  \x1b[91mErased: everything in {what}\x1b[0m\n  Created: {} in it, {}\n  Not changed: the other \
                 partitions",
                kind_name(kind),
                Named(name)
            );
            Ok(Step::Format {
                crc,
                number,
                kind,
                name,
            })
        }
        Change::Delete(number) => {
            let (crc, _) = free(block, 0).map_err(code)?;
            let (_, _, what) = partition(block, disk, number).ok_or(NONE)?;
            let _ = writeln!(
                plan,
                "  \x1b[91mErased: {what}, and everything in it\x1b[0m\n  Not changed: the other partitions"
            );
            Ok(Step::Delete { crc, number })
        }
        Change::Empty => {
            let _ = match disk.partitions {
                0 => writeln!(plan, "  \x1b[91mErased: everything on the disk\x1b[0m"),
                n => writeln!(
                    plan,
                    "  \x1b[91mErased: all {n} partition(s) on the disk and everything in them\x1b[0m"
                ),
            };
            let _ = writeln!(plan, "  Created: a partition table without partitions");
            Ok(Step::Empty)
        }
        Change::Repair => {
            if place::look(block, false)? == place::Space::Finish {
                return Err(
                    "an installation of Toren was cut off at its last step, and `install` finishes it",
                );
            }
            if disk.table != blockproto::TABLE_GPT || disk.status == 0 {
                return Err("the partition table is whole, or not one that can be repaired");
            }
            let _ = writeln!(
                plan,
                "  Repaired: the partition table. The copy of it that counts now, whose partitions are shown by \
                 `install`, is written over the other one\n  Erased: nothing"
            );
            Ok(Step::Repair)
        }
    }
}

struct Target(BlockClient);

impl fat_format::Device for Target {
    type Error = &'static str;

    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), &'static str> {
        self.0
            .write(offset / BLOCK as u64, data)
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
    let mut first = 0;
    let mut out = vec![0u8; MAX_MESSAGE];
    let mut from = 0;
    while first == 0 && from < disk.partitions + 1 {
        let len = crate::block::describe(block, from, &mut out)
            .map_err(|_| "the disk driver does not answer")?;
        let records = out
            .get(DESCRIBE_HEADER..len)
            .unwrap_or(&[])
            .as_chunks::<RECORD>()
            .0;
        if records.is_empty() {
            break;
        }
        let found = records.iter().find(|r| u32_at(*r, R_NUMBER) == number);
        first = found.map_or(0, |r| u64_at(r, R_FIRST));
        from += records.len() as u32;
    }
    let client = BlockClient::open_with(block, &payload)?;
    let sectors = client.block_count() * (BLOCK as u64 / disk.sector_size);
    let mut serial = [0u8; 4];
    let _ = random_fill(&mut serial);
    let volume = fat_format::Partition {
        first,
        sectors,
        sector_size: disk.sector_size as u32,
        serial: u32::from_le_bytes(serial),
        name,
    };
    let mut buf = vec![0u8; 16 * BLOCK];
    fat_format::format(&mut Target(client), kind, &volume, &mut buf).map_err(|e| match e {
        fat_format::Error::Device(why) => why,
        _ => "the file system does not fit in the partition",
    })
}

pub fn carry_out(block: Handle, disk: &Disk, step: &Step<'_>) -> Result<(), &'static str> {
    match *step {
        Step::New {
            crc,
            area,
            contents,
        } => {
            let mut payload = [0u8; 24];
            payload[..4].copy_from_slice(&crc.to_le_bytes());
            payload[4..12].copy_from_slice(&area.0.to_le_bytes());
            payload[12..20].copy_from_slice(&area.1.to_le_bytes());
            let kind = if contents == Contents::Linux {
                DATA_LINUX
            } else {
                DATA_BASIC
            };
            payload[20..].copy_from_slice(&kind.to_le_bytes());
            let mut out = [0u8; 8];
            call(&Endpoint(block), CREATE, &payload, None, &mut out)
                .map_err(|_| "the partition was not created")?;
            let (number, crc) = (u32_at(&out, 0), u32_at(&out, 4));
            say!("installer: partition {number} is created\n");
            match contents {
                Contents::New(kind, name) => format(block, disk, number, crc, kind, name),
                Contents::Windows | Contents::Linux => Ok(()),
            }
        }
        Step::Format {
            crc,
            number,
            kind,
            name,
        } => format(block, disk, number, crc, kind, name),
        Step::Delete { crc, number } => {
            let mut payload = [0u8; 8];
            payload[..4].copy_from_slice(&crc.to_le_bytes());
            payload[4..].copy_from_slice(&number.to_le_bytes());
            call(&Endpoint(block), DELETE, &payload, None, &mut [])
                .map(|_| ())
                .map_err(|_| "the partition was not deleted")
        }
        Step::Empty => call(
            &Endpoint(block),
            EMPTY,
            &disk.sectors.to_le_bytes(),
            None,
            &mut [],
        )
        .map(|_| ())
        .map_err(|_| "the partition table was not written"),
        Step::Repair => match call(&Endpoint(block), MEND, &[], None, &mut []) {
            Ok(_) => Ok(()),
            Err(ERR_NO_VOLUME) => {
                Err("this damage is not from a change that was cut off, so nothing was written")
            }
            Err(_) => Err("the partition table was not written"),
        },
    }
}

/// Show what will happen, ask for the code, and do it.
pub fn change(block: Handle, disk: &Disk, change: Change<'_>, expected: &str) -> u32 {
    if change == Change::Help {
        say!("{HELP}");
        return 0;
    }
    let mut plan = String::new();
    let step = match prepare(block, disk, change, &mut plan) {
        Ok(step) => step,
        Err(why) => {
            say!("installer: {why}. Nothing was written\n");
            return 2;
        }
    };
    let console = match CONSOLE.load(core::sync::atomic::Ordering::Acquire) {
        0 => None,
        raw => Handle::from_raw(raw).ok(),
    };
    let Some(Ok(console)) = console.map(Console::open) else {
        say!("installer: no console to ask for the code: nothing was written\n");
        return 2;
    };
    match ask::confirm_plan(&console, &plan, expected) {
        Ok(()) => {}
        Err(Stop::Cancelled) => {
            say!("installer: cancelled: nothing was written\n");
            return 2;
        }
        Err(Stop::Failed(why)) => {
            say!("installer: FAIL {why}: nothing was written\n");
            return 1;
        }
    }
    let done = carry_out(block, disk, &step);
    let listed = describe(block, true);
    match (done, listed) {
        (Ok(()), Ok(_)) => {
            say!("installer: done\n");
            0
        }
        (Err(why), _) => {
            say!("installer: FAIL {why}. Above is what the disk has now\n");
            1
        }
        (_, Err(code)) => {
            say!("installer: FAIL the disk driver does not answer (error {code})\n");
            1
        }
    }
}
