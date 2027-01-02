// SPDX-License-Identifier: MIT OR Apache-2.0
//! The apps that somebody can install, as text that a program can hand to another: `toren-packages` writes it, the window of
//! the app library reads it, and both search it here (ADR-0065).
//!
//! Each line has one fact: `key`, `key value` or `key.language value`. An app begins with `app` and its id. Unknown lines are
//! passed over.
//!
//! Names and descriptions are the words of the apps' makers, and nobody has checked that they are true.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
#![cfg_attr(test, allow(clippy::arithmetic_side_effects, clippy::indexing_slicing))]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Display;

pub mod icons;
#[cfg(test)]
mod tests;

/// Of a description.
pub const PARAGRAPH: &str = "paragraph";
pub const ITEM: &str = "item";
pub const HEADING: &str = "heading";
/// About the app, from the list of apps.
pub const VERIFIED: &str = "verified";
pub const OVER: &str = "over";
pub const INCOMPLETE: &str = "incomplete";
pub const SIZE: &str = "size";
pub const DOWNLOAD: &str = "download";
/// Of one that is installed.
pub const VERSION: &str = "version";
pub const OUTDATED: &str = "outdated";
/// Besides [`OUTDATED`]: all there is to fetch is the user's language.
pub const ONLY_LANGUAGE: &str = "only-language";
pub const RUNTIME: &str = "runtime";
/// Of one that is not installed yet, but will be by itself: why it did not come so far, as the service's state says it, or 0.
pub const WAITS: &str = "waits";
pub const RUNTIME_SIZE: &str = "runtime-size";
pub const RUNTIME_DOWNLOAD: &str = "runtime-download";
pub const ASKS: &str = "asks";

/// What an app can ask for that matters to the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    /// The internet, which it gets.
    Network,
    /// The user's files.
    Files,
    /// Windows by X11, and not in another way too.
    X11,
    /// Devices other than the graphics card.
    Devices,
    /// The system's D-Bus.
    SystemBus,
}

impl Wish {
    pub const ALL: [Self; 5] = [
        Wish::Network,
        Wish::Files,
        Wish::X11,
        Wish::Devices,
        Wish::SystemBus,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Wish::Network => "network",
            Wish::Files => "files",
            Wish::X11 => "x11",
            Wish::Devices => "devices",
            Wish::SystemBus => "system-bus",
        }
    }
}

/// Begins an app.
pub fn begin(out: &mut String, id: &str) {
    out.push_str("app ");
    push_clean(out, id);
    out.push('\n');
}

/// Writes a line. The value can be a stranger's: it stays in the line, without what nobody sees.
pub fn write(out: &mut String, key: &str, value: impl Display) {
    out.push_str(key);
    out.push(' ');
    push_clean(out, &value.to_string());
    out.push('\n');
}

/// `text` in one line, with one space where it has several, and without the characters that nobody sees or that turn the
/// direction of what comes after them.
pub fn push_clean(out: &mut String, text: &str) {
    let start = out.len();
    for word in text.split_whitespace() {
        let mut letters = word.chars().filter(|c| is_shown(*c)).peekable();
        if letters.peek().is_some() {
            if out.len() != start {
                out.push(' ');
            }
            out.extend(letters);
        }
    }
}

fn is_shown(c: char) -> bool {
    let is_hidden = matches!(c, '\u{ad}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}');
    !c.is_control() && !is_hidden
}

/// All apps in `text`.
pub fn apps(text: &str) -> impl Iterator<Item = About<'_>> {
    let mut rest = text;
    core::iter::from_fn(move || {
        let (id, after) = rest.strip_prefix("app ")?.split_once('\n')?;
        let end = after
            .find("\napp ")
            .map_or(after.len(), |end| end.saturating_add(1));
        // One of which nothing is said.
        let end = if after.starts_with("app ") { 0 } else { end };
        let (lines, next) = after.split_at(end);
        rest = next;
        Some(About { id, lines })
    })
}

/// The app that [`About::place`] said is there.
pub fn at(text: &str, place: usize) -> Option<About<'_>> {
    apps(text.get(place..)?).next()
}

/// The apps that have to do with every word of `text`, the likeliest first. In capitals or not.
pub fn find<'a>(
    apps: impl IntoIterator<Item = About<'a>>,
    text: &str,
    language: &str,
) -> Vec<About<'a>> {
    let text = text.to_lowercase();
    let words: Vec<_> = text.split_whitespace().collect();
    let ranked = apps
        .into_iter()
        .filter_map(|app| Some((distance(&app, &words, language)?, app)));
    let mut ranked: Vec<_> = ranked.collect();
    // Those that are as near stay in their order.
    ranked.sort_by_key(|(far, _)| *far);
    ranked.into_iter().map(|(_, app)| app).collect()
}

/// What is said about one app. `language` is `sv` or the like, and English is used where the app has none for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct About<'a> {
    pub id: &'a str,
    lines: &'a str,
}

/// A part of a description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block<'a> {
    Paragraph(&'a str),
    /// Of a list.
    Item(&'a str),
    Heading(&'a str),
}

impl<'a> About<'a> {
    /// An app of which nothing is known but its id.
    pub fn nothing(id: &'a str) -> Self {
        About { id, lines: "" }
    }

    /// Where it is in `text`, which it was read from.
    pub fn place(&self, text: &str) -> Option<usize> {
        let id = self.id.as_ptr().addr();
        let from_start = id.checked_sub(text.as_ptr().addr())?;
        from_start.checked_sub("app ".len())
    }

    /// All that is said, to be written down again.
    pub fn lines(&self) -> &'a str {
        self.lines
    }

    /// Flathub knows who publishes it. Not a promise that it is safe.
    pub fn is_verified(&self) -> bool {
        self.has(VERIFIED)
    }

    /// Why nobody looks after it any more.
    pub fn over(&self) -> Option<&'a str> {
        self.text(OVER, "")
    }

    /// Whether it downloads the rest of itself from its maker, which Toren does not do.
    pub fn is_incomplete(&self) -> bool {
        self.has(INCOMPLETE)
    }

    /// Bytes on the disk, without the runtime. What the server says.
    pub fn size(&self) -> u64 {
        self.number(SIZE)
    }

    /// Bytes to fetch, without the runtime.
    pub fn download(&self) -> u64 {
        self.number(DOWNLOAD)
    }

    /// What it runs on, such as `org.gnome.Platform/x86_64/51`, which several apps share, with its size and what there is
    /// to fetch.
    pub fn runtime(&self) -> Option<(&'a str, u64, u64)> {
        let name = self.text(RUNTIME, "")?;
        Some((
            name,
            self.number(RUNTIME_SIZE),
            self.number(RUNTIME_DOWNLOAD),
        ))
    }

    /// The one that is installed.
    pub fn version(&self) -> Option<&'a str> {
        self.text(VERSION, "")
    }

    /// Whether there is a newer version of an installed app or of what it runs on, and how much there is to fetch.
    pub fn outdated(&self) -> Option<u64> {
        self.text(OUTDATED, "")?.parse().ok()
    }

    /// Whether that is no newer version, but only what the app says in the user's language.
    pub fn lacks_only_language(&self) -> bool {
        self.has(ONLY_LANGUAGE)
    }

    /// Whether it is still to be installed by itself ([`WAITS`]).
    pub fn waits(&self) -> Option<u32> {
        self.text(WAITS, "")?.parse().ok()
    }

    /// Whether it asks for it. Toren decides what it gets.
    pub fn asks(&self, wish: Wish) -> bool {
        self.all(ASKS, "").any(|asked| asked == wish.key())
    }

    fn has(&self, key: &str) -> bool {
        self.lines.lines().any(|line| line == key)
    }

    fn number(&self, key: &str) -> u64 {
        self.text(key, "").and_then(|n| n.parse().ok()).unwrap_or(0)
    }

    pub fn name(&self, language: &str) -> Option<&'a str> {
        self.text("name", language)
    }

    /// One line.
    pub fn summary(&self, language: &str) -> Option<&'a str> {
        self.text("summary", language)
    }

    /// Who says that they made it. Not what makes an app verified.
    pub fn developer(&self, language: &str) -> Option<&'a str> {
        self.text("developer", language)
    }

    /// In the form of SPDX: `GPL-3.0-or-later AND MIT`.
    pub fn licence(&self) -> Option<&'a str> {
        self.text("licence", "")
    }

    /// How Flathub knows the publisher: a site of theirs, or a name and where they sign in with it.
    /// `None` if it does not.
    pub fn publisher(&self) -> Option<(&'a str, Option<&'a str>)> {
        // The app's own text could claim it too.
        if !self.is_verified() {
            return None;
        }
        let site = self.text("site", "").map(|site| (site, None));
        site.or_else(|| Some((self.text("login", "")?, self.text("provider", ""))))
    }

    /// Words of a fixed list: `Game`, `Office`.
    pub fn categories(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.all("category", "")
    }

    /// Other words to find it by, in English and in `language`.
    pub fn keywords<'l>(&self, language: &'l str) -> impl Iterator<Item = &'a str> + use<'a, 'l> {
        let own = (!language.is_empty()).then(|| self.all("keyword", language));
        self.all("keyword", "").chain(own.into_iter().flatten())
    }

    pub fn description(&self, language: &str) -> Vec<Block<'a>> {
        let read = |language: &str| {
            let blocks = self.lines.lines().filter_map(|line| {
                let (key, text) = line.split_once(' ')?;
                let (key, of) = key.split_once('.').unwrap_or((key, ""));
                match key {
                    _ if of != language => None,
                    PARAGRAPH => Some(Block::Paragraph(text)),
                    ITEM => Some(Block::Item(text)),
                    HEADING => Some(Block::Heading(text)),
                    _ => None,
                }
            });
            blocks.collect::<Vec<_>>()
        };
        let own = read(language);
        if own.is_empty() { read("") } else { own }
    }

    fn text(&self, key: &str, language: &str) -> Option<&'a str> {
        let own = self.all(key, language).next();
        own.or_else(|| self.all(key, "").next())
    }

    fn all<'k>(
        &self,
        key: &'k str,
        language: &'k str,
    ) -> impl Iterator<Item = &'a str> + use<'a, 'k> {
        self.lines.lines().filter_map(move |line| {
            let rest = line.strip_prefix(key)?;
            let rest = match language {
                "" => rest,
                _ => rest.strip_prefix('.')?.strip_prefix(language)?,
            };
            rest.strip_prefix(' ')
        })
    }
}

/// How far an app is from what somebody looks for. `None`: it has nothing to do with one of the words.
fn distance(about: &About<'_>, words: &[&str], language: &str) -> Option<usize> {
    let lower = |text: Option<&str>| text.unwrap_or_default().to_lowercase();
    // Many know an app by its English name.
    let names = [lower(about.name(language)), lower(about.name(""))];
    let summary = lower(about.summary(language));
    let id = about.id.to_lowercase();
    let mut far = 0usize;
    for word in words {
        let begins = |text: &str| text.split(is_between).any(|part| part.starts_with(word));
        let is_keyword = || about.keywords(language).any(|k| begins(&k.to_lowercase()));
        let one = if names.iter().any(|name| name == word) {
            0
        } else if names.iter().any(|name| begins(name)) {
            1
        } else if names.iter().any(|name| name.contains(word)) {
            2
        } else if id.contains(word) {
            3
        } else if is_keyword() {
            4
        } else if summary.contains(word) {
            5
        } else {
            return None;
        };
        far = far.saturating_add(one);
    }
    Some(far)
}

fn is_between(c: char) -> bool {
    !c.is_alphanumeric()
}
