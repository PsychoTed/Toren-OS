//! The settings service (ADR-0028, roadmap 0.5 desktop foundation).
//!
//! `settings-server` is a boot module that owns every settings file. The
//! kernel only wires it up: it gets RECEIVE on the endpoint `settings` and
//! SEND on the file service's settings endpoint as `files`, which reaches
//! only `/system/settings` and `/user/settings` (user/tfs-server/src/access.rs);
//! no other process can reach those directories. The desktop and the terminal
//! get SEND on `settings` ([`client_grant`]); calls carry no capabilities
//! and the protocol is the service's own. A change notification needs no
//! kernel part: a client's watch call waits as one IPC call (ADR-0017
//! requirement 7).
//!
//! Without the module (an ISO built before it exists) nothing starts and
//! clients get no `settings` capability: they use their compiled-in
//! defaults. A crashed server is started again on the same endpoint, so
//! clients keep their capability, at most [`MAX_RESTARTS`] times per boot.

use crate::cap::{Endpoint, Object, Table, rights};
use crate::mm::tryarc::TryArc;
use crate::process::Process;
use crate::programs::{Grant, StartError, Target};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

/// The boot module that owns the settings.
pub const SERVER: &str = "settings-server";
/// The service endpoint's name in the server's and the clients' startup
/// blocks.
pub const CAP: &str = "settings";
/// The server's name for its file service endpoint (settings directories only).
const FILES_CAP: &str = "files";
/// How often a crashed server is started again before settings stay at
/// their defaults until the next boot.
const MAX_RESTARTS: u32 = 3;
/// How long `stop` waits for the request the server is working on (a save
/// is a few file requests).
const STOP_WAIT_MS: u64 = 5_000;

struct Service {
    endpoint: TryArc<Endpoint>,
    /// Holds the kernel's send capability: the server never sees "no
    /// sender", and clients get theirs derived from it.
    holder: &'static Table,
    send: u32,
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
/// Set while `start` creates the service (it spawns, so not under `SERVICE`).
static STARTING: AtomicBool = AtomicBool::new(false);
/// Set by `stop` (shutdown): no new start or restart.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// Set when no server runs any more (restarts used up or failed): `stop`
/// then has nothing to wait for.
static GONE: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
#[allow(dead_code)] // the fields are read through `Debug`
pub enum Error {
    /// The ISO has no `settings-server` module.
    NotInstalled,
    /// The file service could not be reached.
    Files(crate::fs::Error),
    Start(StartError),
    /// Another caller is starting the service right now.
    Busy,
    NoMemory,
    /// The computer is shutting down (`stop`).
    ShuttingDown,
}

fn module() -> Result<&'static crate::limine::Module, Error> {
    match crate::programs::find_any(SERVER) {
        Some(Target::Module(m)) => Ok(m),
        _ => Err(Error::NotInstalled),
    }
}

/// Start the server unless it already runs (or has been given up on: then
/// the endpoint stays, and calls on it wait until their deadline).
pub fn start() -> Result<(), Error> {
    if STOPPED.load(Ordering::Acquire) {
        return Err(Error::ShuttingDown);
    }
    if SERVICE.lock().is_some() {
        return Ok(());
    }
    if STARTING.swap(true, Ordering::Acquire) {
        return Err(Error::Busy);
    }
    let result = create();
    STARTING.store(false, Ordering::Release);
    *SERVICE.lock() = Some(result?);
    Ok(())
}

fn create() -> Result<Service, Error> {
    let module = module()?;
    let endpoint = Endpoint::create().ok_or(Error::NoMemory)?;
    let holder = Table::with_owner(0).map_err(|_| Error::NoMemory)?;
    let send = holder.insert_root(Object::Endpoint(endpoint.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let server = launch(module, &endpoint)?;
    let watched = endpoint.clone();
    // The watcher starts the server again after a crash, on the same
    // endpoint, so the clients' capabilities stay valid.
    crate::sched::spawn("settings-restart", move || watch(module, watched, server))
        .map_err(|_| Error::NoMemory)?;
    // Lives as long as the kernel: the service is never torn down.
    let holder = Box::leak(Box::new(holder));
    Ok(Service { endpoint, holder, send })
}

fn launch(module: &'static crate::limine::Module, endpoint: &TryArc<Endpoint>) -> Result<Arc<Process>, Error> {
    let files = crate::fs::settings_grant(FILES_CAP).map_err(Error::Files)?;
    let serve = Grant { name: CAP, object: Object::Endpoint(endpoint.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    crate::programs::start_module(module, "", &[serve, files]).map_err(Error::Start)
}

fn watch(module: &'static crate::limine::Module, endpoint: TryArc<Endpoint>, mut server: Arc<Process>) {
    let mut restarts = 0;
    loop {
        let status = server.wait_for_exit();
        drop(server);
        if STOPPED.load(Ordering::Acquire) {
            return;
        }
        if restarts == MAX_RESTARTS {
            GONE.store(true, Ordering::Release);
            crate::println!("Settings: the settings service ended ({status:?}); settings stay at their defaults until restart");
            return;
        }
        restarts += 1;
        crate::println!("Settings: the settings service ended ({status:?}); starting it again");
        server = match launch(module, &endpoint) {
            Ok(server) => server,
            Err(e) => {
                GONE.store(true, Ordering::Release);
                crate::println!("Settings: could not start the settings service again: {e:?}");
                return;
            }
        };
    }
}

/// A send-only `settings` grant for a desktop process (compositor,
/// terminal), starting the service first if needed. `None` without the
/// module, or (with a console line) when the service cannot start.
pub fn client_grant() -> Option<Grant<'static>> {
    match start() {
        Ok(()) => {}
        Err(Error::NotInstalled | Error::ShuttingDown) => return None,
        Err(e) => {
            crate::println!("Settings: service unavailable: {e:?}");
            return None;
        }
    }
    let guard = SERVICE.lock();
    let service = guard.as_ref()?;
    Some(Grant { name: CAP, object: Object::Endpoint(service.endpoint.clone()), rights: rights::SEND, under: Some((service.holder, service.send)), flags: 0 })
}

/// Before power-off or restart, and before the file service stops: no new
/// settings requests, and the one in progress (a save) is answered first.
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
    let Some(endpoint) = SERVICE.lock().as_ref().map(|s| s.endpoint.clone()) else {
        return;
    };
    crate::ipc::close(&endpoint);
    let deadline = crate::sched::deadline_after_ms(STOP_WAIT_MS);
    while !GONE.load(Ordering::Acquire) && !crate::ipc::closed_and_idle(&endpoint)
        && crate::time::ticks() < deadline
    {
        crate::sched::sleep_ms(1);
    }
}
