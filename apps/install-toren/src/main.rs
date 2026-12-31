// SPDX-License-Identifier: MIT OR Apache-2.0
//! `install-toren`: the window that installs Toren (docs/INSTALLER.md, "The window"). It asks the person, draws what the disk
//! will look like, and hands one order to the installer (`user/installer`), which alone reaches the disks.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(target_os = "none")]
mod engine;
#[cfg(any(target_os = "none", test))]
mod field;
#[cfg(any(target_os = "none", test))]
#[path = "../../settings/src/places.rs"]
mod places;
#[cfg(any(target_os = "none", test))]
mod setup;
#[cfg(any(target_os = "none", test))]
mod shown;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod view;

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
    use crate::engine::Engine;
    use libtoren::{Endpoint, startup::Startup};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let engine = Engine::new(
            start.capability("setup").map(Endpoint),
            start.capability("logs").map(Endpoint),
        );
        let app = crate::setup::Setup::new(engine);
        toren_app::run(start, "install-toren", app, &crate::TRANSLATIONS)
    }
}
