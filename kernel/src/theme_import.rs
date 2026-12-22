// SPDX-License-Identifier: MIT OR Apache-2.0

//! The theme import worker (ADR-0043, GUI-169): the boot module
//! `theme-importer`, started with every managed desktop. The kernel only
//! wires it up. It reads one picked file, has the isolated `theme-reader`
//! parse it, and saves the result through `settings-import`. It gets exactly
//! four capabilities ([`grants`] and the reader's image), and none of them
//! names a file, changes a setting or starts another program.
//!
//! The desktop's session holds the sender, so closing the app that uses it
//! does not end the worker. When the session drops its [`Importer`], the
//! worker sees its last sender go and exits. A crashed worker is started
//! again on the same endpoint, at most [`MAX_RESTARTS`] times.

use super::spawn::Spawner;
use super::{BootModuleGrant, Grant, Module, StartError, Target, find_any, start_module_with_boot_modules};
use crate::cap::{Endpoint, Object, Table, rights};
use crate::process::{ExitStatus, Process};
use alloc::sync::Arc;

const MODULE: &str = "theme-importer";
const READER: &str = "theme-reader";
/// The endpoint's name for the worker (RECEIVE) and the app (SEND).
const CAP: &str = "theme-import";
/// The reader's name in the worker's startup block.
const IMAGE: &str = "image-theme-reader";
/// The largest reader image to copy for the worker.
const IMAGE_MAX: usize = 4 << 20;
const MAX_RESTARTS: u32 = 3;

/// The way to one session's worker. Dropping it ends the worker.
pub(super) struct Importer {
    /// Holds `send`, the one sender the apps' are derived from.
    table: Table,
    send: u32,
    object: Object,
    #[cfg(feature = "selftest")]
    worker: Arc<crate::sync::Mutex<Arc<Process>>>,
}

impl Importer {
    /// Start a worker. `None` without its module, the reader's or the
    /// settings service: the desktop starts all the same, and no app gets
    /// the sender.
    pub(super) fn start() -> Option<Self> {
        Self::with_settings(crate::settings::import_grant()?)
    }

    fn with_settings(settings: Grant<'static>) -> Option<Self> {
        let Target::Module(module) = find_any(MODULE)?;
        match Self::create(module, settings) {
            Ok(importer) => importer,
            Err(error) => {
                crate::println!("Theme import not started: {:?}", error);
                None
            }
        }
    }

    fn create(module: &'static Module, settings: Grant<'static>) -> Result<Option<Self>, StartError> {
        let object = Object::Endpoint(Endpoint::create().ok_or(StartError::NoMemory)?);
        let table = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
        // GRANT: a request carries the picked file's capability.
        let send = table
            .insert_root(object.clone(), rights::SEND | rights::GRANT, 0)
            .map_err(|_| StartError::NoMemory)?;
        let Some(worker) = launch(module, &object, &settings)? else { return Ok(None) };
        #[cfg(feature = "selftest")]
        let shown = Arc::new(crate::sync::Mutex::new(worker.clone()));
        #[cfg(feature = "selftest")]
        let current = shown.clone();
        let endpoint = object.clone();
        crate::sched::spawn("theme-import", move || {
            watch(module, &endpoint, &settings, worker, &|_worker| {
                #[cfg(feature = "selftest")]
                {
                    *current.lock() = _worker.clone();
                }
            });
        })
        .map_err(|error| StartError::Spawn(crate::process::SpawnError::Thread(error)))?;
        Ok(Some(Self {
            table,
            send,
            object,
            #[cfg(feature = "selftest")]
            worker: shown,
        }))
    }

    /// The app's end: it can send requests with a file and nothing else, and
    /// cannot pass the endpoint on.
    pub(super) fn app_grant(&self) -> Grant<'_> {
        Grant {
            name: CAP,
            object: self.object.clone(),
            rights: rights::SEND | rights::GRANT,
            under: Some((&self.table, self.send)),
            flags: 0,
        }
    }
}

/// What the worker gets besides the reader's image.
fn grants(object: &Object, settings: &Grant<'static>) -> Result<[Grant<'static>; 3], StartError> {
    // One reader at a time.
    let spawner = Spawner::create(1).ok_or(StartError::NoMemory)?;
    let receive = Grant { name: CAP, object: object.clone(), rights: rights::RECEIVE, under: None, flags: 0 };
    let spawner = Grant { name: "spawner", object: Object::Spawner(spawner), rights: rights::SEND, under: None, flags: 0 };
    Ok([receive, settings.clone(), spawner])
}

fn launch(
    module: &'static Module, object: &Object, settings: &Grant<'static>,
) -> Result<Option<Arc<Process>>, StartError> {
    let Some(image) = BootModuleGrant::find(READER, IMAGE, IMAGE_MAX) else { return Ok(None) };
    let grants = grants(object, settings)?;
    let args = alloc::format!("{READER}={}", image.len());
    start_module_with_boot_modules(module, &args, &grants, &[image]).map(Some)
}

/// Start the worker again after a crash. The session's end is a normal exit.
fn watch(
    module: &'static Module, object: &Object, settings: &Grant<'static>, mut worker: Arc<Process>,
    started: &dyn Fn(&Arc<Process>),
) {
    for _ in 0..MAX_RESTARTS {
        let status = worker.wait_for_exit();
        if status == ExitStatus::Exited(0) {
            return;
        }
        crate::println!("Theme import: the worker ended ({status:?}); starting it again");
        worker = match launch(module, object, settings) {
            Ok(Some(worker)) => worker,
            other => {
                crate::println!("Theme import: could not start the worker again: {:?}", other.err());
                return;
            }
        };
        started(&worker);
    }
}

/// Part of `test=session_launcher`: the worker holds exactly its four
/// capabilities, answers through an app's grant, comes back after a crash on
/// the same endpoint, and ends with the session.
#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use crate::cap::Kind;
    use crate::ipc::{self, Deadline};

    let check = |name: &str, ok: bool| {
        if !ok {
            crate::test::line(format_args!("theme_import FAIL {name}"));
        }
        ok
    };
    let run = || -> Option<bool> {
        // The self-test kernel boots without the settings service, and then
        // no worker starts. An endpoint nobody serves stands in for it.
        let none = crate::settings::import_grant().is_some() || Importer::start().is_none();
        let object = Object::Endpoint(Endpoint::create()?);
        let settings = object.id();
        let importer = Importer::with_settings(Grant { name: crate::settings::IMPORT_CAP, object, rights: rights::SEND, under: None, flags: 0 })?;
        let app = Arc::new(Table::with_owner(0).ok()?);
        let grant = importer.app_grant();
        let (table, parent) = grant.under?;
        let send = table.derive_into(parent, grant.rights, grant.flags, &app).ok()?;
        let info = app.info(send).ok()?;
        let narrow = info.rights == rights::SEND | rights::GRANT && info.flags == 0 && app.detach(&[send]).is_err();
        // Not a request: the worker answers with nothing, which shows it runs.
        let answers = || {
            let deadline = Deadline::from_ns(crate::arch::monotonic_ns().saturating_add(5_000_000_000));
            ipc::call(&app, send, alloc::vec![0; 4], &[], 0, deadline, &|| false).is_ok_and(|reply| reply.data.is_empty() && reply.count == 0)
        };
        let answered = answers();
        let exact = |worker: &Process| -> Option<bool> {
            let own = importer.object.id();
            let caps = worker.caps().list().ok()?;
            let count = |wanted: &dyn Fn(&crate::cap::ListedCap) -> bool| {
                caps.iter().filter_map(|entry| entry.cap).filter(|cap| cap.flags == 0 && wanted(cap)).count()
            };
            Some(caps.iter().filter(|entry| entry.cap.is_some()).count() == 4
                && count(&|c| c.kind == Kind::Endpoint && c.object == own && c.rights == rights::RECEIVE) == 1
                && count(&|c| c.kind == Kind::Endpoint && c.object == settings && c.rights == rights::SEND) == 1
                && count(&|c| c.kind == Kind::Spawner && c.rights == rights::SEND) == 1
                && count(&|c| c.kind == Kind::Memory && c.rights == rights::READ | rights::MAP) == 1)
        };
        let first = importer.worker.lock().clone();
        let four = exact(&first)?;
        first.kill();
        first.wait(5_000)?;
        // The watcher starts another on the same endpoint.
        let second = (0..500).find_map(|_| {
            crate::sched::sleep_ms(10);
            let worker = importer.worker.lock().clone();
            (worker.id != first.id).then_some(worker)
        })?;
        let again = answers() && exact(&second)?;
        app.close(send).ok()?;
        drop(importer);
        let ended = second.wait(5_000) == Some(ExitStatus::Exited(0));
        Some(check("needs settings", none) & check("app grant", narrow) & check("answer", answered) & check("four capabilities", four)
            & check("restart", again) & check("ends with the session", ended))
    };
    check("start", run() == Some(true))
}
