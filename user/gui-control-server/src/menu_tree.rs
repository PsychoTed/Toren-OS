// SPDX-License-Identifier: MIT OR Apache-2.0
//! The start menu tree (ADR-0031 section 2), without drawing.
//!
//! Two levels: groups on the left, entries on the right. Entries are IDs
//! only: app IDs (ADR-0028 section 6), well-known place IDs and settings
//! pages. The menu never lists files, so the compositor needs no read grant
//! to the user's data. Every visible text is a Fluent message ID from
//! `i18n/en.ftl` (CONTRIBUTING rule 6); this module never holds a label.
//!
//! An entry whose app is not installed yet (Files, Settings) stays in the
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
}

impl Target {
    /// The app that must be installed for this entry to work.
    pub fn app(self) -> Option<&'static str> {
        match self {
            Self::App(id) => Some(id),
            Self::Place(_) => Some(FILES),
            Self::Settings(page) if SETTINGS_PAGES.contains(&page) => Some(SETTINGS),
            Self::Settings(_) => Some(NO_APP),
            Self::Power(_) | Self::AutoHide | Self::Permissions(_) => None,
        }
    }
}

pub const FILES: &str = "files";
/// The auto-hide toggle's label in each state.
pub const AUTOHIDE_OFF: &str = "menu-settings-autohide-off";
pub const AUTOHIDE_ON: &str = "menu-settings-autohide-on";
pub const SETTINGS: &str = "settings";
/// The pages the Settings app has. Entries for later pages stay dimmed.
const SETTINGS_PAGES: [&str; 1] = ["appearance"];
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
}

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
    Open {
        target: Target,
        keyboard: bool,
    },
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
            group: 0,
            row: None,
            pane: Pane::Groups,
        }
    }

    pub fn groups(&self) -> &'static [Group] {
        &self.groups[..self.shown as usize]
    }

    pub fn group(&self) -> usize {
        self.group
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
        let usable = |i: &usize| match self.rows()[*i] {
            Row::Entry { target, .. } => target.app().is_none_or(installed),
            Row::Heading(_) => false,
        };
        let default = |i: &usize| {
            matches!(self.rows()[*i], Row::Entry { target, .. }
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
        match self.row.map(|row| self.rows()[row]) {
            Some(Row::Entry {
                target: Target::App(id),
                ..
            }) => (group, "app:", id),
            Some(Row::Entry { label, .. } | Row::Heading(label)) => (group, "", label),
            None => (group, "", "-"),
        }
    }

    pub fn rows(&self) -> &'static [Row] {
        self.groups[self.group].rows
    }

    fn entries(&self) -> impl DoubleEndedIterator<Item = usize> + use<> {
        self.rows()
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Entry { .. }))
            .map(|(i, _)| i)
    }

    fn select_group(&mut self, group: usize) {
        self.group = group;
        self.row = None;
        self.pane = Pane::Groups;
    }

    fn enter_entries(&mut self) {
        if let Some(first) = self.entries().next() {
            self.row = Some(first);
            self.pane = Pane::Entries;
        }
    }

    fn step(&mut self, down: bool) {
        match self.pane {
            Pane::Groups => {
                let last = self.groups().len() - 1;
                let next = if down {
                    (self.group + 1).min(last)
                } else {
                    self.group.saturating_sub(1)
                };
                self.select_group(next);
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
            (Pane::Groups, false) => self.select_group(0),
            (Pane::Groups, true) => self.select_group(self.groups().len() - 1),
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

    fn activate(
        &mut self,
        row: usize,
        keyboard: bool,
        installed: &dyn Fn(&str) -> bool,
    ) -> Option<TreeAction> {
        let Row::Entry { target, .. } = *self.rows().get(row)? else {
            return None;
        };
        match target.app() {
            Some(app) if !installed(app) => Some(TreeAction::NotInstalled(app)),
            _ => Some(TreeAction::Open { target, keyboard }),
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
            (HOME, Pane::Groups) => self.select_group(0),
            (END, Pane::Groups) => self.select_group(self.groups().len() - 1),
            (HOME, Pane::Entries) => self.row = self.entries().next(),
            (END, Pane::Entries) => self.row = self.entries().next_back(),
            (RIGHT | ENTER, Pane::Groups) => self.enter_entries(),
            (LEFT, Pane::Entries) => {
                self.row = None;
                self.pane = Pane::Groups;
            }
            (ENTER, Pane::Entries) => {
                let row = self.row?;
                return self.activate(row, true, installed);
            }
            _ => {}
        }
        None
    }

    /// A click on a group (hover selects too, as in most start menus).
    pub fn point_group(&mut self, group: usize) {
        if group < self.groups().len() && group != self.group {
            self.select_group(group);
        }
    }

    /// Moving over an entry changes focus without activating it.
    pub fn point_row(&mut self, row: usize) {
        if matches!(self.rows().get(row), Some(Row::Entry { .. })) {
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
        let action = self.activate(row, false, installed)?;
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
        assert_eq!(Target::Settings("localisation").app(), Some(NO_APP));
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
            Some(TreeAction::Open {
                target: Target::App("terminal"),
                keyboard: true
            })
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
            Some(TreeAction::NotInstalled(NO_APP))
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
            Some(TreeAction::Open {
                target: Target::Place("documents"),
                keyboard: false
            })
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
        assert!(tree.groups().iter().all(|g| g.id != "power"));
        tree.key(press(END), &only_terminal);
        assert_eq!(DEFAULT[tree.group()].id, "settings");
        tree.point_group(3);
        assert_eq!(DEFAULT[tree.group()].id, "settings");
        let mut with_power = Tree::new(DEFAULT, true);
        with_power.key(press(END), &only_terminal);
        with_power.key(press(ENTER), &only_terminal);
        assert_eq!(
            with_power.key(press(ENTER), &only_terminal),
            Some(TreeAction::Open {
                target: Target::Power(PowerAction::PowerOff),
                keyboard: true
            })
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
