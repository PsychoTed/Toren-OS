// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed Linux programs that the Apps menu shows (ADR-0065).
#![forbid(unsafe_code)]

use crate::apps::APPS;
use crate::slots::{NoRoom, Slots};
use toren_gui_proto::installed::{ID, Kind, NAME, Name, Outcome, WINDOWS, own_id};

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
    /// Its shortcut is to come on the desktop (`toren_gui_proto::installed::App::desktop`).
    desktop: bool,
    /// It is still to be fetched (`toren_gui_proto::installed::App::waits`).
    waits: bool,
    /// What it asks for, and what it had of that when the list was made (`toren_gui_proto::installed::rights`).
    rights: [u8; 2],
    /// The group of the menu that it is in.
    kind: Kind,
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
    /// The one in the build, for one of Toren's own apps in [`APPS`].
    Own(u8),
}

/// The installed programs in the dock, by their places in a [`List`], in the order that they stand in.
#[derive(Clone, Copy)]
pub struct Docked {
    places: [u16; MOST],
    len: usize,
}

impl Docked {
    pub const EMPTY: Self = Self {
        places: [0; MOST],
        len: 0,
    };

    pub fn places(&self) -> &[u16] {
        &self.places[..self.len]
    }

    pub fn has(&self, index: usize) -> bool {
        self.places().iter().any(|&own| usize::from(own) == index)
    }

    /// This one is there from now on, last, or not any more.
    pub fn set(&mut self, index: usize, on: bool) {
        let own = |place: &u16| usize::from(*place) == index;
        match (self.places().iter().position(own), on) {
            (Some(at), false) => {
                self.places[at..self.len].rotate_left(1);
                self.len -= 1;
            }
            (None, true) => {
                if let Some(place) = self.places.get_mut(self.len) {
                    *place = index as u16;
                    self.len += 1;
                }
            }
            _ => {}
        }
    }
}

/// The apps in the order of their names.
pub struct List {
    text: [u8; TEXT],
    used: usize,
    apps: [App; MOST],
    len: usize,
    /// The groups that the user has chosen for Toren's own apps.
    own: [Option<Kind>; APPS.len()],
    pub docked: Docked,
}

const _: () =
    assert!(TEXT <= u16::MAX as usize && ID <= u8::MAX as usize && NAME + 10 <= u8::MAX as usize);

/// Whether one of Toren's own apps has this name too.
fn is_torens(name: &Name) -> bool {
    let lower = |name: &'static str| name.chars().flat_map(char::to_lowercase);
    let name = name.as_str().chars().flat_map(char::to_lowercase);
    APPS.iter()
        .any(|app| lower(crate::i18n::text(app.label)).eq(name.clone()))
}

impl List {
    pub const EMPTY: Self = Self {
        text: [0; TEXT],
        used: 0,
        apps: [App {
            at: 0,
            id: 0,
            name: 0,
            opens: false,
            desktop: false,
            waits: false,
            rights: [0; 2],
            kind: Kind::Program,
            icon: Icon::Unknown,
        }; MOST],
        len: 0,
        own: [None; APPS.len()],
        docked: Docked::EMPTY,
    };

    pub fn clear(&mut self) {
        (self.used, self.len) = (0, 0);
        self.own = [None; APPS.len()];
        self.docked = Docked::EMPTY;
    }

    /// `opens`: it opens files. `rights`: what it asks for, and what it has of that. `false`: there is no room for more.
    pub fn add(&mut self, id: &str, name: &Name, opens: bool, rights: [u8; 2]) -> bool {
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
        // They stand in the same list, and the user is to know which is which.
        let more = match is_torens(name) {
            true if id.starts_with(WINDOWS) => " (Windows)",
            true => " (Linux)",
            false => "",
        };
        if push(more.as_bytes()).is_none() {
            return false;
        }
        *app = App {
            at: at as u16,
            id: id.len() as u8,
            name: (end - at - id.len()) as u8,
            opens,
            desktop: false,
            waits: false,
            rights,
            kind: Kind::Program,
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
        (self.used, self.len, self.own) = (other.used, other.len, other.own);
        self.docked = other.docked;
    }

    /// Take over what `other` knows of the icons of the apps that are here too. One that was still to be fetched there had none, and can
    /// have one now.
    pub fn take_icons(&mut self, other: &Self) {
        for index in 0..self.len {
            if let Some(same) = other.find(self.id(index))
                && (!other.waits(same) || self.waits(index))
            {
                self.apps[index].icon = other.icon(same);
            }
        }
    }

    /// The app with this id.
    pub fn exactly(&self, id: &str) -> Option<usize> {
        (0..self.len).find(|&index| self.id(index) == id)
    }

    /// The app with this id, or the first program of the Windows program that is called so.
    pub fn find(&self, id: &str) -> Option<usize> {
        let first = || (0..self.len).find(|&index| own_id(self.id(index)) == id);
        self.exactly(id).or_else(first)
    }

    pub fn kind(&self, index: usize) -> Kind {
        let app = self.apps[..self.len].get(index);
        app.map_or(Kind::Program, |app| app.kind)
    }

    pub fn set_kind(&mut self, index: usize, kind: Kind) {
        if let Some(app) = self.apps[..self.len].get_mut(index) {
            app.kind = kind;
        }
    }

    /// The first app whose shortcut is to come on the desktop.
    pub fn for_desktop(&self) -> Option<usize> {
        self.apps[..self.len].iter().position(|app| app.desktop)
    }

    pub fn set_for_desktop(&mut self, index: usize, desktop: bool) {
        if let Some(app) = self.apps[..self.len].get_mut(index) {
            app.desktop = desktop;
        }
    }

    /// Whether it is still to be fetched.
    pub fn waits(&self, index: usize) -> bool {
        self.apps[..self.len]
            .get(index)
            .is_some_and(|app| app.waits)
    }

    /// Whether any of them is still to be fetched.
    #[cfg_attr(test, allow(dead_code))]
    pub fn any_waits(&self) -> bool {
        self.apps[..self.len].iter().any(|app| app.waits)
    }

    /// The one that was added last is still to be fetched, and says so after its name.
    pub fn last_waits(&mut self) {
        let more = crate::i18n::text("app-waits").as_bytes();
        let Some(app) = self.apps[..self.len].last_mut() else {
            return;
        };
        app.waits = true;
        let len = usize::from(app.name) + 1 + more.len();
        let Ok(name) = u8::try_from(len) else {
            return;
        };
        if let Some(to) = self.text.get_mut(self.used..self.used + 1 + more.len()) {
            let (space, text) = to.split_at_mut(1);
            space.fill(b' ');
            text.copy_from_slice(more);
            (app.name, self.used) = (name, self.used + 1 + more.len());
        }
    }

    /// The group that the user has chosen for the app in [`APPS`].
    pub fn own_kind(&self, app: usize) -> Option<Kind> {
        self.own.get(app).copied().flatten()
    }

    pub fn set_own_kind(&mut self, app: usize, kind: Option<Kind>) {
        if let Some(own) = self.own.get_mut(app) {
            *own = kind;
        }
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

    /// What an app asks for, and what it had of that when the list was made.
    pub fn rights(&self, index: usize) -> Option<[u8; 2]> {
        self.apps[..self.len].get(index).map(|app| app.rights)
    }

    /// The places of the apps that have rights of their own: several programs on one `C:` are one.
    pub fn owners(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.len).filter(|&index| {
            let id = self.id(index);
            own_id(id) == id || self.find(own_id(id)) == Some(index)
        })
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

impl Default for AppId {
    fn default() -> Self {
        Self::EMPTY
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
    apps: Slots<Start>,
    next: usize,
    /// The ticket of each window.
    windows: Slots<u64>,
    /// A Windows program has closed a window or ended. It may have been an installer that is done.
    installs: bool,
}

/// A start from the menu.
#[derive(Clone, Copy, Default)]
struct Start {
    ticket: u64,
    id: AppId,
    /// It has ended, or never ran.
    ended: bool,
    /// It has tried to reach the home network.
    tried_home: bool,
    /// The user was asked about that.
    asked: bool,
}

impl Started {
    pub const EMPTY: Self = Self {
        apps: Slots::new(),
        next: 0,
        windows: Slots::new(),
        installs: false,
    };
    /// So many starts are known besides those of apps that have a window.
    const BESIDE: usize = 8;

    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.apps.make_room(windows + Self::BESIDE)?;
        self.windows.make_room(windows)
    }

    /// Set in the ticket of a program that is not installed, so that each of its windows says so.
    pub const LOOSE: u64 = 1 << 63;

    /// The window is of a program that is not installed.
    pub fn is_loose(&self, window: usize) -> bool {
        self.windows[window] & Self::LOOSE != 0
    }

    pub fn start(&mut self, ticket: u64, id: &str) {
        // Never the place of an app that has a window.
        let places = (0..self.apps.len()).map(|i| (self.next + i) % self.apps.len());
        let free = |&place: &usize| {
            let ticket = self.apps[place].ticket;
            ticket == 0 || !self.windows.contains(&ticket)
        };
        if let Some(place) = places.into_iter().find(free) {
            self.apps[place] = Start {
                ticket,
                id: AppId::new(own_id(id)),
                ..Start::default()
            };
            self.next = (place + 1) % self.apps.len();
        }
    }

    /// The app that was started last is this one, which only the worker knew. Empty: it has nothing to say about that.
    pub fn is_called(&mut self, id: &str) {
        let latest = self.apps.iter_mut().max_by_key(|app| app.ticket);
        if let Some(latest) = latest.filter(|_| !id.is_empty()) {
            latest.id = AppId::new(id);
        }
    }

    /// The app that was started last ran since before, so its windows come with an older ticket: that one, and the new one
    /// is nobody's. `None` if it is not known any more.
    pub fn ran_before(&mut self) -> Option<u64> {
        let latest = self.apps.iter_mut().max_by_key(|app| app.ticket)?;
        latest.ticket = 0;
        let id = latest.id;
        let same = self.apps.iter();
        let same = same.filter(|app| app.id.as_str() == id.as_str());
        same.map(|app| app.ticket)
            .max()
            .filter(|&ticket| ticket != 0)
    }

    /// The app whose windows come with this ticket has ended, or did not start.
    pub fn ended(&mut self, ticket: u64) {
        if let Some(app) = self.apps.iter_mut().find(|app| app.ticket == ticket) {
            app.ended = true;
            self.installs |= app.id.as_str().starts_with(WINDOWS);
        }
    }

    /// The app whose windows come with this ticket has tried to reach the home network.
    pub fn tried_home(&mut self, ticket: u64) {
        // An app that says so again and again is not asked about again, until it is started again.
        let mut apps = self.apps.iter_mut();
        if let Some(app) = apps.find(|app| ticket != 0 && app.ticket == ticket) {
            app.tried_home = true;
        }
    }

    /// The next app to ask the user about, because it has tried that.
    pub fn ask_about_home(&mut self) -> Option<AppId> {
        let mut apps = self.apps.iter_mut();
        let app = apps.find(|app| app.tried_home && !app.asked && !app.ended)?;
        app.asked = true;
        Some(app.id)
    }

    /// The ticket of an app that runs, which it gets the files that the user gives it with.
    pub fn running(&self, id: &str) -> Option<u64> {
        let apps = self.apps.iter();
        let own = apps.filter(|app| app.ticket != 0 && !app.ended && app.id.as_str() == own_id(id));
        own.map(|app| app.ticket).max()
    }

    /// The id of the app whose windows come with this ticket.
    pub fn id(&self, ticket: u64) -> Option<&str> {
        let mut apps = self.apps.iter().filter(|app| app.ticket != 0);
        Some(apps.find(|app| app.ticket == ticket)?.id.as_str())
    }

    /// The id of the app that was started last.
    pub fn latest(&self) -> &str {
        let latest = self.apps.iter().max_by_key(|app| app.ticket);
        latest.map_or("", |app| app.id.as_str())
    }

    pub fn opened(&mut self, ticket: u64, window: usize) {
        self.windows[window] = ticket;
    }

    /// Whether there may be more programs since the last time.
    pub fn take_installs(&mut self) -> bool {
        core::mem::take(&mut self.installs)
    }

    pub fn closed(&mut self, window: usize) {
        let is_windows = self.app(window).is_some_and(|id| id.starts_with(WINDOWS));
        self.installs |= is_windows;
        self.windows[window] = 0;
    }

    /// The id of the app that the window is of.
    pub fn app(&self, window: usize) -> Option<&str> {
        self.id(self.windows[window])
    }

    /// Whether the app has a window.
    pub fn has_window(&self, id: &str) -> bool {
        (0..self.windows.len()).any(|window| self.app(window) == Some(id))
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

    fn started() -> Started {
        let mut started = Started::EMPTY;
        started.make_room(8).unwrap();
        started
    }

    #[test]
    fn each_of_many_apps_with_a_window_stays_known() {
        let mut started = Started::EMPTY;
        started.make_room(200).unwrap();
        for window in 0..200 {
            let ticket = window as u64 + 1;
            started.start(ticket, &format!("app.{ticket}"));
            started.opened(ticket, window);
        }
        started.start(999, "one.more");
        assert_eq!(started.running("one.more"), Some(999));
        for window in 0..200 {
            assert_eq!(started.app(window), Some(&*format!("app.{}", window + 1)));
        }
    }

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
        let mut started = started();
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
    fn an_app_is_asked_about_once_for_each_start() {
        let mut started = started();
        started.start(3, "org.a.b");
        started.start(4, "org.c.d");
        assert!(started.ask_about_home().is_none());
        for ticket in [0, 4, 77, 4] {
            started.tried_home(ticket);
        }
        let mut next = || started.ask_about_home().map(|id| id.as_str().to_string());
        assert_eq!(next().as_deref(), Some("org.c.d"));
        assert_eq!(next(), None);
        started.tried_home(4);
        assert!(started.ask_about_home().is_none());
        // It has ended before anybody was asked.
        started.tried_home(3);
        started.ended(3);
        assert!(started.ask_about_home().is_none());
        for ticket in 5..13 {
            started.start(ticket, "org.c.d");
            started.tried_home(ticket);
            assert!(started.ask_about_home().is_some(), "{ticket}");
        }
    }

    #[test]
    fn an_app_with_the_name_of_one_of_torens_says_what_it_is() {
        let mut list = Box::new(List::EMPTY);
        let own = crate::i18n::text(APPS[0].label);
        for (id, text) in [
            ("a.b", own.to_uppercase()),
            ("windows.a/A", own.to_string()),
            ("a.c", format!("{own} 2")),
        ] {
            assert!(list.add(id, &name(&text), false, [0; 2]));
        }
        let names: Vec<_> = (0..3).map(|app| list.name(app)).collect();
        let linux = format!("{} (Linux)", own.to_uppercase());
        assert_eq!(
            names,
            [linux, format!("{own} (Windows)"), format!("{own} 2")]
        );
    }

    #[test]
    fn an_app_that_is_still_to_be_fetched_says_so() {
        let mut list = Box::new(List::EMPTY);
        list.last_waits();
        for (id, waits) in [("org.b", false), ("org.a", true), ("org.c", false)] {
            assert!(list.add(id, &name(id), false, [0; 2]));
            if waits {
                list.last_waits();
            }
        }
        list.sort();
        let more = crate::i18n::text("app-waits");
        let names: Vec<_> = (0..3).map(|at| (list.name(at), list.waits(at))).collect();
        let first = format!("org.a {more}");
        assert_eq!(names, [(&*first, true), ("org.b", false), ("org.c", false)]);
        assert_eq!((list.id(0), list.id(2)), ("org.a", "org.c"));
        for more in crate::i18n::all("app-waits") {
            assert!(NAME + more.len() + 11 <= u8::MAX.into(), "{more}");
        }
    }

    #[test]
    fn a_list_knows_which_apps_open_files() {
        let mut list = Box::new(List::EMPTY);
        assert_eq!(list.openers().count(), 0);
        for (id, opens) in [("a.b.D", true), ("a.b.C", false), ("windows.a/A", true)] {
            list.add(id, &name(id), opens, [0; 2]);
        }
        list.sort();
        let openers: Vec<_> = list.openers().map(|app| list.id(app)).collect();
        assert_eq!(openers, ["a.b.D", "windows.a/A"]);
    }

    #[test]
    fn icons_follow_the_apps_and_not_their_places() {
        let mut old = Box::new(List::EMPTY);
        old.add("b", &name("B"), false, [0; 2]);
        old.add("c", &name("C"), false, [0; 2]);
        old.sort();
        assert_eq!(old.without_icon(), Some(0));
        old.set_icon(0, Icon::At(7));
        assert_eq!(old.without_icon(), Some(1));
        old.set_icon(1, Icon::Missing);
        assert_eq!(old.without_icon(), None);

        let mut new = Box::new(List::EMPTY);
        for (id, text) in [("a", "A"), ("b", "B"), ("c", "C")] {
            new.add(id, &name(text), false, [0; 2]);
        }
        new.sort();
        new.take_icons(&old);
        let icons = |list: &List| (0..4).map(|i| list.icon(i)).collect::<Vec<_>>();
        let missing = Icon::Missing;
        assert_eq!(icons(&new), [Icon::Unknown, Icon::At(7), missing, missing]);
        old.copy(&new);
        assert_eq!((old.len(), old.id(2), old.name(0)), (3, "c", "A"));
        assert_eq!(icons(&old), icons(&new));

        new.add("windows.npp/a.lnk", &name("D"), false, [0; 2]);
        new.add("windows.npp/b.lnk", &name("E"), false, [0; 2]);
        let found = ["windows.npp", "windows.npp/b.lnk", "windows.np"].map(|id| new.find(id));
        assert_eq!(found, [Some(3), Some(4), None]);
    }

    #[test]
    fn an_app_gets_its_icon_when_it_has_been_fetched() {
        let list = |waits: bool| {
            let mut list = Box::new(List::EMPTY);
            assert!(list.add("org.a", &name("A"), false, [0; 2]));
            if waits {
                list.last_waits();
            }
            assert_eq!(list.any_waits(), waits);
            list
        };
        let mut old = list(true);
        old.set_icon(0, Icon::Missing);
        // It is not asked for again as long as the app waits, but when it is there.
        for (waits, asks) in [(true, None), (false, Some(0))] {
            let mut new = list(waits);
            new.take_icons(&old);
            assert_eq!(new.without_icon(), asks);
        }
    }

    #[test]
    fn a_shortcut_waits_for_the_desktop_after_the_list_is_in_order() {
        let mut list = std::boxed::Box::new(List::EMPTY);
        for (id, desktop) in [("windows.b/b.lnk", true), ("windows.a/a.lnk", false)] {
            assert!(list.add(id, &name(id), true, [0; 2]));
            list.set_for_desktop(list.len() - 1, desktop);
        }
        list.sort();
        assert_eq!(list.for_desktop(), Some(1));
        list.set_for_desktop(1, false);
        assert_eq!(list.for_desktop(), None);
    }

    #[test]
    fn a_windows_program_that_is_done_may_have_installed_another() {
        let mut started = started();
        started.start(3, "windows.setup");
        started.start(4, "org.kde.kmines");
        started.opened(3, 0);
        started.opened(4, 1);
        started.closed(1);
        started.ended(4);
        assert!(!started.take_installs());
        started.closed(0);
        assert!(started.take_installs() && !started.take_installs());
        started.ended(3);
        assert!(started.take_installs());
    }

    #[test]
    fn several_programs_on_one_drive_have_the_same_rights() {
        let mut list = std::boxed::Box::new(List::EMPTY);
        for (id, text, rights) in [
            ("windows.npp/b.lnk", "Notepad++", [7, 1]),
            ("org.kde.kmines", "KMines", [4, 0]),
            ("windows.npp/a.lnk", "Help", [7, 1]),
        ] {
            assert!(list.add(id, &name(text), false, rights));
        }
        list.sort();
        let owners: std::vec::Vec<_> = list.owners().map(|app| own_id(list.id(app))).collect();
        assert_eq!(owners, ["windows.npp", "org.kde.kmines"]);
        let rights = |id| list.rights(list.find(id)?);
        assert_eq!(rights("windows.npp"), Some([7, 1]));
        assert_eq!(rights("org.kde.kmines"), Some([4, 0]));
        assert_eq!(rights("org.kde.kcalc"), None);
    }

    #[test]
    fn an_app_that_runs_keeps_its_ticket() {
        let mut started = started();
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
        let mut started = started();
        started.opened(Started::LOOSE | 9, 7);
        assert!(started.is_loose(7) && started.app(7).is_none());
        started.closed(7);
        assert!(!started.is_loose(7));
        assert_eq!((started.app(3), started.has_window("")), (None, false));
        started.start(1, "org.kde.kmines");
        // One from a command in a terminal.
        started.opened(2, 6);
        started.opened(1, 7);
        started.opened(1, 5);
        assert_eq!(
            (started.app(7), started.app(6)),
            (Some("org.kde.kmines"), None)
        );
        assert!(started.has_window("org.kde.kmines"));
        // Many starts later its windows are still its own.
        for ticket in 3..30 {
            started.start(ticket, "other");
        }
        assert_eq!(started.app(5), Some("org.kde.kmines"));
        assert_eq!(started.latest(), "other");
        started.closed(5);
        started.closed(7);
        assert!(!started.has_window("org.kde.kmines"));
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
            assert!(list.add(id, &name(text), false, [0; 2]));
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
        assert!(list.add("a.b", &name("Räknare 计算"), false, [0; 2]));
        assert_eq!(list.name(0), "Räknare ??");
    }

    #[test]
    fn a_full_list_takes_no_more() {
        let mut list = Box::new(List::EMPTY);
        let added =
            (0..MOST + 1).take_while(|i| list.add(&format!("a.b{i}"), &name("B"), false, [0; 2]));
        assert_eq!(added.count(), MOST);
        let mut list = Box::new(List::EMPTY);
        let long = "a".repeat(ID);
        while list.add(&long, &name("B"), false, [0; 2]) {}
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
