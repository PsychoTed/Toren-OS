// SPDX-License-Identifier: MIT OR Apache-2.0
//! `calculator`: the first app on the toolkit (ADR-0033 step 6). The
//! window, theme and language come from `toren-app`; this program is the
//! calculator's state, messages and view, and its Fluent files.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the calculator.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod calc;
#[cfg(any(target_os = "none", test))]
mod decimal;
#[cfg(test)]
mod tests;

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
            "calculator",
            crate::calc::Calculator::default(),
            &crate::TRANSLATIONS,
        )
    }
}
