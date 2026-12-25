// SPDX-License-Identifier: MIT OR Apache-2.0

//! A process that works for the apps of a managed desktop, on an endpoint of its own: the theme
//! import worker ([`super::theme_import`]) and the log worker ([`super::log_worker`]). The one that starts
//! installed apps ([`super::installed_apps`]) works for the desktop itself.
//!
//! The kernel holds a sender while it has the [`Worker`]. When that and the apps' are gone, the
//! worker sees its last sender go and exits. A crashed worker is started again on the same
//! endpoint, at most [`MAX_RESTARTS`] times.

use super::{Grant, StartError};
use crate::cap::{Endpoint, Object, Table, rights};
use crate::process::{ExitStatus, Process};
use alloc::sync::Arc;

const MAX_RESTARTS: u32 = 3;

/// The way to a worker.
pub(super) struct Worker {
    /// The endpoint's name for the worker (RECEIVE) and the app.
    cap: &'static str,
    /// What an app may do with it.
    rights: u32,
    /// Holds `send`, the one sender the apps' are derived from.
    table: Table,
    send: u32,
    pub(super) object: Object,
    #[cfg(feature = "selftest")]
    pub(super) process: Arc<crate::sync::Mutex<Arc<Process>>>,
}

impl Worker {
    /// Start a worker with `launch`, which gets the grant for the worker's end. `None`: it has
    /// nothing to start.
    pub(super) fn start(
        cap: &'static str, app: u32,
        launch: impl Fn(Grant<'static>) -> Result<Option<Arc<Process>>, StartError> + Send + 'static,
    ) -> Result<Option<Self>, StartError> {
        let object = Object::Endpoint(Endpoint::create().ok_or(StartError::NoMemory)?);
        let table = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
        let send = table.insert_root(object.clone(), app, 0).map_err(|_| StartError::NoMemory)?;
        let endpoint = object.clone();
        let start = move || launch(Grant { name: cap, object: endpoint.clone(), rights: rights::RECEIVE, under: None, flags: 0 });
        let Some(worker) = start()? else { return Ok(None) };
        #[cfg(feature = "selftest")]
        let process = Arc::new(crate::sync::Mutex::new(worker.clone()));
        #[cfg(feature = "selftest")]
        let current = process.clone();
        crate::sched::spawn(cap, move || {
            watch(cap, &start, worker, &|_worker| {
                #[cfg(feature = "selftest")]
                {
                    *current.lock() = _worker.clone();
                }
            });
        })
        .map_err(|error| StartError::Spawn(crate::process::SpawnError::Thread(error)))?;
        Ok(Some(Self {
            cap,
            rights: app,
            table,
            send,
            object,
            #[cfg(feature = "selftest")]
            process,
        }))
    }

    /// An app's end. It cannot pass the endpoint on.
    pub(super) fn app_grant(&self) -> Grant<'_> {
        Grant { name: self.cap, object: self.object.clone(), rights: self.rights, under: Some((&self.table, self.send)), flags: 0 }
    }
}

/// Start the worker again after a crash. An end without one is a normal exit.
fn watch(
    cap: &str, start: &dyn Fn() -> Result<Option<Arc<Process>>, StartError>, mut worker: Arc<Process>,
    started: &dyn Fn(&Arc<Process>),
) {
    for _ in 0..MAX_RESTARTS {
        let status = worker.wait_for_exit();
        if status == ExitStatus::Exited(0) {
            return;
        }
        crate::println!("{cap}: the worker ended ({status:?}); starting it again");
        worker = match start() {
            Ok(Some(worker)) => worker,
            other => {
                crate::println!("{cap}: could not start the worker again: {:?}", other.err());
                return;
            }
        };
        started(&worker);
    }
}
