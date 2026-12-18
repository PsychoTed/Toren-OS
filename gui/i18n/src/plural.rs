// SPDX-License-Identifier: MIT OR Apache-2.0
//! CLDR cardinal plural categories for integers, for the languages Toren
//! ships. A language not listed here uses `other` for every number; its
//! translators can still match exact numbers (`[0]`, `[1]`).

use crate::primary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plural {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl Plural {
    /// The variant key a `.ftl` file uses for this category.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }
}

/// The category of an integer `n` in `language` (CLDR rules for integers,
/// where the visible fraction digits v = 0).
pub fn plural_category(language: &str, n: i64) -> Plural {
    let i = n.unsigned_abs();
    match primary(language) {
        // one: i = 1 and v = 0
        "en" | "sv" | "de" | "nl" | "nb" | "nn" | "da" | "fi" | "et" => {
            if i == 1 {
                Plural::One
            } else {
                Plural::Other
            }
        }
        // one: i = 1 (French and Portuguese: i = 0,1); many: whole millions
        "es" | "it" | "fr" | "pt" => {
            let one = if matches!(primary(language), "fr" | "pt") {
                i <= 1
            } else {
                i == 1
            };
            if one {
                Plural::One
            } else if i != 0 && i.is_multiple_of(1_000_000) {
                Plural::Many
            } else {
                Plural::Other
            }
        }
        // one: i % 10 = 1 and i % 100 != 11; few: 2..4 not 12..14; else many
        "ru" | "uk" => {
            let (m10, m100) = (i % 10, i % 100);
            if m10 == 1 && m100 != 11 {
                Plural::One
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                Plural::Few
            } else {
                Plural::Many
            }
        }
        // one: i = 1; few: 2..4 not 12..14; else many
        "pl" => {
            let (m10, m100) = (i % 10, i % 100);
            if i == 1 {
                Plural::One
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                Plural::Few
            } else {
                Plural::Many
            }
        }
        _ => Plural::Other,
    }
}
