// SPDX-License-Identifier: MIT OR Apache-2.0

//! The package service for the window of the app library (ADR-0065, step 7): the boot module `packages`, which finds,
//! installs and removes Linux programs. The kernel only wires it up.
//!
//! What it fetches is a stranger's, so it gets three capabilities and nothing else ([`launch`]): its endpoint, the
//! internet as an app has it, and a sender of its own to the file service, which gives it `/apps` and refuses the rest.
//! Only an app with the grant `packages` can ask it. The desktop's session holds the [`Worker`], so what is being installed
//! goes on when the window closes, and ends with the desktop.

use super::session_worker::Worker;
use super::{Grant, StartError, Target, find_any, start_module};
use crate::cap::rights;
use crate::process::Process;
use alloc::sync::Arc;

/// The endpoint's name for the service (RECEIVE) and the app (SEND).
const CAP: &str = "packages";
/// The boot module. The shell starts it too, for one command and without the endpoint.
const MODULE: &str = "packages";

/// Start the service. `None` without the file service, or when it cannot start: then the window says so.
pub(super) fn start() -> Option<Worker> {
    if crate::fs::install_boot() {
        return None;
    }
    with_files(crate::fs::packages_grant().ok()?)
}

fn with_files(files: Grant<'static>) -> Option<Worker> {
    match Worker::start(CAP, rights::SEND, move |receive| launch(receive, &files)) {
        Ok(worker) => worker,
        Err(error) => {
            crate::println!("Package service not started: {:?}", error);
            None
        }
    }
}

fn launch(receive: Grant<'static>, files: &Grant<'static>) -> Result<Option<Arc<Process>>, StartError> {
    let Some(Target::Module(module)) = find_any(MODULE) else { return Ok(None) };
    // Without a network it still shows and removes what is installed.
    match crate::net::app_grant(false) {
        Some(net) => start_module(module, "", &[receive, files.clone(), net.grant()]),
        None => start_module(module, "", &[receive, files.clone()]),
    }
    .map(Some)
}

/// Part of `test=session_launcher`: the service holds exactly its capabilities, answers through an app's grant, which only
/// the bit for it gives, and ends with the desktop.
#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use super::session_launcher::{GRANT_PACKAGES, GRANTS, packages_grant};
    use crate::cap::{Endpoint, Kind, Object, Table};
    use crate::ipc::{self, Deadline};
    use crate::process::ExitStatus;

    let check = |name: &str, ok: bool| {
        if !ok {
            crate::test::line(format_args!("app_library FAIL {name}"));
        }
        ok
    };
    let run = || -> Option<bool> {
        // The self-test kernel boots without the file service: an endpoint nobody serves stands in for it.
        let object = Object::Endpoint(Endpoint::create()?);
        let files = object.id();
        let worker = with_files(Grant { name: "tfs", object, rights: rights::SEND, under: None, flags: 0 })?;
        let refused = packages_grant(GRANTS & !GRANT_PACKAGES, Some(&worker)).is_none() && packages_grant(0, Some(&worker)).is_none();
        let app = Arc::new(Table::with_owner(0).ok()?);
        let grant = packages_grant(GRANT_PACKAGES, Some(&worker))?;
        let (table, parent) = grant.under?;
        let send = table.derive_into(parent, grant.rights, grant.flags, &app).ok()?;
        let info = app.info(send).ok()?;
        let narrow = info.rights == rights::SEND && info.flags == 0 && app.detach(&[send]).is_err();
        let own = worker.object.id();
        let process = worker.process.lock().clone();
        // As when the desktop has ended, but for the app's capability.
        drop(worker);
        // Not a request: the service answers with nothing, which shows it runs.
        let deadline = Deadline::from_ns(crate::arch::monotonic_ns().saturating_add(5_000_000_000));
        let answered = ipc::call(&app, send, alloc::vec![0; 4], &[], 0, deadline, &|| false)
            .is_ok_and(|reply| reply.data.is_empty() && reply.count == 0);
        let caps = process.caps().list().ok()?;
        let caps: alloc::vec::Vec<_> = caps.iter().filter_map(|entry| entry.cap).collect();
        let has = |object: u64, rights| caps.iter().filter(|c| c.object == object && c.rights == rights && c.flags == 0).count() == 1;
        // Beyond these only a notification that it made itself. Here is no network.
        let given = caps.iter().filter(|c| c.kind != Kind::Notification).count() == 2
            && has(own, rights::RECEIVE)
            && has(files, rights::SEND);
        app.close(send).ok()?;
        let ended = process.wait(5_000) == Some(ExitStatus::Exited(0));
        Some(check("no grant without the bit", refused) & check("app grant", narrow) & check("answer", answered)
            & check("two capabilities", given) & check("ends with the desktop", ended))
    };
    check("start", run() == Some(true))
}
