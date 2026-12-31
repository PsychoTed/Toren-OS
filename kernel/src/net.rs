// SPDX-License-Identifier: MIT OR Apache-2.0

//! The network service (ADR-0032, docs/NETWORK.md). The kernel has no network
//! code: it starts the boot module `net-service` and holds the ends of its two
//! endpoints.
//!
//! `net` is the network capability: whoever may send on it can ask for the
//! status, look up names and ping ([`client_grant`]; only the shell today).
//! An app gets one that leads to the internet only ([`app_grant`]).
//! `net-link` is for network drivers, which offer a link through it
//! ([`driver_grant`]): the USB driver, that of the wired port, and the driver VM's monitor.
//!
//! The service has no device, no files and no display. A crashed one is
//! started again on the same endpoints, at most [`MAX_RESTARTS`] times in
//! a row, so clients keep their capability.

use crate::cap::{Endpoint, Object, Table, rights};
use crate::limine::Module;
use crate::mm::tryarc::TryArc;
use crate::process::Process;
use crate::programs::{Grant, StartError, Target};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

const SERVER: &str = "net-service";
/// The clients' endpoint, by its name in the startup blocks.
const CAP: &str = "net";
/// The network drivers' endpoint.
const LINK_CAP: &str = "net-link";
/// The right to set the wall clock (ADR-0056).
const CLOCK_CAP: &str = "clock";
/// Whether the clock is set from the network; `time=off` turns it off ([`keep_own_time`]).
static NETWORK_TIME: AtomicBool = AtomicBool::new(true);
const MAX_RESTARTS: u32 = 3;
/// The badge of an app's sender: what the app may do (user/net-protocol.rs, `rights`), its number from bit
/// `RIGHTS_BITS` on, and the highest bit, which the numbers that the service gives out itself never reach.
const APP: u64 = 1 << 63;
const RIGHTS_BITS: u32 = 8;
/// Connections to the internet, and name lookup for them.
const RIGHT_CONNECT: u64 = 1;
/// A driver sends its shared memory and its notification along.
const DRIVER_RIGHTS: u32 = rights::SEND | rights::GRANT;

/// Who offers the network a link.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    /// Of the USB controller at this PCI address.
    Usb((u16, u8, u8, u8)),
    /// Of the machine's own network port (`arch::pci::start_network`).
    Wired,
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    VmHost,
}

#[derive(Clone)]
struct Endpoints {
    clients: TryArc<Endpoint>,
    drivers: TryArc<Endpoint>,
}

struct Service {
    clients: TryArc<Endpoint>,
    /// Holds `send`, the sender the clients' are derived from.
    holder: &'static Table,
    send: u32,
    /// `SEND | RECEIVE` in `holder`: what the apps' senders are made from.
    clients_root: u32,
    apps: u64,
    drivers: TryArc<Endpoint>,
    /// `SEND | GRANT | RECEIVE` in `holder`: what badged senders are made from.
    drivers_root: u32,
    /// The senders made so far. A driver that is started again gets the same one, with the same
    /// badge: that is how the service knows that its link replaces the old one.
    senders: Vec<(Driver, u32)>,
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
/// The one attempt to start the service has begun (it spawns, so not under
/// `SERVICE`).
static TRIED: AtomicBool = AtomicBool::new(false);

/// The boot setting `time=off`: the clock is not set from the network.
pub fn keep_own_time() {
    NETWORK_TIME.store(false, Ordering::Relaxed);
}

/// Start the service, once per boot. Without the module nothing happens, and
/// no program gets the network capability.
pub fn start() {
    let Some(Target::Module(module)) = crate::programs::find_any(SERVER) else { return };
    if TRIED.swap(true, Ordering::AcqRel) {
        return;
    }
    match create(module) {
        Ok(service) => *SERVICE.lock() = Some(service),
        Err(error) => crate::println!("Network: service not started: {error:?}"),
    }
}

fn create(module: &'static Module) -> Result<Service, StartError> {
    let endpoint = || Endpoint::create().ok_or(StartError::NoMemory);
    let endpoints = Endpoints { clients: endpoint()?, drivers: endpoint()? };
    let holder = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
    let send = holder
        .insert_root(Object::Endpoint(endpoints.clients.clone()), rights::SEND, 0)
        .map_err(|_| StartError::NoMemory)?;
    // Only the holder of `RECEIVE` can name a sender. Nobody receives with it.
    let clients_root = holder
        .insert_root(Object::Endpoint(endpoints.clients.clone()), rights::SEND | rights::RECEIVE, 0)
        .map_err(|_| StartError::NoMemory)?;
    let drivers_root = holder
        .insert_root(Object::Endpoint(endpoints.drivers.clone()), DRIVER_RIGHTS | rights::RECEIVE, 0)
        .map_err(|_| StartError::NoMemory)?;
    let (clients, drivers) = (endpoints.clients.clone(), endpoints.drivers.clone());
    let server = launch(module, &endpoints, 0)?;
    crate::sched::spawn("net-restart", move || watch(module, &endpoints, server))
        .map_err(|error| StartError::Spawn(crate::process::SpawnError::Thread(error)))?;
    // Lives as long as the kernel, like the settings service's.
    Ok(Service {
        clients,
        holder: Box::leak(Box::new(holder)),
        send,
        clients_root,
        apps: 0,
        drivers,
        drivers_root,
        senders: Vec::new(),
    })
}

/// `apps`: how many apps have got a capability ([`app_grant`]). A service that is started again knows nothing of what the user has
/// changed for them, so it gives them nothing (`apps=`, user/net-service/src/rights.rs).
fn launch(module: &'static Module, endpoints: &Endpoints, apps: u64) -> Result<Arc<Process>, StartError> {
    let receive = |name, endpoint: &TryArc<Endpoint>| Grant {
        name,
        object: Object::Endpoint(endpoint.clone()),
        rights: rights::RECEIVE,
        under: None,
        flags: 0,
    };
    // The right to set the clock, unless the machine is told to keep its own (`time=off`):
    // without it the service asks no time server at all.
    let clock = Grant { name: CLOCK_CAP, object: Object::Clock, rights: rights::SEND, under: None, flags: 0 };
    let grants = [receive(CAP, &endpoints.clients), receive(LINK_CAP, &endpoints.drivers), clock];
    let count = if NETWORK_TIME.load(Ordering::Relaxed) { grants.len() } else { grants.len() - 1 };
    crate::programs::start_module(module, &alloc::format!("apps={apps}"), &grants[..count])
}

fn watch(module: &'static Module, endpoints: &Endpoints, server: Arc<Process>) {
    let again = || {
        let apps = SERVICE.lock().as_ref().map_or(0, |service| service.apps);
        launch(module, endpoints, apps)
    };
    crate::programs::keep_running("Network: the service", "no network until restart", crate::programs::Tries::UpTo(MAX_RESTARTS), &|_| false, server, &again);
    // Calls fail at once instead of waiting for nobody.
    crate::ipc::close(&endpoints.clients);
    crate::ipc::close(&endpoints.drivers);
}

/// The network capability: SEND only, so the holder cannot pass it on.
/// Starts the service if nobody has. `None` when there is none.
pub fn client_grant() -> Option<Grant<'static>> {
    start();
    let guard = SERVICE.lock();
    let service = guard.as_ref()?;
    Some(Grant {
        name: CAP,
        object: Object::Endpoint(service.clients.clone()),
        rights: rights::SEND,
        under: Some((service.holder, service.send)),
        flags: 0,
    })
}

/// The capability for a service (the network, or sound) of one app, while the app is being started: its own is derived
/// from this one.
pub struct AppSender {
    pub name: &'static str,
    pub service: TryArc<Endpoint>,
    pub rights: u32,
    pub holder: &'static Table,
    pub send: u32,
    /// What the service knows the app by. A number, which gives no access by itself.
    pub badge: u64,
}

/// For an app whose manifest asks for `network` (ADR-0053): connections to the internet, not to the home network, and
/// nothing that listens. Its badge is its own, so the service counts its sockets apart. `None` when there is no service.
/// `off`: it begins without the right to connect, until the service is told otherwise (`CHANGE` in user/net-protocol.rs).
pub fn app_grant(off: bool) -> Option<AppSender> {
    start();
    let mut guard = SERVICE.lock();
    let service = guard.as_mut()?;
    service.apps += 1;
    let badge = APP | service.apps << RIGHTS_BITS | if off { 0 } else { RIGHT_CONNECT };
    let send = service.holder.mint_badge(service.clients_root, rights::SEND, 0, badge).ok()?;
    Some(AppSender { name: CAP, service: service.clients.clone(), rights: rights::SEND, holder: service.holder, send, badge })
}

impl AppSender {
    pub fn grant(&self) -> Grant<'static> {
        Grant {
            name: self.name,
            object: Object::Endpoint(self.service.clone()),
            rights: self.rights,
            under: Some((self.holder, self.send)),
            flags: 0,
        }
    }
}

impl Drop for AppSender {
    /// What was derived from it stays.
    fn drop(&mut self) {
        let _ = self.holder.close(self.send);
    }
}

/// For a driver of a device that can be a network adapter: it may offer a
/// link. Starts the service if nobody has; `None` when there is none, as in a
/// boot that installs with commands.
pub fn driver_grant(driver: Driver) -> Option<Grant<'static>> {
    if crate::fs::offline_boot() {
        return None;
    }
    start();
    let mut guard = SERVICE.lock();
    let service = guard.as_mut()?;
    let send = match service.senders.iter().find(|(known, _)| *known == driver) {
        Some(&(_, send)) => send,
        None => {
            // From 1: a badge is not 0.
            let badge = service.senders.len() as u64 + 1;
            let send = service.holder.mint_badge(service.drivers_root, DRIVER_RIGHTS, 0, badge).ok()?;
            service.senders.push((driver, send));
            send
        }
    };
    Some(Grant {
        name: LINK_CAP,
        object: Object::Endpoint(service.drivers.clone()),
        rights: DRIVER_RIGHTS,
        under: Some((service.holder, send)),
        flags: 0,
    })
}
