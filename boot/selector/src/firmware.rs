// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the selector and `start-disk` both ask of the firmware: files, partitions, keys, and the
//! computer's own list of what it can start (`user/boot-list.rs`).

use crate::boot_list::{BootOption, Order, variable};
use crate::boot_slots::SECTOR;
use core::mem::MaybeUninit;
use uefi::boot::{
    self, LoadImageSource, OpenProtocolAttributes, OpenProtocolParams, ScopedProtocol,
};
use uefi::prelude::*;
use uefi::proto::BootPolicy;
use uefi::proto::ProtocolPointer;
use uefi::proto::console::text::Key;
use uefi::proto::device_path::build::{self, DevicePathBuilder};
use uefi::proto::device_path::media::HardDrive;
use uefi::proto::device_path::{DevicePath, DevicePathNode, DevicePathNodeEnum};
use uefi::proto::media::file::{File, FileAttribute, FileMode, RegularFile};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::runtime::{self, ResetType, VariableAttributes, VariableVendor};
use uefi::{CStr16, Handle, cstr16};

/// The file with the choice between the two systems.
pub const MENU: &CStr16 = cstr16!("\\boot\\limine\\limine.conf");
pub const LOADER: &CStr16 = cstr16!("\\EFI\\BOOT\\BOOTX64.EFI");
/// Bytes of a device path, and of one option in the list. A longer option is not Toren's.
pub const PATH_MAX: usize = 1024;
pub const OPTION_MAX: usize = 2048;

/// A pressed key. One without a character is NUL.
pub fn key() -> Option<char> {
    match uefi::system::with_stdin(|stdin| stdin.read_key()).ok()?? {
        Key::Printable(c) => Some(char::from(c)),
        Key::Special(_) => Some('\0'),
    }
}

/// The first sector of a file, and how much of it the file fills.
pub fn read(volume: &mut SimpleFileSystem, path: &CStr16) -> Option<([u8; SECTOR], usize)> {
    let mut file: RegularFile = volume
        .open_volume()
        .ok()?
        .open(path, FileMode::Read, FileAttribute::empty())
        .ok()?
        .into_regular_file()?;
    let mut sector = [b'\n'; SECTOR];
    let length = file.read(&mut sector).ok()?;
    Some((sector, length))
}

/// Look at a protocol without taking it from anyone. `open_protocol_exclusive` would make the firmware
/// disconnect the driver that uses it, and the PCI bus's driver holds the path of its own bridge.
#[allow(unsafe_code)]
pub fn look<P: ProtocolPointer + ?Sized>(handle: Handle) -> uefi::Result<ScopedProtocol<P>> {
    let params = OpenProtocolParams {
        handle,
        agent: boot::image_handle(),
        controller: None,
    };
    // SAFETY: the protocol must stay while it is looked at. Those who look let go of it before they call
    // anything that connects drivers or starts a program.
    unsafe { boot::open_protocol(params, OpenProtocolAttributes::GetProtocol) }
}

pub fn hard_drive(node: &DevicePathNode) -> Option<&HardDrive> {
    match node.as_enum() {
        Ok(DevicePathNodeEnum::MediaHardDrive(partition)) => Some(partition),
        _ => None,
    }
}

/// Load the program that firmware starts from the partition `handle` by default. The firmware reads the
/// file itself, once, and checks what it read.
pub fn load(handle: Handle) -> uefi::Result<Handle> {
    let mut space = [MaybeUninit::uninit(); PATH_MAX];
    let path = {
        let partition = look::<DevicePath>(handle)?;
        path_to_loader(partition.node_iter(), &mut space).ok_or(Status::BUFFER_TOO_SMALL)?
    };
    boot::load_image(
        boot::image_handle(),
        LoadImageSource::FromDevicePath {
            device_path: path,
            boot_policy: BootPolicy::ExactMatch,
        },
    )
}

/// These nodes, and [`LOADER`] after them.
pub fn path_to_loader<'a, 'b>(
    nodes: impl Iterator<Item = &'b DevicePathNode>,
    space: &'a mut [MaybeUninit<u8>],
) -> Option<&'a DevicePath> {
    let mut path = DevicePathBuilder::with_buf(space);
    for node in nodes {
        path = path.push(&node).ok()?;
    }
    path.push(&build::media::FilePath { path_name: LOADER })
        .ok()?
        .finalize()
        .ok()
}

const VENDOR: &VariableVendor = &VariableVendor::GLOBAL_VARIABLE;
const ORDER: &CStr16 = cstr16!("BootOrder");
const NEXT: &CStr16 = cstr16!("BootNext");

/// The order of the computer's list. An empty one when it has none.
pub fn order() -> uefi::Result<Order> {
    let mut bytes = [0; 2 * crate::boot_list::ORDER_MAX];
    match runtime::get_variable(ORDER, VENDOR, &mut bytes) {
        Ok((order, _)) => Order::parse(order).ok_or(Status::UNSUPPORTED.into()),
        Err(error) if error.status() == Status::NOT_FOUND => {
            Order::parse(&[]).ok_or(Status::UNSUPPORTED.into())
        }
        Err(error) => Err(error.status().into()),
    }
}

/// Call `with` with option `number`, if it can be read.
pub fn option<T>(number: u16, with: impl FnOnce(&BootOption<'_>) -> T) -> Option<T> {
    let mut bytes = [0; OPTION_MAX];
    let name = variable(number);
    let name = CStr16::from_u16_with_nul(&name).ok()?;
    let (bytes, _) = runtime::get_variable(name, VENDOR, &mut bytes).ok()?;
    BootOption::parse(bytes).map(|option| with(&option))
}

/// The first number of 256 that no option has.
pub fn free_number() -> Option<u16> {
    (0..256).find(|&number| {
        CStr16::from_u16_with_nul(&variable(number))
            .is_ok_and(|name| runtime::variable_exists(name, VENDOR) == Ok(false))
    })
}

/// Write one of the list's variables, and see that it reads back.
fn write(name: &CStr16, bytes: &[u8]) -> uefi::Result {
    let attributes = VariableAttributes::NON_VOLATILE
        | VariableAttributes::BOOTSERVICE_ACCESS
        | VariableAttributes::RUNTIME_ACCESS;
    runtime::set_variable(name, VENDOR, attributes, bytes)?;
    let mut back = [0; OPTION_MAX];
    match runtime::get_variable(name, VENDOR, &mut back) {
        Ok((back, _)) if back == bytes => Ok(()),
        _ => Err(Status::DEVICE_ERROR.into()),
    }
}

pub fn write_option(number: u16, bytes: &[u8]) -> uefi::Result {
    let name = variable(number);
    let name = CStr16::from_u16_with_nul(&name).map_err(|_| Status::INVALID_PARAMETER)?;
    write(name, bytes)
}

pub fn write_order(order: &Order) -> uefi::Result {
    write(ORDER, order.as_bytes())
}

/// Restart the computer into the option with this name, once. Comes back only if that did not work.
pub fn restart_into(name: &str) -> uefi::Error {
    let found = order().map(|order| {
        order
            .numbers()
            .find(|&number| option(number, |o| o.is_named(name)) == Some(true))
    });
    match found {
        Ok(Some(number)) => match write(NEXT, &number.to_le_bytes()) {
            Ok(()) => {
                runtime::reset(ResetType::COLD, Status::SUCCESS, None);
                Status::ABORTED.into()
            }
            Err(error) => error,
        },
        Ok(None) => Status::NOT_FOUND.into(),
        Err(error) => error,
    }
}
