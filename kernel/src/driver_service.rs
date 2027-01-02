// SPDX-License-Identifier: MIT OR Apache-2.0

//! The service that fetches driver packages (ADR-0071, section 3): the boot module `driver-service`. The kernel only wires it up, and
//! only if a device here needs a package that the system lists.
//!
//! What it fetches is a stranger's until the kernel has checked it (`crate::virtual_guest::packages`), so it gets five capabilities and
//! nothing else ([`launch`]): its endpoint, the right to hand in packages, the internet as an app has it, and a sender of its own to the
//! file service, which gives it one folder. The desktop asks it what to tell the user, and the app with the grant `drivers` shows the
//! rest. The desktop's session holds the [`Worker`]. A guest that it has started goes on without it.

use super::session_worker::Worker;
use super::{Grant, StartError, Target, find_any, start_module};
use crate::cap::{Object, rights};
use crate::process::Process;
use alloc::sync::Arc;

/// The endpoint's name for the service (RECEIVE), and for the desktop and the app (SEND).
const CAP: &str = "drivers";
const MODULE: &str = "driver-service";

/// Start the service. `None` if nothing here needs a package, without the file service, or when it cannot start.
pub(super) fn start() -> Option<Worker> {
    if crate::fs::install_boot() || !crate::virtual_guest::packages::is_needed() {
        return None;
    }
    with_files(crate::fs::drivers_grant().ok()?)
}

fn with_files(files: Grant<'static>) -> Option<Worker> {
    match Worker::start(CAP, rights::SEND, move |receive| launch(receive, &files)) {
        Ok(worker) => worker,
        Err(error) => {
            crate::println!("Driver service not started: {:?}", error);
            None
        }
    }
}

fn launch(receive: Grant<'static>, files: &Grant<'static>) -> Result<Option<Arc<Process>>, StartError> {
    let Some(Target::Module(module)) = find_any(MODULE) else { return Ok(None) };
    let starter = Grant { name: "driver-packages", object: Object::DriverPackages, rights: rights::SEND, under: None, flags: 0 };
    // Without a network it still starts what is on the disk.
    match crate::net::app_grant(false) {
        Some(net) => start_module(module, "", &[receive, starter, files.clone(), net.grant()]),
        None => start_module(module, "", &[receive, starter, files.clone()]),
    }
    .map(Some)
}

/// Part of `test=session_launcher`: the service holds exactly its capabilities, answers through an app's grant, which only the bit for it
/// gives, and ends with the desktop.
#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use super::session_launcher::{GRANT_DRIVERS, GRANTS, drivers_grant};
    use crate::cap::{Endpoint, Kind, Table};
    use crate::ipc::{self, Deadline};
    use crate::process::ExitStatus;

    let check = |name: &str, ok: bool| {
        if !ok {
            crate::test::line(format_args!("driver_service FAIL {name}"));
        }
        ok
    };
    let run = || -> Option<bool> {
        // The self-test kernel boots without the file service: an endpoint nobody serves stands in for it.
        let object = Object::Endpoint(Endpoint::create()?);
        let files = object.id();
        let worker = with_files(Grant { name: "tfs", object, rights: rights::SEND, under: None, flags: 0 })?;
        let refused = drivers_grant(GRANTS & !GRANT_DRIVERS, Some(&worker)).is_none() && drivers_grant(0, Some(&worker)).is_none();
        let app = Arc::new(Table::with_owner(0).ok()?);
        let grant = drivers_grant(GRANT_DRIVERS, Some(&worker))?;
        let (table, parent) = grant.under?;
        let send = table.derive_into(parent, grant.rights, grant.flags, &app).ok()?;
        let info = app.info(send).ok()?;
        let narrow = info.rights == rights::SEND && info.flags == 0 && app.detach(&[send]).is_err();
        let own = worker.object.id();
        let process = worker.process().unwrap();
        // As when the desktop has ended, but for the app's capability.
        drop(worker);
        // Not a request: the service answers with nothing, which shows it runs.
        let deadline = Deadline::from_ns(crate::arch::monotonic_ns().saturating_add(5_000_000_000));
        let answered = ipc::call(&app, send, alloc::vec![0; 4], &[], 0, deadline, &|| false)
            .is_ok_and(|reply| reply.data.is_empty() && reply.count == 0);
        let caps = process.caps().list().ok()?;
        let caps: alloc::vec::Vec<_> = caps.iter().filter_map(|entry| entry.cap).collect();
        let has = |object: u64, rights| caps.iter().filter(|c| c.object == object && c.rights == rights && c.flags == 0).count() == 1;
        let starter = caps.iter().filter(|c| c.kind == Kind::DriverPackages && c.rights == rights::SEND && c.flags == 0).count() == 1;
        // Beyond these only a notification that it made itself. Here is no network.
        let given = caps.iter().filter(|c| c.kind != Kind::Notification).count() == 3
            && has(own, rights::RECEIVE)
            && has(files, rights::SEND)
            && starter;
        app.close(send).ok()?;
        let ended = process.wait(5_000) == Some(ExitStatus::Exited(0));
        Some(check("no grant without the bit", refused) & check("app grant", narrow) & check("answer", answered)
            & check("three capabilities", given) & check("ends with the desktop", ended))
    };
    check("start", run() == Some(true))
}
