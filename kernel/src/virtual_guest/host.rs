// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starts `vm-host`, the program that runs the driver VM (docs/DRIVER_VM.md), when the boot medium has a
//! guest for it. The ordinary images have none yet.

use crate::cap::{Endpoint, Object, rights};
use crate::mm::tryarc::TryArc;
use crate::programs::{BootModuleGrant, Grant, StartError, Target};
use crate::sync::Mutex;
use alloc::sync::Arc;

/// The guest's 64 MiB and its page tables.
pub(crate) const GUEST_PAGES: u64 = 16 * 1024 + 256;
/// Boot modules. Neither is part of Toren (tools/driver-vm builds them).
const LINUX: &str = "driver-vm-linux";
const RAMDISK: &str = "driver-vm-ramdisk";
const MAX_LINUX: usize = 32 << 20;
const MAX_RAMDISK: usize = 16 << 20;

/// Where the USB drivers offer `vm-host` a device for the guest (user/usb-link.rs).
static USB_LINK: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);
/// Where the shell names the Wi-Fi network for the guest to join (user/wifi-protocol.rs).
static WIFI: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);

fn grant(name: &'static str, at: &Mutex<Option<TryArc<Endpoint>>>, rights: u32) -> Option<Grant<'static>> {
    let mut endpoint = at.lock();
    if endpoint.is_none() {
        *endpoint = Endpoint::create();
    }
    let object = Object::Endpoint(endpoint.as_ref()?.clone());
    Some(Grant { name, object, rights, under: None, flags: 0 })
}

/// `None` without `vm-host`, a guest or virtualization: nobody would answer.
fn client_grant(name: &'static str, at: &Mutex<Option<TryArc<Endpoint>>>, rights: u32) -> Option<Grant<'static>> {
    guest()?;
    super::vm::supported()?;
    crate::programs::find_any("vm-host")?;
    grant(name, at, rights)
}

fn guest() -> Option<[BootModuleGrant<'static>; 2]> {
    Some([
        BootModuleGrant::find(LINUX, "linux", MAX_LINUX)?,
        BootModuleGrant::find(RAMDISK, "ramdisk", MAX_RAMDISK)?,
    ])
}

/// For a USB driver: it may offer the guest a device. `None` without a guest, and the driver uses all it can itself.
pub(crate) fn usb_driver_grant() -> Option<Grant<'static>> {
    // It sends its shared memory and its notification along.
    client_grant("usb-link", &USB_LINK, rights::SEND | rights::GRANT)
}

/// For the shell: it may name a Wi-Fi network and ask what became of it.
pub(crate) fn wifi_grant() -> Option<Grant<'static>> {
    client_grant("wifi", &WIFI, rights::SEND)
}

/// The ordinary boot.
pub(crate) fn start_at_boot() {
    if guest().is_some() && super::vm::supported().is_none() {
        crate::println!("Driver VM: this machine has no virtualization, or it is turned off in the firmware setup");
        return;
    }
    match start("") {
        Some(Ok(process)) => crate::println!("Driver VM: started as process {}", process.id),
        Some(Err(error)) => crate::println!("Driver VM: not started: {error:?}"),
        None => {}
    }
}

/// `None` without the program or a guest.
fn start(args: &str) -> Option<Result<Arc<crate::process::Process>, StartError>> {
    let Some(Target::Module(program)) = crate::programs::find_any("vm-host") else { return None };
    let files = guest()?;
    let creator = Grant { name: "vm-creator", object: Object::VmCreator, rights: rights::SEND, under: None, flags: 0 };
    let mut grants = alloc::vec::Vec::from([creator]);
    // The guest's network card becomes Toren's.
    grants.extend(crate::net::driver_grant(crate::net::Driver::VmHost));
    grants.extend(grant("usb-link", &USB_LINK, rights::RECEIVE));
    grants.extend(grant("wifi", &WIFI, rights::RECEIVE));
    Some(crate::programs::start_module_with_boot_modules(program, args, &grants, &files))
}

/// The case `driver_vm`: Linux boots until its first program says that it runs.
pub(crate) fn test() -> bool {
    use crate::process::ExitStatus;
    let start_ms = crate::time::ticks();
    let status = match start("check") {
        Some(Ok(process)) => process.wait(120_000),
        other => {
            crate::test::line(format_args!("driver_vm start={:?}", other.map(|result| result.err())));
            return false;
        }
    };
    crate::test::line(format_args!("driver_vm status={status:?} ticks={}", crate::time::ticks() - start_ms));
    status == Some(ExitStatus::Exited(0))
}
