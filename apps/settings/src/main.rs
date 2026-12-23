// SPDX-License-Identifier: MIT OR Apache-2.0
//! `settings`: the Settings app. Its first page, Appearance, shows the look
//! in use, exports it as a theme file, imports theme files and tries themes
//! (docs/THEMES.md, ADR-0043). The page Logs turns the hardware log on or off
//! and saves the logs on a USB stick (ADR-0046). The app only reads settings
//! (`settings-read`); the rest goes through the import worker
//! (`theme-import`), which cannot keep a look either, and the log worker
//! (`logs`), which never tells what is in a log.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod appearance;
#[cfg(any(target_os = "none", test))]
mod export;
#[cfg(any(target_os = "none", test))]
mod logs;
#[cfg(test)]
mod tests;
#[cfg(target_os = "none")]
mod worker;

// The settings service's strict parser, to read exported files back.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../user/settings-server/src/document.rs"]
mod document;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../user/settings-server/src/theme.rs"]
mod theme;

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
    use crate::{appearance::Page, export, worker};
    use libtoren::{Deadline, Endpoint, clock_get, startup::Startup};
    use toren_settings::{Client, Values};

    libtoren::entry!(run);

    /// For all the reads of one export together.
    const READ_NS: u64 = 500_000_000;

    fn run(start: Startup<'_>) -> u32 {
        let client = start
            .capability("settings-read")
            .map(|handle| Client(Endpoint(handle)));
        let look = move || -> Option<Values> {
            let client = client?;
            let deadline = Deadline::At(clock_get().ok()?.saturating_add(READ_NS));
            export::snapshot(|key| client.get(key, deadline).ok())
        };
        // Without the import worker the page still exports; without the log worker there is no
        // page about the logs.
        let themes = start.capability("theme-import").and_then(worker::themes);
        let logs = start.capability("logs").and_then(worker::logs);
        let page = Page::new(look, themes, logs);
        toren_app::run(start, "settings", page, &crate::TRANSLATIONS)
    }
}
