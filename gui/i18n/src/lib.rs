// SPDX-License-Identifier: MIT OR Apache-2.0
//! Translations for Toren OS programs (ADR-0033 section 6).
//!
//! Each program keeps one Project Fluent file per language (`en.ftl`,
//! `sv.ftl`, ...). This crate reads a subset of Fluent without `std`, so
//! programs can use it before the `std` port exists; the files stay valid
//! Fluent, so moving to `fluent-bundle` later changes no translation.
//!
//! The subset:
//!
//! ```ftl
//! # A comment.
//! plain = Calculator
//! greeting = Hello, { $name }!
//! long =
//!     A value on the following lines,
//!     joined with line breaks.
//! windows = { $count ->
//!     [one] One window open
//!    *[other] { $count } windows open
//! }
//! ```
//!
//! Anything else (terms, attributes, functions, string literals, nested
//! selections) is a parse error with a line number, so a file never shows
//! the wrong text silently. Leading indentation of continuation lines is
//! removed entirely.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod parse;
mod plural;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub use parse::{ErrorKind, ParseError};
pub use plural::{Plural, plural_category};

/// A message ID: the key on the left of `=` in a `.ftl` file (ADR-0006).
/// Programs get these as constants generated from their `en.ftl` by
/// [`ids_rs`], so a wrong ID does not compile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MsgId(pub &'static str);

/// An argument for a placeable or a selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Str(&'a str),
    /// An integer: selects plural categories and is formatted for the
    /// language.
    Int(i64),
}

#[derive(Debug, PartialEq)]
enum Element {
    Text(String),
    Var(String),
    Select {
        var: String,
        variants: Vec<(String, Vec<Element>)>,
        default: usize,
    },
}

#[derive(Debug)]
struct Message {
    id: String,
    pattern: Vec<Element>,
}

/// All messages of one program in one language.
#[derive(Debug)]
pub struct Bundle {
    language: String,
    messages: Vec<Message>,
}

impl Bundle {
    /// Parse a `.ftl` file. `language` is a language tag such as `sv`.
    pub fn parse(language: &str, source: &str) -> Result<Self, ParseError> {
        let mut messages: Vec<Message> = Vec::new();
        for (id, pattern) in parse::entries(source)? {
            // `entries` rejects duplicates, so the search never finds one.
            let at = messages
                .binary_search_by(|m| m.id.as_str().cmp(&id))
                .unwrap_or_else(|at| at);
            messages.insert(at, Message { id, pattern });
        }
        Ok(Self {
            language: String::from(language),
            messages,
        })
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn has(&self, id: &str) -> bool {
        self.find(id).is_some()
    }

    /// Every message ID, sorted.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.messages.iter().map(|m| m.id.as_str())
    }

    fn find(&self, id: &str) -> Option<&Message> {
        self.messages
            .binary_search_by(|m| m.id.as_str().cmp(id))
            .ok()
            .map(|at| &self.messages[at])
    }

    /// Append the message to `out`. Returns false if the message does not
    /// exist here. A missing argument is written as `{$name}`, so the gap
    /// shows instead of hiding.
    pub fn format(&self, id: &str, args: &[(&str, Value<'_>)], out: &mut String) -> bool {
        let Some(message) = self.find(id) else {
            return false;
        };
        self.write(&message.pattern, args, out);
        true
    }

    fn write(&self, pattern: &[Element], args: &[(&str, Value<'_>)], out: &mut String) {
        let arg = |name: &str| args.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        for element in pattern {
            match element {
                Element::Text(text) => out.push_str(text),
                Element::Var(name) => match arg(name) {
                    Some(Value::Str(s)) => out.push_str(s),
                    Some(Value::Int(n)) => format_integer(&self.language, n, out),
                    None => {
                        let _ = write!(out, "{{${name}}}");
                    }
                },
                Element::Select {
                    var,
                    variants,
                    default,
                } => {
                    let chosen = match arg(var) {
                        Some(Value::Str(s)) => variants.iter().position(|(key, _)| key == s),
                        Some(Value::Int(n)) => {
                            let exact = variants
                                .iter()
                                .position(|(key, _)| key.parse::<i64>().is_ok_and(|key| key == n));
                            let category = plural_category(&self.language, n).name();
                            exact.or_else(|| variants.iter().position(|(key, _)| key == category))
                        }
                        None => None,
                    };
                    self.write(&variants[chosen.unwrap_or(*default)].1, args, out);
                }
            }
        }
    }
}

/// The messages a program shows: the user's language, then English.
pub struct Localizer {
    bundles: Vec<Bundle>,
}

impl Localizer {
    /// `bundles` in order of preference; the last should be English, the
    /// source language, which must be complete.
    pub fn new(bundles: Vec<Bundle>) -> Self {
        Self { bundles }
    }

    /// Pick the user's language from a program's files: `files` holds
    /// (language tag, `.ftl` source) pairs and must include `en`.
    pub fn select(user: &str, files: &[(&str, &str)]) -> Result<Self, ParseError> {
        let mut bundles = Vec::new();
        for wanted in [primary(user), "en"] {
            if bundles.iter().any(|b: &Bundle| b.language == wanted) {
                continue;
            }
            if let Some((tag, source)) = files.iter().find(|(tag, _)| primary(tag) == wanted) {
                bundles.push(Bundle::parse(tag, source)?);
            }
        }
        Ok(Self { bundles })
    }

    /// The language of the first bundle: what the program shows.
    pub fn language(&self) -> &str {
        self.bundles.first().map_or("en", |b| b.language())
    }

    pub fn format(&self, id: MsgId, args: &[(&str, Value<'_>)]) -> String {
        let mut out = String::new();
        if !self.bundles.iter().any(|b| b.format(id.0, args, &mut out)) {
            // A missing ID shows itself rather than nothing.
            out.push_str(id.0);
        }
        out
    }

    pub fn text(&self, id: MsgId) -> String {
        self.format(id, &[])
    }
}

/// The primary language subtag: `sv` for `sv-SE`.
pub fn primary(tag: &str) -> &str {
    tag.split(['-', '_']).next().unwrap_or(tag)
}

/// The decimal separator for a language (CLDR).
pub fn decimal_separator(language: &str) -> char {
    match primary(language) {
        "sv" | "fi" | "de" | "fr" | "nb" | "nn" | "da" | "es" | "it" | "nl" | "pl" | "pt"
        | "ru" | "cs" => ',',
        _ => '.',
    }
}

/// Write an integer for a language. No grouping yet: "10000", not "10 000".
pub fn format_integer(_language: &str, n: i64, out: &mut String) {
    let _ = write!(out, "{n}");
}

/// Replace the `.` of a decimal number written in Rust's format with the
/// language's separator: "0.3" becomes "0,3" in Swedish.
pub fn localize_decimal(language: &str, number: &str) -> String {
    let separator = decimal_separator(language);
    number
        .chars()
        .map(|c| if c == '.' { separator } else { c })
        .collect()
}

/// IDs that `source` has and `translation` lacks: for tests that keep
/// translations complete.
pub fn missing<'a>(source: &'a Bundle, translation: &Bundle) -> Vec<&'a str> {
    source.ids().filter(|id| !translation.has(id)).collect()
}

/// Rust constants for every message in a program's `en.ftl`, for its
/// build script: `pub const CLEAR_ALL: MsgId = MsgId("clear-all");`.
pub fn ids_rs(source: &str) -> Result<String, ParseError> {
    let bundle = Bundle::parse("en", source)?;
    let mut out = String::from("// Generated from en.ftl. Do not edit.\n");
    for id in bundle.ids() {
        let name: String = id
            .chars()
            .map(|c| match c {
                '-' => '_',
                c => c.to_ascii_uppercase(),
            })
            .collect();
        let _ = writeln!(
            out,
            "pub const {name}: toren_i18n::MsgId = toren_i18n::MsgId(\"{id}\");"
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
