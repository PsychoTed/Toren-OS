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
const INTERVAL_NS: u64 = 250_000_000;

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
    let original = compositor.clone();
    if let Err(error) = sched::spawn("session-launcher", move || {
        let mut admission = Admission::default();
        serve(&table, receiver, &mut admission, &|| {
            original.status().is_some()
        });
        original.wait_for_exit();
        let claim = display::take_restart(original.id);
        drop(original);
        if let Some(claim) = claim {
            let Ok((object, receiver)) = endpoint(&table) else {
                display::abandon();
                return;
            };
            if let Ok(replacement) = launch_compositor(module, claim, object) {
                serve(&table, receiver, &mut admission, &|| {
                    replacement.status().is_some()
                });
                replacement.wait_for_exit();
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
    launch_display(module, "--managed", claim, &[launcher_grant(object)])
}

fn launcher_grant(object: Object) -> Grant<'static> {
    Grant {
        name: CAP,
        object,
        rights: rights::SEND,
        under: None,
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
    let Some(super::Target::Module(module)) = super::find_any(app) else {
        return Err(syscall::NOT_SUPPORTED);
    };
    let (object, gui_receiver) = endpoint(table).map_err(|_| syscall::NO_MEMORY)?;
    let gui = Grant {
        name: SESSION_GUI_CAP,
        object,
        rights: rights::SEND | rights::GRANT,
        under: None,
    };
    let args = arch::keymap().code();
    let started = if let Ok(tfs) = fs::client_grant() {
        start_module(module, args, &[gui, tfs])
    } else {
        start_module(module, args, &[gui])
    };
    let result = match started {
        Ok(app) => {
            admission.active = Some(Arc::downgrade(&app));
            ipc::reply_with_kernel_grant(table, pending, request.token, gui_receiver)
        }
        Err(_) => Err(syscall::NO_MEMORY),
    };
    // A successful reply moved the handle. Otherwise this wakes the terminal
    // with PEER_DEAD, even if the caller cancelled after the spawn.
    let _ = table.close(gui_receiver);
    result
}

#[cfg(feature = "selftest")]
pub(crate) fn test() -> bool {
    use crate::cap::{Kind, flags};
    use alloc::vec;
    use core::sync::atomic::{AtomicU32, Ordering};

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

        // A separate endpoint lets the same request prove failure when the
        // supervisor no longer holds RECEIVE.
        let (closed, closed_receiver) = endpoint(&table).ok()?;
        let closed_sender = caller.insert_root(closed, rights::SEND, 0).ok()?;
        table.close(closed_receiver).ok()?;
        let dead = matches!(
            ipc::call(
                &caller,
                closed_sender,
                vec![0; 4],
                &[],
                0,
                Deadline::from_ns(0),
                &|| false
            ),
            Err(syscall::PEER_DEAD)
        );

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
            let _ = client.close(launcher);
        })
        .ok()?;

        let mut admission = Admission::default();
        serve(&table, receiver, &mut admission, &|| false);
        let gui = passed.load(Ordering::Acquire);
        let gui_info = caller.info(gui).ok()?;
        let gui_object = caller.object(gui, rights::RECEIVE).ok()?.id();
        let app = admission.active?.upgrade()?;
        let listed = app.caps().list().ok()?;
        // The real terminal is blocked on its first GUI call. It may have
        // allocated pixel memory. Its only endpoints must be the new GUI
        // connection and the normal file-service grant.
        let isolated = app.name() == fs::CLIENT
            && gui_info.rights == rights::RECEIVE
            && gui_info.flags == 0
            && listed.iter().filter_map(|entry| entry.cap).all(|cap| {
                (cap.kind == Kind::Endpoint
                    && cap.object == gui_object
                    && cap.rights == rights::SEND | rights::GRANT)
                    || (cap.kind == Kind::Endpoint
                        && cap.object == tfs
                        && cap.rights == rights::SEND)
                    || (cap.kind == Kind::Memory && cap.origin == app.id)
            })
            && listed
                .iter()
                .filter_map(|entry| entry.cap)
                .any(|cap| cap.kind == Kind::Endpoint && cap.object == gui_object)
            && listed
                .iter()
                .filter_map(|entry| entry.cap)
                .any(|cap| cap.kind == Kind::Endpoint && cap.object == tfs);
        caller.close(gui).ok()?;
        let reaped = app.wait(5_000).is_some();
        Some(rate_limit && restricted && dead && isolated && reaped)
    };
    run() == Some(true)
}
