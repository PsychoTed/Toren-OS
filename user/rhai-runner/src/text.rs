// SPDX-License-Identifier: MIT OR Apache-2.0
//! The runner's own messages, from `i18n/*.ftl` (ADR-0033 section 6, CONTRIBUTING rule 6).
//! The script's output and Rhai's error details are data and never translated.

extern crate alloc;

use alloc::string::String;
use toren_i18n::{Localizer, MsgId, Value};

const FILES: &[(&str, &str)] = &[
    ("en", include_str!("../i18n/en.ftl")),
    ("sv", include_str!("../i18n/sv.ftl")),
    ("de", include_str!("../i18n/de.ftl")),
    ("fr", include_str!("../i18n/fr.ftl")),
];

#[derive(Clone, Copy, Debug)]
pub enum Msg {
    Usage,
    NoFileService,
    NotFound,
    TooLarge,
    ReadFailed,
    NotText,
    Syntax,
    Error,
    LimitOperations,
    LimitTime,
    LimitDepth,
    LimitSize,
    LimitMemory,
}

impl Msg {
    #[cfg(test)]
    const ALL: [Msg; 13] = [
        Msg::Usage,
        Msg::NoFileService,
        Msg::NotFound,
        Msg::TooLarge,
        Msg::ReadFailed,
        Msg::NotText,
        Msg::Syntax,
        Msg::Error,
        Msg::LimitOperations,
        Msg::LimitTime,
        Msg::LimitDepth,
        Msg::LimitSize,
        Msg::LimitMemory,
    ];

    fn id(self) -> MsgId {
        MsgId(match self {
            Msg::Usage => "rhai-usage",
            Msg::NoFileService => "rhai-no-file-service",
            Msg::NotFound => "rhai-not-found",
            Msg::TooLarge => "rhai-too-large",
            Msg::ReadFailed => "rhai-read-failed",
            Msg::NotText => "rhai-not-text",
            Msg::Syntax => "rhai-syntax",
            Msg::Error => "rhai-error",
            Msg::LimitOperations => "rhai-limit-operations",
            Msg::LimitTime => "rhai-limit-time",
            Msg::LimitDepth => "rhai-limit-depth",
            Msg::LimitSize => "rhai-limit-size",
            Msg::LimitMemory => "rhai-limit-memory",
        })
    }
}

/// The messages in the user's language (`lang=` from the shell), English where one is missing.
pub struct Texts(Localizer);

impl Texts {
    /// `None` only if a file does not parse, which the host tests rule out.
    pub fn new(lang: &str) -> Option<Self> {
        Localizer::select(lang, FILES).ok().map(Texts)
    }

    pub fn text(&self, msg: Msg) -> String {
        self.0.text(msg.id())
    }

    pub fn format(&self, msg: Msg, args: &[(&str, Value<'_>)]) -> String {
        self.0.format(msg.id(), args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_i18n::Bundle;

    #[test]
    fn every_file_parses_and_every_message_exists() {
        let en = Bundle::parse("en", FILES[0].1).unwrap();
        for (lang, source) in FILES {
            let bundle = Bundle::parse(lang, source).unwrap();
            for msg in Msg::ALL {
                assert!(bundle.has(msg.id().0), "{lang}: {msg:?}");
            }
            assert_eq!(
                bundle.ids().count(),
                en.ids().count(),
                "{lang}: unused or extra IDs"
            );
        }
    }

    #[test]
    fn formats_in_the_users_language() {
        let sv = Texts::new("sv-SE").unwrap();
        let text = sv.format(
            Msg::Syntax,
            &[
                ("file", Value::Str("/a.rhai")),
                ("line", Value::Int(2)),
                ("column", Value::Int(5)),
                ("detail", Value::Str("x")),
            ],
        );
        assert_eq!(text, "/a.rhai, rad 2, kolumn 5: syntaxfel: x");
        assert_eq!(
            Texts::new("xx").unwrap().text(Msg::Usage),
            "Usage: rhai <file> [arguments]"
        );
    }
}
