// SPDX-License-Identifier: MIT OR Apache-2.0
//! Single partitions (docs/INSTALLER.md, "Partitions"): make one, format it, or take it away, before Toren is
//! installed or without installing it. The partition server checks every step against the table that was shown.

use super::*;
use crate::blockproto::ERR_DENIED;
use crate::commands::{Change, Contents, HELP};
use crate::disk_changes::{Entry, Step, Way, carry_out, free, partition, unfit};
use fat_format::Kind;
use toren_setup::Format;

const MIB: u64 = 1 << 20;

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

/// A partition, for the plan.
struct Line<'a>(Handle, &'a Disk, Entry);

impl core::fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Self(block, disk, entry) = self;
        write!(
            f,
            "partition {}, {}, {}{}",
            entry.number,
            gpt::type_name(&entry.kind).unwrap_or("unknown type"),
            Size(entry.sectors().saturating_mul(disk.sector_size)),
            volume(*block, entry.number)
        )
    }
}

/// What was asked for, checked, with the plan for the screen.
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
            let (format, name) = match contents {
                Contents::New(Kind::ExFat, name) => (Format::ExFat, name),
                Contents::New(Kind::Fat32, name) => (Format::Fat32, name),
                Contents::Windows => (Format::Windows, ""),
                Contents::Linux => (Format::Linux, ""),
            };
            Ok(Step::New {
                crc,
                area,
                format,
                name,
            })
        }
        Change::Format(number, kind, name) => {
            let (crc, _) = free(block, 0).map_err(code)?;
            let entry = partition(block, number).ok_or(NONE)?;
            let (sectors, what) = (entry.sectors(), Line(block, disk, entry));
            if entry.kind != gpt::MS_BASIC_DATA {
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
            let what = Line(block, disk, partition(block, number).ok_or(NONE)?);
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
    let done = carry_out(Way { block, key: None }, disk, &step);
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
