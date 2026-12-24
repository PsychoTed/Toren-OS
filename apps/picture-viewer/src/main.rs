// SPDX-License-Identifier: MIT OR Apache-2.0
//! `picture-viewer`: shows one picture that the user opens (PNG or JPEG). It has no network and sees no other file.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod decode;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod viewer;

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
    libtoren::entry!(run);

    fn run(start: libtoren::startup::Startup<'_>) -> u32 {
        let app = crate::viewer::Viewer::default();
        toren_app::run(start, "picture-viewer", app, &crate::TRANSLATIONS)
    }
}
