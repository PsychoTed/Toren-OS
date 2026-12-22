// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a widget shows: a translated message or explicit data (ADR-0033
//! section 6). There is deliberately no conversion from `&str`: a visible
//! text in code has to say which of the two it is.

use alloc::string::String;
use alloc::vec::Vec;
use toren_i18n::{Localizer, MsgId, Value};

/// An argument of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    Str(String),
    Int(i64),
}

impl From<i64> for Arg {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<String> for Arg {
    fn from(value: String) -> Self {
        Self::Str(value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Id(MsgId, Vec<(&'static str, Arg)>),
    Data(String),
    Decimal(String),
}

/// The text of a widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text(Kind);

impl Text {
    /// A message from the program's `.ftl` files, in the user's language.
    pub fn id(id: MsgId) -> Self {
        Self(Kind::Id(id, Vec::new()))
    }

    /// Content that is data, never translated: a number, a file name, what
    /// the user typed. A string literal here fails `tools/check-i18n.py`
    /// unless the line explains itself with `// i18n: data`.
    pub fn data(text: impl Into<String>) -> Self {
        Self(Kind::Data(text.into()))
    }

    /// A decimal number written with `.` (as Rust formats it), shown with
    /// the language's decimal separator: `0.3` reads `0,3` in Swedish.
    pub fn decimal(number: impl Into<String>) -> Self {
        Self(Kind::Decimal(number.into()))
    }

    /// Add an argument for a `{ $name }` placeable.
    pub fn with(mut self, name: &'static str, value: impl Into<Arg>) -> Self {
        if let Kind::Id(_, args) = &mut self.0 {
            args.push((name, value.into()));
        }
        self
    }

    pub(crate) fn resolve(&self, localizer: &Localizer) -> String {
        match &self.0 {
            Kind::Data(text) => text.clone(),
            Kind::Decimal(number) => toren_i18n::localize_decimal(localizer.language(), number),
            Kind::Id(id, args) => {
                let values: Vec<(&str, Value<'_>)> = args
                    .iter()
                    .map(|(name, arg)| {
                        let value = match arg {
                            Arg::Str(s) => Value::Str(s),
                            Arg::Int(n) => Value::Int(*n),
                        };
                        (*name, value)
                    })
                    .collect();
                localizer.format(*id, &values)
            }
        }
    }
}
