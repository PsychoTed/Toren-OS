// SPDX-License-Identifier: MIT OR Apache-2.0

//! Temporary launcher service for an empty managed session. Its private IPC
//! endpoint carries only an index into a kernel-owned app list.

use super::{Grant, Module, SESSION_GUI_CAP, StartError, launch_display, start_module};
use crate::cap::{Endpoint, Object, Table, rights};
use crate::ipc::{self, Deadline, Pending, Received};
use crate::process::{Process, SpawnError};
use crate::{arch, display, fs, sched, syscall};
use alloc::sync::{Arc, Weak};

const CAP: &str = "session-launcher";
const APPS: [&str; 1] = [fs::CLIENT];
/// The terminal window module (ABI 0.33); replaces app 0 when present.
const TERMINAL: &str = "terminal";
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
    active: Option<Weak<Process>>,
    next: u64,
}

impl Admission {
    fn request(&mut self, data: &[u8], now: u64) -> Result<&'static str, u64> {
        let bytes = data.try_into().map_err(|_| syscall::INVALID_ARGUMENT)?;
        let index = u32::from_le_bytes(bytes) as usize;
        let app = *APPS.get(index).ok_or(syscall::INVALID_ARGUMENT)?;
        if now < self.next
            || self
                .active
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|p| p.threads() != 0)
        {
            return Err(syscall::WOULD_BLOCK);
        }
        self.active = None;
        self.next = now.saturating_add(INTERVAL_NS);
        Ok(app)
    }
}

fn endpoint(table: &Table) -> Result<(Object, u32), StartError> {
    let object = Object::Endpoint(Endpoint::create().ok_or(StartError::NoMemory)?);
    let receiver = table
        .insert_root(object.clone(), rights::RECEIVE, 0)
        .map_err(|_| StartError::NoMemory)?;
    Ok((object, receiver))
}

pub(super) fn start(module: &'static Module) -> Result<Arc<Process>, StartError> {
    let table = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
    let (object, receiver) = endpoint(&table)?;
    let claim = display::claim_session().map_err(StartError::Display)?;
    let compositor = launch_compositor(module, claim, object)?;
    let started = arch::monotonic_ns();
    let original = compositor.clone();
    if let Err(error) = sched::spawn("session-launcher", move || {
        let mut admission = Admission::default();
        let mut budget = RestartBudget::default();
        let (mut current, mut receiver, mut started) = (original, receiver, started);
        loop {
            serve(&table, receiver, &mut admission, &|| {
                current.status().is_some()
            });
            current.wait_for_exit();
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
            match launch_compositor(module, claim, object) {
                Ok(replacement) => {
                    started = arch::monotonic_ns();
                    current = replacement;
                    receiver = next_receiver;
                }
                Err(error) => {
                    crate::println!("Session restart failed: {:?}", error);
                    break;
                }
            }
        }
    }) {
        display::cancel_restart(compositor.id);
        return Err(StartError::Spawn(SpawnError::Thread(error)));
    }
    Ok(compositor)
}

fn launch_compositor(
    module: &'static Module,
    claim: display::Claimed,
    object: Object,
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
    match (crate::settings::client_grant(), crate::settings::desktop_grant()) {
        (Some(settings), Some(desktop)) => launch_display(module, "--managed", claim, &[launcher_grant(object), power, settings, desktop]),
        (Some(settings), None) => launch_display(module, "--managed", claim, &[launcher_grant(object), power, settings]),
        (None, _) => launch_display(module, "--managed", claim, &[launcher_grant(object), power]),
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

fn serve(table: &Table, receiver: u32, admission: &mut Admission, stopping: &dyn Fn() -> bool) {
    let pending = Pending::new();
    let deadline = Deadline::from_ns(u64::MAX);
    while let Ok(request) = ipc::recv(table, &pending, receiver, 4, deadline, stopping) {
        if stopping() {
            ipc::abort(&pending, request.token);
            break;
        }
        if let Err(error) = launch(table, &pending, admission, &request) {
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
    request: &Received,
) -> Result<(), u64> {
    if request.count != 0 {
        for &handle in &request.handles[..request.count] {
            let _ = table.close(handle);
        }
        return Err(syscall::INVALID_ARGUMENT);
    }
    let app = admission.request(&request.data, arch::monotonic_ns())?;
    // The terminal window, when the ISO has it, runs the same shell as the
    // screen (ABI 0.33); else the file client's own window.
    let (app, module) = match (app == fs::CLIENT).then(terminal_module).flatten() {
        Some(m) => (TERMINAL, m),
        None => match super::find_any(app) {
            Some(super::Target::Module(m)) => (app, m),
            None => return Err(syscall::NOT_SUPPORTED),
        },
    };
    let (object, gui_receiver) = endpoint(table).map_err(|_| syscall::NO_MEMORY)?;
    let gui = Grant {
        name: SESSION_GUI_CAP,
        object,
        rights: rights::SEND | rights::GRANT,
        under: None,
        flags: 0,
    };
    let args = arch::keymap().code();
    let started = if app == TERMINAL {
        start_terminal(module, args, &[gui])
    } else {
        match (fs::client_grant(), crate::settings::client_grant()) {
        (Ok(tfs), Some(settings)) => start_module(module, args, &[gui, tfs, settings]),
        (Ok(tfs), None) => start_module(module, args, &[gui, tfs]),
        (Err(_), Some(settings)) => start_module(module, args, &[gui, settings]),
        (Err(_), None) => start_module(module, args, &[gui]),
        }
    };
    let result = match started {
        Ok(app) => {
            admission.active = Some(Arc::downgrade(&app));
            ipc::reply_with_kernel_grant(table, pending, request.token, gui_receiver)
        }
        Err(error) => Err(start_status(error)),
    };
    // A successful reply moved the handle. Otherwise this wakes the terminal
    // with PEER_DEAD, even if the caller cancelled after the spawn.
    let _ = table.close(gui_receiver);
    result
}

/// Start the terminal window with a shell on its own pseudo-console: the
/// window gets `console-host` (not transferable), the shell the same
/// capabilities as the screen's shell (`user_shell::start_on_pty`). If
/// the window cannot start, dropping the host kills the shell.
pub(super) fn start_terminal(module: &'static Module, args: &str, gui: &[Grant]) -> Result<Arc<Process>, StartError> {
    let (host, _shell) = crate::user_shell::start_on_pty().map_err(|e| match e {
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
    grants.extend(crate::settings::client_grant());
    start_module(module, args, &grants)
}

/// The terminal window module, when the ISO has it.
pub(super) fn terminal_module() -> Option<&'static Module> {
    match super::find_any(TERMINAL) {
        Some(super::Target::Module(m)) => Some(m),
        None => None,
    }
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
        #[cfg(target_arch = "x86_64")]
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
pub(crate) fn test() -> bool {
    use crate::cap::{Kind, flags};
    use alloc::vec;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    let run = || -> Option<bool> {
        // Check the cooldown independently of a living process.
        let mut limiter = Admission::default();
        let rate_limit = limiter.request(&[0; 4], 0) == Ok(fs::CLIENT)
            && limiter.request(&[0; 4], INTERVAL_NS - 1) == Err(syscall::WOULD_BLOCK)
            && limiter.request(&[0; 4], INTERVAL_NS) == Ok(fs::CLIENT);
        fs::start().ok()?;
        let tfs = fs::client_grant().ok()?.object.id();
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
        let client = caller.clone();
        sched::spawn("test-launcher", move || {
            let call = |index: u32| {
                ipc::call(
                    &client,
                    launcher,
                    index.to_le_bytes().to_vec(),
                    &[],
                    0,
                    Deadline::from_ns(arch::monotonic_ns().saturating_add(5_000_000_000)),
                    &|| false,
                )
            };
            let unknown = matches!(call(1), Err(syscall::INVALID_ARGUMENT));
            let malformed = matches!(
                ipc::call(
                    &client,
                    launcher,
                    vec![0; 5],
                    &[],
                    0,
                    Deadline::from_ns(arch::monotonic_ns().saturating_add(5_000_000_000)),
                    &|| false
                ),
                Err(syscall::INVALID_ARGUMENT)
            );
            let success = call(0)
                .ok()
                .filter(|reply| reply.data.is_empty() && reply.count == 1);
            // Let the cooldown expire so the live-process cap is tested too.
            sched::sleep_ms(300);
            let bounded = (0..32).all(|_| matches!(call(0), Err(syscall::WOULD_BLOCK)));
            let gui = success.map_or(0, |reply| reply.handles[0]);
            if unknown && malformed && bounded {
                result.store(gui, Ordering::Release);
            }
            stop.store(true, Ordering::Release);
            // Wake the real service if it is blocked in receive. Keep SEND
            // live so the test can call this same endpoint after teardown.
            let _ = call(0);
        })
        .ok()?;

        let mut admission = Admission::default();
        serve(&table, receiver, &mut admission, &|| {
            stopping.load(Ordering::Acquire)
        });
        let dead = matches!(
            ipc::call(
                &caller,
                launcher,
                vec![0; 4],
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
        let app = admission.active?.upgrade()?;
        let listed = app.caps().list().ok()?;
        // The real terminal is blocked on its first GUI call. It may have
        // allocated pixel memory. Its only endpoints must be the new GUI
        // connection and the normal file-service grant.
        // With the terminal module, the window holds its shell's
        // `console-host` instead of the file service (and its settings).
        let window = terminal_module().is_some();
        let settings = crate::settings::client_grant().map(|g| g.object.id());
        let has = |kind: Kind, object: Option<u64>| {
            listed
                .iter()
                .filter_map(|entry| entry.cap)
                .any(|cap| cap.kind == kind && object.is_none_or(|o| cap.object == o))
        };
        let isolated = app.name() == if window { TERMINAL } else { fs::CLIENT }
            && gui_info.rights == rights::RECEIVE
            && gui_info.flags == 0
            && listed.iter().filter_map(|entry| entry.cap).all(|cap| {
                (cap.kind == Kind::Endpoint
                    && cap.object == gui_object
                    && cap.rights == rights::SEND | rights::GRANT)
                    || (!window
                        && cap.kind == Kind::Endpoint
                        && cap.object == tfs
                        && cap.rights == rights::SEND)
                    || (window
                        && cap.kind == Kind::ConsoleHost
                        && cap.rights == rights::READ | rights::WRITE
                        && cap.flags & flags::TRANSFERABLE == 0)
                    || (window
                        && cap.kind == Kind::Endpoint
                        && Some(cap.object) == settings
                        && cap.rights == rights::SEND)
                    || (cap.kind == Kind::Memory && cap.origin == app.id)
                    // Its own wake-up for the shell's output.
                    || (window && cap.kind == Kind::Notification && cap.origin == app.id)
            })
            && has(Kind::Endpoint, Some(gui_object))
            && if window { has(Kind::ConsoleHost, None) } else { has(Kind::Endpoint, Some(tfs)) };
        caller.close(gui).ok()?;
        let reaped = app.wait(5_000).is_some();
        Some(rate_limit && restricted && dead && isolated && reaped)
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
    errors && test_restart_budget() && run() == Some(true)
}
