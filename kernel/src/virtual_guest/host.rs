// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starts `vm-host`, the program that runs the driver VM (docs/DRIVER_VM.md), when the boot medium has a
//! guest for it. The ordinary images have none yet.

use crate::cap::{Endpoint, Object, Table, rights};
use crate::mm::tryarc::TryArc;
use crate::programs::{BootModuleGrant, Grant, StartError, Target};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Boot modules. Neither is part of Toren (tools/driver-vm builds them).
const LINUX: &str = "driver-vm-linux";
const RAMDISK: &str = "driver-vm-ramdisk";
const MAX_LINUX: usize = 32 << 20;
const MAX_RAMDISK: usize = 16 << 20;

/// Where the USB drivers offer `vm-host` a device for the guest (user/usb-link.rs).
static USB_LINK: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);
/// What the USB drivers' senders are made from, and those made so far, by the PCI address of the controller.
struct UsbSenders {
    holder: &'static Table,
    /// `SEND | GRANT | RECEIVE` in `holder`. Nobody receives with it.
    root: u32,
    made: Vec<((u16, u8, u8, u8), u32)>,
}
static USB_SENDERS: Mutex<Option<UsbSenders>> = Mutex::new(None);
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
/// A driver that is started again for the same controller gets the same sender, with the same badge: that is how
/// `vm-host` knows that its device replaces the old one (DOS-255).
pub(crate) fn usb_driver_grant(controller: (u16, u8, u8, u8)) -> Option<Grant<'static>> {
    // It sends its shared memory and its notification along.
    const RIGHTS: u32 = rights::SEND | rights::GRANT;
    let grant = client_grant("usb-link", &USB_LINK, RIGHTS)?;
    let mut senders = USB_SENDERS.lock();
    if senders.is_none() {
        let holder = Table::with_owner(0).ok()?;
        let root = holder.insert_root(grant.object.clone(), RIGHTS | rights::RECEIVE, 0).ok()?;
        // Lives as long as the kernel, like the endpoint.
        *senders = Some(UsbSenders { holder: Box::leak(Box::new(holder)), root, made: Vec::new() });
    }
    let UsbSenders { holder, root, made } = senders.as_mut()?;
    let sender = match made.iter().find(|(known, _)| *known == controller) {
        Some(&(_, sender)) => sender,
        None => {
            // From 1: a badge is not 0.
            let sender = holder.mint_badge(*root, RIGHTS, 0, made.len() as u64 + 1).ok()?;
            made.push((controller, sender));
            sender
        }
    };
    Some(Grant { under: Some((*holder, sender)), ..grant })
}

/// For the shell: it may name a Wi-Fi network and ask what became of it.
pub(crate) fn wifi_grant() -> Option<Grant<'static>> {
    client_grant("wifi", &WIFI, rights::SEND)
}

/// How often the guest is started again after it has ended.
const MAX_RESTARTS: u32 = 3;

/// The ordinary boot.
pub(crate) fn start_at_boot() {
    if guest().is_some() && super::vm::supported().is_none() {
        crate::println!("Driver VM: this machine has no virtualization, or it is turned off in the firmware setup");
        return;
    }
    match start("") {
        Some(Ok(process)) => {
            crate::println!("Driver VM: started as process {}", process.id);
            if let Err(error) = crate::sched::spawn("vm-restart", move || watch(process)) {
                crate::println!("Driver VM: it will not be started again if it ends: {error:?}");
            }
        }
        Some(Err(error)) => crate::println!("Driver VM: not started: {error:?}"),
        None => {}
    }
}

/// The `vm-host` that runs, for the case `driver_vm_restart`.
#[cfg(feature = "test-cases")]
static RUNNING: Mutex<Option<Arc<crate::process::Process>>> = Mutex::new(None);

/// Ends `vm-host`. `false`: none runs.
#[cfg(feature = "test-cases")]
pub(crate) fn kill() -> bool {
    let process = RUNNING.lock().take();
    process.is_some_and(|process| {
        process.kill();
        true
    })
}

/// Starts `vm-host` again when it ends, whatever the reason: Linux is not trusted to stay up. The drivers see that the
/// old one is gone and offer their devices to the new one.
fn watch(mut process: Arc<crate::process::Process>) {
    for _ in 0..MAX_RESTARTS {
        #[cfg(feature = "test-cases")]
        RUNNING.lock().replace(process.clone());
        let status = process.wait_for_exit();
        // Its memory comes back before the next guest needs as much.
        drop(process);
        crate::println!("Driver VM: ended ({status:?}); starting it again");
        process = match start("again") {
            Some(Ok(process)) => process,
            other => {
                crate::println!("Driver VM: not started again: {:?}", other.and_then(Result::err));
                return give_up();
            }
        };
    }
    #[cfg(feature = "test-cases")]
    RUNNING.lock().replace(process.clone());
    let status = process.wait_for_exit();
    crate::println!("Driver VM: ended ({status:?}); no Wi-Fi or other network through it until Toren restarts");
    give_up();
}

/// Calls fail at once instead of waiting for nobody.
fn give_up() {
    for endpoint in [&USB_LINK, &WIFI] {
        if let Some(endpoint) = endpoint.lock().as_ref() {
            crate::ipc::close(endpoint);
        }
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
    // Where it keeps the networks that the user wants remembered (ADR-0048).
    grants.extend(crate::fs::secrets_grant().ok());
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
