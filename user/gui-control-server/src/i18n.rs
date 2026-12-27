// SPDX-License-Identifier: MIT OR Apache-2.0
//! The desktop's texts in the selected language (CONTRIBUTING rule 6).
//!
//! The build script compiles `i18n/{en,sv,de,fr}.ftl` into static tables,
//! so the compositor shows translated text without a heap or a parser.
//! The language follows `locale.language` from the settings service.
#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicU8, Ordering};

include!(concat!(env!("OUT_DIR"), "/texts.rs"));

/// The order of the tables built from `i18n/`. `locale.language` offers
/// only English and Swedish so far; German and French are ready for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)] // German and French wait for `locale.language`.
pub enum Language {
    English = 0,
    Swedish = 1,
    German = 2,
    French = 3,
}

#[cfg_attr(test, allow(dead_code))]
static SELECTED: AtomicU8 = AtomicU8::new(Language::English as u8);

/// Select the language; returns true if it changed.
#[cfg_attr(test, allow(dead_code))]
pub fn select(language: Language) -> bool {
    SELECTED.swap(language as u8, Ordering::AcqRel) != language as u8
}

/// The selected language's code.
#[cfg_attr(test, allow(dead_code))]
pub fn code() -> &'static str {
    const CODES: [&str; 4] = ["en", "sv", "de", "fr"];
    let language = SELECTED.load(Ordering::Acquire);
    CODES.get(usize::from(language)).unwrap_or(&CODES[0])
}

/// The text of message `id`, or the ID itself if it does not exist (a bug
/// the unit tests catch), so a gap shows instead of hiding.
#[cfg_attr(test, allow(dead_code))]
pub fn text(id: &'static str) -> &'static str {
    text_in(SELECTED.load(Ordering::Acquire), id)
}

fn text_in(language: u8, id: &'static str) -> &'static str {
    let table = TEXTS.get(usize::from(language)).unwrap_or(&TEXTS[0]);
    IDS.binary_search(&id).map_or(id, |at| table[at])
}

/// The text of `id` in every language.
#[cfg(test)]
pub fn all(id: &'static str) -> impl Iterator<Item = &'static str> {
    (0..TEXTS.len() as u8).map(move |language| text_in(language, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_message_and_falls_back_to_the_id() {
        assert!(TEXTS.iter().all(|t| t.len() == IDS.len()));
        assert_eq!(
            text_in(Language::Swedish as u8, "menu-group-settings"),
            "Inställningar"
        );
        assert_eq!(
            text_in(Language::German as u8, "menu-group-settings"),
            "Einstellungen"
        );
        assert_eq!(text_in(9, "menu-group-settings"), "Settings");
        assert_eq!(text_in(0, "no-such-message"), "no-such-message");
    }
}
