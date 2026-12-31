// SPDX-License-Identifier: MIT OR Apache-2.0
//! `disks`: the window that shows the computer's disks and changes their partitions while Toren runs (docs/INSTALLER.md, "Disks
//! in the running system"; ADR-0078). It only plans. Its order goes to `user/disk-manager`, and that program waits until the
//! person has read it and typed the code behind Ctrl+Alt+Del.
//!
//! The modules are those of the window that installs (`apps/install-toren`), which has the same page with partitions.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
#[path = "../../install-toren/src/devices.rs"]
mod devices;
#[cfg(target_os = "none")]
#[path = "../../install-toren/src/engine.rs"]
mod engine;
#[cfg(any(target_os = "none", test))]
#[path = "../../install-toren/src/field.rs"]
mod field;
#[cfg(any(target_os = "none", test))]
#[path = "../../install-toren/src/network.rs"]
mod network;
#[cfg(any(target_os = "none", test))]
#[path = "../../../user/pci-names.rs"]
mod pci_names;
#[cfg(any(target_os = "none", test))]
#[path = "../../settings/src/places.rs"]
mod places;
#[cfg(any(target_os = "none", test))]
#[path = "../../install-toren/src/setup.rs"]
mod setup;
#[cfg(any(target_os = "none", test))]
#[path = "../../install-toren/src/shown.rs"]
mod shown;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
#[path = "../../install-toren/src/view.rs"]
mod view;
#[cfg(any(target_os = "none", test))]
#[path = "../../../user/wifi-protocol.rs"]
#[allow(dead_code)] // The panel of the desktop uses the rest.
mod wifi;

#[cfg(test)]
#[path = "../../install-toren/src/world.rs"]
#[allow(dead_code)] // The installer's tests use the rest.
mod world;

/// This is the window that changes disks in a running Toren, not the one that installs.
#[cfg(any(target_os = "none", test))]
pub const MANAGES: bool = true;

/// Message IDs from `i18n/en.ftl`.
#[cfg(any(target_os = "none", test))]
mod ids {
    include!(concat!(env!("OUT_DIR"), "/ids.rs"));
}

/// The program's translations; English is the source and the fallback.
#[cfg(any(target_os = "none", test))]
pub const TRANSLATIONS: [(&str, &str); 4] = [
    ("en", include_str!("../../install-toren/i18n/en.ftl")),
    ("sv", include_str!("../../install-toren/i18n/sv.ftl")),
    ("de", include_str!("../../install-toren/i18n/de.ftl")),
    ("fr", include_str!("../../install-toren/i18n/fr.ftl")),
];

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use crate::engine::Engine;
    use libtoren::{Endpoint, startup::Startup};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let engine = Engine::new(start.capability("setup").map(Endpoint), None, None, None);
        let app = crate::setup::Setup::new(engine);
        toren_app::run(start, "disks", app, &crate::TRANSLATIONS)
    }
}
