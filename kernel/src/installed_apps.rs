// SPDX-License-Identifier: MIT OR Apache-2.0

//! The worker that starts installed Linux programs for the desktop (ADR-0065): the boot module `shell` without a
//! console, so an app starts from the Apps menu by the code of `apps run`. The kernel only wires it up.
//!
//! It gets exactly the capabilities that such a start takes ([`launch`]). Of the files it reaches the installed
//! programs, to read, and the apps' own folders. Only the desktop can ask it, never an app or another shell. The
//! desktop's session holds the [`Worker`]: the worker and the apps that it started end with the desktop.

use super::session_worker::Worker;
use super::spawn::Spawner;
use super::{Grant, StartError, Target, find_any, start_named};
use crate::cap::{Object, flags, rights};
use crate::launcher::{LauncherCap, OP_IMAGE};
use crate::process::Process;
use crate::sysinfo::SystemInfoCap;
use alloc::sync::Arc;

/// The endpoint's name for the worker (RECEIVE) and the desktop (SEND, and GRANT: a request carries the way to
/// ask for the app's windows). Also what the worker is called among the programs that run.
const CAP: &str = "installed-apps";

/// Start a worker. `None` without the file service, or when it cannot start: the desktop starts all the same, and
/// its menu has no installed apps.
pub(super) fn start() -> Option<Worker> {
    if crate::fs::install_boot() {
        return None;
    }
    with_files(crate::fs::apps_grant().ok()?, crate::net::client_grant())
}

fn with_files(files: Grant<'static>, net: Option<Grant<'static>>) -> Option<Worker> {
    match Worker::start(CAP, rights::SEND | rights::GRANT, move |receive| launch(receive, &files, net.as_ref())) {
        Ok(worker) => worker,
        Err(error) => {
            crate::println!("Installed apps not started: {:?}", error);
            None
        }
    }
}

fn launch(receive: Grant<'static>, files: &Grant<'static>, net: Option<&Grant<'static>>) -> Result<Option<Arc<Process>>, StartError> {
    use crate::user_shell::{MODULE, common_args};
    let Some(Target::Module(module)) = find_any(MODULE) else { return Ok(None) };
    // Any number of apps (ADR-0074). Each process has a thread, and one app never gets all of those (`sched::has_room`).
    let most = u32::try_from(crate::sched::limit()).unwrap_or(u32::MAX);
    let spawner = Spawner::create(most).ok_or(StartError::NoMemory)?;
    let copier = Spawner::create(most).ok_or(StartError::NoMemory)?;
    // The program that runs Linux programs.
    let launcher = LauncherCap::only(OP_IMAGE).ok_or(StartError::NoMemory)?;
    // What the apps are told about the computer.
    let machine = SystemInfoCap::machine().ok_or(StartError::NoMemory)?;
    // As a shell's, which explains the two that are transferable (`crate::user_shell`).
    let own = |name, object, rights, flags| Grant { name, object, rights, under: None, flags };
    let mut grants = alloc::vec::Vec::new();
    grants.try_reserve_exact(11).map_err(|_| StartError::NoMemory)?;
    grants.push(receive);
    grants.push(own("spawner", Object::Spawner(spawner), rights::SEND, 0));
    grants.push(own("new-code", Object::NewCode, rights::EXECUTE, flags::TRANSFERABLE));
    grants.push(own("copier", Object::Spawner(copier), rights::EXECUTE, flags::TRANSFERABLE));
    grants.push(own(crate::launcher::CAP, Object::Launcher(launcher), rights::SEND, 0));
    grants.push(own(crate::sysinfo::CAP, Object::SystemInfo(machine), rights::READ, 0));
    grants.push(files.clone());
    grants.extend(net.cloned());
    // For the apps that may play sound.
    #[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
    grants.extend(crate::virtual_guest::host::sound_grant().into_iter().chain(crate::virtual_guest::host::graphics_grant()));
    // For Windows programs, which cannot use a font that is not among their own files. The worker hands it on.
    let font = super::session_launcher::font_grant();
    grants.extend(font.map(|font| Grant { flags: flags::TRANSFERABLE, ..font }));
    start_named(CAP, module, &common_args(false), &grants).map(Some)
}

/// Part of `test=session_launcher`: the worker holds exactly its capabilities, of which `launcher` does nothing but
/// hand out programs, answers through the desktop's grant, and ends with the desktop.
#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use crate::cap::{Endpoint, Kind, Table};
    use crate::ipc::{self, Deadline};
    use crate::process::ExitStatus;

    let check = |name: &str, ok: bool| {
        if !ok {
            crate::test::line(format_args!("installed_apps FAIL {name}"));
        }
        ok
    };
    let run = || -> Option<bool> {
        // The self-test kernel boots without the file service: an endpoint nobody serves stands in for it.
        let object = Object::Endpoint(Endpoint::create()?);
        let files = object.id();
        let worker = with_files(Grant { name: "tfs", object, rights: rights::SEND, under: None, flags: 0 }, None)?;
        let desktop = Arc::new(Table::with_owner(0).ok()?);
        let grant = worker.app_grant();
        let (table, parent) = grant.under?;
        let send = table.derive_into(parent, grant.rights, grant.flags, &desktop).ok()?;
        let info = desktop.info(send).ok()?;
        let narrow = info.rights == rights::SEND | rights::GRANT && info.flags == 0 && desktop.detach(&[send]).is_err();
        let own = worker.object.id();
        let process = worker.process.lock().clone();
        // As when the desktop has ended, but for its own capability.
        drop(worker);
        // Not a request: the worker answers with nothing, which shows it runs.
        let deadline = Deadline::from_ns(crate::arch::monotonic_ns().saturating_add(5_000_000_000));
        let answered = ipc::call(&desktop, send, alloc::vec![0; 4], &[], 0, deadline, &|| false)
            .is_ok_and(|reply| reply.data.is_empty() && reply.count == 0);
        let caps = process.caps().list().ok()?;
        let caps: alloc::vec::Vec<_> = caps.iter().filter_map(|entry| entry.cap.map(|cap| (entry.handle, cap))).collect();
        let has = |kind, object: Option<u64>, rights, flags| {
            let fits = |c: &crate::cap::ListedCap| c.kind == kind && object.is_none_or(|o| c.object == o) && c.rights == rights && c.flags == flags;
            caps.iter().filter(|(_, c)| fits(c)).count() == 1
        };
        // Beyond these only a notification that it made itself.
        let given = caps.iter().filter(|(_, c)| c.kind != Kind::Notification).count() == 8
            && has(Kind::Endpoint, Some(own), rights::RECEIVE, 0)
            && has(Kind::Endpoint, Some(files), rights::SEND, 0)
            && has(Kind::Spawner, None, rights::SEND, 0)
            && has(Kind::Spawner, None, rights::EXECUTE, flags::TRANSFERABLE)
            && has(Kind::NewCode, None, rights::EXECUTE, flags::TRANSFERABLE)
            && has(Kind::Launcher, None, rights::SEND, 0)
            && has(Kind::SystemInfo, None, rights::READ, 0)
            && has(Kind::Memory, None, rights::READ | rights::MAP, flags::TRANSFERABLE);
        let named = process.name() == CAP;
        let launcher = caps.iter().find(|(_, c)| c.kind == Kind::Launcher)?.0;
        let info = caps.iter().find(|(_, c)| c.kind == Kind::SystemInfo)?.0;
        let memory = (0..64).all(|kind| crate::sysinfo::answers(process.caps(), info, kind) == (kind == crate::sysinfo::MEMORY || kind == crate::sysinfo::CPU));
        let only = (1..=16).all(|op| crate::launcher::authorized(process.caps(), launcher, op).is_ok() == (op == OP_IMAGE));
        desktop.close(send).ok()?;
        let ended = process.wait(5_000) == Some(ExitStatus::Exited(0));
        Some(check("desktop grant", narrow) & check("a name of its own", named) & check("answer", answered) & check("eight capabilities", given)
            & check("launcher only hands out programs", only)
            & check("only the memory and the processors", memory) & check("ends with the desktop", ended))
    };
    check("start", run() == Some(true))
}
