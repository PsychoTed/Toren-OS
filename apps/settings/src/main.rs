// SPDX-License-Identifier: MIT OR Apache-2.0
//! `settings`: the Settings app. Its first page, Appearance, shows the look
//! in use, exports it as a theme file, imports theme files and tries themes
//! (docs/THEMES.md, ADR-0043). The page Display tries another scale. The page Logs turns the hardware log on or off
//! and saves the logs on a USB stick (ADR-0046). The page Date and time chooses the time zone
//! (ADR-0057), Language and keyboard the language and the layout, and Network
//! whether a card that the computer cannot shield is used (ADR-0067). Security has that choice and the others
//! between protection and speed (ADR-0028). Updates turns the daily look for a newer version on or off (ADR-0058). Drivers says
//! how far the service is that fetches driver packages, and whether it may (ADR-0071). The app only reads settings
//! (`settings-read`); the rest goes through the import worker
//! (`theme-import`), which cannot keep a look or a scale either, and the log worker
//! (`logs`), which never tells what is in a log and also saves the time zone, the language, the layout,
//! the protections and the choice about updates. Less protection waits for the user behind Ctrl+Alt+Del.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod appearance;
#[cfg(any(target_os = "none", test))]
mod card;
#[cfg(any(target_os = "none", test))]
mod display;
#[cfg(any(target_os = "none", test))]
mod drivers;
#[cfg(any(target_os = "none", test))]
mod export;
#[cfg(any(target_os = "none", test))]
mod icons;
#[cfg(any(target_os = "none", test))]
mod locale;
#[cfg(any(target_os = "none", test))]
mod logs;
#[cfg(any(target_os = "none", test))]
mod network;
#[cfg(any(target_os = "none", test))]
mod places;
#[cfg(any(target_os = "none", test))]
mod protections;
#[cfg(any(target_os = "none", test))]
mod security;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod time;
#[cfg(any(target_os = "none", test))]
mod updates;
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

/// Whether `update-check` of this Toren has a key for the notices of new versions. Without one it asks nobody.
#[cfg(target_os = "none")]
const HAS_NOTICE_KEY: bool = include!(concat!(env!("OUT_DIR"), "/notice-key.rs"));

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
    use crate::appearance::Page;
    use crate::display::Display;
    use crate::drivers::Drivers;
    use crate::locale::Locale;
    use crate::network::Network;
    use crate::protections::{Protections, Wishes};
    use crate::security::Security;
    use crate::time::{Reading, Time};
    use crate::updates::Updates;
    use crate::{export, worker};
    use libtoren::{Deadline, Endpoint, clock_get, startup::Startup};
    use toren_settings::{Client, HardwareClock, Key, Value, Values};

    libtoren::entry!(run);

    /// For all the reads of one export together.
    const READ_NS: u64 = 500_000_000;

    /// What the page about the time shows, read once a second while it is open.
    fn reading(client: Client) -> Reading {
        let get = |key| {
            let deadline = Deadline::At(clock_get().ok()?.saturating_add(READ_NS));
            client.get(key, deadline).ok().map(|(value, _)| value)
        };
        let (Some(Value::TimeZone(zone)), Some(Value::HardwareClock(clock))) =
            (get(Key::TimeZone), get(Key::HardwareClock))
        else {
            return Reading::UNKNOWN;
        };
        let local_rtc = clock == HardwareClock::Local;
        let shown = libtoren::wall_clock_get().ok();
        let utc = libtoren::unix_time_ns().ok();
        let utc = utc.map(|ns| (ns / 1_000_000_000) as i64);
        Reading {
            settings: Some((zone, local_rtc)),
            now: shown.zip(utc).map(|(s, utc)| zone.clock(s, utc, local_rtc)),
            unix: utc,
            language: toren_app::language(),
        }
    }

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
        let importer = start.capability("theme-import");
        let themes = importer.and_then(worker::themes);
        let screen = move || {
            let deadline = Deadline::At(clock_get().ok()?.saturating_add(READ_NS));
            let get = |key| Some(client?.get(key, deadline).ok()?.0);
            match (get(Key::DisplayScale)?, get(Key::DisplayResolution)?) {
                (Value::Scale(scale), Value::Resolution(part)) => Some((scale, part)),
                _ => None,
            }
        };
        let display = importer
            .and_then(worker::display)
            .map(|worker| Display::new(worker, screen));
        let log_worker = start.capability("logs");
        let drivers = start.capability("drivers").and_then(worker::drivers);
        let drivers = drivers.map(Drivers::new);
        let logs = log_worker.and_then(worker::logs);
        let time = log_worker
            .and_then(worker::time)
            .map(|worker| Time::new(worker, move || client.map_or(Reading::UNKNOWN, reading)));
        let locale = log_worker
            .and_then(worker::locale)
            .map(|worker| Locale::new(worker, || (toren_app::language(), toren_app::keyboard())));
        let protections = move || {
            let deadline = Deadline::At(clock_get().ok()?.saturating_add(READ_NS));
            let get = |key| Some(client?.get(key, deadline).ok()?.0);
            match (
                get(Key::SecurityThreads)?,
                get(Key::SecurityBarrier)?,
                get(Key::SecurityBranches)?,
                get(Key::NetworkCards)?,
            ) {
                (
                    Value::Threads(threads),
                    Value::Barrier(barrier),
                    Value::Branches(branches),
                    Value::NetworkCards(cards),
                ) => Some(Protections {
                    threads,
                    barrier,
                    branches,
                    cards,
                }),
                _ => None,
            }
        };
        let network = log_worker
            .and_then(worker::network)
            .map(|worker| Network::new(Wishes::new(worker, protections)));
        let security = log_worker
            .and_then(worker::security)
            .map(|worker| Security::new(Wishes::new(worker, protections)));
        let updates = log_worker.and_then(worker::updates).map(|worker| {
            Updates::new(worker, crate::HAS_NOTICE_KEY, move || {
                let deadline = Deadline::At(clock_get().ok()?.saturating_add(READ_NS));
                match client?.get(Key::UpdatesCheck, deadline).ok()?.0 {
                    Value::UpdatesCheck(on) => Some(on),
                    _ => None,
                }
            })
        });
        let page = Page::new(
            look,
            themes,
            display,
            time,
            locale,
            (network, security, updates),
            (logs, drivers),
        );
        toren_app::run(start, "settings", page, &crate::TRANSLATIONS)
    }
}
