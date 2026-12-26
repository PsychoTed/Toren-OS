// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reads XML in pieces, as they come. As much of it as a list of apps needs: elements, attributes and text.

use crate::{Error, Result};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

const BAD: Error = Error::Malformed("XML");
/// The longest honest tag has some hundred bytes.
const TAG_MAX: usize = 64 * 1024;
/// The rest of a longer text is left out.
const TEXT_MAX: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event<'a> {
    Start(Tag<'a>),
    End(&'a str),
    /// Never empty. One text can come as several.
    Text(&'a str),
}

/// What stands between `<name` and `>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tag<'a> {
    pub name: &'a str,
    attributes: &'a str,
}

impl<'a> Tag<'a> {
    pub fn get(&self, wanted: &str) -> Option<Cow<'a, str>> {
        let mut rest = self.attributes;
        loop {
            let (name, after) = rest.split_once('=')?;
            let after = after.trim_ascii_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (value, after) = after.get(1..)?.split_once(quote)?;
            if name.trim_ascii() == wanted {
                return Some(decode(value));
            }
            rest = after;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inside {
    Text,
    /// With the quote that is open.
    Tag(Option<u8>),
    /// `<!--` to `-->`.
    Comment,
    /// `<![CDATA[` to `]]>`.
    Plain,
}

pub(crate) struct Reader {
    inside: Inside,
    /// The text or the tag so far, without its `<`.
    had: Vec<u8>,
}

impl Reader {
    pub fn new() -> Self {
        Reader {
            inside: Inside::Text,
            had: Vec::new(),
        }
    }

    pub fn push(
        &mut self,
        mut data: &[u8],
        mut give: impl FnMut(Event<'_>) -> Result<()>,
    ) -> Result<()> {
        while let Some((&byte, after)) = data.split_first() {
            if self.inside == Inside::Text {
                let end = data.iter().position(|b| *b == b'<');
                let (text, rest) = data.split_at(end.unwrap_or(data.len()));
                let room = TEXT_MAX.saturating_sub(self.had.len());
                self.had.extend_from_slice(text.get(..room).unwrap_or(text));
                if end.is_some() {
                    self.text(false, &mut give)?;
                    self.inside = Inside::Tag(None);
                    data = rest.get(1..).unwrap_or_default();
                    continue;
                }
                return Ok(());
            }
            self.had.push(byte);
            data = after;
            match self.inside {
                Inside::Tag(None) if self.had == b"!--" => self.inside = Inside::Comment,
                Inside::Tag(None) if self.had == b"![CDATA[" => {
                    self.had.clear();
                    self.inside = Inside::Plain;
                }
                Inside::Tag(None) if byte == b'>' => {
                    self.had.pop();
                    self.tag(&mut give)?;
                }
                Inside::Tag(None) if matches!(byte, b'"' | b'\'') => {
                    self.inside = Inside::Tag(Some(byte));
                }
                Inside::Tag(Some(quote)) if byte == quote => self.inside = Inside::Tag(None),
                // The start's own two lines do not count for the end.
                Inside::Comment if self.had.len() > 5 && self.had.ends_with(b"-->") => {
                    self.had.clear();
                    self.inside = Inside::Text;
                }
                Inside::Plain if self.had.ends_with(b"]]>") => {
                    self.had.truncate(self.had.len().saturating_sub(3));
                    self.text(true, &mut give)?;
                    self.inside = Inside::Text;
                }
                _ if self.had.len() > TAG_MAX => return Err(Error::TooLarge),
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether all of it has come: nothing is open but text.
    pub fn is_done(&self) -> bool {
        self.inside == Inside::Text
    }

    fn text(
        &mut self,
        is_plain: bool,
        give: &mut impl FnMut(Event<'_>) -> Result<()>,
    ) -> Result<()> {
        // A text that was cut off can end inside a character.
        let text = String::from_utf8_lossy(&self.had);
        if !text.is_empty() {
            let text = if is_plain {
                text
            } else {
                decode(&text).into_owned().into()
            };
            give(Event::Text(&text))?;
        }
        self.had.clear();
        Ok(())
    }

    fn tag(&mut self, give: &mut impl FnMut(Event<'_>) -> Result<()>) -> Result<()> {
        let tag = core::str::from_utf8(&self.had).map_err(|_| BAD)?;
        if let Some(name) = tag.strip_prefix('/') {
            give(Event::End(name.trim_ascii_end()))?;
        } else if tag.starts_with('!') {
            // Definitions, which can make a small file into gigabytes.
            return Err(Error::Unsupported("XML with definitions"));
        } else if !tag.starts_with('?') {
            let open = tag.strip_suffix('/').unwrap_or(tag);
            let end = open.find(|c: char| c.is_ascii_whitespace());
            let (name, attributes) = open.split_at(end.unwrap_or(open.len()));
            if name.is_empty() {
                return Err(BAD);
            }
            give(Event::Start(Tag { name, attributes }))?;
            if open.len() != tag.len() {
                give(Event::End(name))?;
            }
        }
        self.had.clear();
        self.inside = Inside::Text;
        Ok(())
    }
}

/// Puts characters in the place of `&amp;` and its like. One that is unknown stays as it is.
fn decode(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split('&');
    out.extend(parts.next());
    for part in parts {
        let known = part
            .split_once(';')
            .and_then(|(name, rest)| Some((character(name)?, rest)));
        if let Some((character, rest)) = known {
            out.push(character);
            out.push_str(rest);
        } else {
            out.push('&');
            out.push_str(part);
        }
    }
    out.into()
}

fn character(name: &str) -> Option<char> {
    match name {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        _ => {}
    }
    let number = name.strip_prefix('#')?;
    let number = match number.strip_prefix('x') {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => number.parse(),
    };
    char::from_u32(number.ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn read(text: &[u8], piece: usize) -> Result<Vec<String>> {
        let mut reader = Reader::new();
        let mut out = Vec::new();
        for piece in text.chunks(piece) {
            reader.push(piece, |event| {
                out.push(match event {
                    Event::Start(tag) => format!("<{} {:?}", tag.name, tag.get("a")),
                    Event::End(name) => format!(">{name}"),
                    Event::Text(text) => text.into(),
                });
                Ok(())
            })?;
        }
        if reader.is_done() { Ok(out) } else { Err(BAD) }
    }

    #[test]
    fn everything_that_can_stand_in_it() {
        let text = "<?xml version='1.0'?><x b = 'a=\"1\"' a=\"2 &gt; > 1\"><!-- <y> --><!----><y/>\
            å &amp;&#229;&#xE5;&what; & <![CDATA[<z> &amp;]]></x>";
        let wanted = [
            "<x Some(\"2 > 1\")".replace("2 >", "2 > >"),
            "<y None".into(),
            ">y".into(),
            "å &åå&what; & ".into(),
            "<z> &amp;".into(),
            ">x".into(),
        ];
        for piece in 1..text.len() {
            assert_eq!(read(text.as_bytes(), piece).unwrap(), wanted, "{piece}");
        }
    }

    #[test]
    fn what_it_refuses() {
        let long = format!("<{}", "x".repeat(TAG_MAX + 1));
        for (text, error) in [
            ("<!DOCTYPE x>", Error::Unsupported("XML with definitions")),
            ("< x>", BAD),
            ("<x", BAD),
            (&long, Error::TooLarge),
        ] {
            assert_eq!(read(text.as_bytes(), 1000), Err(error));
        }
        let long = format!("{}<x>", "å".repeat(TEXT_MAX));
        assert_eq!(read(long.as_bytes(), 1000).unwrap()[0].len(), TEXT_MAX);
    }

    proptest! {
        #[test]
        fn pieces_make_no_difference(text in "[<>/!a='\"&;\\-\\[\\]CDAT ]{0,60}", piece in 1usize..9) {
            prop_assert_eq!(read(text.as_bytes(), piece), read(text.as_bytes(), 1000));
        }
    }
}
