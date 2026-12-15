//! The file service (roadmap 0.5, "TFS mounted from RAM").
//!
//! TFS does not run in the kernel: linked in, it would add about 390 KiB of code
//! (measured 2026-12-15) and a whole file system to ring 0. The boot module
//! `tfs-server` owns the volume, in RAM until Toren has a disk driver (0.6),
//! and serves it over an endpoint. The kernel only holds a send capability
//! to that endpoint. The shell's file commands start the small `tfs-client`
//! module with the command as its arguments and a send capability derived
//! from the kernel's; the client prints the result itself. A shell in user
//! mode will later call the server directly, with no kernel part.

use crate::cap::{Endpoint, Object, Table, rights};
use crate::mm::tryarc::TryArc;
use crate::process::{ExitStatus, Process};
use crate::programs::{Grant, StartError, Target};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

/// The boot module that serves the volume.
pub const SERVER: &str = "tfs-server";
/// The boot module that runs one file command.
pub const CLIENT: &str = "tfs-client";
/// The endpoint's name in both startup blocks.
const CAP: &str = "tfs";
/// How long a file command may take.
const CLIENT_WAIT_MS: u64 = 10_000;

struct Service {
    endpoint: TryArc<Endpoint>,
    /// Holds the kernel's send capability, so the server never sees "no
    /// sender" and clients get theirs derived from it.
    holder: &'static Table,
    send: u32,
    server: Arc<Process>,
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
/// Set while `start` creates the service (it spawns, so not under `SERVICE`).
static STARTING: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
#[allow(dead_code)] // the fields are read through `Debug`
pub enum Error {
    /// The ISO has no `tfs-server` or `tfs-client` module.
    NotInstalled,
    Start(StartError),
    /// The server has ended (its RAM volume is gone with it).
    Stopped(ExitStatus),
    /// Another caller is starting the service right now.
    Busy,
    NoMemory,
    /// The command did not finish within `CLIENT_WAIT_MS`.
    TimedOut,
}

fn module(name: &str) -> Result<&'static crate::limine::Module, Error> {
    match crate::programs::find_any(name) {
        Some(Target::Module(m)) => Ok(m),
        _ => Err(Error::NotInstalled),
    }
}

/// Start the server unless it already runs. Its volume is created empty
/// apart from `readme.txt` at each start.
pub fn start() -> Result<(), Error> {
    if let Some(s) = SERVICE.lock().as_ref() {
        return s.server.status().map_or(Ok(()), |status| Err(Error::Stopped(status)));
    }
    if STARTING.swap(true, Ordering::Acquire) {
        return Err(Error::Busy);
    }
    let result = create();
    STARTING.store(false, Ordering::Release);
    let service = result?;
    *SERVICE.lock() = Some(service);
    Ok(())
}

fn create() -> Result<Service, Error> {
    let server = module(SERVER)?;
    module(CLIENT)?;
    let endpoint = Endpoint::create().ok_or(Error::NoMemory)?;
    let holder = Table::with_owner(0).map_err(|_| Error::NoMemory)?;
    let send = holder.insert_root(Object::Endpoint(endpoint.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let grant = Grant { name: CAP, object: Object::Endpoint(endpoint.clone()), rights: rights::RECEIVE, under: None };
    let server = crate::programs::start_module(server, "", &[grant]).map_err(Error::Start)?;
    // Lives as long as the kernel: the service is never torn down.
    let holder = Box::leak(Box::new(holder));
    Ok(Service { endpoint, holder, send, server })
}

/// Run one file command (`ls /`, `cat /a.txt`, ...) through `tfs-client`,
/// starting the service first if needed. The client prints its output and
/// errors; the result is its exit status (0 = success).
pub fn run(command: &str) -> Result<ExitStatus, Error> {
    start()?;
    let (endpoint, holder, send) = {
        let guard = SERVICE.lock();
        let s = guard.as_ref().ok_or(Error::NoMemory)?;
        (s.endpoint.clone(), s.holder, s.send)
    };
    let grant = Grant { name: CAP, object: Object::Endpoint(endpoint), rights: rights::SEND, under: Some((holder, send)) };
    let client = crate::programs::start_module(module(CLIENT)?, command, &[grant]).map_err(Error::Start)?;
    client.wait(CLIENT_WAIT_MS).ok_or(Error::TimedOut)
}
