// SPDX-License-Identifier: MIT OR Apache-2.0
//! `files`: the file manager (ADR-0045). It shows the user's home folder with
//! the places on the left and the open folder on the right, and makes,
//! renames, moves, copies and removes what is in it. Names come from anybody:
//! they are shown as text and never followed or run.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod desk;
#[cfg(any(target_os = "none", test))]
mod files;
#[cfg(any(target_os = "none", test))]
mod format;
#[cfg(any(target_os = "none", test))]
mod icons;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod view;
#[cfg(any(target_os = "none", test))]
mod work;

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
    use libtoren::startup::Startup;

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        toren_app::run(
            start,
            "files",
            crate::files::Files::default(),
            &crate::TRANSLATIONS,
        )
    }
}
