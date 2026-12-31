// SPDX-License-Identifier: MIT OR Apache-2.0
//! The selector for Secure Boot (ADR-0058, docs/BOOT.md "Secure Boot"): the first program that the
//! firmware starts on an installed disk. It reads which of the two system slots is the usual one
//! and starts that slot's Limine.
//!
//! The choice is written on the machine, so nothing vouches for it. It can only name one of the two
//! slots: the firmware loads the file, checks its signature, and refuses it if it is not trusted.
//!
//! `toren/boot.conf` (language, keyboard layout, clock) is written there too, and Limine loads no
//! file without a hash. So this program hands its bytes to the kernel in a configuration table, as
//! they are: only the kernel looks at them, and takes only the values that it knows.
#![no_main]
#![no_std]
#![deny(unsafe_code)]

#[path = "../../../user/boot-list.rs"]
#[allow(dead_code)]
mod boot_list;
#[path = "../../../user/boot-slots.rs"]
#[allow(dead_code)]
mod boot_slots;
#[allow(dead_code)] // shared with `start-disk`
mod firmware;

use boot_slots::{Menu, SECTOR, Slot};
use core::ptr::NonNull;
use core::time::Duration;
use firmware::{MENU, hard_drive, key, look};
use uefi::boot::{self, MemoryType, SearchType};
use uefi::prelude::*;
use uefi::proto::device_path::media::{HardDrive, PartitionFormat};
use uefi::proto::device_path::{DevicePath, LoadedImageDevicePath};
use uefi::{CStr16, Guid, Handle, Identify, cstr16, guid, println};

const SETTINGS: &CStr16 = cstr16!("\\toren\\boot.conf");
/// The same as in kernel/src/boot_table.rs. What it leads to is `SECTOR` bytes.
const SETTINGS_TABLE: Guid = guid!("64520cbc-0a5c-4945-b2f4-5e965e715489");
/// Seconds to choose in, when there is a choice, and when the first choice did not start.
const WAIT: u32 = 3;
const WAIT_AFTER_FAILURE: u32 = 10;
const POLLS_PER_SECOND: u32 = 20;

type Choice = (&'static str, What);

#[derive(Clone, Copy)]
enum What {
    Toren(Slot),
    Windows,
}

#[entry]
fn main() -> Status {
    let menu = read(MENU).and_then(|(sector, length)| Menu::parse(&sector[..length]));
    // Without them Toren starts in English with a US keyboard.
    if let Some((settings, _)) = read(SETTINGS) {
        let _ = hand_over(&settings);
    }
    let mut choices = match menu {
        Some(menu) => {
            let [usual, other] = menu
                .choices()
                .map(|choice| choice.map(|(name, slot)| (name, What::Toren(slot))));
            [
                usual,
                other,
                menu.windows.then_some(("Windows", What::Windows)),
            ]
        }
        None => [
            Some(("Toren OS, system A", What::Toren(Slot::A))),
            Some(("Toren OS, system B", What::Toren(Slot::B))),
            None,
        ],
    };
    // Without a usual one nothing starts by itself.
    let mut wait = menu.map(|_| WAIT);
    if menu.is_none() {
        println!("The start menu of this disk cannot be read.");
    }
    while let Some(at) = choose(&choices, wait) {
        let Some((name, what)) = choices[at].take() else {
            continue;
        };
        let problem = match what {
            What::Toren(slot) => start(slot),
            // Its own way, as if the computer had started it: disk encryption that watches the start
            // (BitLocker) sees no difference.
            What::Windows => firmware::restart_into(boot_list::WINDOWS),
        };
        match problem.status() {
            Status::SECURITY_VIOLATION | Status::ACCESS_DENIED => {
                println!("{name}: refused by Secure Boot. Its signature is not trusted.")
            }
            Status::NOT_FOUND => println!("{name}: not found."),
            status => println!("{name}: did not start ({status})."),
        }
        wait = wait.map(|_| WAIT_AFTER_FAILURE);
    }
    println!("No Toren OS on this disk can start. Start from a USB stick to repair it.");
    println!("Press a key to go back to the computer's own menu.");
    while key().is_none() {
        boot::stall(Duration::from_millis(50));
    }
    Status::LOAD_ERROR
}

/// Which choice to start. `wait`: seconds until the first one starts by itself.
fn choose(choices: &[Option<Choice>; 3], wait: Option<u32>) -> Option<usize> {
    let first = choices.iter().position(Option::is_some)?;
    let only = choices.iter().flatten().count() == 1;
    // The ordinary start of a disk with one version, without a word.
    if only && wait == Some(WAIT) {
        return Some(first);
    }
    println!();
    for (number, choice) in (1..).zip(choices) {
        if let Some((name, _)) = choice {
            println!("  {number}  {name}");
        }
    }
    println!();
    match wait {
        Some(seconds) => println!("Press a number. {} starts in {seconds} seconds.", first + 1),
        None => println!("Press a number."),
    }
    let mut left = wait.map(|seconds| seconds * POLLS_PER_SECOND);
    loop {
        match key() {
            Some('\r') => return Some(first),
            Some(c) => {
                let number = c.to_digit(10).and_then(|n| (n as usize).checked_sub(1));
                if let Some(at) = number
                    && choices.get(at).is_some_and(Option::is_some)
                {
                    return Some(at);
                }
                // Somebody is there: no hurry.
                left = None;
            }
            None => {}
        }
        match &mut left {
            Some(0) => return Some(first),
            Some(polls) => *polls -= 1,
            None => {}
        }
        boot::stall(Duration::from_millis(1000 / u64::from(POLLS_PER_SECOND)));
    }
}

/// The first sector of a file on the partition that this program was started from, and how much of
/// it the file fills.
fn read(path: &CStr16) -> Option<([u8; SECTOR], usize)> {
    let mut volume = boot::get_image_file_system(boot::image_handle()).ok()?;
    firmware::read(&mut volume, path)
}

#[allow(unsafe_code)]
fn hand_over(settings: &[u8; SECTOR]) -> uefi::Result {
    let place = boot::allocate_pool(MemoryType::RUNTIME_SERVICES_DATA, SECTOR)?;
    // SAFETY: `place` is `SECTOR` new bytes of the kind that a table must be in, and is never
    // changed or freed after this.
    unsafe {
        place.copy_from_nonoverlapping(NonNull::from(settings).cast(), SECTOR);
        boot::install_configuration_table(&SETTINGS_TABLE, place.as_ptr().cast())
    }
}

/// Start the slot's Limine. Comes back only if that did not work.
fn start(slot: Slot) -> uefi::Error {
    match load(slot).and_then(boot::start_image) {
        Ok(()) => Status::ABORTED.into(),
        Err(problem) => problem,
    }
}

fn load(slot: Slot) -> uefi::Result<Handle> {
    let handle = find(slot)?;
    // Firmware in a hurry may have looked for files only where it started from.
    let _ = boot::connect_controller(handle, &[], None, true);
    firmware::load(handle)
}

/// The slot's partition, on the disk that this program was started from. The slots lie right after
/// this program's own partition, first A and then B (user/gpt.rs, `Layout`). Their numbers in the
/// partition table depend on what else is on the disk.
fn find(slot: Slot) -> uefi::Result<Handle> {
    let own = look::<LoadedImageDevicePath>(boot::image_handle())?;
    let me = own
        .node_iter()
        .find_map(|node| hard_drive(node).map(end))
        .ok_or(Status::NOT_FOUND)?;
    let (a, after_a) = starting_at(&own, me)?;
    match slot {
        Slot::A => Ok(a),
        Slot::B => Ok(starting_at(&own, after_a)?.0),
    }
}

/// The block after a partition.
fn end(partition: &HardDrive) -> u64 {
    partition
        .partition_start()
        .saturating_add(partition.partition_size())
}

/// The partition of the disk that holds `own` which begins at block `start`, and the block after it.
fn starting_at(own: &DevicePath, start: u64) -> uefi::Result<(Handle, u64)> {
    let handles = boot::locate_handle_buffer(SearchType::ByProtocol(&DevicePath::GUID))?;
    for &handle in handles.iter() {
        let Ok(path) = look::<DevicePath>(handle) else {
            continue;
        };
        if let Some(partition) = partition_beside(&path, own)
            && partition.partition_start() == start
        {
            return Ok((handle, end(partition)));
        }
    }
    Err(Status::NOT_FOUND.into())
}

/// The GPT partition that `path` is, if it is one of the disk that holds `own`: the same way there
/// up to the partition, and nothing after it.
fn partition_beside<'a>(path: &'a DevicePath, own: &DevicePath) -> Option<&'a HardDrive> {
    let mut nodes = path.node_iter();
    for mine in own.node_iter() {
        let node = nodes.next()?;
        if hard_drive(mine).is_none() {
            if node != mine {
                return None;
            }
            continue;
        }
        return hard_drive(node)
            .filter(|p| p.partition_format() == PartitionFormat::GPT && nodes.next().is_none());
    }
    None
}
