// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed Linux programs that the Apps menu shows (ADR-0065).
#![forbid(unsafe_code)]

use toren_gui_proto::installed::{ID, NAME, Name, Outcome, own_id};

/// The most apps in the menu.
pub const MOST: usize = 256;
/// Room for all their ids and names, which together are about 40 bytes for an ordinary app.
const TEXT: usize = 16 * 1024;

#[derive(Clone, Copy)]
struct App {
    at: u16,
    id: u8,
    name: u8,
    opens: bool,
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
            opens: false,
            icon: Icon::Unknown,
        }; MOST],
        len: 0,
    };

    pub fn clear(&mut self) {
        (self.used, self.len) = (0, 0);
    }

    /// `opens`: it opens files. `false`: there is no room for more.
    pub fn add(&mut self, id: &str, name: &Name, opens: bool) -> bool {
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
            opens,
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

    /// The app with this id, or the first program of the Windows program that is called so.
    pub fn find(&self, id: &str) -> Option<usize> {
        let all = || 0..self.len;
        let same = all().find(|&index| self.id(index) == id);
        same.or_else(|| all().find(|&index| own_id(self.id(index)) == id))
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

    /// The places of the apps that open files.
    pub fn openers(&self) -> impl Iterator<Item = usize> + '_ {
        let all = self.apps[..self.len].iter().enumerate();
        all.filter(|(_, app)| app.opens).map(|(index, _)| index)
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

/// An app's id.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct AppId {
    bytes: [u8; ID],
    len: u8,
}

impl core::fmt::Debug for AppId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

impl AppId {
    pub const EMPTY: Self = Self {
        bytes: [0; ID],
        len: 0,
    };

    /// Empty for one that is too long, which there is not.
    pub fn new(id: &str) -> Self {
        let mut own = Self::EMPTY;
        if let Some(to) = own.bytes.get_mut(..id.len()) {
            to.copy_from_slice(id.as_bytes());
            own.len = id.len() as u8;
        }
        own
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

/// The windows of the apps that were started from the menu: which app each one is of.
pub struct Started {
    /// The latest starts: the ticket that an app's windows come with, and its id. Ticket 0 is nobody's.
    apps: [(u64, AppId); 8],
    /// Which of them have ended, or never ran: a bit each.
    ended: u8,
    next: usize,
    /// The ticket of each window.
    windows: [u64; 8],
}

impl Started {
    pub const EMPTY: Self = Self {
        apps: [(0, AppId::EMPTY); 8],
        ended: 0,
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
        if let Some(place) = places.into_iter().find(free) {
            self.apps[place] = (ticket, AppId::new(own_id(id)));
            self.ended &= !(1 << place);
            self.next = (place + 1) % self.apps.len();
        }
    }

    /// The app that was started last is this one, which only the worker knew. Empty: it has nothing to say about that.
    pub fn is_called(&mut self, id: &str) {
        let latest = self.apps.iter_mut().max_by_key(|app| app.0);
        if let Some(latest) = latest.filter(|_| !id.is_empty()) {
            latest.1 = AppId::new(id);
        }
    }

    /// The app that was started last ran since before, so its windows come with an older ticket: that one, and the new one
    /// is nobody's. `None` if it is not known any more.
    pub fn ran_before(&mut self) -> Option<u64> {
        let latest = self.apps.iter_mut().max_by_key(|app| app.0)?;
        latest.0 = 0;
        let id = latest.1;
        let same = self.apps.iter().filter(|app| app.1.as_str() == id.as_str());
        same.map(|app| app.0).max().filter(|&ticket| ticket != 0)
    }

    /// The app whose windows come with this ticket has ended, or did not start.
    pub fn ended(&mut self, ticket: u64) {
        if let Some(place) = self.apps.iter().position(|app| app.0 == ticket) {
            self.ended |= 1 << place;
        }
    }

    /// The ticket of an app that runs, which it gets the files that the user gives it with.
    pub fn running(&self, id: &str) -> Option<u64> {
        let apps = self.apps.iter().enumerate();
        let own = apps.filter(|(place, app)| {
            app.0 != 0 && self.ended & (1 << place) == 0 && app.1.as_str() == own_id(id)
        });
        own.map(|(_, app)| app.0).max()
    }

    /// The id of the app whose windows come with this ticket.
    pub fn id(&self, ticket: u64) -> Option<&str> {
        let mut apps = self.apps.iter().filter(|app| app.0 != 0);
        Some(apps.find(|app| app.0 == ticket)?.1.as_str())
    }

    /// The id of the app that was started last.
    pub fn latest(&self) -> &str {
        let latest = self.apps.iter().max_by_key(|app| app.0);
        latest.map_or("", |(_, id)| id.as_str())
    }

    pub fn opened(&mut self, ticket: u64, window: usize) {
        self.windows[window] = ticket;
    }

    pub fn closed(&mut self, window: usize) {
        self.windows[window] = 0;
    }

    /// The id of the app that the window is of.
    pub fn app(&self, window: usize) -> Option<&str> {
        self.id(self.windows[window])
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
        Outcome::Started | Outcome::Passed | Outcome::Removed => None,
        // `StartNote` says it, for as long as it takes.
        Outcome::Preparing => None,
        Outcome::Running => Some("linux-app-running"),
        Outcome::Full => Some("linux-app-full"),
        Outcome::NotInstalled => Some("linux-app-gone"),
        Outcome::Files | Outcome::Failed => Some("linux-app-failed"),
        Outcome::NoProgram => Some("linux-file-no-program"),
        Outcome::NoLibraries => Some("linux-file-no-libraries"),
        Outcome::NoOpener => Some("linux-file-no-wine"),
        Outcome::NoProton => Some("linux-app-no-proton"),
        Outcome::OtherEngine => Some("linux-app-other-engine"),
    }
}

/// The same for an app that was to be removed.
pub fn removal_message(outcome: Outcome) -> &'static str {
    match outcome {
        // Whoever removed it, it is gone.
        Outcome::Removed | Outcome::NotInstalled => "linux-app-removed",
        Outcome::Running => "linux-app-open",
        _ => "linux-app-not-removed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_gui_proto::installed::WINE;

    fn name(text: &str) -> Name {
        Name::clean(text).unwrap()
    }

    #[test]
    fn an_app_that_was_gone_already_is_said_to_be_removed() {
        let said = [Outcome::Removed, Outcome::NotInstalled].map(removal_message);
        assert_eq!(said, ["linux-app-removed"; 2]);
        assert_eq!(removal_message(Outcome::Running), "linux-app-open");
        assert_eq!(removal_message(Outcome::Files), "linux-app-not-removed");
        // Nothing to say about a start.
        assert_eq!(message(Outcome::Removed), None);
    }

    #[test]
    fn an_app_that_runs_is_known_by_its_ticket() {
        let mut started = Started::EMPTY;
        assert_eq!(started.running("windows.a"), None);
        started.start(3, "windows.a/x");
        started.start(4, "windows.b/x");
        assert_eq!(started.running("windows.a/y"), Some(3));
        started.ended(3);
        started.ended(77);
        assert_eq!(started.running("windows.a"), None);
        assert_eq!(started.running("windows.b"), Some(4));
        // It starts again, in the same place or in another.
        for ticket in 5..20 {
            started.start(ticket, "windows.a/x");
            assert_eq!(started.running("windows.a"), Some(ticket));
            started.ended(ticket);
        }
    }

    #[test]
    fn a_list_knows_which_apps_open_files() {
        let mut list = Box::new(List::EMPTY);
        assert_eq!(list.openers().count(), 0);
        for (id, opens) in [("a.b.D", true), ("a.b.C", false), ("windows.a/A", true)] {
            list.add(id, &name(id), opens);
        }
        list.sort();
        let openers: Vec<_> = list.openers().map(|app| list.id(app)).collect();
        assert_eq!(openers, ["a.b.D", "windows.a/A"]);
    }

    #[test]
    fn icons_follow_the_apps_and_not_their_places() {
        let mut old = Box::new(List::EMPTY);
        old.add("b", &name("B"), false);
        old.add("c", &name("C"), false);
        old.sort();
        assert_eq!(old.without_icon(), Some(0));
        old.set_icon(0, Icon::At(7));
        assert_eq!(old.without_icon(), Some(1));
        old.set_icon(1, Icon::Missing);
        assert_eq!(old.without_icon(), None);

        let mut new = Box::new(List::EMPTY);
        for (id, text) in [("a", "A"), ("b", "B"), ("c", "C")] {
            new.add(id, &name(text), false);
        }
        new.sort();
        new.take_icons(&old);
        let icons = |list: &List| (0..4).map(|i| list.icon(i)).collect::<Vec<_>>();
        let missing = Icon::Missing;
        assert_eq!(icons(&new), [Icon::Unknown, Icon::At(7), missing, missing]);
        old.copy(&new);
        assert_eq!((old.len(), old.id(2), old.name(0)), (3, "c", "A"));
        assert_eq!(icons(&old), icons(&new));

        new.add("windows.npp/a.lnk", &name("D"), false);
        new.add("windows.npp/b.lnk", &name("E"), false);
        let found = ["windows.npp", "windows.npp/b.lnk", "windows.np"].map(|id| new.find(id));
        assert_eq!(found, [Some(3), Some(4), None]);
    }

    #[test]
    fn an_app_that_runs_keeps_its_ticket() {
        let mut started = Started::EMPTY;
        assert_eq!(started.ran_before(), None);
        started.start(4, "org.winehq.Wine");
        started.start(5, "org.kde.kmines");
        started.start(6, "org.winehq.Wine");
        assert_eq!(started.ran_before(), Some(4));
        // Nobody opens a window with 6, and the next one is not taken for it.
        started.opened(4, 2);
        assert_eq!(started.app(2), Some("org.winehq.Wine"));
        started.start(7, "org.gnome.Clocks");
        assert_eq!(started.ran_before(), None);

        // From a file, and then from the menu.
        started.start(8, WINE);
        started.is_called("windows.npp");
        started.start(9, "windows.npp/a/b.lnk");
        started.is_called("");
        assert_eq!(started.latest(), "windows.npp");
        assert_eq!(started.ran_before(), Some(8));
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
            assert!(list.add(id, &name(text), false));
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
        assert!(list.add("a.b", &name("Räknare 计算"), false));
        assert_eq!(list.name(0), "Räknare ??");
    }

    #[test]
    fn a_full_list_takes_no_more() {
        let mut list = Box::new(List::EMPTY);
        let added = (0..MOST + 1).take_while(|i| list.add(&format!("a.b{i}"), &name("B"), false));
        assert_eq!(added.count(), MOST);
        let mut list = Box::new(List::EMPTY);
        let long = "a".repeat(ID);
        while list.add(&long, &name("B"), false) {}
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
                Outcome::NoOpener,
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
