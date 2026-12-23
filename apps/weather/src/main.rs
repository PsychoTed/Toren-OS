// SPDX-License-Identifier: MIT OR Apache-2.0
//! `weather`: the weather in a town that the user chooses from a list. The first app with the grant `network`
//! (ADR-0053). `toren-weather` asks the weather service; this program is the window.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod picture;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod weather;
#[cfg(target_os = "none")]
mod worker;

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
        let worker = crate::worker::start(start.capability("net").map(Endpoint));
        let app = crate::weather::Weather::new(worker);
        toren_app::run(start, "weather", app, &crate::TRANSLATIONS)
    }
}
