// SPDX-License-Identifier: MIT OR Apache-2.0

//! The daily look for a newer version of Toren (ADR-0058 section 8): the boot module `update-check`, which the shell also
//! starts for `update check`. The kernel only wires it up.
//!
//! It talks to GitHub, so it gets four capabilities and nothing else ([`launch`]): its endpoint, the internet as an app has
//! it, the settings to read, and a sender to the file service that keeps 16 bytes for it. It cannot install anything. It lives
//! as long as the desktop, whose session holds the [`Worker`].

use super::session_worker::Worker;
use super::{Grant, StartError, Target, find_any, start_module};
use crate::cap::rights;
use crate::process::Process;
use alloc::sync::Arc;

/// The endpoint's name for the program (RECEIVE) and the desktop (SEND).
const CAP: &str = "updates";
const MODULE: &str = "update-check";

/// Start it. `None` in a boot that installs, or without a network, the settings or the file service.
pub(super) fn start() -> Option<Worker> {
    if crate::fs::install_boot() {
        return None;
    }
    let notes = crate::fs::notes_grant().ok()?;
    match Worker::start(CAP, rights::SEND, move |receive| launch(receive, &notes)) {
        Ok(worker) => worker,
        Err(error) => {
            crate::println!("The look for updates was not started: {:?}", error);
            None
        }
    }
}

fn launch(receive: Grant<'static>, notes: &Grant<'static>) -> Result<Option<Arc<Process>>, StartError> {
    let Some(Target::Module(module)) = find_any(MODULE) else { return Ok(None) };
    let (Some(net), Some(settings)) = (crate::net::app_grant(false), crate::settings::read_grant()) else {
        return Ok(None);
    };
    start_module(module, "", &[receive, notes.clone(), net.grant(), settings]).map(Some)
}
