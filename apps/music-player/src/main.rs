// SPDX-License-Identifier: MIT OR Apache-2.0
//! `music-player`: plays one sound file, WAV or MP3, that the user picks in the system's dialog. The app has no network
//! and sees no other file, so the decoder (`toren-audio`) runs in this process. A thread of its own plays, and this
//! program's window tells it what to do.
#![cfg_attr(any(target_os = "none", toren), no_std)]
#![cfg_attr(any(target_os = "none", toren), no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", toren, test))]
extern crate alloc;

#[cfg(any(target_os = "none", toren))]
mod deck;
#[cfg(any(target_os = "none", toren, test))]
mod player;
#[cfg(test)]
mod tests;

/// Message IDs from `i18n/en.ftl`.
#[cfg(any(target_os = "none", toren, test))]
mod ids {
    include!(concat!(env!("OUT_DIR"), "/ids.rs"));
}

/// The program's translations; English is the source and the fallback.
#[cfg(any(target_os = "none", toren, test))]
pub const TRANSLATIONS: [(&str, &str); 4] = [
    ("en", include_str!("../i18n/en.ftl")),
    ("sv", include_str!("../i18n/sv.ftl")),
    ("de", include_str!("../i18n/de.ftl")),
    ("fr", include_str!("../i18n/fr.ftl")),
];

#[cfg(not(any(target_os = "none", toren)))]
fn main() {}

#[cfg(any(target_os = "none", toren))]
mod target {
    use libtoren::{Endpoint, startup::Startup};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let deck = crate::deck::start(start.capability("sound").map(Endpoint));
        let app = crate::player::Player::new(deck);
        toren_app::run(start, "music-player", app, &crate::TRANSLATIONS)
    }
}
