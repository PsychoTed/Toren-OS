// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an app says about itself and wants to have. A wish is not a right: Toren decides what it gets (ADR-0065).

/// Lines of `key=value` under headings in brackets.
#[derive(Clone, Copy, Debug)]
pub struct Manifest<'a>(&'a str);

impl<'a> Manifest<'a> {
    pub fn new(text: &'a str) -> Self {
        Manifest(text)
    }

    pub fn get(&self, heading: &str, key: &str) -> Option<&'a str> {
        let mut inside = false;
        for line in self.0.lines() {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                inside = name == heading;
            } else if inside
                && let Some((name, value)) = line.split_once('=')
                && name.trim_end() == key
            {
                return Some(value.trim_start());
            }
        }
        None
    }

    pub fn has_heading(&self, heading: &str) -> bool {
        let inside = |line: &str| {
            line.strip_prefix('[')?
                .strip_suffix(']')
                .map(|h| h == heading)
        };
        self.0.lines().filter_map(inside).any(|same| same)
    }

    /// The parts of a value with several, each followed by a semicolon.
    pub fn list(&self, heading: &str, key: &str) -> impl Iterator<Item = &'a str> + use<'a> {
        let value = self.get(heading, key).unwrap_or_default();
        value.split(';').filter(|part| !part.is_empty())
    }

    /// The app's id, such as `org.gnome.Calculator`.
    pub fn id(&self) -> Option<&'a str> {
        self.get("Application", "name")
    }

    /// What it runs on, such as `org.gnome.Platform/x86_64/49`.
    pub fn runtime(&self) -> Option<&'a str> {
        self.get("Application", "runtime")
    }

    /// The program in `/app/bin` that starts it.
    pub fn command(&self) -> Option<&'a str> {
        self.get("Application", "command")
    }
}
