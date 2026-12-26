// SPDX-License-Identifier: MIT OR Apache-2.0
//! The start menu tree (ADR-0031 section 2), without drawing.
//!
//! Two levels: groups on the left, entries on the right. Entries are IDs
//! only: app IDs (ADR-0028 section 6), well-known place IDs and settings
//! pages. The menu never lists files, so the compositor needs no read grant
//! to the user's data. Every visible text is a Fluent message ID from
//! `i18n/en.ftl` (CONTRIBUTING rule 6); this module never holds a label.
//! The installed Linux programs ([`LINUX`]) are the exception: the tree knows
//! how many there are, and the menu has their names.
//!
//! An entry whose app or settings page does not exist yet stays in the
//! tree, drawn dimmed; choosing it yields [`TreeAction::NotInstalled`] so the
//! menu can say so instead of doing nothing.
#![forbid(unsafe_code)]

use libtoren::PowerAction;

use crate::sak::KeyEvent;

const UP: u16 = 0x148;
const DOWN: u16 = 0x150;
const LEFT: u16 = 0x14b;
const RIGHT: u16 = 0x14d;
const HOME: u16 = 0x147;
const END: u16 = 0x14f;
const ENTER: u16 = 0x01c;
const ESCAPE: u16 = 0x001;

/// What an entry opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// An app by its ID, such as `terminal`.
    App(&'static str),
    /// A well-known place (`place:<id>`), opened in the Files app.
    Place(&'static str),
    /// A page of the Settings app, such as `localisation`.
    Settings(&'static str),
    /// The existing trusted power flow, with its own confirmation.
    Power(PowerAction),
    /// Turn `desktop.autohide` on or off; the menu stays open.
    AutoHide,
    /// The Permissions page of the app with this ID, drawn by the
    /// powerbox (ADR-0037 section 5).
    Permissions(&'static str),
    /// An installed Linux program, by its place in the menu's list.
    Installed(usize),
}

impl Target {
    /// The app that must be installed for this entry to work.
    pub fn app(self) -> Option<&'static str> {
        match self {
            Self::App(id) => Some(id),
            Self::Place(_) => Some(FILES),
            Self::Settings(page) if SETTINGS_PAGES.contains(&page) => Some(SETTINGS),
            Self::Settings(_) => Some(NO_APP),
            Self::Power(_) | Self::AutoHide | Self::Permissions(_) | Self::Installed(_) => None,
        }
    }
}

pub const FILES: &str = "files";
/// The auto-hide toggle's label in each state.
pub const AUTOHIDE_OFF: &str = "menu-settings-autohide-off";
pub const AUTOHIDE_ON: &str = "menu-settings-autohide-on";
pub const SETTINGS: &str = "settings";
/// The pages the Settings app has. Entries for later pages stay dimmed.
const SETTINGS_PAGES: [&str; 2] = ["appearance", "localisation"];
/// Never installed: no app can have an empty ID.
const NO_APP: &str = "";

/// One row on the right. A heading is a label only (the sub-groups of
/// Programs) and is skipped by the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Heading(&'static str),
    Entry {
        label: &'static str,
        /// A second, dimmer line, such as "Language and keyboard layout".
        hint: Option<&'static str>,
        target: Target,
    },
    /// An installed Linux program, by its place in the menu's list.
    Installed(usize),
}

/// The group with the installed Linux programs, which is hidden while there are none.
pub const LINUX: &str = "linux";

pub struct Group {
    /// The group's ID in `[component.apps_menu]` (read once desktop.conf
    /// can replace the tree).
    #[cfg_attr(not(test), allow(dead_code))]
    pub id: &'static str,
    pub label: &'static str,
    pub rows: &'static [Row],
}

pub(crate) const fn app(label: &'static str, id: &'static str) -> Row {
    Row::Entry {
        label,
        hint: None,
        target: Target::App(id),
    }
}

const fn place(label: &'static str, id: &'static str) -> Row {
    Row::Entry {
        label,
        hint: None,
        target: Target::Place(id),
    }
}

/// The app that Enter launches right after the menu opens.
const DEFAULT_APP: &str = "terminal";

/// The Settings group's own entries; the App permissions rows follow.
const FIXED_SETTINGS: [Row; 3] = [
    Row::Entry {
        label: "menu-settings-localisation",
        hint: Some("menu-settings-localisation-hint"),
        target: Target::Settings("localisation"),
    },
    Row::Entry {
        label: "menu-settings-appearance",
        hint: Some("menu-settings-appearance-hint"),
        target: Target::Settings("appearance"),
    },
    // A toggle the desktop handles itself (issue #491). The menu
    // shows AUTOHIDE_ON instead of this label while it is on.
    Row::Entry {
        label: AUTOHIDE_OFF,
        hint: Some("menu-settings-autohide-hint"),
        target: Target::AutoHide,
    },
];

/// The heading over the App permissions rows (ADR-0037 section 5).
pub const PERMISSIONS_HEADING: &str = "menu-heading-app-permissions";

const PERMISSION_ROWS: &[Row] = crate::apps::PERMISSION_ROWS;
const SETTINGS_LEN: usize = FIXED_SETTINGS.len()
    + if PERMISSION_ROWS.is_empty() {
        0
    } else {
        1 + PERMISSION_ROWS.len()
    };

/// The Settings group: its own entries, then a heading and one
/// Permissions page per installed app, generated from the manifests.
const SETTINGS_ROWS: [Row; SETTINGS_LEN] = {
    let mut rows = [Row::Heading(PERMISSIONS_HEADING); SETTINGS_LEN];
    let mut i = 0;
    while i < FIXED_SETTINGS.len() {
        rows[i] = FIXED_SETTINGS[i];
        i += 1;
    }
    let mut j = 0;
    while j < PERMISSION_ROWS.len() {
        rows[FIXED_SETTINGS.len() + 1 + j] = PERMISSION_ROWS[j];
        j += 1;
    }
    rows
};

/// The default tree. `[component.apps_menu]` in `desktop.conf` will be able
/// to replace it later (ADR-0031 section 2); the IDs stay the same.
pub const DEFAULT: &[Group] = &[
    Group {
        id: "programs",
        label: "menu-group-programs",
        // Generated from the app manifests (ADR-0036).
        rows: crate::apps::PROGRAM_ROWS,
    },
    Group {
        id: LINUX,
        label: "menu-group-linux",
        // Known only while Toren runs ([`Tree::set_installed`]).
        rows: &[],
    },
    Group {
        id: "places",
        label: "menu-group-places",
        rows: &[
            place("menu-place-home", "home"),
            place("menu-place-documents", "documents"),
            place("menu-place-pictures", "pictures"),
            place("menu-place-downloads", "downloads"),
            place("menu-place-music", "music"),
            place("menu-place-videos", "videos"),
        ],
    },
    Group {
        id: "settings",
        label: "menu-group-settings",
        rows: &SETTINGS_ROWS,
    },
    Group {
        id: "power",
        label: "menu-group-power",
        rows: &[
            Row::Entry {
                label: "menu-power-off",
                hint: None,
                target: Target::Power(PowerAction::PowerOff),
            },
            Row::Entry {
                label: "menu-power-restart",
                hint: None,
                target: Target::Power(PowerAction::Restart),
            },
        ],
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Groups,
    Entries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeAction {
    /// Open this target. Power targets still go through the confirmation.
    Open(Target),
    /// The entry's app is not installed: show that, keep the menu open.
    NotInstalled(&'static str),
    Close,
}

/// Keyboard and pointer state of an open tree.
pub struct Tree {
    groups: &'static [Group],
    /// Groups shown: a group with no entries (Power without the power
    /// capability) is hidden.
    shown: u8,
    /// How many Linux programs are installed.
    installed: usize,
    group: usize,
    row: Option<usize>,
    pane: Pane,
}

impl Tree {
    /// `power` says whether the compositor holds the power capability; the
    /// Power group is hidden without it. Groups holding power entries must
    /// therefore come last in `groups`.
    pub fn new(groups: &'static [Group], power: bool) -> Self {
        let shown = groups
            .iter()
            .filter(|g| power || !g.rows.iter().any(is_power))
            .count();
        Self {
            groups,
            shown: shown as u8,
            installed: 0,
            group: 0,
            row: None,
            pane: Pane::Groups,
        }
    }

    /// The groups that are shown, with their places among all groups.
    fn visible(&self) -> impl DoubleEndedIterator<Item = (usize, &'static Group)> + use<> {
        let hide_linux = self.installed == 0;
        let groups = self.groups[..self.shown as usize].iter().enumerate();
        groups.filter(move |(_, group)| !(hide_linux && group.id == LINUX))
    }

    pub fn groups(&self) -> impl Iterator<Item = &'static Group> + use<> {
        self.visible().map(|(_, group)| group)
    }

    pub fn group_count(&self) -> usize {
        self.visible().count()
    }

    /// The selected group, by its place among all groups: another number is another group.
    pub fn group(&self) -> usize {
        self.group
    }

    /// The row of the left pane that the selected group has.
    pub fn group_row(&self) -> usize {
        let before = |(place, _): &(usize, _)| *place < self.group;
        self.visible().filter(before).count()
    }

    /// How many Linux programs there are now. The selection stays where it can.
    pub fn set_installed(&mut self, count: usize) {
        self.installed = count;
        if self.groups[self.group].id != LINUX {
            return;
        }
        if count == 0 {
            self.select_group(0);
        } else if self.row.is_some() {
            // Another app may be there now.
            self.enter_entries();
        }
    }

    /// The selected entry row, when the right pane has focus.
    pub fn row(&self) -> Option<usize> {
        self.row
    }

    #[cfg(test)]
    pub fn pane(&self) -> Pane {
        self.pane
    }

    /// Select the first group and the default app (the terminal) in it, or
    /// else its first installed entry, so Enter right after opening
    /// launches the terminal.
    pub fn open(&mut self, installed: &dyn Fn(&str) -> bool) {
        self.select_group(0);
        let usable = |i: &usize| match self.row_at(*i) {
            Some(Row::Entry { target, .. }) => target.app().is_none_or(installed),
            Some(Row::Installed(_)) => true,
            Some(Row::Heading(_)) | None => false,
        };
        let default = |i: &usize| {
            matches!(self.row_at(*i), Some(Row::Entry { target, .. })
                if target.app() == Some(DEFAULT_APP) && installed(DEFAULT_APP))
        };
        let row = self
            .entries()
            .find(default)
            .or_else(|| self.entries().find(usable))
            .or_else(|| self.entries().next());
        if row.is_some() {
            self.row = row;
            self.pane = Pane::Entries;
        }
    }

    /// The selection as a test reads it (`test-trace`): the group's id
    /// (`programs`, `settings`, `power`...), then `app:<id>` for an app entry, the entry's message ID
    /// for any other, or `-` while the left pane has focus.
    #[cfg(any(test, feature = "test-menu-trace"))]
    pub fn selection(&self) -> (&'static str, &'static str, &'static str) {
        let group = self.groups[self.group].id;
        match self.row.and_then(|row| self.row_at(row)) {
            Some(Row::Entry {
                target: Target::App(id),
                ..
            }) => (group, "app:", id),
            Some(Row::Entry { label, .. } | Row::Heading(label)) => (group, "", label),
            Some(Row::Installed(_)) | None => (group, "", "-"),
        }
    }

    /// How many rows the selected group has.
    pub fn row_count(&self) -> usize {
        let group = &self.groups[self.group];
        match group.id {
            LINUX => self.installed,
            _ => group.rows.len(),
        }
    }

    /// Row `row` of the selected group.
    pub fn row_at(&self, row: usize) -> Option<Row> {
        let group = &self.groups[self.group];
        match group.id {
            LINUX => (row < self.installed).then_some(Row::Installed(row)),
            _ => group.rows.get(row).copied(),
        }
    }

    fn entries(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        (0..self.row_count()).filter(|row| !matches!(self.row_at(*row), Some(Row::Heading(_))))
    }

    fn select_group(&mut self, group: usize) {
        self.group = group;
        self.row = None;
        self.pane = Pane::Groups;
    }

    fn enter_entries(&mut self) {
        let first = self.entries().next();
        if first.is_some() {
            self.row = first;
            self.pane = Pane::Entries;
        }
    }

    /// The first or the last group.
    fn select_end(&mut self, last: bool) {
        let mut groups = self.visible();
        let end = if last {
            groups.next_back()
        } else {
            groups.next()
        };
        if let Some((group, _)) = end {
            self.select_group(group);
        }
    }

    fn step(&mut self, down: bool) {
        match self.pane {
            Pane::Groups => {
                let mut groups = self.visible().map(|(group, _)| group);
                let next = if down {
                    groups.find(|&group| group > self.group)
                } else {
                    groups.rfind(|&group| group < self.group)
                };
                self.select_group(next.unwrap_or(self.group));
            }
            Pane::Entries => {
                let current = self.row.unwrap_or(0);
                let next = if down {
                    self.entries().find(|&i| i > current)
                } else {
                    self.entries().rev().find(|&i| i < current)
                };
                if let Some(next) = next {
                    self.row = Some(next);
                }
            }
        }
    }

    /// Page Up or Page Down: `rows` rows up or down in the entries (the
    /// rows one screen of the menu shows), stopping on an entry; in the
    /// groups pane the first or last group, as there is no more than a page.
    pub fn page(&mut self, down: bool, rows: usize) {
        match (self.pane, down) {
            (Pane::Groups, last) => self.select_end(last),
            (Pane::Entries, _) => {
                let current = self.row.unwrap_or(0);
                let rows = rows.max(1);
                let next = if down {
                    let far = current.saturating_add(rows);
                    self.entries()
                        .rfind(|&i| i > current && i <= far)
                        .or_else(|| self.entries().find(|&i| i > current))
                } else {
                    let far = current.saturating_sub(rows);
                    (self.entries().find(|&i| i < current && i >= far))
                        .or_else(|| self.entries().rev().find(|&i| i < current))
                };
                if let Some(next) = next {
                    self.row = Some(next);
                }
            }
        }
    }

    fn activate(&mut self, row: usize, installed: &dyn Fn(&str) -> bool) -> Option<TreeAction> {
        let target = match self.row_at(row)? {
            Row::Entry { target, .. } => target,
            Row::Installed(app) => Target::Installed(app),
            Row::Heading(_) => return None,
        };
        match target.app() {
            Some(app) if !installed(app) => Some(TreeAction::NotInstalled(app)),
            _ => Some(TreeAction::Open(target)),
        }
    }

    /// A key press while the menu is open. Releases are ignored.
    pub fn key(&mut self, event: KeyEvent, installed: &dyn Fn(&str) -> bool) -> Option<TreeAction> {
        if !event.pressed {
            return None;
        }
        match (event.scancode, self.pane) {
            (ESCAPE, _) => return Some(TreeAction::Close),
            (UP, _) => self.step(false),
            (DOWN, _) => self.step(true),
            (HOME, Pane::Groups) => self.select_end(false),
            (END, Pane::Groups) => self.select_end(true),
            (HOME, Pane::Entries) => {
                let first = self.entries().next();
                self.row = first;
            }
            (END, Pane::Entries) => {
                let last = self.entries().next_back();
                self.row = last;
            }
            (RIGHT | ENTER, Pane::Groups) => self.enter_entries(),
            (LEFT, Pane::Entries) => {
                self.row = None;
                self.pane = Pane::Groups;
            }
            (ENTER, Pane::Entries) => {
                let row = self.row?;
                return self.activate(row, installed);
            }
            _ => {}
        }
        None
    }

    /// A click on the group in a row of the left pane (hover selects too, as in most start menus).
    pub fn point_group(&mut self, row: usize) {
        if let Some((group, _)) = self.visible().nth(row)
            && group != self.group
        {
            self.select_group(group);
        }
    }

    /// Moving over an entry changes focus without activating it.
    pub fn point_row(&mut self, row: usize) {
        if matches!(
            self.row_at(row),
            Some(Row::Entry { .. } | Row::Installed(_))
        ) {
            self.row = Some(row);
            self.pane = Pane::Entries;
        }
    }

    /// A click on a row of the right pane. Headings do nothing.
    pub fn click_row(
        &mut self,
        row: usize,
        installed: &dyn Fn(&str) -> bool,
    ) -> Option<TreeAction> {
        let action = self.activate(row, installed)?;
        self.row = Some(row);
        self.pane = Pane::Entries;
        Some(action)
    }
}

fn is_power(row: &Row) -> bool {
    matches!(
        row,
        Row::Entry {
            target: Target::Power(_),
            ..
        }
    )
}

/// Every message ID the tree shows, for the translation test.
#[cfg(test)]
fn message_ids(groups: &[Group]) -> impl Iterator<Item = &'static str> + '_ {
    groups.iter().flat_map(|g| {
        core::iter::once(g.label).chain(g.rows.iter().flat_map(|r| {
            match *r {
                Row::Heading(id) => [Some(id), None],
                Row::Installed(_) => [None, None],
                Row::Entry { label, hint, .. } => [Some(label), hint],
            }
            .into_iter()
            .flatten()
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(scancode: u16) -> KeyEvent {
        KeyEvent {
            scancode,
            pressed: true,
        }
    }

    fn only_terminal(app: &str) -> bool {
        app == "terminal"
    }

    #[test]
    fn every_label_is_a_message_in_every_language() {
        let files = [
            ("en", include_str!("../i18n/en.ftl")),
            ("sv", include_str!("../i18n/sv.ftl")),
            ("de", include_str!("../i18n/de.ftl")),
            ("fr", include_str!("../i18n/fr.ftl")),
        ];
        // App labels come from each app's own i18n/ (ADR-0036, apps.rs).
        let from_manifest = |id: &str| crate::apps::APPS[1..].iter().any(|a| a.label == id);
        let ids = message_ids(DEFAULT).chain([AUTOHIDE_ON]);
        for id in ids.filter(|id| !from_manifest(id)) {
            for (language, file) in files {
                let defined = file
                    .lines()
                    .any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == id));
                assert!(defined, "{id} missing in {language}.ftl");
            }
        }
    }

    #[test]
    fn a_settings_entry_opens_only_a_page_the_app_has() {
        assert_eq!(Target::Settings("appearance").app(), Some(SETTINGS));
        assert_eq!(Target::Settings("localisation").app(), Some(SETTINGS));
        assert_eq!(Target::Settings("network").app(), Some(NO_APP));
    }

    #[test]
    fn settings_has_localisation_and_entries_are_ids_not_paths() {
        let settings = DEFAULT.iter().find(|g| g.id == "settings").unwrap();
        assert!(settings.rows.contains(&Row::Entry {
            label: "menu-settings-localisation",
            hint: Some("menu-settings-localisation-hint"),
            target: Target::Settings("localisation"),
        }));
        for group in DEFAULT {
            for row in group.rows {
                match row {
                    // App IDs follow the manifest rule (ADR-0036, build.rs),
                    // which allows digits.
                    Row::Entry {
                        target: Target::App(id),
                        ..
                    } => assert!(
                        !id.is_empty()
                            && id.bytes().all(|b| {
                                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
                            }),
                        "{id} is not a plain ID"
                    ),
                    Row::Entry {
                        target: Target::Place(id) | Target::Settings(id),
                        ..
                    } => assert!(
                        !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                        "{id} is not a plain ID"
                    ),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn keyboard_walks_groups_then_entries_and_skips_headings() {
        // The Programs rows come from the app manifests (ADR-0036): walk
        // whatever entries there are; Down never stops on a heading.
        let entries: Vec<usize> = (DEFAULT[0].rows.iter().enumerate())
            .filter(|(_, r)| matches!(r, Row::Entry { .. }))
            .map(|(i, _)| i)
            .collect();
        assert!(entries.len() >= 2 && DEFAULT[0].rows.iter().any(|r| matches!(r, Row::Heading(_))));
        let mut tree = Tree::new(DEFAULT, true);
        assert_eq!(tree.key(press(ENTER), &only_terminal), None);
        assert_eq!((tree.pane(), tree.row()), (Pane::Entries, Some(entries[0])));
        for &entry in &entries[1..] {
            assert_eq!(tree.key(press(DOWN), &only_terminal), None);
            assert_eq!(tree.row(), Some(entry), "headings are skipped");
        }
        let last = *entries.last().unwrap();
        tree.key(press(DOWN), &only_terminal);
        assert_eq!(tree.row(), Some(last), "no wrap past the last entry");
        assert_eq!(
            tree.key(press(ENTER), &only_terminal),
            Some(TreeAction::Open(Target::App("terminal")))
        );
        tree.key(press(UP), &only_terminal);
        assert_eq!(tree.row(), Some(entries[entries.len() - 2]));
        tree.key(press(LEFT), &only_terminal);
        assert_eq!((tree.pane(), tree.row()), (Pane::Groups, None));
        tree.key(press(END), &only_terminal);
        assert_eq!(DEFAULT[tree.group()].id, "power");
        tree.key(press(HOME), &only_terminal);
        assert_eq!(tree.group(), 0);
        tree.key(press(UP), &only_terminal);
        assert_eq!(tree.group(), 0, "no wrap above the first group");
    }

    #[test]
    fn entries_of_missing_apps_say_so_instead_of_opening() {
        let mut tree = Tree::new(DEFAULT, true);
        tree.key(press(DOWN), &only_terminal);
        tree.key(press(DOWN), &only_terminal);
        assert_eq!(DEFAULT[tree.group()].id, "settings");
        tree.key(press(RIGHT), &only_terminal);
        assert_eq!(
            tree.key(press(ENTER), &only_terminal),
            Some(TreeAction::NotInstalled(SETTINGS))
        );
        assert_eq!(
            tree.click_row(1, &only_terminal),
            Some(TreeAction::NotInstalled(SETTINGS))
        );
        tree.point_group(1);
        assert_eq!(
            tree.click_row(1, &only_terminal),
            Some(TreeAction::NotInstalled(FILES))
        );
        assert_eq!(
            tree.click_row(1, &|_| true),
            Some(TreeAction::Open(Target::Place("documents")))
        );
    }

    #[test]
    fn headings_and_rows_past_the_end_do_nothing() {
        let heading = DEFAULT[0]
            .rows
            .iter()
            .position(|r| matches!(r, Row::Heading(_)))
            .unwrap();
        let mut tree = Tree::new(DEFAULT, true);
        assert_eq!(tree.click_row(heading, &|_| true), None);
        assert_eq!(tree.click_row(99, &|_| true), None);
        assert_eq!((tree.pane(), tree.row()), (Pane::Groups, None));
    }

    #[test]
    fn power_group_is_hidden_without_the_power_capability() {
        let mut tree = Tree::new(DEFAULT, false);
        assert!(tree.groups().all(|g| g.id != "power"));
        tree.key(press(END), &only_terminal);
        assert_eq!(DEFAULT[tree.group()].id, "settings");
        tree.point_group(3);
        assert_eq!(DEFAULT[tree.group()].id, "settings");
        let mut with_power = Tree::new(DEFAULT, true);
        with_power.key(press(END), &only_terminal);
        with_power.key(press(ENTER), &only_terminal);
        assert_eq!(
            with_power.key(press(ENTER), &only_terminal),
            Some(TreeAction::Open(Target::Power(PowerAction::PowerOff)))
        );
    }

    #[test]
    fn opening_selects_the_terminal_or_the_first_installed_program() {
        // The Programs rows come from the app manifests (ADR-0036).
        let row_of = |id: &str| {
            DEFAULT[0].rows.iter().position(
                |r| matches!(r, Row::Entry { target: Target::App(app), .. } if *app == id),
            )
        };
        let terminal = row_of("terminal");
        let mut tree = Tree::new(DEFAULT, true);
        tree.key(press(END), &only_terminal);
        tree.open(&only_terminal);
        assert_eq!(
            (tree.group(), tree.pane(), tree.row()),
            (0, Pane::Entries, terminal)
        );
        // The terminal stays the default when earlier apps are installed.
        tree.open(&|_| true);
        assert_eq!(tree.row(), terminal);
        // Without a terminal: the first installed entry.
        let first = crate::apps::APPS[1].id;
        tree.open(&|app| app == first);
        assert_eq!(tree.row(), row_of(first));
    }

    #[test]
    fn linux_programs_have_a_group_only_when_there_are_some() {
        let mut tree = Tree::new(DEFAULT, true);
        let ids = |tree: &Tree| tree.groups().map(|g| g.id).collect::<Vec<_>>();
        assert_eq!(ids(&tree), ["programs", "places", "settings", "power"]);
        // Down passes it by, and rows are counted without it.
        tree.key(press(DOWN), &only_terminal);
        assert_eq!((DEFAULT[tree.group()].id, tree.group_row()), ("places", 1));
        tree.set_installed(2);
        assert_eq!(ids(&tree)[1], LINUX);
        assert_eq!((DEFAULT[tree.group()].id, tree.group_row()), ("places", 2));
        tree.key(press(UP), &only_terminal);
        assert_eq!((DEFAULT[tree.group()].id, tree.row_count()), (LINUX, 2));
        tree.key(press(RIGHT), &only_terminal);
        tree.key(press(DOWN), &only_terminal);
        assert_eq!(
            tree.key(press(ENTER), &only_terminal),
            Some(TreeAction::Open(Target::Installed(1)))
        );
        // The list changed: the selection does not stay on what may be another app.
        tree.set_installed(3);
        assert_eq!((tree.pane(), tree.row()), (Pane::Entries, Some(0)));
        assert_eq!(tree.click_row(3, &only_terminal), None);
        assert_eq!(
            tree.click_row(2, &only_terminal),
            Some(TreeAction::Open(Target::Installed(2)))
        );
        tree.set_installed(0);
        assert_eq!((tree.group(), tree.row()), (0, None));
    }

    #[test]
    fn escape_closes_and_releases_are_ignored() {
        let mut tree = Tree::new(DEFAULT, true);
        let release = KeyEvent {
            scancode: ESCAPE,
            pressed: false,
        };
        assert_eq!(tree.key(release, &only_terminal), None);
        assert_eq!(
            tree.key(press(ESCAPE), &only_terminal),
            Some(TreeAction::Close)
        );
    }
}
