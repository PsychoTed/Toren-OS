//! The settings service (ADR-0028, roadmap 0.5 desktop foundation).
//!
//! `settings-server` is a boot module that owns every settings file. The
//! kernel only wires it up: it gets RECEIVE on the endpoint `settings` and
//! SEND on the file service's settings endpoint as `files`, which reaches
//! only `/system/settings` and `/user/settings` (user/tfs-server/src/access.rs);
//! no other process can reach those directories. On an installed disk it also gets SEND on the partition server's
//! `block-conf`, for the settings that are needed before the disk is unlocked (`toren/boot.conf`). The desktop, the GUI terminal and the console shell
//! get SEND on `settings` ([`client_grant`]); calls carry no capabilities
//! and the protocol is the service's own.
//!
//! The server also gets RECEIVE on a second endpoint, `settings-desktop`,
//! and only the managed compositor gets SEND on it ([`desktop_grant`]): the
//! desktop layout (`desktop.conf`, ADR-0028 section 6) is written only
//! through it, so the terminal or an app, which hold only `settings`, cannot
//! move or restyle the desktop. A third endpoint, `settings-read`
//! ([`read_grant`]), only gets and watches: apps and the terminal window
//! follow the theme and language through it but cannot change them
//! (GUI-082). A fourth, `settings-import` ([`import_grant`]), saves, lists and
//! previews themes for the import worker (ADR-0043). A call carries no sender identity, so the
//! endpoint is the authority. The compositor's grant is SEND only (no
//! GRANT), so it cannot pass it on; a restarted compositor gets it again. A change notification needs no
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

/// How long [`start`] waits for a new server to receive.
const READY_WAIT_MS: u64 = 3_000;
/// The boot module that owns the settings.
pub const SERVER: &str = "settings-server";
/// The service endpoint's name in the server's and the clients' startup
/// blocks.
pub const CAP: &str = "settings";
/// The desktop-layout endpoint's name in the server's and the compositor's
/// startup blocks.
pub const DESKTOP_CAP: &str = "settings-desktop";
/// The read-only endpoint's name in the server's and the apps' startup
/// blocks.
pub const READ_CAP: &str = "settings-read";
/// The import-only endpoint's name in the server's and the theme import
/// worker's startup blocks (ADR-0043).
pub const IMPORT_CAP: &str = "settings-import";
/// The server's name for its file service endpoint (settings directories only).
const FILES_CAP: &str = "files";
/// How often a crashed server is started again before settings stay at
/// their defaults until the next boot.
const MAX_RESTARTS: u32 = 3;
/// How long `stop` waits for the request the server is working on (a save
/// is a few file requests).
const STOP_WAIT_MS: u64 = 5_000;

/// The server's four endpoints.
#[derive(Clone)]
struct Endpoints {
    /// `settings`: the shell and the compositor.
    general: TryArc<Endpoint>,
    /// `settings-desktop`: the managed compositor only.
    desktop: TryArc<Endpoint>,
    /// `settings-read`: apps and the terminal window.
    read: TryArc<Endpoint>,
    /// `settings-import`: the theme import worker only.
    import: TryArc<Endpoint>,
}

struct Service {
    endpoints: Endpoints,
    /// Holds the kernel's send capabilities: the server never sees "no
    /// sender", and clients get theirs derived from them.
    holder: &'static Table,
    send: u32,
    desktop_send: u32,
    read_send: u32,
    import_send: u32,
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
    let endpoints = Endpoints {
        general: Endpoint::create().ok_or(Error::NoMemory)?,
        desktop: Endpoint::create().ok_or(Error::NoMemory)?,
        read: Endpoint::create().ok_or(Error::NoMemory)?,
        import: Endpoint::create().ok_or(Error::NoMemory)?,
    };
    let holder = Table::with_owner(0).map_err(|_| Error::NoMemory)?;
    let send = holder.insert_root(Object::Endpoint(endpoints.general.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let desktop_send = holder.insert_root(Object::Endpoint(endpoints.desktop.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let read_send = holder.insert_root(Object::Endpoint(endpoints.read.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let import_send = holder.insert_root(Object::Endpoint(endpoints.import.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let server = launch(module, &endpoints)?;
    // Wait until it receives: its console lines about the settings files
    // then come before the caller's output (the shell's prompt), never
    // inside it. Reading the files takes milliseconds; the bound only
    // covers a hung file service.
    let deadline = crate::sched::deadline_after_ms(READY_WAIT_MS);
    while !endpoints.general.queue.lock().has_receiver() && server.status().is_none() && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
    let watched = endpoints.clone();
    // The watcher starts the server again after a crash, on the same
    // endpoints, so the clients' capabilities stay valid.
    crate::sched::spawn("settings-restart", move || watch(module, watched, server))
        .map_err(|_| Error::NoMemory)?;
    // Lives as long as the kernel: the service is never torn down.
    let holder = Box::leak(Box::new(holder));
    Ok(Service { endpoints, holder, send, desktop_send, read_send, import_send })
}

fn launch(module: &'static crate::limine::Module, endpoints: &Endpoints) -> Result<Arc<Process>, Error> {
    let files = crate::fs::settings_grant(FILES_CAP).map_err(Error::Files)?;
    let serve = Grant { name: CAP, object: Object::Endpoint(endpoints.general.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let desktop = Grant { name: DESKTOP_CAP, object: Object::Endpoint(endpoints.desktop.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let read = Grant { name: READ_CAP, object: Object::Endpoint(endpoints.read.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let import = Grant { name: IMPORT_CAP, object: Object::Endpoint(endpoints.import.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    // It alone changes the protection while the computer runs: it is the one that asks for the password.
    let protection = Grant { name: "protection", object: Object::Protection, rights: rights::SEND, under: None, flags: 0 };
    let mut grants = alloc::vec::Vec::from([serve, desktop, read, import, files, protection]);
    grants.extend(crate::fs::boot_conf_grant());
    crate::programs::start_module(module, "", &grants).map_err(Error::Start)
}

fn watch(module: &'static crate::limine::Module, endpoint: Endpoints, mut server: Arc<Process>) {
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

/// A send-only `settings` grant for the shell and the compositor, starting
/// the service first if needed. `None` without the module, or (with a
/// console line) when the service cannot start.
pub fn client_grant() -> Option<Grant<'static>> {
    grant(Kind::General)
}

/// A send-only `settings-read` grant: get and watch only, for apps and the
/// terminal window (GUI-082).
pub fn read_grant() -> Option<Grant<'static>> {
    grant(Kind::Read)
}

/// A send-only `settings-desktop` grant: for the managed compositor alone,
/// at every start and restart. Never give it to a terminal or an app.
pub fn desktop_grant() -> Option<Grant<'static>> {
    grant(Kind::Desktop)
}

/// A send-only `settings-import` grant: save a checked theme under a new ID,
/// list the saved ones and preview one. For the theme import worker alone
/// (ADR-0043), never for the app that asks it.
pub fn import_grant() -> Option<Grant<'static>> {
    grant(Kind::Import)
}

#[derive(Clone, Copy)]
enum Kind {
    General,
    Desktop,
    Read,
    Import,
}

fn grant(kind: Kind) -> Option<Grant<'static>> {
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
    let (name, endpoint, send) = match kind {
        Kind::Desktop => (DESKTOP_CAP, &service.endpoints.desktop, service.desktop_send),
        Kind::Read => (READ_CAP, &service.endpoints.read, service.read_send),
        Kind::Import => (IMPORT_CAP, &service.endpoints.import, service.import_send),
        Kind::General => (CAP, &service.endpoints.general, service.send),
    };
    // SEND only: no GRANT, so the holder cannot pass it on.
    Some(Grant { name, object: Object::Endpoint(endpoint.clone()), rights: rights::SEND, under: Some((service.holder, send)), flags: 0 })
}

/// `test=tfs`: the four grants name different endpoints and are SEND only
/// (so none can be passed on). `None` without the module.
#[cfg(feature = "test-cases")]
pub fn test_grants() -> Option<bool> {
    let grants = [client_grant()?, desktop_grant()?, read_grant()?, import_grant()?];
    let distinct = grants.iter().enumerate().all(|(i, a)| {
        matches!(a.object, Object::Endpoint(_)) && grants[..i].iter().all(|b| a.object.id() != b.object.id())
    });
    Some(distinct
        && grants.each_ref().map(|g| g.name) == [CAP, DESKTOP_CAP, READ_CAP, IMPORT_CAP]
        && grants.iter().all(|g| g.rights == rights::SEND && g.flags == 0))
}

/// Before power-off or restart, and before the file service stops: no new
/// settings requests, and the one in progress (a save) is answered first.
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
    let Some(endpoints) = SERVICE.lock().as_ref().map(|s| s.endpoints.clone()) else {
        return;
    };
    crate::ipc::close(&endpoints.general);
    crate::ipc::close(&endpoints.desktop);
    crate::ipc::close(&endpoints.read);
    crate::ipc::close(&endpoints.import);
    // Idle = a thread waits in `recv` on each again, so the server must
    // receive on every endpoint in blocking `recv` calls (one thread each).
    let idle = || crate::ipc::closed_and_idle(&endpoints.general)
        && crate::ipc::closed_and_idle(&endpoints.desktop)
        && crate::ipc::closed_and_idle(&endpoints.read)
        && crate::ipc::closed_and_idle(&endpoints.import);
    let deadline = crate::sched::deadline_after_ms(STOP_WAIT_MS);
    while !GONE.load(Ordering::Acquire) && !idle() && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
}
