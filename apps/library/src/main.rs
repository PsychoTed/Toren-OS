// SPDX-License-Identifier: MIT OR Apache-2.0
//! `library`: the window where the user finds, installs and removes Linux apps (ADR-0065). The package service
//! (`user/packages`) does the work; this program shows it, and searches in the list of apps itself.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

/// How the service says why something failed.
#[cfg(any(target_os = "none", test))]
#[path = "../../../user/packages-exit.rs"]
#[allow(dead_code)] // The service has more to say than the window needs.
mod exit;
#[cfg(any(target_os = "none", test))]
mod library;
#[cfg(any(target_os = "none", test))]
mod page;
#[cfg(any(target_os = "none", test))]
mod picture;
#[cfg(target_os = "none")]
mod service;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod trouble;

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
        let service = crate::service::Service {
            endpoint: start.capability("packages").map(Endpoint),
            icons: None,
        };
        let app = crate::library::Library::new(service);
        toren_app::run(start, "library", app, &crate::TRANSLATIONS)
    }
}
