// SPDX-License-Identifier: MIT OR Apache-2.0
//! What people read about the apps: names, summaries, descriptions. Flathub has it in one AppStream file for all apps, 54 MB
//! of XML that is mostly screenshots, old versions and other languages. [`Condenser`] keeps the few megabytes that Toren
//! shows, in the form that `toren-shelf` reads.
//!
//! The last line has the checksum of all others.
//!
//! The words are the apps' makers' own. Nobody has checked that they are true, and what could confuse a screen is left out.

use crate::xml::{self, Event, Tag};
use crate::{Checksum, Error, Result};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_shelf::{HEADING, ITEM, PARAGRAPH};

/// Besides English, which is what an app has if it has no other. Those of Toren's own texts.
const LANGUAGES: [&str; 3] = ["de", "fr", "sv"];
/// All apps together have 5 MB, and the longest 20 KB.
const MOST: usize = 64 << 20;
const APP_MAX: usize = 128 * 1024;
const DEPTH: usize = 32;
const BAD: Error = Error::Malformed("catalogue");
const COMPONENT: &str = "/components/component";
const LAST: &str = "sha256 ";

/// Makes the short form out of Flathub's file as it comes.
pub struct Condenser {
    xml: xml::Reader,
    state: State,
}

impl Default for Condenser {
    fn default() -> Self {
        Condenser {
            xml: xml::Reader::new(),
            state: State::default(),
        }
    }
}

impl Condenser {
    pub fn push(&mut self, data: &[u8]) -> Result<()> {
        let state = &mut self.state;
        self.xml.push(data, |event| match event {
            Event::Start(tag) => state.start(&tag),
            Event::End(name) => state.end(name),
            Event::Text(text) => {
                if state.ignored == 0 && state.text.len() < APP_MAX {
                    state.text.push_str(text);
                }
                Ok(())
            }
        })
    }

    pub fn finish(self) -> Result<String> {
        let all = self.state.all;
        if !self.xml.is_done() || !self.state.path.is_empty() || all.is_empty() {
            return Err(BAD);
        }
        Ok(seal(all))
    }
}

#[derive(Default)]
struct State {
    all: String,
    /// `/components/component/name`. Only elements that are read.
    path: String,
    /// How deep we are in an element that is not.
    ignored: usize,
    /// What the element has said so far.
    text: String,
    /// `.sv` or nothing.
    language: &'static str,
    /// The `key` of a `value`.
    key: &'static str,
    /// Of the app: its id, its lines and what they are about.
    id: Option<String>,
    lines: String,
    seen: Vec<(&'static str, &'static str)>,
}

impl State {
    fn start(&mut self, tag: &Tag<'_>) -> Result<()> {
        if self.ignored != 0 || !self.enter(tag) {
            self.ignored = self.ignored.saturating_add(1);
        } else if self.path.matches('/').count() > DEPTH {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    /// Whether the element is one that is read.
    fn enter(&mut self, tag: &Tag<'_>) -> bool {
        let length = self.path.len();
        self.path.push('/');
        self.path.push_str(tag.name);
        let is_read = self.is_read(tag);
        if !is_read {
            self.path.truncate(length);
        }
        is_read
    }

    fn is_read(&mut self, tag: &Tag<'_>) -> bool {
        let language = tag.get("xml:lang");
        let Some(inside) = self.path.strip_prefix(COMPONENT) else {
            return self.path == "/components";
        };
        let about = match inside {
            "" => {
                self.id = None;
                self.lines.clear();
                self.seen.clear();
                return true;
            }
            "/name" => "name",
            "/summary" => "summary",
            "/description" => "description",
            "/keywords" => "keyword",
            "/developer/name" | "/developer_name" => "developer",
            "/project_license" => "licence",
            "/categories" | "/custom" | "/developer" => return true,
            "/bundle" => {
                self.text.clear();
                return tag.get("type").is_some_and(|kind| kind == "flatpak");
            }
            "/categories/category" | "/keywords/keyword" => {
                self.text.clear();
                return language.is_none();
            }
            "/custom/value" => {
                self.text.clear();
                self.key = match tag.get("key").as_deref() {
                    Some("flathub::verification::website") => "site",
                    Some("flathub::verification::login_name") => "login",
                    Some("flathub::verification::login_provider") => "provider",
                    _ => return false,
                };
                return true;
            }
            _ => {
                if inside.starts_with("/description/") && language.is_none() {
                    if block(tag.name).is_some() {
                        // An item can have a list of its own after its text.
                        self.line(PARAGRAPH);
                    }
                    return true;
                }
                return false;
            }
        };
        self.text.clear();
        self.language = match language {
            None => "",
            Some(name) => {
                let base = name.split(['-', '_', '@']).next().unwrap_or_default();
                let known = LANGUAGES.iter().find(|known| **known == base);
                let Some(known) = known else { return false };
                known
            }
        };
        // The first counts: some have one for `de` and one for `de-CH`.
        let new = !self.seen.contains(&(about, self.language));
        self.seen.push((about, self.language));
        new
    }

    fn end(&mut self, name: &str) -> Result<()> {
        if let Some(ignored) = self.ignored.checked_sub(1) {
            self.ignored = ignored;
            return Ok(());
        }
        let above = self.path.strip_suffix(name);
        let above = above.and_then(|p| p.strip_suffix('/')).ok_or(BAD)?;
        let above = above.len();
        match self.path.strip_prefix(COMPONENT) {
            Some("") => {
                if let Some(id) = self.id.take() {
                    toren_shelf::begin(&mut self.all, &id);
                    self.all.push_str(&self.lines);
                    if self.all.len() > MOST {
                        return Err(Error::TooLarge);
                    }
                }
            }
            Some("/name") => self.line("name"),
            Some("/summary") => self.line("summary"),
            Some("/developer/name" | "/developer_name") => self.line("developer"),
            Some("/project_license") => self.line("licence"),
            Some("/keywords/keyword") => self.line("keyword"),
            Some("/categories/category") => {
                self.language = "";
                self.line("category");
            }
            Some("/custom/value") => {
                self.language = "";
                self.line(self.key);
            }
            Some("/bundle") => self.id = crate::summary::app_id(self.text.trim()).map(String::from),
            Some(inside) if inside.starts_with("/description/") => {
                if let Some(block) = block(name) {
                    self.line(block);
                }
            }
            _ => {}
        }
        self.path.truncate(above);
        Ok(())
    }

    /// Writes down what the element said, if it said something.
    fn line(&mut self, key: &str) {
        let start = self.lines.len();
        self.lines.push_str(key);
        if !self.language.is_empty() {
            self.lines.push('.');
            self.lines.push_str(self.language);
        }
        self.lines.push(' ');
        let empty = self.lines.len();
        toren_shelf::push_clean(&mut self.lines, &self.text);
        if self.lines.len() == empty || self.lines.len() > APP_MAX {
            self.lines.truncate(start);
        } else {
            self.lines.push('\n');
        }
        self.text.clear();
    }
}

fn block(name: &str) -> Option<&'static str> {
    match name {
        "p" => Some(PARAGRAPH),
        "li" => Some(ITEM),
        "heading" => Some(HEADING),
        _ => None,
    }
}

/// Adds a last line, by which [`whole`] sees that all of a text is there.
pub fn seal(mut text: String) -> String {
    let checksum = Checksum::of(text.as_bytes());
    text.push_str(&format!("{LAST}{checksum}\n"));
    text
}

/// What [`seal`] got. Refuses a text that was not written whole.
pub fn whole(data: &[u8]) -> Result<&str> {
    let text = core::str::from_utf8(data).map_err(|_| BAD)?;
    let (text, checksum) = text.rsplit_once(LAST).ok_or(BAD)?;
    if format!("{}\n", Checksum::of(text.as_bytes())) != checksum {
        return Err(Error::Checksum);
    }
    Ok(text)
}
