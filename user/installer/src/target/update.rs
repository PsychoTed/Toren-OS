// SPDX-License-Identifier: MIT OR Apache-2.0
//! `update` (ADR-0058): replaces the system on a disk the installer made with the one on the
//! stick, and leaves the user's files alone. The partition server serves the Toren partition
//! read-only in this boot, and says which of these the disk is:
//!
//! * **Two system slots** (`UPDATE_SLOTS`). The new system goes into the slot that is not the usual
//!   one, and the start menu then offers it for a try. The version that works is not written, and
//!   the disk starts at every moment: first the menu forgets the slot that is written over.
//! * **The layout before the slots** (`UPDATE_CONVERT`): one system partition of 256 MiB, whose
//!   space is divided into the selector and two slots. The new system is first written whole into
//!   slot B, in the end of that space, which no image of the old layout uses; so far the old one still
//!   starts. Then come the selector, the partition table (the Toren partition's entry is not
//!   changed) and last the selector's first block.
//! * **Two slots without a readable start menu** (`UPDATE_REPAIR`): the same, without the table.
//!
//! In the last two, a marker with the boot settings lies in the selector's first block from the
//! moment the old system is given up (`settings.rs`). Cut off in between, the disk does not start;
//! running `update` again finds the settings in the marker and finishes.
//!
//! Before anything is written: the disk is one of these, this Toren can use the disk's TFS
//! (`check_files`), and the old `toren/boot.conf` was read.

use super::write::{self, Images};
use super::*;
use crate::blockproto::{UPDATE_CONVERT, UPDATE_NONE, UPDATE_SLOTS};
use crate::boot_slots::{LOCATOR_AT, Locator, Numbers};
use crate::loader::Failure;
use crate::slot::TOO_LARGE;
use alloc::vec::Vec;
use tfs::keys::read_area;
use tfs::pool::{Pool, PoolError};

/// The old layout's system partition for the FAT reader.
struct Esp(BlockClient);

impl foreign_fs::Disk for Esp {
    fn size(&self) -> u64 {
        self.0.block_count() * BLOCK as u64
    }

    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), foreign_fs::IoError> {
        let mut block = [0u8; BLOCK];
        let to = buf.len();
        if to > BLOCK || !offset.is_multiple_of(BLOCK as u64) {
            return Err(foreign_fs::IoError);
        }
        self.0
            .read(offset / BLOCK as u64, &mut block)
            .map_err(|_| foreign_fs::IoError)?;
        buf.copy_from_slice(&block[..to]);
        Ok(())
    }
}

/// Where the boot settings come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    /// The disk's `toren/boot.conf`.
    Disk,
    /// The marker of a conversion or repair that was cut off.
    CutOff,
    /// Nothing readable on the disk: this boot's.
    ThisBoot,
}

/// Can this Toren (the same TFS code as in the image it writes) use the files on the disk?
/// Only the unencrypted parts are read: labels, superblocks with their feature bits, key area.
fn check_files(block: Handle) -> Result<(), &'static str> {
    const UNUSABLE: &str = "this version of Toren OS cannot use the files on the disk: they were \
                            written by a newer version, or the file system is damaged";
    const IO: &str = "disk error while checking the files";
    let mut tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
    let (geometry, uuid, keys) = {
        let (mut pool, _) = Pool::open(&mut tfs).map_err(|e| match e {
            PoolError::Io(_) => IO,
            _ => UNUSABLE,
        })?;
        // Features this version may only read are not enough.
        pool.check_writable().map_err(|_| UNUSABLE)?;
        let keys = pool.has_key_area().map_err(|_| IO)?;
        let label = pool.label();
        (label.geometry, label.pool_uuid, keys)
    };
    if keys {
        read_area(&mut tfs, &geometry, &uuid).map_err(|_| UNUSABLE)?;
    }
    Ok(())
}

/// What the disk's system partitions say.
struct Found {
    settings: Settings,
    from: From,
    /// With `UPDATE_SLOTS`: the menu, and where it is in the selector.
    menu: Option<(u64, Menu)>,
}

const ESP_IO: &str = "disk error in the EFI system partition";

/// The boot settings of the system on the disk, and its menu if it has one.
fn look(block: Handle, kind: u8) -> Result<Found, &'static str> {
    let mut esp = BlockClient::open_with(block, &PART_ESP.to_le_bytes())?;
    if esp.read_only() {
        return Err("the disk is read-only");
    }
    let bytes = esp.block_count() * BLOCK as u64;
    let mut sector = |at: u64| -> Result<[u8; SECTOR], &'static str> {
        let mut data = [0u8; BLOCK];
        esp.read(at / BLOCK as u64, &mut data).map_err(|_| ESP_IO)?;
        let mut sector = [0u8; SECTOR];
        sector.copy_from_slice(&data[(at % BLOCK as u64) as usize..][..SECTOR]);
        Ok(sector)
    };
    if let Some(settings) = Settings::from_marker(&sector(0)?) {
        return Ok(Found {
            settings,
            from: From::CutOff,
            menu: None,
        });
    }
    if kind == UPDATE_CONVERT {
        drop(esp);
        let settings = old_settings(block)?;
        return Ok(Found {
            from: settings.as_ref().map_or(From::ThisBoot, |_| From::Disk),
            settings: settings.unwrap_or_default(),
            menu: None,
        });
    }
    let (mut settings, mut menu) = (Settings::default(), None);
    if let Some(places) = Locator::parse(&sector(LOCATOR_AT)?, bytes) {
        settings = Settings::parse(&sector(places.boot_conf)?);
        menu = Menu::parse(&sector(places.menu)?).map(|menu| (places.menu, menu));
    }
    let from = if settings == Settings::default() {
        From::ThisBoot
    } else {
        From::Disk
    };
    Ok(Found {
        settings,
        from,
        menu,
    })
}

/// The `toren/boot.conf` of a disk with the old layout, read through its FAT. `None`: not
/// readable.
fn old_settings(block: Handle) -> Result<Option<Settings>, &'static str> {
    const PATH: &str = "/toren/boot.conf";
    let esp = BlockClient::open_with(block, &PART_OLD_ESP.to_le_bytes())?;
    let mut file = [0u8; BLOCK];
    let read = foreign_fs::Volume::open(Esp(esp)).and_then(|mut v| {
        // The kernel ignores a longer file too.
        let size = v.metadata(PATH)?.size;
        let len = if size > BLOCK as u64 { 0 } else { BLOCK };
        v.read(PATH, 0, &mut file[..len])
    });
    Ok(read.ok().map(|len| Settings::parse(&file[..len])))
}

const FINISH_FIRST: &str = "the new system is too large for this disk's system partitions, and an \
                            earlier update of this disk was cut off. Your files are still there. \
                            To finish that update, write the earlier version of Toren to a stick \
                            again, and start the update from it";

/// How the new system gets onto the disk.
enum Plan {
    /// Into the slot that is not the usual one, on trial. `u64`: where the menu is.
    Slot(u64, Menu),
    /// Into this slot, as the usual one, with a new selector; and with a converted table.
    Whole { slot: Slot, convert: bool },
}

fn plan(block: Handle, kind: u8, found: &Found) -> Result<Plan, &'static str> {
    if kind == UPDATE_SLOTS {
        let (at, menu) = found
            .menu
            .ok_or("the start menu changed since it was read")?;
        return Ok(Plan::Slot(at, menu));
    }
    let convert = kind == UPDATE_CONVERT;
    // A repair spares the one whole system there may be.
    let spare_b = !convert
        && found.from != From::CutOff
        && write::slot_whole(block, Slot::B)?
        && !write::slot_whole(block, Slot::A)?;
    let slot = if spare_b { Slot::A } else { Slot::B };
    Ok(Plan::Whole { slot, convert })
}

pub fn update(block: Handle, expected: &str, typed: &str) -> u32 {
    let list = typed.is_empty();
    let disk = match describe(block, list) {
        Ok(disk) => disk,
        Err(code) => {
            say!("installer: FAIL the disk driver does not answer (error {code})\n");
            return 1;
        }
    };
    if disk.update == UPDATE_NONE {
        say!(
            "\ninstaller: there is no complete Toren OS installation on this disk to update: \
             nothing was written.\nAn update needs an intact partition table with all the \
             partitions that the installer makes. To install from the beginning, which erases the \
             disk, restart and choose \"Install Toren OS\".\n"
        );
        return 1;
    }
    let Some(images) = write::images() else {
        return 1;
    };
    let ready = check_files(block)
        .and_then(|()| look(block, disk.update))
        .and_then(|found| {
            let plan = plan(block, disk.update, &found)?;
            let slot = match &plan {
                Plan::Slot(_, menu) => menu.usual.other(),
                Plan::Whole { slot, .. } => *slot,
            };
            let convert = matches!(plan, Plan::Whole { convert: true, .. });
            let numbers = if convert {
                (1, USUAL_NUMBERS)
            } else {
                numbers(block)?
            };
            write::check_slot(block, slot, &images, numbers.0).map_err(|why| {
                // This disk does not start, but its files are whole.
                let unfinished = found.from == From::CutOff && why == TOO_LARGE;
                if unfinished { FINISH_FIRST } else { why }
            })?;
            // A start partition that cannot be read keeps its boot loader: it may start all the same.
            let loader = match plan {
                Plan::Slot(..) => write::newer_loader(block, &images).unwrap_or_else(|why| {
                    say!(
                        "installer: WARNING {why}: the program that shows the first start menu is \
                         left as it is\n"
                    );
                    None
                }),
                Plan::Whole { .. } => None,
            };
            Ok((found, plan, numbers, loader))
        });
    let (mut found, plan, numbers, loader) = match ready {
        Ok(ready) => ready,
        Err(why) => {
            say!("installer: {why}: nothing was written\n");
            return 1;
        }
    };
    let running = running_settings();
    for key in ["lang", "keymap", "disk"] {
        if let (None, Some(value)) = (found.settings.get(key), running.get(key)) {
            found.settings.set(key, value);
        }
    }
    if list {
        explain(&disk, &found, &plan, loader.is_some(), expected);
        return 0;
    }
    if !confirmed(typed, expected) {
        say!("installer: \"{typed}\" is not the code that `update` shows: nothing was written\n");
        return 2;
    }
    say!("installer: updating Toren OS on {} ...\n", disk.name());
    let result = match plan {
        Plan::Slot(at, menu) => write_trial(
            block,
            &images,
            at,
            menu.with_windows(disk.windows),
            numbers.0,
        )
        .map_err(|why| {
            say!(
                "installer: FAIL {why}. The version you had is still the one that starts. Your \
                 files were not touched.\n"
            )
        }),
        Plan::Whole { slot, convert } => write_whole(
            block,
            &images,
            &found.settings,
            slot,
            convert,
            numbers,
            disk.windows,
        )
        .map_err(|why| {
            say!(
                "installer: FAIL {why}. The disk may not start until `update` has been run \
                     again. Your files were not touched.\n"
            )
        }),
    };
    if result.is_err() {
        return 1;
    }
    if let Some(loader) = loader {
        say!("installer: replacing the program that shows the first start menu\n");
        match write::write_loader(block, &loader) {
            Ok(()) => {}
            Err(Failure::Kept(why)) => say!(
                "installer: WARNING {why}. The one you had is still there, and the rest is done.\n"
            ),
            Err(Failure::Unsure(why)) => {
                say!(
                    "installer: FAIL {why}. The disk may not start. Run the update from the stick \
                     again. Your files were not touched.\n"
                );
                return 1;
            }
        }
    }
    match plan {
        Plan::Slot(..) => say!(
            "installer: done. The new version is on the disk. Remove the USB stick, restart, and \
             choose \"Toren OS, new version (not tried)\" in the first menu.\nWhen it has worked \
             for a minute it becomes the usual one by itself. Until then, a restart without a \
             choice starts the version you had.\n"
        ),
        Plan::Whole { .. } => say!(
            "installer: done. Toren OS is updated, and from now on the disk has room for two \
             versions. Remove the USB stick and restart.\n"
        ),
    }
    0
}

/// What `update` without a code says about the disk.
fn explain(disk: &Disk, found: &Found, plan: &Plan, loader: bool, expected: &str) {
    say!(
        "\nUpdating puts the system on this USB stick on {} (",
        disk.name()
    );
    size(disk.bytes());
    say!("). Your files, settings and password stay as they are.\n");
    match (plan, found.from) {
        (Plan::Slot(_, menu), _) => {
            say!(
                "The version you have now is not written over: it stays the usual one until the \
                 new one has worked.\n"
            );
            match menu.other {
                Other::Nothing => {}
                Other::Previous => say!(
                    "The previous version, which is still in the start menu, is replaced by the \
                     new one.\n"
                ),
                Other::Trial => say!(
                    "The new version from the last update, which has not been tried or has not \
                     worked, is replaced.\n"
                ),
            }
        }
        (_, From::CutOff) => {
            say!("An earlier update of this disk was cut off: this finishes it.\n")
        }
        (Plan::Whole { convert: true, .. }, _) => say!(
            "This disk was installed with room for one system. Its system partition is now \
             divided into a start partition and two system slots, so that the next update can \
             keep the old version. This once, the old version is replaced. The partition with \
             your files is not moved, resized or written.\n"
        ),
        (Plan::Whole { .. }, _) => say!(
            "The disk's start menu cannot be read. It is made again, with the system on this \
             stick as the usual one.\n"
        ),
    }
    if loader {
        say!(
            "The program that shows the first start menu is replaced too, by the one on \
             this stick.\n"
        );
    }
    if found.from == From::ThisBoot {
        say!("The disk's start settings cannot be read, so they are taken from this start.\n");
    }
    say!(
        "At start: language {}, keyboard {}.\n",
        found.settings.get("lang").unwrap_or("?"),
        found.settings.get("keymap").unwrap_or("?")
    );
    if matches!(plan, Plan::Whole { .. }) {
        say!(
            "Keep the power on. If it is cut during the update, the disk may not start until you \
             have run the update from the stick again.\n"
        );
    }
    say!(
        "To update, type this code (valid until restart):\n    update {}\n",
        disks::Command(expected)
    );
}

/// The new system into the slot that is not the usual one. The disk starts the usual one, whatever
/// happens here.
fn write_trial(
    block: Handle,
    images: &Images,
    at: u64,
    menu: Menu,
    start: u8,
) -> Result<(), &'static str> {
    let forget = Menu {
        other: Other::Nothing,
        ..menu
    };
    say!("installer: 1/3 taking the other version out of the start menu\n");
    write::write_menu(block, at, forget)?;
    say!("installer: 2/3 writing the new system\n");
    write::write_slot(block, menu.usual.other(), images, start)?;
    say!("installer: 3/3 offering it in the start menu\n");
    write::write_menu(
        block,
        at,
        Menu {
            other: Other::Trial,
            ..menu
        },
    )
}

/// The numbers in the partition table of the start partition, and of the two system slots after it; the
/// first of them is A.
fn numbers(block: Handle) -> Result<(u8, Numbers), &'static str> {
    const WHY: &str = "the disk's system partitions cannot be found";
    let mut out = vec![0u8; MAX_MESSAGE];
    let (mut all, mut slots) = (Vec::new(), Vec::new());
    let mut from = 0;
    loop {
        let len = crate::block::describe(block, from, &mut out).map_err(|_| WHY)?;
        let reply = out.get(..len).ok_or(WHY)?;
        let records = reply
            .get(DESCRIBE_HEADER..)
            .ok_or(WHY)?
            .as_chunks::<RECORD>()
            .0;
        for r in records {
            let number = u8::try_from(u32_at(r, R_NUMBER)).map_err(|_| WHY)?;
            all.push((u64_at(r, R_LAST).saturating_add(1), number));
            if r[R_TYPE..R_TYPE + 16] == gpt::TOREN_SLOT {
                slots.push((u64_at(r, R_FIRST), number));
            }
        }
        from += records.len() as u32;
        if records.is_empty() || from >= u32_at(reply, D_TOTAL) {
            break;
        }
    }
    slots.sort_unstable();
    let [(first, a), (_, b)] = slots[..] else {
        return Err(WHY);
    };
    let start = all.iter().find(|(end, _)| *end == first).ok_or(WHY)?.1;
    Ok((start, [a, b]))
}

/// The new system into `slot` as the usual one, and a new selector; see the module's comment.
fn write_whole(
    block: Handle,
    images: &Images,
    settings: &Settings,
    slot: Slot,
    convert: bool,
    (start, numbers): (u8, Numbers),
    windows: bool,
) -> Result<(), &'static str> {
    say!("installer: 1/4 writing the new system\n");
    write::write_slot(block, slot, images, start)?;
    let other = if !convert && write::slot_whole(block, slot.other())? {
        Other::Previous
    } else {
        Other::Nothing
    };
    say!("installer: 2/4 writing the start partition\n");
    write::write_selector(
        block,
        images,
        Menu {
            usual: slot,
            other,
            numbers,
            windows,
        },
        settings,
    )?;
    if other == Other::Nothing {
        write::clear_slot(block, slot.other())?;
    }
    if convert {
        say!("installer: 3/4 dividing the system partition\n");
        request(block, TABLE, &[])?;
    } else {
        say!("installer: 3/4 the partition table stays as it is\n");
    }
    say!("installer: 4/4 making the disk startable\n");
    write::finish_selector(block, images)
}
