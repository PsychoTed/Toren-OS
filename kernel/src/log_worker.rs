// SPDX-License-Identifier: MIT OR Apache-2.0

//! The log worker (ADR-0046 section 5): turns the hardware log on or off, remembers the choice and
//! saves the logs on a USB stick for the Settings app, which can do none of it itself. It is the
//! boot module `shell` without a console, so a file it saves is made by the code of `log save`.
//! It gets exactly four capabilities ([`launch`]).
//!
//! Each app that has the grant `logs` gets a worker of its own, which ends with it. A desktop also
//! starts one that nobody can ask, to turn the log off if that is the saved choice.

use super::session_worker::Worker;
use super::{Grant, StartError, Target, find_any, start_module};
use crate::cap::{Object, rights};
use crate::launcher::{LauncherCap, OP_SAVE_LOG};
use crate::process::Process;
use crate::sysinfo::SystemInfoCap;
use alloc::sync::Arc;

/// The endpoint's name for the worker (RECEIVE) and the app (SEND).
const CAP: &str = "logs";

/// Start a worker. `None` without the settings service, or when it cannot start: then the app's
/// page says so.
pub(super) fn start() -> Option<Worker> {
    with_settings(crate::settings::client_grant()?)
}

/// Let a worker apply the saved choice, unless something has done that since the boot.
pub(super) fn apply_saved_choice() {
    if crate::syslog::choice_waits() {
        // It does that before it finds out that nobody can ask it anything.
        drop(start());
    }
}

fn with_settings(settings: Grant<'static>) -> Option<Worker> {
    match Worker::start(CAP, rights::SEND, move |receive| launch(receive, &settings)) {
        Ok(worker) => worker,
        Err(error) => {
            crate::println!("Log worker not started: {:?}", error);
            None
        }
    }
}

fn launch(receive: Grant<'static>, settings: &Grant<'static>) -> Result<Option<Arc<Process>>, StartError> {
    let Some(Target::Module(module)) = find_any(crate::user_shell::MODULE) else { return Ok(None) };
    let info = SystemInfoCap::create().ok_or(StartError::NoMemory)?;
    let launcher = LauncherCap::only(OP_SAVE_LOG).ok_or(StartError::NoMemory)?;
    let grants = [
        receive,
        settings.clone(),
        Grant { name: crate::sysinfo::CAP, object: Object::SystemInfo(info), rights: rights::READ, under: None, flags: 0 },
        Grant { name: crate::launcher::CAP, object: Object::Launcher(launcher), rights: rights::SEND, under: None, flags: 0 },
    ];
    start_module(module, &crate::user_shell::common_args(true), &grants).map(Some)
}

/// Part of `test=session_launcher`: the worker holds exactly its four capabilities, of which
/// `launcher` does nothing but save a log, answers through an app's grant, and ends with the app.
#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use crate::cap::{Endpoint, Kind, Table};
    use crate::ipc::{self, Deadline};
    use crate::process::ExitStatus;

    let check = |name: &str, ok: bool| {
        if !ok {
            crate::test::line(format_args!("log_worker FAIL {name}"));
        }
        ok
    };
    let run = || -> Option<bool> {
        // The self-test kernel boots without the settings service: an endpoint nobody serves
        // stands in for it.
        let object = Object::Endpoint(Endpoint::create()?);
        let settings = object.id();
        let worker = with_settings(Grant { name: crate::settings::CAP, object, rights: rights::SEND, under: None, flags: 0 })?;
        let app = Arc::new(Table::with_owner(0).ok()?);
        let grant = worker.app_grant();
        let (table, parent) = grant.under?;
        let send = table.derive_into(parent, grant.rights, grant.flags, &app).ok()?;
        let info = app.info(send).ok()?;
        let narrow = info.rights == rights::SEND && info.flags == 0 && app.detach(&[send]).is_err();
        let own = worker.object.id();
        let process = worker.process.lock().clone();
        // As when the app has started.
        drop(worker);
        // Not a request: the worker answers with nothing, which shows it runs.
        let deadline = Deadline::from_ns(crate::arch::monotonic_ns().saturating_add(5_000_000_000));
        let answered = ipc::call(&app, send, alloc::vec![0; 4], &[], 0, deadline, &|| false).is_ok_and(|reply| reply.data.is_empty() && reply.count == 0);
        let caps = process.caps().list().ok()?;
        let caps: alloc::vec::Vec<_> = caps.iter().filter_map(|entry| entry.cap.map(|cap| (entry.handle, cap))).collect();
        let has = |kind, object: Option<u64>, rights| {
            caps.iter().filter(|(_, c)| c.kind == kind && object.is_none_or(|o| c.object == o) && c.rights == rights && c.flags == 0).count() == 1
        };
        // Beyond these only a notification that it made itself.
        let given = caps.iter().filter(|(_, c)| c.kind != Kind::Notification).count() == 4
            && has(Kind::Endpoint, Some(own), rights::RECEIVE)
            && has(Kind::Endpoint, Some(settings), rights::SEND)
            && has(Kind::SystemInfo, None, rights::READ)
            && has(Kind::Launcher, None, rights::SEND);
        let launcher = caps.iter().find(|(_, c)| c.kind == Kind::Launcher)?.0;
        let only = (1..=16).all(|op| crate::launcher::authorized(process.caps(), launcher, op).is_ok() == (op == OP_SAVE_LOG));
        app.close(send).ok()?;
        let ended = process.wait(5_000) == Some(ExitStatus::Exited(0));
        Some(check("app grant", narrow) & check("answer", answered) & check("four capabilities", given)
            & check("launcher only saves", only) & check("ends with the app", ended))
    };
    check("start", run() == Some(true))
}
