// SPDX-License-Identifier: MIT OR Apache-2.0
//! `powerbox`: the trusted file dialog (ADR-0037). Started by the kernel
//! with every managed compositor, it is the only GUI program that holds the
//! user's files (the unbadged `tfs-powerbox` sender). It takes one pick at
//! a time from the compositor, shows the dialog in the trusted window the
//! compositor hands it, grants the app exactly what the user chose, keeps
//! the grants the user made permanent, draws each app's Permissions page,
//! and removes an app's grants when the compositor reports that it exited.
//! It never loads app code or app data.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod appdata;
#[cfg(any(target_os = "none", test))]
mod ask;
#[cfg(any(target_os = "none", test))]
mod dialog;
#[cfg(any(target_os = "none", test))]
mod home;
#[cfg(any(target_os = "none", test))]
mod list;
#[cfg(any(target_os = "none", test))]
mod page;
#[cfg(target_os = "none")]
mod service;
#[cfg(any(target_os = "none", test))]
mod state;
#[cfg(any(target_os = "none", test))]
mod store;
#[cfg(test)]
mod tests;

/// Where a dialog opens: the user's folder, else the root.
#[cfg(any(target_os = "none", test))]
const START: &[u8] = appdata::HOME;
/// The same for installed apps, most of which come from Windows or another Linux, where it is so.
#[cfg(target_os = "none")]
const START_INSTALLED: &[u8] = b"/user/Documents";

/// Message IDs from `i18n/en.ftl`.
#[cfg(any(target_os = "none", test))]
mod ids {
    include!(concat!(env!("OUT_DIR"), "/ids.rs"));
}

/// The program's translations; English is the source and the fallback.
#[cfg(any(target_os = "none", test))]
pub const TRANSLATIONS: [(&str, &str); 4] = [
    ("en", include_str!("../i18n/en.ftl")),
    ("sv", include_str!("../i18n/sv.ftl")),
    ("de", include_str!("../i18n/de.ftl")),
    ("fr", include_str!("../i18n/fr.ftl")),
];

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use libtoren::{Endpoint, startup::Startup};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let (Some(link), Some(files)) = (
            start.capability("compositor"),
            start.capability("tfs-powerbox"),
        ) else {
            let _ = libtoren::debug_write("powerbox: FAIL missing capabilities\n");
            return 1;
        };
        toren_app::serve(start, "powerbox", &crate::TRANSLATIONS, move |host| {
            crate::service::run(&host, Endpoint(link), toren_fs::Grantor(Endpoint(files)))
        })
    }
}
