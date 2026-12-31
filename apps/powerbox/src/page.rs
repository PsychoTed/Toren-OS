// SPDX-License-Identifier: MIT OR Apache-2.0
//! An app's Permissions page (ADR-0037 section 5): one place to see and
//! change what the app may do. Opened from the padlock in the app window's
//! title bar or from the list of all apps ([`crate::list`]), drawn by the powerbox in a
//! trusted window so no app can fake or cover it.
//!
//! It shows the switches for what the manifest declares (off: the app's
//! requests answer `NotAllowed`), every grant (kept ones, and "this
//! session" ones while the app runs) with Remove, "Add folder..." to give
//! the app a folder ahead of time through the same dialog, and "Remove
//! all". Every change takes effect at once through revocation.
//!
//! An installed app (ADR-0065) has switches for the internet, the home network and sound too, for as much of that as it asks for.
//! With one that can draw with the graphics card the user chooses whether Toren decides it, or always, or never.
//! It gets files only when the user picks them, so there is no "Add folder..." for it.
//!
//! The work behind the buttons goes through [`Grants`], so the tests run
//! the page on fakes. Keyboard: Up/Down select a grant, Delete removes it,
//! Esc closes.

use crate::dialog::{self, Dialog, Folders, Msg, Offer, Outcome, visible};
use crate::ids;
use crate::list::Item;
use crate::store::Kept;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::app::{
    Align, App, Element, Key, KeyEvent, Modifiers, MsgId, Named, Role, Task, Text, Timer,
    WindowSpec, button, checkbox, column, every, label, row,
};
use toren_gui_proto::PickRequest;
use toren_gui_proto::installed::{WINDOWS, rights};
use toren_gui_proto::powerbox::AppInfo;

/// Launch grant bits from `app.conf` (docs/ABI.md, "Session launcher").
pub const GRANT_FILES: u32 = 1 << 2;
pub const GRANT_FILES_RW: u32 = 1 << 3;
pub const GRANT_NETWORK: u32 = 1 << 6;
pub const GRANT_SOUND: u32 = 1 << 10;
/// `home` (ADR-0045), from the compositor alone. An app with it has no
/// `files` grant, so the two switches mean the home for it.
pub const GRANT_HOME: u32 = 1 << 31;
/// Grants shown at once; the selection scrolls over the rest.
const ROWS: usize = 6;
/// Fewer when there are switches for more than files.
const ROWS_INSTALLED: usize = 2;
/// How often the page looks for grants that came or went meanwhile (an
/// app that exited, a pick in another window).
const REFRESH: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageMsg {
    /// The "may ask for files" switch.
    Files,
    /// The "may change files and folders" switch.
    Write,
    /// One of the [`rights`], on or off.
    Right(u8),
    /// Draw with the graphics card: always, never, or as Toren decides.
    Graphics(Option<bool>),
    Select(usize),
    Move(isize),
    Remove,
    AddFolder,
    RemoveAll,
    Refresh,
    Close,
}

/// One row of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: Vec<u8>,
    pub folder: bool,
    pub write: bool,
    /// `Some(badge)` for a grant of this session, else a kept one.
    pub session: Option<u64>,
    /// The kept grant's object (also set for a session grant made from it).
    pub object: u64,
    pub kept: bool,
}

/// What the page changes, and where it reads the grants from.
pub trait Grants {
    /// The app's switches: (files off, write off).
    fn switches(&self, app: &str) -> (bool, bool);
    /// Set them; turning one off also takes away what it covered.
    fn set_switches(&mut self, app: &str, files_off: bool, write_off: bool);
    /// The app's grants: kept ones and those of running instances.
    fn rows(&self, app: &str) -> Vec<Row>;
    /// Take one away (revoke it, forget it if kept).
    fn remove(&mut self, app: &str, row: &Row);
    fn remove_all(&mut self, app: &str);
    /// Keep a folder for the app, picked on this page.
    fn add_folder(&mut self, app: &str, path: &[u8], write: bool) -> Result<(), ()>;
    /// All apps, for the list.
    fn apps(&self) -> Vec<Item>;
    /// What the app asks for, and what it has of that ([`rights`]). `None`: nobody knows, and it does not ask for any of that or has no switch.
    fn rights(&self, app: &str) -> Option<[u8; 2]>;
    /// From now on it has this.
    fn set_rights(&mut self, app: &str, has: u8) -> Result<(), ()>;
}

/// For the list and the page that it shows.
impl<T: Grants> Grants for &RefCell<&mut T> {
    fn switches(&self, app: &str) -> (bool, bool) {
        self.borrow().switches(app)
    }
    fn set_switches(&mut self, app: &str, files_off: bool, write_off: bool) {
        self.borrow_mut().set_switches(app, files_off, write_off)
    }
    fn rows(&self, app: &str) -> Vec<Row> {
        self.borrow().rows(app)
    }
    fn remove(&mut self, app: &str, row: &Row) {
        self.borrow_mut().remove(app, row)
    }
    fn remove_all(&mut self, app: &str) {
        self.borrow_mut().remove_all(app)
    }
    fn add_folder(&mut self, app: &str, path: &[u8], write: bool) -> Result<(), ()> {
        self.borrow_mut().add_folder(app, path, write)
    }
    fn apps(&self) -> Vec<Item> {
        self.borrow().apps()
    }
    fn rights(&self, app: &str) -> Option<[u8; 2]> {
        self.borrow().rights(app)
    }
    fn set_rights(&mut self, app: &str, has: u8) -> Result<(), ()> {
        self.borrow_mut().set_rights(app, has)
    }
}

pub struct Page<G, F> {
    grants: G,
    folders: F,
    app: String,
    label: String,
    /// The manifest's grant bits.
    declared: u32,
    installed: bool,
    /// As [`Grants::rights`].
    rights: Option<[u8; 2]>,
    selected: Option<usize>,
    /// "Add folder...": the folder dialog shown in the page's window.
    dialog: Option<Dialog<F>>,
    error: Option<MsgId>,
    /// It was opened from the list, and closes to there.
    in_list: bool,
}

impl<G: Grants, F: Folders + Clone> Page<G, F> {
    pub fn new(grants: G, folders: F, info: &AppInfo<'_>) -> Self {
        let &AppInfo {
            id: app,
            label,
            grants: declared,
        } = info;
        let installed = info.is_installed();
        Self {
            rights: grants.rights(app),
            installed,
            grants,
            folders,
            app: String::from(app),
            label: String::from(label),
            declared,
            selected: None,
            dialog: None,
            error: None,
            in_list: false,
        }
    }

    pub fn in_list(mut self) -> Self {
        self.in_list = true;
        self
    }

    fn rows(&self) -> Vec<Row> {
        self.grants.rows(&self.app)
    }

    #[cfg(test)]
    pub fn grants_ref(&self) -> &G {
        &self.grants
    }

    /// Whether the app may ask for folders read-write: declared and on.
    fn may_write(&self) -> bool {
        let (files_off, write_off) = self.grants.switches(&self.app);
        self.declared & GRANT_FILES_RW != 0 && !files_off && !write_off
    }

    fn page_update(&mut self, message: PageMsg) -> Task {
        self.error = None;
        let rows = self.rows();
        let (files_off, write_off) = self.grants.switches(&self.app);
        match message {
            PageMsg::Files => self.grants.set_switches(&self.app, !files_off, write_off),
            PageMsg::Write => self.grants.set_switches(&self.app, files_off, !write_off),
            PageMsg::Right(right) => {
                if let Some([_, has]) = self.rights {
                    self.set_rights(turned(has, right));
                }
            }
            PageMsg::Graphics(choice) => {
                if let Some([_, has]) = self.rights {
                    let said = match choice {
                        Some(true) => rights::SAID_GRAPHICS | rights::GRAPHICS,
                        Some(false) => rights::SAID_GRAPHICS,
                        None => 0,
                    };
                    self.set_rights(has & !(rights::SAID_GRAPHICS | rights::GRAPHICS) | said);
                }
            }
            PageMsg::Select(index) => self.selected = Some(index),
            PageMsg::Move(delta) => {
                if !rows.is_empty() {
                    let last = rows.len() as isize - 1;
                    let at = self.selected.map_or(-1, |i| i as isize);
                    self.selected = Some((at + delta).clamp(0, last) as usize);
                }
            }
            PageMsg::Remove => {
                if let Some(row) = self.selected.and_then(|i| rows.get(i)) {
                    self.grants.remove(&self.app, row);
                    let left = rows.len() - 1;
                    self.selected = self.selected.filter(|_| left > 0).map(|i| i.min(left - 1));
                }
            }
            PageMsg::RemoveAll => {
                self.grants.remove_all(&self.app);
                self.selected = None;
            }
            PageMsg::AddFolder => {
                let request = PickRequest::open_folder(self.may_write());
                self.dialog = Some(Dialog::new(
                    self.folders.clone(),
                    request,
                    "",
                    "",
                    "",
                    crate::START,
                    &self.label,
                    Offer::Nothing,
                ));
            }
            PageMsg::Refresh => self.look(),
            PageMsg::Close => return Task::Close,
        }
        Task::None
    }

    fn set_rights(&mut self, has: u8) {
        if self.grants.set_rights(&self.app, has).is_err() {
            self.error = Some(ids::PAGE_ERROR_RIGHTS);
        }
        self.look();
    }

    /// See what the app may do now. If nobody can tell, it is as it was.
    fn look(&mut self) {
        self.rights = self.grants.rights(&self.app).or(self.rights);
    }

    /// The folder dialog finished: keep what the user chose.
    fn dialog_done(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        if let Some(Outcome::Folder { path }) = dialog.outcome() {
            let write = self.may_write();
            if self.grants.add_folder(&self.app, path, write).is_err() {
                self.error = Some(ids::PAGE_ERROR_ADD);
            }
        }
    }

    /// Who decides whether the app draws with the graphics card, and what that means now.
    fn graphics<'a>(&self, has: u8) -> [Element<'a, Msg>; 2] {
        let draws = has & rights::GRAPHICS != 0;
        let chosen = (has & rights::SAID_GRAPHICS != 0).then_some(draws);
        let choice = |what, text, id| {
            button(Text::id(text))
                .on_press(Msg::Page(PageMsg::Graphics(what)))
                .selected(chosen == what)
                .id(id)
        };
        let now = match draws {
            // Proton comes with what it needs for that.
            true if self.app.starts_with(WINDOWS) => ids::PAGE_GRAPHICS_CARD,
            true => ids::PAGE_GRAPHICS_FETCH,
            false => ids::PAGE_GRAPHICS_PROCESSOR,
        };
        [
            row(vec![
                label(Text::id(ids::PAGE_GRAPHICS))
                    .align(Align::Start)
                    .fill(),
                choice(None, ids::PAGE_GRAPHICS_AUTOMATIC, "graphics-automatic"),
                choice(Some(true), ids::PAGE_GRAPHICS_ALWAYS, "graphics-always"),
                choice(Some(false), ids::PAGE_GRAPHICS_NEVER, "graphics-never"),
            ])
            .spacing(4),
            label(Text::id(now))
                .align(Align::Start)
                .color(Role::TextDim),
        ]
    }

    fn row_text(row: &Row) -> Text {
        let name = visible(&dialog::display(&row.name));
        let kind = match (row.folder, row.write) {
            (true, true) => "folder-write",
            (true, false) => "folder-read",
            (false, true) => "file-write",
            (false, false) => "file-read",
        };
        let lifetime = if row.kept { "kept" } else { "session" };
        Text::id(ids::PAGE_ROW)
            .with("name", name)
            .with("kind", String::from(kind))
            .with("lifetime", String::from(lifetime))
    }
}

impl<G: Grants, F: Folders + Clone> App for Page<G, F> {
    type Message = Msg;

    fn title(&self) -> Text {
        match &self.dialog {
            Some(dialog) => dialog.title(),
            None => Text::id(ids::PAGE_TITLE).with("app", visible(&self.label)),
        }
    }

    fn update(&mut self, message: Msg) -> Task {
        if let Some(dialog) = &mut self.dialog {
            if let Msg::Page(PageMsg::Refresh) = message {
                return Task::None;
            }
            if dialog.update(message) == Task::Close {
                self.dialog_done();
            }
            return Task::None;
        }
        match message {
            Msg::Page(message) => self.page_update(message),
            _ => Task::None,
        }
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        if let Some(dialog) = &self.dialog {
            return dialog.key(event);
        }
        if event.modifiers.contains(Modifiers::CONTROL) || event.modifiers.contains(Modifiers::ALT)
        {
            return None;
        }
        let page = match event.key {
            Key::Named(Named::ArrowUp) => PageMsg::Move(-1),
            Key::Named(Named::ArrowDown) => PageMsg::Move(1),
            Key::Named(Named::Delete) => PageMsg::Remove,
            Key::Named(Named::Escape) => PageMsg::Close,
            _ => return None,
        };
        Some(Msg::Page(page))
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        vec![every("refresh", REFRESH, Msg::Page(PageMsg::Refresh))]
    }

    fn view(&self) -> Element<'_, Msg> {
        if let Some(dialog) = &self.dialog {
            return dialog.view();
        }
        let (files_off, write_off) = self.grants.switches(&self.app);
        let mut items = vec![
            label(Text::id(ids::PAGE_INTRO).with("app", visible(&self.label))).align(Align::Start),
        ];
        let page = |m| Msg::Page(m);
        if let Some([asks, has]) = self.rights {
            for (right, text, id) in [
                (rights::INTERNET, ids::PAGE_INTERNET, "internet"),
                (rights::HOME, ids::PAGE_NETWORK, "network"),
                (rights::SOUND, ids::PAGE_SOUND, "sound"),
            ] {
                if asks & right != 0 {
                    items.push(
                        checkbox(Text::id(text), has & right != 0)
                            .on_press(page(PageMsg::Right(right)))
                            .id(id),
                    );
                }
            }
        }
        if let Some([asks, has]) = self.rights
            && asks & rights::FILES != 0
        {
            items.push(
                checkbox(Text::id(ids::PAGE_ALL_FILES), has & rights::FILES != 0)
                    .on_press(page(PageMsg::Right(rights::FILES)))
                    .id("all-files"),
            );
            items.push(
                label(Text::id(ids::PAGE_NOT_ALL))
                    .align(Align::Start)
                    .color(Role::TextDim),
            );
        }
        if let Some([asks, has]) = self.rights
            && asks & rights::GRAPHICS != 0
        {
            items.extend(self.graphics(has));
        }
        if self.installed {
            items.push(
                label(Text::id(ids::PAGE_NO_CAMERA))
                    .align(Align::Start)
                    .color(Role::TextDim),
            );
        }
        if self.installed || self.declared & GRANT_FILES != 0 {
            items.push(
                checkbox(Text::id(ids::PAGE_FILES), !files_off)
                    .on_press(page(PageMsg::Files))
                    .id("files"),
            );
        }
        if self.installed || self.declared & GRANT_FILES_RW != 0 {
            items.push(
                checkbox(Text::id(ids::PAGE_WRITE), !write_off)
                    .on_press(page(PageMsg::Write))
                    .id("write"),
            );
        }
        if self.declared & GRANT_HOME != 0 {
            items.push(
                checkbox(Text::id(ids::PAGE_HOME), !files_off)
                    .on_press(page(PageMsg::Files))
                    .id("files"),
            );
            items.push(
                checkbox(Text::id(ids::PAGE_HOME_WRITE), !write_off)
                    .on_press(page(PageMsg::Write))
                    .id("write"),
            );
        }
        let asks = self.rights.is_some_and(|[asks, _]| asks != 0);
        if !self.installed
            && !asks
            && self.declared & (GRANT_FILES | GRANT_FILES_RW | GRANT_HOME) == 0
        {
            items.push(label(Text::id(ids::PAGE_NOTHING_DECLARED)).color(Role::TextDim));
        }
        items.push(label(Text::id(ids::PAGE_GRANTED)).align(Align::Start));
        let rows = self.rows();
        let selected = self.selected.filter(|&i| i < rows.len());
        let mut list = Vec::new();
        let most = if self.installed { ROWS_INSTALLED } else { ROWS };
        let first = selected
            .unwrap_or(0)
            .saturating_sub(most / 2)
            .min(rows.len().saturating_sub(most));
        if first > 0 {
            list.push(
                label(Text::id(ids::MORE_ABOVE).with("count", first as i64)).color(Role::TextDim),
            );
        }
        for (index, row) in rows.iter().enumerate().skip(first).take(most) {
            list.push(
                button(Self::row_text(row))
                    .on_press(page(PageMsg::Select(index)))
                    .align(Align::Start)
                    .selected(selected == Some(index)),
            );
        }
        let below = rows.len().saturating_sub(first + most);
        if below > 0 {
            list.push(
                label(Text::id(ids::MORE_BELOW).with("count", below as i64)).color(Role::TextDim),
            );
        }
        if rows.is_empty() {
            list.push(label(Text::id(ids::PAGE_NONE)).color(Role::TextDim));
        }
        items.push(column(list).spacing(4));
        if let Some(error) = self.error {
            items.push(label(Text::id(error)).color(Role::Error).status());
        }
        let remove = button(Text::id(ids::PAGE_REMOVE));
        let remove = if selected.is_some() {
            remove.on_press(page(PageMsg::Remove))
        } else {
            remove
        };
        let add = button(Text::id(ids::PAGE_ADD_FOLDER));
        let add = if self.declared & GRANT_FILES != 0 && !files_off {
            add.on_press(page(PageMsg::AddFolder))
        } else {
            add
        };
        let all = button(Text::id(ids::PAGE_REMOVE_ALL));
        let all = if rows.is_empty() {
            all
        } else {
            all.on_press(page(PageMsg::RemoveAll))
        };
        let buttons = match self.installed {
            true => vec![remove, all],
            false => vec![remove, add.id("add"), all],
        };
        items.push(row(buttons).spacing(8));
        items.push(
            button(Text::id(match self.in_list {
                true => ids::PAGE_BACK,
                false => ids::PAGE_CLOSE,
            }))
            .on_press(page(PageMsg::Close))
            .id("close"),
        );
        column(items).padding(12).spacing(4)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(520, 644).min(400, 644).uses_escape()
    }
}

/// `has` with this one of the [`rights`] on if it was off, and off if it was on.
pub fn turned(has: u8, right: u8) -> u8 {
    let said = match right {
        rights::HOME => rights::SAID_HOME,
        _ => 0,
    };
    has ^ right | said
}

/// The page's rows: session grants first (newest last), then kept grants
/// not in use this session, most recent first.
pub fn merge(sessions: &[crate::state::Session], kept: &[Kept]) -> Vec<Row> {
    let mut rows: Vec<Row> = sessions
        .iter()
        .map(|s| Row {
            name: s.name.clone(),
            folder: s.folder,
            write: s.write,
            session: Some(s.badge),
            object: s.object,
            kept: kept.iter().any(|k| k.object == s.object),
        })
        .collect();
    for k in kept {
        if !sessions.iter().any(|s| s.object == k.object) {
            rows.push(Row {
                name: k.name.clone(),
                folder: k.folder,
                write: k.write,
                session: None,
                object: k.object,
                kept: true,
            });
        }
    }
    rows
}
