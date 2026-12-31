// SPDX-License-Identifier: MIT OR Apache-2.0
//! The list of all apps and what each may do (ADR-0065, "What an app may do"), from the Settings group of the Apps menu. It is the
//! powerbox's own window, so no other program can draw it or press its buttons.
//!
//! By app: a line for each, which opens its Permissions page ([`crate::page`]) in the same window. By right: which apps ask for one of
//! them and which of those have it, to change there.

use crate::dialog::{Folders, Msg, visible};
use crate::ids;
use crate::page::{GRANT_FILES, GRANT_HOME, GRANT_NETWORK, GRANT_SOUND, Grants, Page, turned};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, App, Element, Key, KeyEvent, Length, Modifiers, MsgId, Named, Role, Task, Text, Timer,
    WindowSpec, button, column, label, list, row,
};
use toren_gui_proto::installed::{WINDOWS, rights};
use toren_gui_proto::powerbox::AppInfo;

/// An app of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub label: String,
    /// The manifest's grant bits, of one of Toren's own.
    pub grants: u32,
    /// What it asks for of the [`rights`], and what it has of that. Nothing for one of Toren's own that has no switch for them.
    pub rights: [u8; 2],
}

/// What the list can be about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Right {
    Internet,
    Home,
    Sound,
    /// Those that the user picks for it.
    Files,
    /// The user's whole home.
    AllFiles,
}

impl Right {
    pub const ALL: [Self; 5] = [
        Self::Internet,
        Self::Home,
        Self::Sound,
        Self::Files,
        Self::AllFiles,
    ];
    /// With a column each where all apps are shown. The last one says it too when an app has all files.
    const COLUMNS: [Self; 4] = [Self::Internet, Self::Home, Self::Sound, Self::Files];

    fn name(self) -> MsgId {
        match self {
            Self::Internet => ids::LIST_INTERNET,
            Self::Home => ids::LIST_HOME,
            Self::Sound => ids::LIST_SOUND,
            Self::Files => ids::LIST_FILES,
            Self::AllFiles => ids::LIST_ALL_FILES,
        }
    }

    /// Which of the installed apps' [`rights`] it is. Files are the powerbox's own.
    fn bit(self) -> u8 {
        match self {
            Self::Internet => rights::INTERNET,
            Self::Home => rights::HOME,
            Self::Sound => rights::SOUND,
            Self::Files => 0,
            Self::AllFiles => rights::FILES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListMsg {
    /// All apps, or those that ask for one right.
    Show(Option<Right>),
    Select(usize),
    /// Open the page of the app in this row, or change the right that is shown.
    Use(usize),
    Close,
}

pub struct AppList<G, F> {
    grants: G,
    folders: F,
    apps: Vec<Item>,
    shown: Option<Right>,
    selected: Option<usize>,
    /// The page of one of them.
    page: Option<Page<G, F>>,
    error: Option<MsgId>,
}

impl<G: Grants + Clone, F: Folders + Clone> AppList<G, F> {
    pub fn new(grants: G, folders: F) -> Self {
        Self {
            apps: grants.apps(),
            grants,
            folders,
            shown: None,
            selected: None,
            page: None,
            error: None,
        }
    }

    /// Whether the app has the right, or `None` if it does not ask for it.
    fn has(&self, app: &Item, right: Right) -> Option<bool> {
        let own = |grant| (app.grants & grant != 0).then_some(true);
        let [asks, has] = app.rights;
        if asks & right.bit() != 0 {
            return Some(has & right.bit() != 0);
        }
        match right {
            Right::Files => {
                let asks = is_installed(app) || app.grants & (GRANT_FILES | GRANT_HOME) != 0;
                asks.then(|| !self.grants.switches(&app.id).0)
            }
            Right::Internet => own(GRANT_NETWORK),
            Right::Sound => own(GRANT_SOUND),
            Right::Home | Right::AllFiles => None,
        }
    }

    /// The apps that are shown.
    fn rows(&self) -> Vec<&Item> {
        let asks = |app: &&Item| {
            self.shown
                .is_none_or(|right| self.has(app, right).is_some())
        };
        self.apps.iter().filter(asks).collect()
    }

    fn open(&mut self, app: &Item) {
        let info = AppInfo {
            id: &app.id,
            label: &app.label,
            grants: app.grants,
        };
        let page = Page::new(self.grants.clone(), self.folders.clone(), &info);
        self.page = Some(page.in_list());
    }

    fn turn(&mut self, app: &Item, right: Right) {
        if !can_turn(app, right) {
            return;
        }
        if right == Right::Files {
            let (files_off, write_off) = self.grants.switches(&app.id);
            self.grants.set_switches(&app.id, !files_off, write_off);
            return;
        }
        // It can have changed since the list was made.
        let now = self.grants.rights(&app.id);
        let has = now.map(|[_, has]| turned(has, right.bit()));
        let changed = has
            .ok_or(())
            .and_then(|has| self.grants.set_rights(&app.id, has));
        if changed.is_err() {
            self.error = Some(ids::PAGE_ERROR_RIGHTS);
        }
        self.look(&app.id);
    }

    /// See what the app may do now. If nobody can tell, it is as it was.
    fn look(&mut self, id: &str) {
        if let Some(app) = self.apps.iter_mut().find(|app| app.id == id)
            && let Some(rights) = self.grants.rights(id)
        {
            app.rights = rights;
        }
    }

    fn line(&self, app: &Item) -> Element<'_, Msg> {
        let name = label(Text::data(visible(&app.label)))
            .align(Align::Start)
            .fill()
            .truncate();
        let word = |id| label(Text::id(id)).align(Align::Start);
        let mut cells = vec![name];
        match self.shown {
            None => cells.extend(Right::COLUMNS.map(|right| {
                let has_all = self.has(app, Right::AllFiles) == Some(true);
                let right = match right {
                    Right::Files if has_all => Right::AllFiles,
                    right => right,
                };
                let cell = match self.has(app, right) {
                    Some(true) => word(right.name()),
                    // Nothing is shown for what it does not ask for.
                    Some(false) => word(ids::LIST_OFF).color(Role::TextDim),
                    None => label(Text::data("")), // i18n: data (nothing)
                };
                cell.length(Length::Fixed(CELL))
            })),
            Some(right) => {
                let (id, role) = match self.has(app, right) {
                    _ if !can_turn(app, right) => (ids::LIST_FIXED, Role::TextDim),
                    Some(true) => (ids::LIST_ALLOWED, Role::Text),
                    _ => (ids::LIST_DENIED, Role::TextDim),
                };
                cells.push(word(id).color(role).length(Length::Fixed(2 * CELL)));
            }
        }
        row(cells).spacing(8)
    }
}

/// The width of a column, in logical pixels.
const CELL: u32 = 114;

fn is_installed(app: &Item) -> bool {
    app.id.contains('.')
}

/// Not the internet and the sound of Toren's own apps where the worker that keeps the choices does not run.
fn can_turn(app: &Item, right: Right) -> bool {
    right == Right::Files || app.rights[0] & right.bit() != 0
}

/// Where the app comes from.
fn kind(app: &Item) -> MsgId {
    match app.id.as_str() {
        id if id.starts_with(WINDOWS) => ids::LIST_WINDOWS,
        _ if is_installed(app) => ids::LIST_LINUX,
        _ => ids::LIST_TOREN,
    }
}

impl<G: Grants + Clone, F: Folders + Clone> App for AppList<G, F> {
    type Message = Msg;

    fn title(&self) -> Text {
        match &self.page {
            Some(page) => page.title(),
            None => Text::id(ids::LIST_TITLE),
        }
    }

    fn update(&mut self, message: Msg) -> Task {
        let message = match (message, &mut self.page) {
            (Msg::List(message), None) => message,
            (Msg::List(_), Some(_)) | (_, None) => return Task::None,
            (message, Some(page)) => {
                if page.update(message) != Task::Close {
                    return Task::None;
                }
                self.page = None;
                let row = self.selected.and_then(|row| self.rows().get(row).copied());
                if let Some(id) = row.map(|app| app.id.clone()) {
                    self.look(&id);
                }
                return Task::None;
            }
        };
        self.error = None;
        match message {
            ListMsg::Show(right) => (self.shown, self.selected) = (right, None),
            ListMsg::Select(row) => self.selected = Some(row),
            ListMsg::Use(row) => {
                if let Some(app) = self.rows().get(row).copied().cloned() {
                    self.selected = Some(row);
                    match self.shown {
                        None => self.open(&app),
                        Some(right) => self.turn(&app, right),
                    }
                }
            }
            ListMsg::Close => return Task::Close,
        }
        Task::None
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        if let Some(page) = &self.page {
            return page.key(event);
        }
        let held = [Modifiers::CONTROL, Modifiers::ALT];
        let is_held = held.into_iter().any(|own| event.modifiers.contains(own));
        let closes = matches!(event.key, Key::Named(Named::Escape));
        (closes && !is_held).then_some(Msg::List(ListMsg::Close))
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        self.page.as_ref().map_or_else(Vec::new, App::timers)
    }

    fn view(&self) -> Element<'_, Msg> {
        if let Some(page) = &self.page {
            return page.view();
        }
        let say = |message| Msg::List(message);
        let tab = |right: Option<Right>, id| {
            let name = right.map_or(ids::LIST_ALL, Right::name);
            button(Text::id(name))
                .on_press(say(ListMsg::Show(right)))
                .selected(self.shown == right)
                .id(id)
        };
        let [internet, home, sound, files, all_files] = Right::ALL.map(Some);
        let rows = self.rows();
        let selected = self.selected.filter(|&row| row < rows.len());
        let chosen = selected.map(|row| rows[row]);
        let count = rows.len();
        // The ids are not those of the page's widgets, or the focus would go from one to the other.
        // A list of its own for each, or it would stay where the last one was scrolled to.
        let id = match self.shown {
            None => "apps",
            Some(Right::Internet) => "apps-internet",
            Some(Right::Home) => "apps-home",
            Some(Right::Sound) => "apps-sound",
            Some(Right::Files) => "apps-files",
            Some(Right::AllFiles) => "apps-all-files",
        };
        let apps = list(count, move |at| self.line(rows[at]))
            .name(Text::id(self.shown.map_or(ids::LIST_ALL, Right::name)))
            .selected(selected)
            .on_select(|row| Msg::List(ListMsg::Select(row)))
            .on_activate(|row| Msg::List(ListMsg::Use(row)));
        let mut items = vec![
            label(Text::id(ids::LIST_INTRO)).align(Align::Start),
            // Six in one row have no room for their names.
            row(vec![
                tab(None, "show-all"),
                tab(internet, "show-internet"),
                tab(home, "show-home"),
            ])
            .spacing(4),
            row(vec![
                tab(sound, "show-sound"),
                tab(files, "show-files"),
                tab(all_files, "show-all-files"),
            ])
            .spacing(4),
            Element::from(apps).id(id).fill(),
        ];
        let about = match chosen {
            Some(app) => Text::id(kind(app)).with("app", visible(&app.label)),
            None if count == 0 => Text::id(ids::LIST_NONE),
            None if self.shown == all_files => Text::id(ids::PAGE_NOT_ALL),
            None => Text::id(ids::LIST_CHOOSE),
        };
        items.push(label(about).align(Align::Start).color(Role::TextDim));
        items.push(
            label(Text::id(ids::PAGE_NO_CAMERA))
                .align(Align::Start)
                .color(Role::TextDim),
        );
        if let Some(error) = self.error {
            items.push(label(Text::id(error)).color(Role::Error).status());
        }
        let name = match (self.shown, chosen) {
            (Some(right), Some(app)) if self.has(app, right) == Some(true) => ids::LIST_DENY,
            (Some(_), _) => ids::LIST_ALLOW,
            (None, _) => ids::LIST_OPEN,
        };
        let mut change = button(Text::id(name)).id("change");
        if let Some((at, app)) = selected.zip(chosen)
            && self.shown.is_none_or(|right| can_turn(app, right))
        {
            change = change.on_press(say(ListMsg::Use(at)));
        }
        let close = button(Text::id(ids::PAGE_CLOSE)).on_press(say(ListMsg::Close));
        items.push(row(vec![change, close.id("close-list")]).spacing(8));
        column(items).padding(12).spacing(6)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(720, 644).min(720, 644).uses_escape()
    }
}
