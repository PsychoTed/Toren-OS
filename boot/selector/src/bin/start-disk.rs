// SPDX-License-Identifier: MIT OR Apache-2.0
//! "Start Toren OS from the disk" in the boot menu of the stick (docs/INSTALLER.md, "Boot entry"). It
//! finds Toren on the disks inside the computer, and can put it first in the computer's own list of
//! what it can start: Toren itself cannot, since its kernel never calls the firmware.
//!
//! It asks before it changes the list. No entry of another system is changed or removed, only their place.
#![no_main]
#![no_std]
#![deny(unsafe_code)]

#[path = "../../../../user/boot-list.rs"]
#[allow(dead_code)]
mod boot_list;
#[path = "../../../../user/boot-slots.rs"]
#[allow(dead_code)]
mod boot_slots;
#[path = "../firmware.rs"]
#[allow(dead_code)] // shared with the selector
mod firmware;

use boot_list::{BootOption, Order, TOREN};
use boot_slots::Menu;
use core::mem::MaybeUninit;
use core::time::Duration;
use firmware::{MENU, OPTION_MAX, PATH_MAX, hard_drive, key, look, option, path_to_loader, read};
use uefi::boot::{self, SearchType};
use uefi::prelude::*;
use uefi::proto::device_path::media::{HardDrive, PartitionFormat};
use uefi::proto::device_path::{DevicePath, DevicePathNodeEnum, DeviceSubType};
use uefi::proto::media::block::BlockIO;
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::runtime::{self, ResetType};
use uefi::{Handle, Identify, println};

/// One key chooses.
const DISKS_MAX: usize = 9;

/// A start partition of Toren's.
#[derive(Clone, Copy)]
struct Found {
    handle: Handle,
    number: u32,
    /// The whole disk, in GiB.
    disk: Option<u64>,
}

#[entry]
fn main() -> Status {
    // Firmware in a hurry has looked only at what it started from.
    if let Ok(handles) = boot::locate_handle_buffer(SearchType::AllHandles) {
        for &handle in handles.iter() {
            let _ = boot::connect_controller(handle, &[], None, true);
        }
    }
    let mut disks = [None; DISKS_MAX];
    let count = find(&mut disks);
    println!();
    let found = match count {
        0 => {
            println!("There is no Toren OS on the disks inside this computer.");
            println!("A USB disk with Toren OS is started from the computer's own boot menu.");
            return restart();
        }
        1 => disks[0],
        _ => {
            println!("Toren OS is on more than one disk:\n");
            for (number, found) in (1..).zip(disks.iter().flatten()) {
                println!("  {number}  {found}");
            }
            println!("\nPress a number.");
            disks[usize::from(digit(count)) - 1]
        }
    };
    let Some(found) = found else {
        return restart();
    };
    match first_in_list(&found) {
        Ok(true) => {}
        Ok(false) => {
            println!("Toren OS is on this computer: {found}.\n");
            println!(
                "Should the computer start it from now on? Toren's own start menu can also start"
            );
            println!(
                "Windows, when that is on the disk. Nothing else is taken out of the computer's"
            );
            println!("list, and you can change the order in the computer's setup.\n");
            println!("  1  Yes, put Toren OS first");
            println!("  2  No, start it this time only\n");
            println!("Press a number.");
            if digit(2) == 1 {
                match put_first(&found) {
                    Ok(()) => {
                        println!("\nToren OS is first in the computer's list.");
                        println!("Remove the USB stick or CD.");
                        return restart();
                    }
                    Err(error) => println!(
                        "\nThe computer did not take it ({}). Toren OS starts this time.",
                        error.status()
                    ),
                }
            }
        }
        Err(error) => println!(
            "The computer's list cannot be read ({}). Toren OS starts this time.",
            error.status()
        ),
    }
    let problem = match firmware::load(found.handle).and_then(boot::start_image) {
        Ok(()) => Status::ABORTED,
        Err(problem) => problem.status(),
    };
    println!("Toren OS did not start ({problem}).");
    restart()
}

/// Wait for a digit from 1 to `last`.
fn digit(last: usize) -> u8 {
    loop {
        if let Some(digit) = key().and_then(|c| c.to_digit(10))
            && (1..=last as u32).contains(&digit)
        {
            return digit as u8;
        }
        boot::stall(Duration::from_millis(50));
    }
}

fn restart() -> Status {
    println!("Press a key to restart.");
    while key().is_none() {
        boot::stall(Duration::from_millis(50));
    }
    runtime::reset(ResetType::COLD, Status::SUCCESS, None);
    Status::ABORTED
}

impl core::fmt::Display for Found {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if let Some(size) = self.disk {
            write!(f, "disk of {size} GiB, ")?;
        }
        write!(f, "partition {}", self.number)
    }
}

/// Toren's start partitions on disks that are not on USB: a GPT partition with a start menu of Toren's.
/// How many there are.
fn find(disks: &mut [Option<Found>; DISKS_MAX]) -> usize {
    let Ok(handles) = boot::locate_handle_buffer(SearchType::ByProtocol(&SimpleFileSystem::GUID))
    else {
        return 0;
    };
    let mut count = 0;
    for &handle in handles.iter() {
        let Some(number) = internal(handle) else {
            continue;
        };
        let menu = look::<SimpleFileSystem>(handle)
            .ok()
            .and_then(|mut volume| read(&mut volume, MENU));
        if menu.is_some_and(|(sector, length)| Menu::parse(&sector[..length]).is_some())
            && let Some(place) = disks.get_mut(count)
        {
            *place = Some(Found {
                handle,
                number,
                disk: disk_size(handle),
            });
            count += 1;
        }
    }
    count
}

/// The partition's number, if it is one of a GPT disk that is not on USB.
fn internal(handle: Handle) -> Option<u32> {
    let path = look::<DevicePath>(handle).ok()?;
    let usb = path.node_iter().any(|node| {
        [
            DeviceSubType::MESSAGING_USB,
            DeviceSubType::MESSAGING_USB_WWID,
            DeviceSubType::MESSAGING_USB_CLASS,
        ]
        .contains(&node.sub_type())
            && matches!(
                node.device_type(),
                uefi::proto::device_path::DeviceType::MESSAGING
            )
    });
    let partition = partition(&path)?;
    (!usb && partition.partition_format() == PartitionFormat::GPT)
        .then(|| partition.partition_number())
}

/// The partition that the path ends in.
fn partition(path: &DevicePath) -> Option<&HardDrive> {
    path.node_iter().last().and_then(hard_drive)
}

/// The size in GiB of the disk that holds the partition.
fn disk_size(handle: Handle) -> Option<u64> {
    let own = look::<DevicePath>(handle).ok()?;
    let handles = boot::locate_handle_buffer(SearchType::ByProtocol(&BlockIO::GUID)).ok()?;
    handles.iter().find_map(|&disk| {
        let path = look::<DevicePath>(disk).ok()?;
        let mut nodes = own.node_iter();
        // The same way, up to the partition.
        let same = path.node_iter().all(|node| nodes.next() == Some(node));
        let partition = matches!(
            nodes.next()?.as_enum(),
            Ok(DevicePathNodeEnum::MediaHardDrive(_))
        );
        let block = look::<BlockIO>(disk).ok()?;
        let media = block.media();
        (same && partition)
            .then(|| (media.last_block() + 1).saturating_mul(media.block_size().into()) >> 30)
    })
}

/// The path that the list has for it: the partition by its own GUID, so it is found also when the disk is
/// put in another place, and the program in it.
fn list_path<'a>(found: &Found, space: &'a mut [MaybeUninit<u8>]) -> Option<&'a DevicePath> {
    let path = look::<DevicePath>(found.handle).ok()?;
    path_to_loader(path.node_iter().filter(|n| hard_drive(n).is_some()), space)
}

fn first_in_list(found: &Found) -> uefi::Result<bool> {
    let mut space = [MaybeUninit::uninit(); PATH_MAX];
    let path = list_path(found, &mut space).ok_or(Status::BUFFER_TOO_SMALL)?;
    let first = firmware::order()?.numbers().next();
    Ok(first.is_some_and(|number| option(number, |o| ours(o, path)) == Some(true)))
}

fn ours(option: &BootOption<'_>, path: &DevicePath) -> bool {
    option.active && option.path == path.as_bytes()
}

fn put_first(found: &Found) -> uefi::Result {
    let mut space = [MaybeUninit::uninit(); PATH_MAX];
    let path = list_path(found, &mut space).ok_or(Status::BUFFER_TOO_SMALL)?;
    let order = firmware::order()?;
    let listed = order
        .numbers()
        .find(|&number| option(number, |o| ours(o, path)) == Some(true));
    let number = match listed {
        Some(number) => number,
        None => {
            // An installation that is gone leaves its place, so the list does not grow each time.
            let number = left_over(&order)
                .or_else(firmware::free_number)
                .ok_or(Status::OUT_OF_RESOURCES)?;
            let mut bytes = [0; OPTION_MAX];
            let bytes = BootOption::write(TOREN, path.as_bytes(), &mut bytes)
                .ok_or(Status::BUFFER_TOO_SMALL)?;
            firmware::write_option(number, bytes)?;
            number
        }
    };
    let order = order.with_first(number).ok_or(Status::OUT_OF_RESOURCES)?;
    firmware::write_order(&order)
}

/// An option with Toren's name for a partition that no disk in the computer has.
fn left_over(order: &Order) -> Option<u16> {
    order.numbers().find(|&number| {
        option(number, |o| {
            o.is_named(TOREN)
                && <&DevicePath>::try_from(o.path)
                    .ok()
                    .and_then(|path| path.node_iter().next().and_then(hard_drive))
                    .is_some_and(|partition| !present(partition))
        }) == Some(true)
    })
}

fn present(wanted: &HardDrive) -> bool {
    let Ok(handles) = boot::locate_handle_buffer(SearchType::ByProtocol(&DevicePath::GUID)) else {
        // Not known, so it counts as there.
        return true;
    };
    handles.iter().any(|&handle| {
        look::<DevicePath>(handle).is_ok_and(|path| {
            partition(&path)
                .is_some_and(|p| p.partition_signature() == wanted.partition_signature())
        })
    })
}
