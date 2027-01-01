// SPDX-License-Identifier: MIT OR Apache-2.0
//! The start menu tree (ADR-0031 section 2), without drawing.
//!
//! Two levels: groups on the left, entries on the right. Entries are IDs
//! only: app IDs (ADR-0028 section 6), well-known place IDs and settings
//! pages. The menu never lists files, so the compositor needs no read grant
//! to the user's data. Every visible text is a Fluent message ID from
//! `i18n/en.ftl` (CONTRIBUTING rule 6); this module never holds a label.
//! The programs ([`Group::programs`]) are the exception: the tree knows
//! which there are, and the menu has their names.
//!
//! An entry whose app or settings page does not exist yet stays in the
//! tree, drawn dimmed; choosing it yields [`TreeAction::NotInstalled`] so the
//! menu can say so instead of doing nothing.
#![forbid(unsafe_code)]

use libtoren::PowerAction;
use toren_gui_proto::installed::Kind;

use crate::apps::APPS;
use crate::programs::{Program, Programs};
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
    /// All apps and what each may do, drawn by the powerbox
    /// (ADR-0037 section 5).
    Permissions,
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
            Self::Power(_) | Self::AutoHide | Self::Permissions | Self::Installed(_) => None,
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

/// One row on the right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Entry {
        label: &'static str,
        /// A second, dimmer line, such as "Language and keyboard layout".
        hint: Option<&'static str>,
        target: Target,
    },
    Program(Program),
}

/// The group with the window that installs Toren.
const SETUP: &str = "setup";

pub struct Group {
    /// The group's ID in `[component.apps_menu]` (read once desktop.conf
    /// can replace the tree).
    #[cfg_attr(not(test), allow(dead_code))]
    pub id: &'static str,
    pub label: &'static str,
    pub rows: &'static [Row],
    /// Instead of `rows`: the programs of this kind, known only while Toren runs ([`Tree::set_programs`]).
    /// The group is hidden while there are none.
    pub programs: Option<Kind>,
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

const fn programs(id: &'static str, label: &'static str, kind: Kind) -> Group {
    Group {
        id,
        label,
        rows: &[],
        programs: Some(kind),
    }
}

/// The app that Enter launches right after the menu opens.
const DEFAULT_APP: &str = "terminal";

/// The Settings group.
const SETTINGS_ROWS: [Row; 4] = [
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
    Row::Entry {
        label: "menu-settings-permissions",
        hint: Some("menu-settings-permissions-hint"),
        target: Target::Permissions,
    },
];

/// The default tree. `[component.apps_menu]` in `desktop.conf` will be able
/// to replace it later (ADR-0031 section 2); the IDs stay the same.
pub const DEFAULT: &[Group] = &[
    programs("programs", "menu-group-programs", Kind::Program),
    programs("games", "menu-group-games", Kind::Game),
    programs("tools", "menu-group-tools", Kind::Tool),
    Group {
        id: SETUP,
        label: "menu-group-setup",
        // Only in the boot that installs ([`Tree::set_setup`]).
        rows: crate::apps::SETUP_ROWS,
        programs: None,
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
        programs: None,
    },
    Group {
        id: "settings",
        label: "menu-group-settings",
        rows: &SETTINGS_ROWS,
        programs: None,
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
        programs: None,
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
    programs: Programs,
    /// Toren was started to be installed.
    setup: bool,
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
            programs: Programs::EMPTY,
            setup: false,
            group: 0,
            row: None,
            pane: Pane::Groups,
        }
    }

    /// The groups that are shown, with their places among all groups.
    fn visible(&self) -> impl DoubleEndedIterator<Item = (usize, &'static Group)> + use<> {
        let filled = Kind::ALL.map(|kind| (self.programs.count(kind) != 0).then_some(kind));
        let setup = self.setup;
        let groups = self.groups[..self.shown as usize].iter().enumerate();
        groups.filter(move |(_, group)| match group.programs {
            Some(_) => filled.contains(&group.programs),
            None => setup || group.id != SETUP,
        })
    }

    /// Toren was started to be installed: show the window that does it.
    pub fn set_setup(&mut self) {
        self.setup = true;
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

    /// All programs, in the order of the menu.
    pub fn programs(&self) -> impl Iterator<Item = Program> + '_ {
        let kinds = self.groups.iter().filter_map(|group| group.programs);
        kinds.flat_map(move |kind| {
            (0..self.programs.count(kind)).filter_map(move |row| self.programs.at(kind, row))
        })
    }

    /// The programs that there are now, and the one among them that was selected, if it is still there.
    pub fn set_programs(&mut self, arrange: impl FnOnce(&mut Programs), selected: Option<Program>) {
        arrange(&mut self.programs);
        let Some(kind) = self.groups[self.group].programs else {
            return;
        };
        let count = self.programs.count(kind);
        if count == 0 {
            self.select_end(false);
        } else if let Some(row) = self.row {
            let same = selected.and_then(|program| self.programs.row_of(kind, program));
            // It can have gone to another group: then the one that took its place.
            self.row = Some(same.unwrap_or(row.min(count - 1)));
        }
    }

    /// The selected program.
    pub fn program(&self) -> Option<Program> {
        match self.row_at(self.row?)? {
            Row::Program(program) => Some(program),
            Row::Entry { .. } => None,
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
        self.select_end(false);
        let app = |i: &usize| self.row_at(*i).and_then(|row| target(row).app());
        let usable = |i: &usize| app(i).is_none_or(installed);
        let default = |i: &usize| app(i) == Some(DEFAULT_APP) && installed(DEFAULT_APP);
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
            Some(Row::Entry { label, .. }) => (group, "", label),
            // The menu knows their ids.
            Some(Row::Program(_)) | None => (group, "", "-"),
        }
    }

    /// How many rows the selected group has.
    pub fn row_count(&self) -> usize {
        let group = &self.groups[self.group];
        match group.programs {
            Some(kind) => self.programs.count(kind),
            None => group.rows.len(),
        }
    }

    /// Row `row` of the selected group.
    pub fn row_at(&self, row: usize) -> Option<Row> {
        let group = &self.groups[self.group];
        match group.programs {
            Some(kind) => self.programs.at(kind, row).map(Row::Program),
            None => group.rows.get(row).copied(),
        }
    }

    fn entries(&self) -> core::ops::Range<usize> {
        0..self.row_count()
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
        let target = target(self.row_at(row)?);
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
        if row < self.row_count() {
            self.row = Some(row);
            self.pane = Pane::Entries;
        }
    }

    /// A click on a row of the right pane.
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

/// What a row opens.
fn target(row: Row) -> Target {
    match row {
        Row::Entry { target, .. } => target,
        Row::Program(Program::Own(index)) => Target::App(APPS.get(index).map_or(NO_APP, |a| a.id)),
        Row::Program(Program::Installed(index)) => Target::Installed(index),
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
                Row::Program(_) => [None, None],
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
    use crate::installed::List;
    use toren_gui_proto::installed::Name;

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

    /// With all of Toren's own programs, and so many installed ones in each group.
    fn tree(power: bool, installed: usize) -> Tree {
        let mut tree = Tree::new(DEFAULT, power);
        set(&mut tree, installed, None);
        tree
    }

    fn set(tree: &mut Tree, installed: usize, selected: Option<Program>) {
        let mut list = Box::new(List::EMPTY);
        for index in 0..installed * 3 {
            // After the others.
            let name = Name::clean(&format!("zz{index:03}")).unwrap();
            assert!(list.add(&format!("a.b{index}"), &name, false, [0; 2]));
        }
        let kind = |program| match program {
            Program::Own(index) => Kind::of(APPS[index].category),
            Program::Installed(index) => Kind::ALL[index % 3],
        };
        tree.set_programs(|programs| programs.arrange(APPS, &list, kind), selected);
    }

    fn row_of(tree: &Tree, id: &str) -> Option<usize> {
        (0..tree.row_count()).find(|&row| {
            let program = tree.row_at(row).map(target);
            program
                == Some(Target::App(
                    APPS.iter().find(|app| app.id == id).unwrap().id,
                ))
        })
    }

    #[test]
    fn keyboard_walks_groups_then_entries() {
        let mut tree = tree(true, 0);
        let count = tree.row_count();
        assert!(count >= 2);
        assert_eq!(tree.key(press(ENTER), &only_terminal), None);
        assert_eq!((tree.pane(), tree.row()), (Pane::Entries, Some(0)));
        for row in 1..count {
            assert_eq!(tree.key(press(DOWN), &only_terminal), None);
            assert_eq!(tree.row(), Some(row));
        }
        tree.key(press(DOWN), &only_terminal);
        assert_eq!(tree.row(), Some(count - 1), "no wrap past the last entry");
        tree.key(press(UP), &only_terminal);
        assert_eq!(tree.row(), Some(count - 2));
        let terminal = row_of(&tree, "terminal").unwrap();
        tree.point_row(terminal);
        assert_eq!(
            tree.key(press(ENTER), &only_terminal),
            Some(TreeAction::Open(Target::App("terminal")))
        );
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
        tree.point_group(0);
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
    fn rows_past_the_end_do_nothing() {
        let mut tree = tree(true, 0);
        let count = tree.row_count();
        assert_eq!(tree.click_row(count, &|_| true), None);
        tree.point_row(count);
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
    fn opening_selects_the_terminal_or_the_first_program() {
        let mut tree = tree(true, 1);
        let terminal = row_of(&tree, "terminal");
        assert!(terminal.is_some());
        tree.key(press(END), &only_terminal);
        // The terminal is the default also when all the others are there.
        for installed in [&only_terminal as &dyn Fn(&str) -> bool, &|_| true] {
            tree.open(installed);
            assert_eq!(
                (tree.group(), tree.pane(), tree.row()),
                (0, Pane::Entries, terminal)
            );
        }
        // Without it, the first one.
        let other = (0..).find(|&row| Some(row) != terminal);
        let id = other.and_then(|row| target(tree.row_at(row)?).app());
        tree.open(&|app| Some(app) == id);
        assert_eq!(tree.row(), other);
    }

    #[test]
    fn a_group_of_programs_is_there_when_it_has_some() {
        let ids = |tree: &Tree| tree.groups().map(|g| g.id).collect::<Vec<_>>();
        let mut none = Tree::new(DEFAULT, true);
        assert_eq!(ids(&none), ["places", "settings", "power"]);
        none.open(&|_| true);
        assert_eq!(DEFAULT[none.group()].id, "places");
        let mut tree = tree(true, 1);
        let all = ["programs", "games", "tools", "places", "settings", "power"];
        assert_eq!(ids(&tree), all);
        tree.point_group(1);
        let of_torens = tree.row_count() - 1;
        set(&mut tree, 3, None);
        assert_eq!(tree.row_count(), of_torens + 3);
        let installed = |index| Some(TreeAction::Open(Target::Installed(index)));
        assert_eq!(tree.click_row(of_torens + 1, &only_terminal), installed(4));
        // The selection follows the program.
        assert_eq!(tree.program(), Some(Program::Installed(4)));
        set(&mut tree, 3, Some(Program::Installed(7)));
        assert_eq!(tree.row(), Some(of_torens + 2));
        // It is gone, and so is its place.
        set(&mut tree, 1, Some(Program::Installed(4)));
        assert_eq!(tree.row(), Some(of_torens));
        // All are gone: the group before is hidden, and another one is selected.
        tree.set_programs(
            |programs| programs.arrange(APPS, &List::EMPTY, |_| Kind::Program),
            None,
        );
        assert_eq!(ids(&tree), ["programs", "places", "settings", "power"]);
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
