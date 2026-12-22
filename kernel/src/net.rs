// SPDX-License-Identifier: MIT OR Apache-2.0

//! The network service (ADR-0032, docs/NETWORK.md). The kernel has no network
//! code: it starts the boot module `net-service` and holds the ends of its two
//! endpoints.
//!
//! `net` is the network capability: whoever may send on it can ask for the
//! status, look up names and ping ([`client_grant`]; only the shell today).
//! `net-link` is for network drivers, which offer a link through it. No driver
//! exists yet, so nobody gets a sender.
//!
//! The service has no device, no files and no display. A crashed one is
//! started again on the same endpoints, at most [`MAX_RESTARTS`] times per
//! boot, so clients keep their capability.

use crate::cap::{Endpoint, Object, Table, rights};
use crate::limine::Module;
use crate::mm::tryarc::TryArc;
use crate::process::Process;
use crate::programs::{Grant, StartError, Target};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

const SERVER: &str = "net-service";
/// The clients' endpoint, by its name in the startup blocks.
const CAP: &str = "net";
/// The network drivers' endpoint.
const LINK_CAP: &str = "net-link";
const MAX_RESTARTS: u32 = 3;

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
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
/// The one attempt to start the service has begun (it spawns, so not under
/// `SERVICE`).
static TRIED: AtomicBool = AtomicBool::new(false);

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
    let clients = endpoints.clients.clone();
    let server = launch(module, &endpoints)?;
    crate::sched::spawn("net-restart", move || watch(module, &endpoints, server))
        .map_err(|error| StartError::Spawn(crate::process::SpawnError::Thread(error)))?;
    // Lives as long as the kernel, like the settings service's.
    Ok(Service { clients, holder: Box::leak(Box::new(holder)), send })
}

fn launch(module: &'static Module, endpoints: &Endpoints) -> Result<Arc<Process>, StartError> {
    let receive = |name, endpoint: &TryArc<Endpoint>| Grant {
        name,
        object: Object::Endpoint(endpoint.clone()),
        rights: rights::RECEIVE,
        under: None,
        flags: 0,
    };
    let grants = [receive(CAP, &endpoints.clients), receive(LINK_CAP, &endpoints.drivers)];
    crate::programs::start_module(module, "", &grants)
}

fn watch(module: &'static Module, endpoints: &Endpoints, mut server: Arc<Process>) {
    for _ in 0..MAX_RESTARTS {
        let status = server.wait_for_exit();
        crate::println!("Network: the service ended ({status:?}); starting it again");
        server = match launch(module, endpoints) {
            Ok(server) => server,
            Err(error) => {
                crate::println!("Network: could not start the service again: {error:?}");
                break;
            }
        };
    }
    let status = server.wait_for_exit();
    crate::println!("Network: the service ended ({status:?}); no network until restart");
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
