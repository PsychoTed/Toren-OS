// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed Linux programs that the Apps menu shows (ADR-0065).
#![forbid(unsafe_code)]

use toren_gui_proto::installed::{ID, NAME, Name, Outcome};

/// The most apps in the menu.
pub const MOST: usize = 256;
/// Room for all their ids and names, which together are about 40 bytes for an ordinary app.
const TEXT: usize = 16 * 1024;

#[derive(Clone, Copy)]
struct App {
    at: u16,
    id: u8,
    name: u8,
    icon: Icon,
}

/// An app's own icon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Icon {
    /// Nobody has asked for it yet.
    Unknown,
    /// It has none that can be shown.
    Missing,
    /// The number of its picture, which stays the same picture as long as the desktop runs.
    At(u8),
}

/// The apps in the order of their names.
pub struct List {
    text: [u8; TEXT],
    used: usize,
    apps: [App; MOST],
    len: usize,
}

const _: () =
    assert!(TEXT <= u16::MAX as usize && ID <= u8::MAX as usize && NAME <= u8::MAX as usize);

impl List {
    pub const EMPTY: Self = Self {
        text: [0; TEXT],
        used: 0,
        apps: [App {
            at: 0,
            id: 0,
            name: 0,
            icon: Icon::Unknown,
        }; MOST],
        len: 0,
    };

    pub fn clear(&mut self) {
        (self.used, self.len) = (0, 0);
    }

    /// `false`: there is no room for more.
    pub fn add(&mut self, id: &str, name: &Name) -> bool {
        let at = self.used;
        let Some(app) = self.apps.get_mut(self.len) else {
            return false;
        };
        let mut end = at;
        let mut push = |bytes: &[u8]| {
            let to = self.text.get_mut(end..end + bytes.len())?;
            to.copy_from_slice(bytes);
            end += bytes.len();
            Some(())
        };
        if push(id.as_bytes()).is_none() {
            return false;
        }
        for c in name.as_str().chars() {
            // The menu's font has no others.
            let c = if c <= '\u{ff}' { c } else { '?' };
            if push(c.encode_utf8(&mut [0; 4]).as_bytes()).is_none() {
                return false;
            }
        }
        *app = App {
            at: at as u16,
            id: id.len() as u8,
            name: (end - at - id.len()) as u8,
            icon: Icon::Unknown,
        };
        self.used = end;
        self.len += 1;
        true
    }

    /// By name, and by id where two have the same.
    pub fn sort(&mut self) {
        let text = &self.text;
        let compare = |a: &App, b: &App| {
            let lower = |app: &App| {
                let chars = name_in(text, app).chars();
                chars.flat_map(char::to_lowercase)
            };
            let names = lower(a).cmp(lower(b));
            names.then_with(|| id_in(text, a).cmp(id_in(text, b)))
        };
        self.apps[..self.len].sort_unstable_by(compare);
    }

    /// The same apps as in `other`, with their icons.
    pub fn copy(&mut self, other: &Self) {
        self.text.copy_from_slice(&other.text);
        self.apps.copy_from_slice(&other.apps);
        (self.used, self.len) = (other.used, other.len);
    }

    /// Take over what `other` knows of the icons of the apps that are here too.
    pub fn take_icons(&mut self, other: &Self) {
        for index in 0..self.len {
            if let Some(same) = other.find(self.id(index)) {
                self.apps[index].icon = other.icon(same);
            }
        }
    }

    pub fn find(&self, id: &str) -> Option<usize> {
        (0..self.len).find(|&index| self.id(index) == id)
    }

    pub fn icon(&self, index: usize) -> Icon {
        let app = self.apps[..self.len].get(index);
        app.map_or(Icon::Missing, |app| app.icon)
    }

    pub fn set_icon(&mut self, index: usize, icon: Icon) {
        if let Some(app) = self.apps[..self.len].get_mut(index) {
            app.icon = icon;
        }
    }

    /// The first app whose icon nobody has asked for.
    pub fn without_icon(&self) -> Option<usize> {
        (0..self.len).find(|&index| self.icon(index) == Icon::Unknown)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn id(&self, index: usize) -> &str {
        let app = self.apps[..self.len].get(index);
        app.map_or("", |app| id_in(&self.text, app))
    }

    pub fn name(&self, index: usize) -> &str {
        let app = self.apps[..self.len].get(index);
        app.map_or("", |app| name_in(&self.text, app))
    }
}

fn slice(text: &[u8; TEXT], at: usize, len: u8) -> &str {
    let bytes = text.get(at..at + usize::from(len)).unwrap_or_default();
    core::str::from_utf8(bytes).unwrap_or_default()
}

fn id_in<'a>(text: &'a [u8; TEXT], app: &App) -> &'a str {
    slice(text, app.at.into(), app.id)
}

fn name_in<'a>(text: &'a [u8; TEXT], app: &App) -> &'a str {
    slice(text, usize::from(app.at) + usize::from(app.id), app.name)
}

/// The windows of the apps that were started from the menu: which app each one is of.
pub struct Started {
    /// The latest starts: the ticket that an app's windows come with, and its id. Ticket 0 is nobody's.
    apps: [(u64, [u8; ID], u8); 8],
    next: usize,
    /// The ticket of each window.
    windows: [u64; 8],
}

impl Started {
    pub const EMPTY: Self = Self {
        apps: [(0, [0; ID], 0); 8],
        next: 0,
        windows: [0; 8],
    };

    /// Set in the ticket of a program that is not installed, so that each of its windows says so.
    pub const LOOSE: u64 = 1 << 63;

    /// The window is of a program that is not installed.
    pub fn is_loose(&self, window: usize) -> bool {
        self.windows[window] & Self::LOOSE != 0
    }

    pub fn start(&mut self, ticket: u64, id: &str) {
        // Never the place of an app that has a window.
        let places = (0..self.apps.len()).map(|i| (self.next + i) % self.apps.len());
        let free =
            |&place: &usize| !self.windows.contains(&self.apps[place].0) || self.apps[place].0 == 0;
        let Some(place) = places.into_iter().find(free) else {
            return;
        };
        let (own, bytes, len) = &mut self.apps[place];
        if let Some(to) = bytes.get_mut(..id.len()) {
            to.copy_from_slice(id.as_bytes());
            (*own, *len) = (ticket, id.len() as u8);
            self.next = (place + 1) % self.apps.len();
        }
    }

    /// The id of the app that was started last.
    pub fn latest(&self) -> &str {
        let latest = self.apps.iter().max_by_key(|app| app.0);
        let id = latest.and_then(|(_, id, len)| id.get(..usize::from(*len)));
        id.and_then(|id| core::str::from_utf8(id).ok())
            .unwrap_or_default()
    }

    pub fn opened(&mut self, ticket: u64, window: usize) {
        self.windows[window] = ticket;
    }

    pub fn closed(&mut self, window: usize) {
        self.windows[window] = 0;
    }

    /// The id of the app that the window is of.
    pub fn app(&self, window: usize) -> Option<&str> {
        let ticket = Some(self.windows[window]).filter(|&ticket| ticket != 0)?;
        let (_, id, len) = self.apps.iter().find(|app| app.0 == ticket)?;
        core::str::from_utf8(&id[..usize::from(*len)]).ok()
    }

    /// The app's windows, a bit each.
    pub fn windows(&self, id: &str) -> u8 {
        let own = (0..self.windows.len()).filter(|&window| self.app(window) == Some(id));
        own.fold(0, |bits, window| bits | 1 << window)
    }
}

/// What to tell the user when an app did not start, as a message ID.
pub fn message(outcome: Outcome) -> Option<&'static str> {
    match outcome {
        Outcome::Started => None,
        Outcome::Running => Some("linux-app-running"),
        Outcome::Full => Some("linux-app-full"),
        Outcome::NotInstalled => Some("linux-app-gone"),
        Outcome::Files | Outcome::Failed => Some("linux-app-failed"),
        Outcome::NoProgram => Some("linux-file-no-program"),
        Outcome::NoLibraries => Some("linux-file-no-libraries"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Name {
        Name::clean(text).unwrap()
    }

    #[test]
    fn icons_follow_the_apps_and_not_their_places() {
        let mut old = Box::new(List::EMPTY);
        old.add("b", &name("B"));
        old.add("c", &name("C"));
        old.sort();
        assert_eq!(old.without_icon(), Some(0));
        old.set_icon(0, Icon::At(7));
        assert_eq!(old.without_icon(), Some(1));
        old.set_icon(1, Icon::Missing);
        assert_eq!(old.without_icon(), None);

        let mut new = Box::new(List::EMPTY);
        for (id, text) in [("a", "A"), ("b", "B"), ("c", "C")] {
            new.add(id, &name(text));
        }
        new.sort();
        new.take_icons(&old);
        let icons = |list: &List| (0..4).map(|i| list.icon(i)).collect::<Vec<_>>();
        let missing = Icon::Missing;
        assert_eq!(icons(&new), [Icon::Unknown, Icon::At(7), missing, missing]);
        old.copy(&new);
        assert_eq!((old.len(), old.id(2), old.name(0)), (3, "c", "A"));
        assert_eq!(icons(&old), icons(&new));
    }

    #[test]
    fn a_window_is_of_the_app_that_was_started() {
        let mut started = Started::EMPTY;
        started.opened(Started::LOOSE | 9, 7);
        assert!(started.is_loose(7) && started.app(7).is_none());
        started.closed(7);
        assert!(!started.is_loose(7));
        assert_eq!((started.app(3), started.windows("")), (None, 0));
        started.start(1, "org.kde.kmines");
        // One from a command in a terminal.
        started.opened(2, 6);
        started.opened(1, 7);
        started.opened(1, 5);
        assert_eq!(
            (started.app(7), started.app(6)),
            (Some("org.kde.kmines"), None)
        );
        assert_eq!(started.windows("org.kde.kmines"), 0b1010_0000);
        // Many starts later its windows are still its own.
        for ticket in 3..30 {
            started.start(ticket, "other");
        }
        assert_eq!(started.app(5), Some("org.kde.kmines"));
        assert_eq!(started.latest(), "other");
        started.closed(5);
        started.closed(7);
        assert_eq!(started.windows("org.kde.kmines"), 0);
        started.opened(29, 7);
        assert_eq!(started.app(7), Some("other"));
    }

    #[test]
    fn apps_are_in_the_order_of_their_names() {
        let mut list = Box::new(List::EMPTY);
        assert_eq!((list.len(), list.id(0), list.name(0)), (0, "", ""));
        for (id, text) in [
            ("org.kde.kmines", "KMines"),
            ("org.gnome.Clocks", "clocks"),
            ("b.Notes", "Notes"),
            ("a.Notes", "Notes"),
        ] {
            assert!(list.add(id, &name(text)));
        }
        list.sort();
        let ids: Vec<_> = (0..list.len()).map(|i| list.id(i)).collect();
        let expected = ["org.gnome.Clocks", "org.kde.kmines", "a.Notes", "b.Notes"];
        assert_eq!(ids, expected);
        assert_eq!(list.name(1), "KMines");
        list.clear();
        assert_eq!((list.len(), list.id(0)), (0, ""));
    }

    #[test]
    fn only_characters_that_the_font_has() {
        let mut list = Box::new(List::EMPTY);
        assert!(list.add("a.b", &name("Räknare 计算")));
        assert_eq!(list.name(0), "Räknare ??");
    }

    #[test]
    fn a_full_list_takes_no_more() {
        let mut list = Box::new(List::EMPTY);
        let added = (0..MOST + 1).take_while(|i| list.add(&format!("a.b{i}"), &name("B")));
        assert_eq!(added.count(), MOST);
        let mut list = Box::new(List::EMPTY);
        let long = "a".repeat(ID);
        while list.add(&long, &name("B")) {}
        assert_eq!(list.len(), TEXT / (ID + 1));
        assert_eq!((list.id(list.len() - 1), list.name(0)), (&long[..], "B"));
    }

    #[test]
    fn every_message_is_in_every_language() {
        for file in [
            include_str!("../i18n/en.ftl"),
            include_str!("../i18n/sv.ftl"),
            include_str!("../i18n/de.ftl"),
            include_str!("../i18n/fr.ftl"),
        ] {
            for outcome in [
                Outcome::Running,
                Outcome::Full,
                Outcome::NotInstalled,
                Outcome::Files,
                Outcome::NoProgram,
                Outcome::NoLibraries,
            ] {
                let id = message(outcome).unwrap();
                assert!(
                    file.lines().any(|l| l.starts_with(&format!("{id} ="))),
                    "{id}"
                );
            }
        }
    }
}
