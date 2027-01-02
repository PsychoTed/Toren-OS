// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the window says about one app.

use crate::ids;
use crate::library::{Msg, room};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use toren_gui::app::{Align, Element, MsgId, Role, Text, label, row};
use toren_shelf::{About, Block, Wish};

/// How many letters of a description are in one line. The list does not break lines itself, and this fits in the
/// narrowest window.
const LETTERS: usize = 96;

/// What an app can ask for, and what comes of it on Toren.
const WISHES: [(Wish, MsgId, Role); 5] = [
    (Wish::Network, ids::ASKS_INTERNET, Role::Text),
    (Wish::Files, ids::ASKS_FILES, Role::Text),
    (Wish::X11, ids::ASKS_X11, Role::Warning),
    (Wish::Devices, ids::ASKS_DEVICES, Role::Text),
    (Wish::SystemBus, ids::ASKS_SYSTEM, Role::Text),
];

pub struct Line {
    text: String,
    /// Instead of `text`.
    id: Option<Text>,
    role: Role,
}

impl Line {
    fn data(text: impl Into<String>) -> Self {
        Line {
            text: text.into(),
            id: None,
            role: Role::Text,
        }
    }

    fn id(text: Text, role: Role) -> Self {
        Line {
            text: String::new(),
            id: Some(text),
            role,
        }
    }

    pub fn element<'a>(&self) -> Element<'a, Msg> {
        let text = self.id.clone();
        let text = text.unwrap_or_else(|| Text::data(self.text.clone())); // i18n: data (the app's own words)
        let text = label(text).align(Align::Start).color(self.role);
        row(alloc::vec![room(10), text.truncate().fill(), room(12)])
    }
}

/// Who publishes the app, as far as Flathub knows.
pub fn publisher(app: &About<'_>) -> (Text, Role) {
    let text = match app.publisher() {
        Some((who, None)) => Text::id(ids::PUBLISHER).with("who", String::from(who)),
        Some((who, Some(place))) => Text::id(ids::PUBLISHER_LOGIN)
            .with("who", String::from(who))
            .with("place", String::from(place)),
        None if app.is_verified() => Text::id(ids::PUBLISHER_NO_NAME),
        None => return (Text::id(ids::PUBLISHER_NOT_CONFIRMED), Role::Warning),
    };
    // Not the colour of what is fine: it says who, and no more.
    (text, Role::Text)
}

/// Everything that scrolls. `installed`: the app as it is installed. `has_runtime`: what it runs on is there already.
pub fn lines(
    app: &About<'_>,
    installed: Option<&About<'_>>,
    has_runtime: bool,
    language: &str,
) -> Vec<Line> {
    let mut lines = Vec::new();
    let gap = |lines: &mut Vec<Line>| lines.push(Line::data(""));
    let fact = |id, name, value: &str| {
        Line::id(Text::id(id).with(name, String::from(value)), Role::TextDim)
    };
    if let Some((app, bytes)) = installed.and_then(|app| Some((app, app.outdated()?))) {
        let what = match app.lacks_only_language() {
            true => ids::TRANSLATION,
            false => ids::NEWER,
        };
        let text = Text::id(what).with("fetch", mb(bytes));
        lines.push(Line::id(text, Role::Accent));
    }
    if app.is_incomplete() {
        lines.push(Line::id(Text::id(ids::CANNOT_INSTALL), Role::Warning));
    }
    if let Some(why) = app.over() {
        lines.push(Line::id(Text::id(ids::OVER), Role::Warning));
        // Flathub's words, or the publisher's.
        wrap(&mut lines, why, "", "");
    }
    if !lines.is_empty() {
        gap(&mut lines);
    }
    if let Some(summary) = app.summary(language) {
        wrap(&mut lines, summary, "", "");
        for line in &mut lines {
            if line.id.is_none() {
                line.role = Role::TextBright;
            }
        }
        gap(&mut lines);
    }
    let description = app.description(language);
    for block in &description {
        match block {
            Block::Paragraph(text) => {
                wrap(&mut lines, text, "", "");
                gap(&mut lines);
            }
            Block::Item(text) => wrap(&mut lines, text, "•  ", "    "),
            Block::Heading(text) => {
                gap_before(&mut lines);
                wrap(&mut lines, text, "", "");
                if let Some(line) = lines.last_mut() {
                    line.role = Role::TextBright;
                }
            }
        }
    }
    gap_before(&mut lines);
    if app.version().is_none() {
        lines.push(Line::id(Text::id(ids::ASKS), Role::TextBright));
        let mut asks_nothing = true;
        for (wish, id, role) in WISHES {
            if app.asks(wish) {
                lines.push(Line::id(Text::id(id), role));
                asks_nothing = false;
            }
        }
        if asks_nothing {
            lines.push(Line::id(Text::id(ids::ASKS_NOTHING), Role::Text));
        }
        gap(&mut lines);
        let sizes = |id, download, size| {
            let text = Text::id(id)
                .with("fetch", mb(download))
                .with("size", mb(size));
            Line::id(text, Role::TextDim)
        };
        lines.push(sizes(ids::SIZES, app.download(), app.size()));
        match app.runtime() {
            Some(_) if has_runtime => {
                lines.push(Line::id(Text::id(ids::RUNTIME_THERE), Role::TextDim));
            }
            Some((_, size, download)) => {
                lines.push(sizes(ids::RUNTIME_SIZES, download, size));
            }
            None => {}
        }
    }
    if let Some(who) = app.developer(language) {
        lines.push(fact(ids::DEVELOPER, "who", who));
    }
    if let Some(licence) = app.licence() {
        lines.push(fact(ids::LICENCE, "licence", licence));
    }
    lines.push(fact(ids::ID, "id", app.id));
    if let Some(version) = installed.and_then(About::version) {
        // As much as tells two versions apart.
        let short = version.get(..12).unwrap_or(version);
        lines.push(fact(ids::VERSION, "version", short));
    }
    lines
}

fn mb(bytes: u64) -> i64 {
    i64::try_from(bytes.div_ceil(1_000_000)).unwrap_or(i64::MAX)
}

/// An empty line, unless there is one or nothing at all.
fn gap_before(lines: &mut Vec<Line>) {
    let is_gap = |line: &Line| line.id.is_none() && line.text.is_empty();
    if lines.last().is_some_and(|last| !is_gap(last)) {
        lines.push(Line::data(""));
    }
}

/// Adds `text` in as many lines as it takes, the first after `first` and the others after `next`.
fn wrap(lines: &mut Vec<Line>, text: &str, first: &str, next: &str) {
    let mut line = first.to_string();
    let mut length = line.chars().count();
    let mut is_new = true;
    let mut end = |line: &mut String| {
        lines.push(Line::data(core::mem::replace(line, next.to_string())));
        next.chars().count()
    };
    for word in text.split(' ') {
        let letters: Vec<char> = word.chars().collect();
        if !is_new && length.saturating_add(letters.len()) >= LETTERS {
            length = end(&mut line);
            is_new = true;
        }
        if !is_new {
            line.push(' ');
            length = length.saturating_add(1);
        }
        // A long address, or a language without spaces.
        for part in letters.chunks(LETTERS) {
            if part.len() < letters.len() && !is_new {
                length = end(&mut line);
            }
            line.extend(part);
            length = length.saturating_add(part.len());
            is_new = false;
        }
    }
    if !is_new {
        end(&mut line);
    }
}
