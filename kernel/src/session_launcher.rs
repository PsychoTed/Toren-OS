// SPDX-License-Identifier: MIT OR Apache-2.0

//! Temporary launcher service for an empty managed session. Its private IPC
//! endpoint carries a boot module's name and the narrow grants its app
//! manifest asks for (ADR-0036); the kernel never reads the manifest.

use super::{BootModuleGrant, Grant, Module, SESSION_GUI_CAP, StartError, launch_display, start_module};
use crate::cap::{Endpoint, Object, Table, flags, rights};
use crate::ipc::{self, Deadline, Pending, Received};
use crate::process::{Process, SpawnError};
use crate::programs::session_worker::Worker;
use crate::programs::spawn::ChildRecordRef;
#[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
use crate::programs::driver_service;
use crate::programs::{app_library, installed_apps, log_worker, theme_import, update_watch};
use crate::mm::tryarc::TryArc;
use crate::sync::Mutex;
use crate::sysinfo::SystemInfoCap;
use crate::{arch, display, sched, syscall};
use alloc::sync::Arc;
#[cfg(feature = "selftest")]
use alloc::sync::Weak;

const CAP: &str = "session-launcher";
/// The terminal window module: it runs the same shell as the screen.
pub(super) const TERMINAL: &str = "terminal";
/// Grants an app manifest may ask for besides its window (ADR-0036): read
/// access to settings (theme, language) and the keyboard layout as the
/// argument. The set is closed: a new grant kind is a kernel change.
pub(super) const GRANT_SETTINGS_READ: u32 = 1 << 0;
pub(super) const GRANT_KEYMAP: u32 = 1 << 1;
/// `files` and `files-rw` (ADR-0037): the app may ask the compositor for a
/// file pick (read-write opens and folders with `files-rw`, which needs
/// `files`). The kernel hands out no capability for them; the compositor
/// reads them from the manifest and checks every pick itself.
pub(super) const GRANT_FILES: u32 = 1 << 2;
pub(super) const GRANT_FILES_RW: u32 = 1 << 3;
/// `theme-import` (ADR-0043): the app may ask the theme import worker. The
/// desktop's build gives it to the Settings app only.
pub(super) const GRANT_THEME_IMPORT: u32 = 1 << 4;
/// `logs` (ADR-0046): the app may ask the log worker to turn the hardware log on or off and to save
/// the logs on a USB stick. The desktop's build gives it to the Settings app only.
pub(super) const GRANT_LOGS: u32 = 1 << 5;
/// `network` (ADR-0053): the app reaches the internet, but not the home network.
pub(super) const GRANT_NETWORK: u32 = 1 << 6;
/// `usage` (ADR-0027 item 6): the app may see which programs run and how much processor time and memory they
/// use. The desktop's build gives it to the Performance app only.
pub(super) const GRANT_USAGE: u32 = 1 << 7;
/// `log-read` (ADR-0046 section 6): the app may read the events, the system log and the hardware log. The
/// desktop's build gives it to the Event Viewer only.
pub(super) const GRANT_LOG_READ: u32 = 1 << 8;
/// `packages` (ADR-0065): the app may ask the package service, which installs and removes programs. The desktop's
/// build gives it to the app library only.
pub(super) const GRANT_PACKAGES: u32 = 1 << 9;
/// `sound` (ABI `app-sound`, docs/SOUND.md): the app may play sound, and not set the volume.
pub(super) const GRANT_SOUND: u32 = 1 << 10;
/// `setup`: the app may ask the installer, in the boot that installs (docs/INSTALLER.md, "The window"), or else the engine
/// that changes the disks' partitions (ADR-0078). The desktop's build gives it to the apps for that only.
pub(super) const GRANT_SETUP: u32 = 1 << 12;
/// `drivers` (ABI `driver-service`, ADR-0071): the app may ask the service that fetches driver packages how far it is, and say whether it
/// may fetch. The desktop's build gives it to the Settings app only.
pub(super) const GRANT_DRIVERS: u32 = 1 << 13;
/// Not a grant, but how `network` begins: without the internet, until the user allows it (ABI `app-switches`).
pub(super) const NETWORK_OFF: u32 = 1 << 11;
pub(super) const GRANTS: u32 = GRANT_SETTINGS_READ
    | GRANT_KEYMAP
    | GRANT_FILES
    | GRANT_FILES_RW
    | GRANT_THEME_IMPORT
    | GRANT_LOGS
    | GRANT_NETWORK
    | GRANT_USAGE
    | GRANT_LOG_READ
    | GRANT_PACKAGES
    | GRANT_SOUND
    | GRANT_SETUP
    | GRANT_DRIVERS
    | NETWORK_OFF;
/// The longest module name a request may carry (a startup block name).
const NAME_MAX: usize = 24;
/// Between two starts, so that a held key or a fault in the desktop does not start one app after another. How
/// many run at once is the user's choice: an app that there is no memory for does not start (ADR-0074).
const INTERVAL_NS: u64 = 250_000_000;
const STABLE_UPTIME_NS: u64 = 60_000_000_000;

#[derive(Default)]
struct RestartBudget {
    used: bool,
}

impl RestartBudget {
    fn replacement(&mut self, claim: display::Claimed, uptime: u64) -> Option<display::Claimed> {
        if self.used && uptime < STABLE_UPTIME_NS {
            display::abandon();
            return None;
        }
        self.used = true;
        display::rearm_restart(&claim);
        Some(claim)
    }
}

#[derive(Default)]
struct Admission {
    next: u64,
    /// The first app that was started.
    #[cfg(feature = "selftest")]
    first: Option<Weak<Process>>,
}

/// A launch request (docs/ABI.md, "Session launcher"): a little-endian
/// `u32` of grant bits, then the module name. The terminal takes no bits:
/// its grants are its own.
fn parse(data: &[u8]) -> Result<(&str, u32), u64> {
    let (bits, name) = data.split_first_chunk::<4>().ok_or(syscall::INVALID_ARGUMENT)?;
    let grants = u32::from_le_bytes(*bits);
    let valid = (1..=NAME_MAX).contains(&name.len())
        && name.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    let name = core::str::from_utf8(name).ok().filter(|_| valid).ok_or(syscall::INVALID_ARGUMENT)?;
    if grants & !GRANTS != 0
        || (grants & GRANT_FILES_RW != 0 && grants & GRANT_FILES == 0)
        || (grants & NETWORK_OFF != 0 && grants & GRANT_NETWORK == 0)
        || (name == TERMINAL && grants != 0)
    {
        return Err(syscall::INVALID_ARGUMENT);
    }
    Ok((name, grants))
}

impl Admission {
    /// The app for a request (its name and grant bits), when the interval
    /// since the last launch has passed. The module is looked up by the caller.
    fn request<'a>(&mut self, data: &'a [u8], now: u64) -> Result<(&'a str, u32), u64> {
        let app = parse(data)?;
        if now < self.next {
            return Err(syscall::WOULD_BLOCK);
        }
        self.next = now.saturating_add(INTERVAL_NS);
        Ok(app)
    }
}

/// The way to ask a managed compositor for a window (ADR-0055): the compositor receives, and the shell of
/// a terminal window can send. It ends with the compositor.
struct Windows {
    /// Holds `send`, which the shells' capabilities are derived from.
    table: Table,
    send: u32,
    object: Object,
}

/// The name of both ends.
pub(crate) const WINDOWS_CAP: &str = "windows";

impl Windows {
    fn create() -> Option<Self> {
        let object = Object::Endpoint(Endpoint::create()?);
        let table = Table::with_owner(0).ok()?;
        let send = table.insert_root(object.clone(), rights::SEND, flags::TRANSFERABLE).ok()?;
        Some(Self { table, send, object })
    }

    fn compositor_grant(&self) -> Grant<'static> {
        Grant { name: WINDOWS_CAP, object: self.object.clone(), rights: rights::RECEIVE, under: None, flags: 0 }
    }

    /// The shell hands it on to the service of a `linux` command.
    fn shell_grant(&self) -> Grant<'_> {
        Grant {
            name: WINDOWS_CAP,
            object: self.object.clone(),
            rights: rights::SEND,
            under: Some((&self.table, self.send)),
            flags: flags::TRANSFERABLE,
        }
    }
}

fn endpoint(table: &Table) -> Result<(Object, u32), StartError> {
    let object = Object::Endpoint(Endpoint::create().ok_or(StartError::NoMemory)?);
    let receiver = table
        .insert_root(object.clone(), rights::RECEIVE, 0)
        .map_err(|_| StartError::NoMemory)?;
    Ok((object, receiver))
}

/// Not inlined: `start_session` needs the room on the stack when it starts other programs.
#[inline(never)]
pub(super) fn start(module: &'static Module) -> Result<Arc<Process>, StartError> {
    let table = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
    let (object, receiver) = endpoint(&table)?;
    let claim = display::claim_session().map_err(StartError::Display)?;
    // Without memory for it the desktop runs, and Linux programs get no windows.
    let windows = Windows::create();
    let installed = installed_apps::start();
    let updates = update_watch::start();
    let drivers = start_drivers();
    let compositor = launch_compositor(module, claim, object, windows.as_ref(), [installed.as_ref(), updates.as_ref(), drivers.as_ref()])?;
    let importer = theme_import::start();
    log_worker::apply_saved_choice();
    let started = arch::monotonic_ns();
    let original = compositor.clone();
    if let Err(error) = sched::spawn("session-launcher", move || {
        let mut admission = Admission::default();
        let mut budget = RestartBudget::default();
        let (mut current, mut receiver, mut started) = (original, receiver, started);
        let (mut importer, mut windows, mut installed, mut updates, mut drivers) = (importer, windows, installed, updates, drivers);
        loop {
            // It fetches what was chosen when Toren was installed, whether or not anybody opens its window.
            let mut library = app_library::start();
            let workers = Workers { importer: importer.as_ref(), library: None, drivers: drivers.as_ref() };
            serve(&table, receiver, &mut admission, workers, &mut library, windows.as_ref(), &|| {
                current.status().is_some()
            });
            current.wait_for_exit();
            // Its workers end with it; a new desktop gets new ones.
            drop((importer.take(), installed.take(), library.take(), updates.take(), drivers.take()));
            let reservation = display::take_restart_at(current.id);
            drop(current);
            let Some((claim, exited_at)) = reservation else {
                break;
            };
            let Some(claim) = budget.replacement(claim, exited_at.saturating_sub(started)) else {
                break;
            };
            let Ok((object, next_receiver)) = endpoint(&table) else {
                display::abandon();
                break;
            };
            windows = Windows::create();
            installed = installed_apps::start();
            updates = update_watch::start();
            drivers = start_drivers();
            match launch_compositor(module, claim, object, windows.as_ref(), [installed.as_ref(), updates.as_ref(), drivers.as_ref()]) {
                Ok(replacement) => {
                    started = arch::monotonic_ns();
                    current = replacement;
                    importer = theme_import::start();
                    receiver = next_receiver;
                }
                Err(error) => {
                    crate::println!("Session restart failed: {:?}", error);
                    break;
                }
            }
        }
        release_fonts();
    }) {
        display::cancel_restart(compositor.id);
        release_fonts();
        return Err(StartError::Spawn(SpawnError::Thread(error)));
    }
    Ok(compositor)
}

/// The service that fetches driver packages, where there are guests.
fn start_drivers() -> Option<Worker> {
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    return driver_service::start();
    #[cfg(not(all(target_arch = "x86_64", feature = "hypervisor")))]
    None
}

/// The services of the desktop that an app can have a way to. Each is `None` when it does not run.
#[derive(Clone, Copy, Default)]
pub(super) struct Workers<'a> {
    importer: Option<&'a Worker>,
    library: Option<&'a Worker>,
    drivers: Option<&'a Worker>,
}

fn launch_compositor(
    module: &'static Module,
    claim: display::Claimed,
    object: Object,
    windows: Option<&Windows>,
    [installed, updates, drivers]: [Option<&Worker>; 3],
) -> Result<Arc<Process>, StartError> {
    // The desktop alone may power off or restart (its Apps menu and SAK
    // view): SEND only, so it can never hand the right to an app.
    let Some(power) = crate::power::PowerCap::create() else {
        display::abandon();
        return Err(StartError::NoMemory);
    };
    let power = Grant { name: crate::power::CAP, object: Object::Power(power), rights: rights::SEND, under: None, flags: 0 };
    // Its settings, when the ISO has the service: `settings` (read, watch)
    // and `settings-desktop`, the only way to write the desktop layout. The
    // managed compositor alone gets the latter, again at every restart.
    let mut grants = alloc::vec::Vec::new();
    if grants.try_reserve_exact(14).is_err() {
        display::abandon();
        return Err(StartError::NoMemory);
    }
    grants.push(launcher_grant(object));
    grants.push(power);
    // The two numbers in its bar, and no more than them: the process list is the Performance app's.
    grants.extend(totals_grant());
    grants.extend(windows.map(Windows::compositor_grant));
    grants.extend(installed.map(Worker::app_grant));
    // Where it asks what there is to tell the user about updates (ADR-0058 section 8).
    grants.extend(updates.map(Worker::app_grant));
    grants.extend(drivers.map(Worker::app_grant));
    grants.extend(crate::settings::client_grant());
    grants.extend(crate::settings::client_grant().and(crate::settings::desktop_grant()));
    // The file dialog service (ADR-0037), when the ISO has it and the file
    // service runs: the compositor gets the receive side of a private
    // endpoint, the powerbox the send side.
    let powerbox = powerbox_link();
    grants.extend(powerbox.as_ref().map(|(object, _)| Grant {
        name: POWERBOX_LINK,
        object: object.clone(),
        rights: rights::RECEIVE,
        under: None,
        flags: 0,
    }));
    // Where its view behind Ctrl+Alt+Del hands over the password for changing system files (ADR-0064).
    if powerbox.is_some() {
        grants.extend(crate::fs::unlock_grant().ok());
    }
    // Its panel of Wi-Fi networks, as the shell's `wifi` (docs/DRIVER_VM.md). None without a guest.
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    grants.extend(crate::virtual_guest::host::wifi_grant());
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    grants.extend(crate::virtual_guest::host::sound_grant());
    // Where the same view asks what the disk manager wants to change.
    grants.extend(plan_grant(PLAN_CAP, rights::SEND));
    // The keyboard layout, for that password: as `start_app` tells an app.
    // In the boot that installs, the window that does so is there from the start.
    let first = if crate::fs::install_boot() && !crate::fs::update_boot() { " setup" } else { "" };
    let args = alloc::format!("--managed {}{first}", arch::keymap().code());
    let compositor = launch_display(module, &args, claim, &grants)?;
    if let Some((object, module)) = powerbox {
        start_powerbox(module, object);
    }
    Ok(compositor)
}

/// The compositor's name for its end of the powerbox link, and the
/// powerbox's name for the other end.
const POWERBOX_LINK: &str = "powerbox";
const POWERBOX_COMPOSITOR: &str = "compositor";
/// The boot module of the file dialog service (ADR-0037).
const POWERBOX: &str = "powerbox";

fn powerbox_link() -> Option<(Object, &'static Module)> {
    let super::Target::Module(module) = super::find_any(POWERBOX)?;
    let endpoint = Endpoint::create()?;
    Some((Object::Endpoint(endpoint), module))
}

/// The system's fonts: the boot module, and the name under which a program that draws text with the
/// toolkit gets it (ADR-0033 section 5).
const FONTS: [(&str, &str); 2] = [("font-regular.ttf", "font-regular"), ("font-bold.ttf", "font-bold")];
const REGULAR: usize = 0;
const FONT_MAX: usize = 4 << 20;
static FONT_OBJECTS: Mutex<[Option<Object>; FONTS.len()]> = Mutex::new([const { None }; FONTS.len()]);

/// The desktop is gone. The fonts' pages go when the last program that has them ends.
pub(super) fn release_fonts() {
    let fonts = core::mem::replace(&mut *FONT_OBJECTS.lock(), [const { None }; FONTS.len()]);
    drop(fonts);
}

/// Read access to a font. All programs map the same pages, made when the first one starts and kept while the
/// desktop runs (`release_fonts`).
fn font<'a>(at: usize) -> Option<Grant<'a>> {
    let (file, name) = FONTS[at];
    let made = FONT_OBJECTS.lock()[at].clone();
    let object = match made {
        Some(object) => object,
        None => {
            let object = BootModuleGrant::find(file, name, FONT_MAX)?.shared()?;
            FONT_OBJECTS.lock()[at].get_or_insert(object).clone()
        }
    };
    Some(Grant { name, object, rights: rights::READ | rights::MAP, under: None, flags: 0 })
}

/// The ordinary font only, for the worker that hands it on to Windows programs.
pub(super) fn font_grant() -> Option<Grant<'static>> {
    font(REGULAR)
}

fn font_grants<'a>() -> impl Iterator<Item = Grant<'a>> {
    (0..FONTS.len()).filter_map(font)
}

/// Start the powerbox for a compositor that got the link: its end of the
/// link, the unbadged `tfs-powerbox` sender (the whole user volume except
/// the settings, and `GRANT`), settings read access and the fonts. A new one starts
/// with every compositor; the old one sees its link die and exits.
fn start_powerbox(module: &'static Module, link: Object) {
    let files = match crate::fs::powerbox_grant("tfs-powerbox") {
        Ok(grant) => grant,
        Err(error) => {
            crate::println!("Powerbox not started (file service: {:?})", error);
            return;
        }
    };
    // GRANT: `CHOSEN` carries the chosen object's capability.
    let link = Grant { name: POWERBOX_COMPOSITOR, object: link, rights: rights::SEND | rights::GRANT, under: None, flags: 0 };
    let mut grants = alloc::vec::Vec::new();
    if grants.try_reserve_exact(5).is_err() {
        crate::println!("Powerbox not started: {:?}", StartError::NoMemory);
        return;
    }
    grants.extend([link, files]);
    grants.extend(crate::settings::read_grant());
    grants.extend(font_grants());
    if let Err(error) = start_module(module, "", &grants) {
        crate::println!("Powerbox not started: {:?}", error);
    }
}

fn launcher_grant(object: Object) -> Grant<'static> {
    Grant {
        name: CAP,
        object,
        rights: rights::SEND,
        under: None,
        flags: 0,
    }
}

fn serve(
    table: &Table,
    receiver: u32,
    admission: &mut Admission,
    workers: Workers<'_>,
    library: &mut Option<Worker>,
    windows: Option<&Windows>,
    stopping: &dyn Fn() -> bool,
) {
    let pending = Pending::new();
    let deadline = Deadline::from_ns(u64::MAX);
    while let Ok(request) = ipc::recv(table, &pending, receiver, 4 + NAME_MAX, deadline, stopping) {
        if stopping() {
            ipc::abort(&pending, request.token);
            break;
        }
        if let Err(error) = launch(table, &pending, admission, workers, library, windows, &request) {
            ipc::reject(&pending, request.token, error);
            sched::yield_now();
        }
    }
    let _ = table.close(receiver);
}

fn launch(
    table: &Table,
    pending: &Pending,
    admission: &mut Admission,
    workers: Workers<'_>,
    library: &mut Option<Worker>,
    windows: Option<&Windows>,
    request: &Received,
) -> Result<(), u64> {
    if request.count != 0 {
        for &handle in &request.handles[..request.count] {
            let _ = table.close(handle);
        }
        return Err(syscall::INVALID_ARGUMENT);
    }
    // A name that is no boot module is refused before it counts as a start.
    let (app, _) = parse(&request.data)?;
    let Some(super::Target::Module(module)) = super::find_any(app) else {
        return Err(syscall::NOT_SUPPORTED);
    };
    let (app, grants) = admission.request(&request.data, arch::monotonic_ns())?;
    if grants & GRANT_PACKAGES != 0 && library.is_none() {
        *library = app_library::start();
    }
    let (object, gui_receiver) = endpoint(table).map_err(|_| syscall::NO_MEMORY)?;
    let gui = Grant {
        name: SESSION_GUI_CAP,
        object,
        rights: rights::SEND | rights::GRANT,
        under: None,
        flags: 0,
    };
    // The desktop learns how the app ended (DOS-202): a `process` handle
    // with READ only (status, bind, id), never kill, never transferable.
    let record = crate::programs::spawn::kernel_record().ok_or(syscall::NO_MEMORY);
    let started = record.and_then(|record| {
        let app = if app == TERMINAL {
            start_terminal(module, arch::keymap().code(), &[gui], windows.map(Windows::shell_grant), Some(&record))
                .map(|app| (app, [0; 2]))
        } else {
            start_app(module, grants, &[gui], Workers { library: library.as_ref(), ..workers }, Some(&record))
        }
        .map_err(start_status)?;
        Ok((app.0, app.1, record))
    });
    let result = match started {
        Ok((app, badges, record)) => {
            // By these the desktop has the user's choices about the app followed while it runs.
            let badges = if badges == [0; 2] { alloc::vec::Vec::new() } else { badges.map(u64::to_le_bytes).concat() };
            #[cfg(feature = "selftest")]
            admission.first.get_or_insert_with(|| Arc::downgrade(&app));
            // Without memory for the handle the app still runs; the
            // desktop then only misses its end status.
            let watch = crate::programs::spawn::kernel_handle(&app, record)
                .and_then(|object| table.insert_root(object, rights::READ, 0).ok());
            match watch {
                Some(watch) => {
                    let result = ipc::reply_with_kernel_grants(table, pending, request.token, badges, &[gui_receiver, watch]);
                    let _ = table.close(watch);
                    result
                }
                None => ipc::reply_with_kernel_grants(table, pending, request.token, badges, &[gui_receiver]),
            }
        }
        Err(error) => Err(error),
    };
    // A successful reply moved the handle. Otherwise this wakes the terminal
    // with PEER_DEAD, even if the caller cancelled after the spawn.
    let _ = table.close(gui_receiver);
    result
}

/// Start the terminal window with a shell on its own pseudo-console: the
/// window gets `console-host` (not transferable), the shell the same
/// capabilities as the screen's shell and `windows` (`user_shell::start_on_pty`). If
/// the window cannot start, dropping the host kills the shell.
pub(super) fn start_terminal(
    module: &'static Module, args: &str, gui: &[Grant], windows: Option<Grant>, record: Option<&ChildRecordRef>,
) -> Result<Arc<Process>, StartError> {
    let (host, _shell) = crate::user_shell::start_on_pty(windows).map_err(|e| match e {
        crate::user_shell::Error::Start(e) => e,
        crate::user_shell::Error::NotInstalled => StartError::Spawn(SpawnError::NotSupported),
        crate::user_shell::Error::NoMemory => StartError::NoMemory,
    })?;
    let host = Grant {
        name: crate::terminal::HOST_CAP,
        object: Object::ConsoleHost(host),
        rights: rights::READ | rights::WRITE,
        under: None,
        flags: 0,
    };
    let mut grants = alloc::vec::Vec::new();
    grants.try_reserve_exact(gui.len() + 2).map_err(|_| StartError::NoMemory)?;
    grants.extend(gui.iter().map(|g| Grant { name: g.name, object: g.object.clone(), rights: g.rights, under: g.under, flags: g.flags }));
    grants.push(host);
    // The window only follows the theme; the shell has its own `settings`.
    grants.extend(crate::settings::read_grant());
    start_recorded(module, args, &grants, record)
}

fn start_recorded(module: &'static Module, args: &str, grants: &[Grant], record: Option<&ChildRecordRef>) -> Result<Arc<Process>, StartError> {
    match record {
        Some(record) => crate::programs::start_watched(module, args, grants, record),
        None => start_module(module, args, grants),
    }
}

/// Start an app with its window capabilities, the system's fonts and the grants its manifest
/// asks for (`GRANT_*`, ADR-0036), from `workers` what runs of it: settings read access, the keyboard
/// layout as its argument, the theme import worker, a log worker of its
/// own, the package service, the service that fetches driver packages, the internet, when the network service runs, sound, when that service
/// runs, what the programs use, and the logs.
/// Nothing else, whatever the manifest says.
/// With the app come its badges for the network and for sound, 0 for what it has not got.
pub(super) fn start_app(
    module: &'static Module, requested: u32, gui: &[Grant], workers: Workers<'_>,
    record: Option<&ChildRecordRef>,
) -> Result<(Arc<Process>, [u64; 2]), StartError> {
    let mut grants = alloc::vec::Vec::new();
    grants.try_reserve_exact(gui.len() + 14).map_err(|_| StartError::NoMemory)?;
    grants.extend(gui.iter().map(|g| Grant { name: g.name, object: g.object.clone(), rights: g.rights, under: g.under, flags: g.flags }));
    grants.extend(font_grants());
    if requested & GRANT_SETTINGS_READ != 0 {
        // Get and watch only (GUI-082): an app cannot change the theme or language.
        grants.extend(crate::settings::read_grant());
    }
    if requested & GRANT_THEME_IMPORT != 0 {
        grants.extend(workers.importer.map(Worker::app_grant));
    }
    grants.extend(packages_grant(requested, workers.library));
    grants.extend(drivers_grant(requested, workers.drivers));
    // It ends with the app: from here on the app has the only sender.
    let logs = if requested & GRANT_LOGS != 0 { log_worker::start() } else { None };
    grants.extend(logs.as_ref().map(Worker::app_grant));
    let setup = if requested & GRANT_SETUP != 0 { start_setup() } else { None };
    grants.extend(setup.as_ref().map(Worker::app_grant));
    let installs = setup.is_some() && crate::fs::install_boot();
    if installs {
        grants.push(SystemInfoCap::devices().map(info_grant).ok_or(StartError::NoMemory)?);
    }
    // The window that installs asks which network to join too.
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    if installs {
        grants.extend(crate::virtual_guest::host::wifi_grant());
    }
    let network = if requested & GRANT_NETWORK != 0 { crate::net::app_grant(requested & NETWORK_OFF != 0) } else { None };
    grants.extend(network.as_ref().map(crate::net::AppSender::grant));
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    let sound = if requested & GRANT_SOUND != 0 { crate::virtual_guest::host::app_sound() } else { None };
    #[cfg(not(all(target_arch = "x86_64", feature = "hypervisor")))]
    let sound: Option<crate::net::AppSender> = None;
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    grants.extend(sound.as_ref().map(crate::net::AppSender::grant));
    if requested & GRANT_USAGE != 0 {
        grants.push(usage_grant().ok_or(StartError::NoMemory)?);
    }
    if requested & GRANT_LOG_READ != 0 {
        grants.push(logs_grant().ok_or(StartError::NoMemory)?);
    }
    let args = if requested & GRANT_KEYMAP != 0 { arch::keymap().code() } else { "" };
    let badges = [&network, &sound].map(|own| own.as_ref().map_or(0, |own| own.badge));
    start_recorded(module, args, &grants, record).map(|app| (app, badges))
}

/// The endpoint where the desktop asks the disk manager's engine for its plan, and allows it. The desktop is there first, and
/// the engine comes and goes; without one nobody answers.
static PLAN: Mutex<Option<(Object, Table, u32)>> = Mutex::new(None);
const PLAN_CAP: &str = "disk-plan";

fn plan_grant(name: &'static str, rights: u32) -> Option<Grant<'static>> {
    let mut plan = PLAN.lock();
    if plan.is_none() {
        // It is never without a sender, or the engine would see that the desktop has gone.
        let object = Object::Endpoint(Endpoint::create()?);
        let table = Table::with_owner(0).ok()?;
        let send = table.insert_root(object.clone(), rights::SEND, 0).ok()?;
        *plan = Some((object, table, send));
    }
    let object = plan.as_ref()?.0.clone();
    Some(Grant { name, object, rights, under: None, flags: 0 })
}

/// The installer, for the window that asks it. It ends with the window, but not before what it writes is done. In a normal
/// boot, the engine of the disk manager. The window hears that nobody answers when there is none, as while another one runs.
fn start_setup() -> Option<Worker> {
    let late = Worker::start_late("setup", rights::SEND, |requests| {
        if crate::fs::install_boot() {
            return crate::fs::install_for_window(requests);
        }
        let asked = plan_grant(PLAN_CAP, rights::RECEIVE).ok_or(crate::fs::Error::NoMemory)?;
        crate::fs::manage_disks(requests, asked)
    });
    late.inspect_err(|error| crate::println!("setup: not started: {error:?}")).ok()
}

/// The way to the package service, for an app that asked for it and no other.
pub(super) fn packages_grant(requested: u32, library: Option<&Worker>) -> Option<Grant<'_>> {
    library.filter(|_| requested & GRANT_PACKAGES != 0).map(Worker::app_grant)
}

/// The same for the service that fetches driver packages.
pub(super) fn drivers_grant(requested: u32, drivers: Option<&Worker>) -> Option<Grant<'_>> {
    drivers.filter(|_| requested & GRANT_DRIVERS != 0).map(Worker::app_grant)
}

/// A `system-info` that answers only what [`SystemInfoCap::usage`] allows. The app cannot pass it on.
fn usage_grant() -> Option<Grant<'static>> {
    SystemInfoCap::usage().map(info_grant)
}

/// The same for the logs ([`SystemInfoCap::logs`]).
fn logs_grant() -> Option<Grant<'static>> {
    SystemInfoCap::logs().map(info_grant)
}

/// The same for what the desktop's bar shows ([`SystemInfoCap::totals`]).
fn totals_grant() -> Option<Grant<'static>> {
    SystemInfoCap::totals().map(info_grant)
}

fn info_grant(info: TryArc<SystemInfoCap>) -> Grant<'static> {
    Grant { name: crate::sysinfo::CAP, object: Object::SystemInfo(info), rights: rights::READ, under: None, flags: 0 }
}

pub(crate) fn start_status(error: StartError) -> u64 {
    use crate::{
        elf::ElfError,
        mm::{MapError, stack::StackError},
    };

    match error {
        StartError::NoMemory
        | StartError::Spawn(SpawnError::NoMemory | SpawnError::Map(MapError::OutOfMemory))
        | StartError::Spawn(SpawnError::Thread(
            sched::SpawnError::NoMemory | sched::SpawnError::Stack(StackError::OutOfMemory),
        )) => syscall::NO_MEMORY,
        StartError::Spawn(SpawnError::Thread(
            sched::SpawnError::TooManyThreads | sched::SpawnError::Stack(StackError::Full),
        )) => syscall::WOULD_BLOCK,
        StartError::Elf(ElfError::WriteExecute)
        | StartError::Spawn(SpawnError::Map(MapError::WriteAndExecute)) => syscall::WX_VIOLATION,
        StartError::Elf(
            ElfError::Dynamic | ElfError::Tls | ElfError::WrongKind | ElfError::NotExecutable,
        )
        | StartError::Spawn(SpawnError::NotSupported) => syscall::NOT_SUPPORTED,
        StartError::TooLong
        | StartError::Elf(
            ElfError::Truncated
            | ElfError::BadMagic
            | ElfError::BadHeader
            | ElfError::BadSegment
            | ElfError::Segments
            | ElfError::Reserved,
        )
        | StartError::Spawn(
            SpawnError::BadSegment
            | SpawnError::BadRange
            | SpawnError::Overlap
            | SpawnError::TooLarge
            | SpawnError::BadEntry
            | SpawnError::Map(
                MapError::AlreadyMapped
                | MapError::HugePageInTheWay
                | MapError::Conflict
                | MapError::InvalidRange
                | MapError::InvalidFlags
                | MapError::KernelSlotMissing,
            )
            | SpawnError::Thread(sched::SpawnError::Stack(StackError::BadSize)),
        )
        | StartError::Display(
            crate::display::ClaimError::NoDisplay | crate::display::ClaimError::Busy,
        ) => syscall::INVALID_ARGUMENT,
        StartError::Pci(
            crate::arch::pci::ClaimError::NotFound
            | crate::arch::pci::ClaimError::Busy
            | crate::arch::pci::ClaimError::Unusable
            | crate::arch::pci::ClaimError::ProbeMapping
            | crate::arch::pci::ClaimError::Handoff
            | crate::arch::pci::ClaimError::NoMemory,
        ) => syscall::INVALID_ARGUMENT,
    }
}

#[cfg(feature = "selftest")]
fn test_restart_budget() -> bool {
    // Use real display reservations and teardown with a synthetic elapsed
    // time at the budget boundary. Never hold the display for a minute in CI.
    let exercise = |stable| -> Option<bool> {
        let mut budget = RestartBudget::default();
        display::claim_session().ok()?;
        display::bind(4242);
        display::process_gone(4242, true);
        let (claim, _) = display::take_restart_at(4242)?;
        let first = budget.replacement(claim, 0).is_some();
        display::bind(4243);
        display::process_gone(4243, true);
        let (claim, _) = display::take_restart_at(4243)?;
        let second = budget.replacement(claim, stable).is_some();
        if second {
            display::bind(4244);
            display::process_gone(4244, true);
            let (claim, _) = display::take_restart_at(4244)?;
            if budget.replacement(claim, 0).is_some() {
                display::abandon();
                return Some(false);
            }
        }
        Some(
            first
                && second == (stable >= STABLE_UPTIME_NS)
                && display::holder() == 0
                && !crate::console::paused(),
        )
    };
    exercise(STABLE_UPTIME_NS - 1) == Some(true) && exercise(STABLE_UPTIME_NS + 1) == Some(true)
}

#[cfg(feature = "selftest")]
fn request_bytes(name: &str, grants: u32) -> alloc::vec::Vec<u8> {
    let mut data = grants.to_le_bytes().to_vec();
    data.extend_from_slice(name.as_bytes());
    data
}

#[cfg(feature = "selftest")]
/// DOS-202: the `crash` demo ends as its argument says, and a watched
/// start records how: a panic as exit code 101 with its message on the
/// console, a fault as a faulted status (and a console line in the log).
#[cfg(feature = "selftest")]
fn test_crash_reports() -> bool {
    use crate::process::ExitStatus;
    let Some(super::Target::Module(module)) = super::find_any("crash") else {
        crate::test::line(format_args!("session_launcher no crash module"));
        return false;
    };
    let run = |args: &str| {
        let record = crate::programs::spawn::kernel_record()?;
        let mut app = None;
        let out = syscall::capture_debug_write(|| {
            app = crate::programs::start_watched(module, args, &[], &record).ok();
            if let Some(app) = &app {
                app.wait(10_000);
            }
        });
        let app = app?;
        let status = app.status();
        let handle = crate::programs::spawn::kernel_handle(&app, record)?;
        drop(app);
        let crate::cap::Object::Process(handle) = handle else { return None };
        // The record outlives the process: the status stays readable.
        let recorded = (0..100).find_map(|_| match handle.status() {
            0 => {
                sched::sleep_ms(10);
                None
            }
            code => Some(code),
        });
        Some((status, recorded, alloc::string::String::from_utf8_lossy(&out).into_owned()))
    };
    crate::usertest::expect_user_panic();
    let panic = run("panic");
    crate::usertest::expect_loud_user_fault();
    let fault = run("fault");
    let normal = run("");
    let ok = matches!(&panic, Some((Some(ExitStatus::Exited(101)), Some(code), out))
            if *code == ExitStatus::Exited(101).code()
                && out.starts_with("panicked at ")
                && out.contains("crash.rs:")
                && out.ends_with("deliberate panic for the crash test\n"))
        && matches!(&fault, Some((Some(ExitStatus::Faulted(14)), Some(code), _))
            if *code == ExitStatus::Faulted(14).code())
        && matches!(&normal, Some((Some(ExitStatus::Exited(0)), Some(code), out))
            if *code == ExitStatus::Exited(0).code() && out.is_empty());
    // The log names the program and says why (ADR-0046, DOS-248).
    let (mut panicked, mut faulted) = (false, false);
    crate::event::for_each(&mut |ev| {
        use crate::event::{EventId, Key, Value};
        let has = |key: Key, text: &str| {
            ev.fields().any(|(k, v)| k == key && matches!(v, Value::Text(t) if t.as_str() == text))
        };
        if has(Key::Program, "crash") {
            panicked |= ev.id == EventId::ProgramPanicked
                && has(Key::File, "crash.rs")
                && ev.fields().any(|(k, v)| k == Key::Line && matches!(v, Value::U64(1..)));
            faulted |= ev.id == EventId::UserFault && has(Key::Reason, "null");
        }
    });
    let ok = ok && panicked && faulted;
    if !ok {
        crate::test::line(format_args!("session_launcher crash events panicked={panicked} faulted={faulted}"));
        crate::test::line(format_args!("session_launcher crash reports panic={panic:?} fault={fault:?} normal={normal:?}"));
    }
    ok
}

#[cfg(feature = "selftest")]
pub(crate) fn test() -> bool {
    use crate::cap::{Kind, flags};
    use alloc::vec;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    let run = || -> Option<bool> {
        // Check the cooldown independently of a living process.
        let terminal = request_bytes(TERMINAL, 0);
        let mut limiter = Admission::default();
        let rate_limit = limiter.request(&terminal, 0) == Ok((TERMINAL, 0))
            && limiter.request(&terminal, INTERVAL_NS - 1) == Err(syscall::WOULD_BLOCK)
            && limiter.request(&terminal, INTERVAL_NS) == Ok((TERMINAL, 0));
        // Requests: grant bits from the closed set, a plain module name.
        let all = GRANTS;
        let parsed = parse(&request_bytes("some-app", all)) == Ok(("some-app", all))
            && parse(&request_bytes("app-2", 0)) == Ok(("app-2", 0))
            && [
                request_bytes("some-app", 1 << 31),
                request_bytes("some-app", NETWORK_OFF),
                request_bytes("some-app", GRANT_FILES_RW),
                request_bytes(TERMINAL, GRANT_SETTINGS_READ),
                request_bytes("Some-App", 0),
                request_bytes("../some-app", 0),
                request_bytes("a-name-longer-than-24-bytes", 0),
                request_bytes("", 0),
                vec![0; 3],
            ]
            .iter()
            .all(|data| parse(data) == Err(syscall::INVALID_ARGUMENT));
        // What the programs use, the logs, and the totals of the desktop's bar, and nothing more: read only, not to be passed on.
        let limited = |grant: Grant<'_>| {
            let holder = Table::with_owner(0).ok()?;
            let held = holder.insert_root(grant.object.clone(), grant.rights, grant.flags).ok()?;
            Some(
                grant.rights == rights::READ
                    && grant.flags == 0
                    && crate::sysinfo::authorized(&holder, held).is_err()
                    && holder.detach(&[held]).is_err(),
            )
        };
        let (usage, totals, logs) = (limited(usage_grant()?)?, limited(totals_grant()?)?, limited(logs_grant()?)?);
        let devices = limited(info_grant(SystemInfoCap::devices()?))?;
        if !(usage && totals && logs && devices) {
            crate::test::line(format_args!("session_launcher system info usage={usage} totals={totals} logs={logs} devices={devices}"));
        }
        // The window's shell gets the file service, as the screen's does.
        crate::fs::start().ok()?;
        let table = Table::with_owner(0).ok()?;
        let (object, receiver) = endpoint(&table).ok()?;
        let caller = Arc::new(Table::with_owner(0).ok()?);
        let grant = launcher_grant(object);
        let launcher = caller
            .insert_root(grant.object.clone(), grant.rights, 0)
            .ok()?;
        let info = caller.info(launcher).ok()?;
        let restricted = info.rights == rights::SEND
            && info.flags & flags::TRANSFERABLE == 0
            && caller.detach(&[launcher]).is_err();

        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        let passed = Arc::new(AtomicU32::new(0));
        let result = passed.clone();
        let process_handle = Arc::new(AtomicU32::new(0));
        let watched = process_handle.clone();
        let client = caller.clone();
        sched::spawn("test-launcher", move || {
            let call = |name: &str| {
                ipc::call(
                    &client,
                    launcher,
                    request_bytes(name, 0),
                    &[],
                    0,
                    Deadline::from_ns(arch::monotonic_ns().saturating_add(5_000_000_000)),
                    &|| false,
                )
            };
            // A name that is no boot module starts nothing.
            let unknown = matches!(call("no-such-app"), Err(syscall::NOT_SUPPORTED));
            let malformed = matches!(
                ipc::call(
                    &client,
                    launcher,
                    vec![0; 4],
                    &[],
                    0,
                    Deadline::from_ns(arch::monotonic_ns().saturating_add(5_000_000_000)),
                    &|| false
                ),
                Err(syscall::INVALID_ARGUMENT)
            );
            // The reply: the GUI endpoint, then the app's `process` handle
            // (ABI 0.41, DOS-202).
            let success = call(TERMINAL)
                .ok()
                .filter(|reply| reply.data.is_empty() && reply.count == 2);
            // One start per cooldown interval, and no number of apps where it stops (ADR-0074).
            const MORE: usize = 6;
            let mut others = vec![];
            for _ in 0..MORE {
                sched::sleep_ms(300);
                if let Ok(reply) = call(TERMINAL)
                    && reply.count == 2
                {
                    others.push(reply.handles[0]);
                    let _ = client.close(reply.handles[1]);
                }
            }
            let unbounded = others.len() == MORE;
            // Closing a window's connection ends that terminal.
            for gui in others {
                let _ = client.close(gui);
            }
            let gui = success.as_ref().map_or(0, |reply| reply.handles[0]);
            let process = success.as_ref().map_or(0, |reply| reply.handles[1]);
            if unknown && malformed && unbounded {
                result.store(gui, Ordering::Release);
                watched.store(process, Ordering::Release);
            }
            stop.store(true, Ordering::Release);
            // Wake the real service if it is blocked in receive. Keep SEND
            // live so the test can call this same endpoint after teardown.
            let _ = call(TERMINAL);
        })
        .ok()?;

        let mut admission = Admission::default();
        serve(&table, receiver, &mut admission, Workers::default(), &mut None, None, &|| {
            stopping.load(Ordering::Acquire)
        });
        let dead = matches!(
            ipc::call(
                &caller,
                launcher,
                terminal.clone(),
                &[],
                0,
                Deadline::from_ns(0),
                &|| false
            ),
            Err(syscall::PEER_DEAD)
        );
        let gui = passed.load(Ordering::Acquire);
        let gui_info = caller.info(gui).ok()?;
        let gui_object = caller.object(gui, rights::RECEIVE).ok()?.id();
        let app = admission.first.as_ref()?.upgrade()?;
        let listed = app.caps().list().ok()?;
        // The real terminal is blocked on its first GUI call. It may have
        // allocated pixel memory and its own wake-up for the shell's output.
        // Beyond those it holds only the new GUI connection, its shell's
        // `console-host` and its settings, never the file service.
        let settings = crate::settings::read_grant().map(|g| g.object.id());
        let has = |kind: Kind, object: Option<u64>| {
            listed
                .iter()
                .filter_map(|entry| entry.cap)
                .any(|cap| cap.kind == kind && object.is_none_or(|o| cap.object == o))
        };
        let isolated = app.name() == TERMINAL
            && gui_info.rights == rights::RECEIVE
            && gui_info.flags == 0
            && listed.iter().filter_map(|entry| entry.cap).all(|cap| {
                (cap.kind == Kind::Endpoint
                    && cap.object == gui_object
                    && cap.rights == rights::SEND | rights::GRANT)
                    || (cap.kind == Kind::ConsoleHost
                        && cap.rights == rights::READ | rights::WRITE
                        && cap.flags & flags::TRANSFERABLE == 0)
                    || (cap.kind == Kind::Endpoint
                        && Some(cap.object) == settings
                        && cap.rights == rights::SEND)
                    || (cap.kind == Kind::Memory && cap.origin == app.id)
                    || (cap.kind == Kind::Notification && cap.origin == app.id)
            })
            && has(Kind::Endpoint, Some(gui_object))
            && has(Kind::ConsoleHost, None);
        // The desktop's `process` handle: READ only, not transferable, the
        // terminal's id; it reads the status once the terminal has ended.
        let process = process_handle.load(Ordering::Acquire);
        let process_info = caller.info(process).ok()?;
        let Ok(crate::cap::Object::Process(handle)) = caller.object(process, rights::READ) else {
            return None;
        };
        let watch = process_info.kind == Kind::Process
            && process_info.rights == rights::READ
            && process_info.flags & flags::TRANSFERABLE == 0
            && caller.object(process, rights::WRITE).is_err()
            && handle.id == app.id
            && handle.status() == 0;
        caller.close(gui).ok()?;
        let reaped = app.wait(5_000).is_some();
        // `ended` follows the last thread's teardown: wait for it briefly.
        let ended = (0..100).any(|_| {
            let done = handle.status() != 0;
            if !done {
                sched::sleep_ms(10);
            }
            done
        });
        drop(handle);
        caller.close(process).ok()?;
        if !(watch && ended) {
            crate::test::line(format_args!("session_launcher process handle watch={watch} ended={ended}"));
        }
        let crashes = test_crash_reports();
        Some(rate_limit && parsed && usage && totals && devices && restricted && dead && isolated && reaped && watch && ended && crashes)
    };
    let errors = start_status(StartError::NoMemory) == syscall::NO_MEMORY
        && start_status(StartError::Elf(crate::elf::ElfError::BadMagic))
            == syscall::INVALID_ARGUMENT
        && start_status(StartError::Elf(crate::elf::ElfError::Dynamic)) == syscall::NOT_SUPPORTED
        && start_status(StartError::Elf(crate::elf::ElfError::WriteExecute))
            == syscall::WX_VIOLATION
        && start_status(StartError::Spawn(SpawnError::Thread(
            sched::SpawnError::TooManyThreads,
        ))) == syscall::WOULD_BLOCK;
    errors && test_restart_budget() && run() == Some(true) && theme_import::test() && log_worker::test()
        && installed_apps::test() && app_library::test() && test_drivers()
}

#[cfg(feature = "selftest")]
fn test_drivers() -> bool {
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    return driver_service::test();
    #[cfg(not(all(target_arch = "x86_64", feature = "hypervisor")))]
    true
}
