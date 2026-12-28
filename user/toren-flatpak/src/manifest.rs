// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an app says about itself and wants to have. A wish is not a right: Toren decides what it gets (ADR-0065).

/// Lines of `key=value` under headings in brackets.
#[derive(Clone, Copy, Debug)]
pub struct Manifest<'a>(&'a str);

/// Looks for a value in a file that comes in parts, each of whole lines.
pub struct Search<'k> {
    heading: &'k str,
    key: &'k str,
    inside: bool,
}

impl<'k> Search<'k> {
    pub fn new(heading: &'k str, key: &'k str) -> Self {
        Search {
            heading,
            key,
            inside: false,
        }
    }

    /// The value, if it is in this part.
    pub fn look<'a>(&mut self, part: &'a str) -> Option<&'a str> {
        for line in part.lines() {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                self.inside = name == self.heading;
            } else if self.inside
                && let Some((name, value)) = line.split_once('=')
                && name.trim_end() == self.key
            {
                return Some(value.trim_start());
            }
        }
        None
    }
}

impl<'a> Manifest<'a> {
    pub fn new(text: &'a str) -> Self {
        Manifest(text)
    }

    pub fn get(&self, heading: &str, key: &str) -> Option<&'a str> {
        Search::new(heading, key).look(self.0)
    }

    pub fn has_heading(&self, heading: &str) -> bool {
        self.headings().any(|h| h == heading)
    }

    pub fn headings(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        let inside = |line: &'a str| line.strip_prefix('[')?.strip_suffix(']');
        self.0.lines().filter_map(inside)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// As in the editor of GNOME, whose name comes after 4 KB of names in other languages.
    #[test]
    fn a_value_is_found_in_a_later_part() {
        let entry = "[Other]\nName=No\n[Desktop Entry]\nName[sv]=Textredigerare\n";
        let mut search = Search::new("Desktop Entry", "Name");
        assert_eq!(search.look(entry), None);
        assert_eq!(search.look("Name[de]=Texteditor\n"), None);
        assert_eq!(
            search.look("Name = Text Editor\nName=x"),
            Some("Text Editor")
        );
        assert_eq!(search.look("[Desktop Action new]\nName=New Window"), None);
    }
}
