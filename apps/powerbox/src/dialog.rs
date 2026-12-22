// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file dialog (ADR-0037 sections 3 and 8): one pick, as a toolkit app.
//!
//! The dialog only browses and records what the user chose
//! ([`Outcome`]); the service turns that into a grant afterwards. Folders
//! come through [`Folders`], so the tests run it on a fake volume.
//!
//! Keyboard first: Up/Down (Page Up/Down, Home/End) select, Enter opens a
//! folder or confirms, Esc cancels, Alt+Up or Backspace (when no name is
//! being typed) go to the parent folder, typing a letter jumps to the next
//! entry starting with it; in a save dialog typing edits the file name.

use crate::ids;
use crate::page::PageMsg;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, App, Element, Key, KeyEvent, Modifiers, MsgId, Named, Role, Task, Text, WindowSpec,
    button, checkbox, column, label, row,
};
use toren_gui_proto::{PickKind, PickRequest, pick};

/// Entries shown at once; the selection scrolls the window over the list.
pub const ROWS: usize = 7;
/// Entries read from one folder at most, so a huge folder cannot exhaust
/// the dialog's memory.
pub const MAX_ENTRIES: usize = 4096;
/// The powerbox's private directory (its kept grants), never listed: the
/// folder it is in and its name (tfs-server `access::POWERBOX_ROOT`).
const PRIVATE: (&[u8], &[u8]) = (b"/config", b"powerbox");
/// The apps' private folders (`service::APP_DATA`), never listed either:
/// another app must not be given one through a pick (ADR-0038 section 5).
const APPS: (&[u8], &[u8]) = (b"/user", b"apps");

/// One entry of a folder, its name as TFS stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: Vec<u8>,
    pub folder: bool,
}

/// Where the dialog reads folders from.
pub trait Folders {
    /// The entries of the folder at `path` (absolute, `/`-separated), in
    /// any order; at most [`MAX_ENTRIES`] are used.
    fn list(&self, path: &[u8]) -> Result<Vec<Entry>, ()>;
}

/// What the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Cancelled,
    /// A file: its absolute path, and whether it exists (a save under a
    /// new name: the service creates it first).
    File {
        path: Vec<u8>,
        exists: bool,
    },
    Folder {
        path: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Up,
    /// A click on the entry with this index in the (filtered) list.
    Entry(usize),
    Move(isize),
    Confirm,
    Cancel,
    Type(char),
    Erase,
    /// The "keep" check box: open again later / always allow here.
    Keep,
    /// A message of the Permissions page around a dialog.
    Page(PageMsg),
}

pub struct Dialog<F> {
    folders: F,
    kind: PickKind,
    write: bool,
    /// The extensions to show (open and save), empty for all.
    extensions: Vec<String>,
    filter_label: String,
    /// The current folder's names from the root.
    path: Vec<Vec<u8>>,
    entries: Vec<Entry>,
    selected: Option<usize>,
    /// The entry clicked last, for a second click that opens it.
    clicked: Option<usize>,
    /// The save dialog's file name.
    name: String,
    error: Option<MsgId>,
    outcome: Option<Outcome>,
    /// The app's label, for the check box.
    app: String,
    /// Whether the dialog offers to keep the grant (not when a folder is
    /// added on the Permissions page: that is always kept).
    offer_keep: bool,
    /// The user ticked it (off by default, ADR-0037 section 4).
    keep: bool,
}

impl<F: Folders> Dialog<F> {
    /// A dialog for `request` from the app labelled `app`, starting in
    /// `start` (absolute) or, if that cannot be listed, the root.
    /// `offer_keep` shows the check box that keeps the grant.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        folders: F,
        request: PickRequest,
        name: &str,
        label: &str,
        filter: &str,
        start: &[u8],
        app: &str,
        offer_keep: bool,
    ) -> Self {
        let mut dialog = Self {
            folders,
            kind: request.kind,
            write: request.write,
            extensions: filter
                .split(' ')
                .filter(|e| !e.is_empty())
                .map(String::from)
                .collect(),
            filter_label: String::from(label),
            path: split(start),
            entries: Vec::new(),
            selected: None,
            clicked: None,
            name: String::from(name),
            error: None,
            outcome: None,
            app: String::from(app),
            offer_keep,
            keep: false,
        };
        if !dialog.load() {
            dialog.path.clear();
            dialog.load();
        }
        dialog
    }

    /// What the user chose, once the dialog closed itself; `None` if the
    /// window went away first (the compositor ended the pick).
    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    /// Whether the user ticked "keep" (open again later, always allow).
    pub fn keep(&self) -> bool {
        self.offer_keep && self.keep
    }

    /// The current folder as an absolute path.
    pub fn folder_path(&self) -> Vec<u8> {
        join(&self.path, None)
    }

    /// Read the current folder. False if it cannot be listed (the error
    /// is shown and the list is empty).
    fn load(&mut self) -> bool {
        self.selected = None;
        self.clicked = None;
        match self.folders.list(&self.folder_path()) {
            Ok(mut entries) => {
                entries.truncate(MAX_ENTRIES);
                for (parent, name) in [PRIVATE, APPS] {
                    if self.folder_path() == parent {
                        entries.retain(|e| e.name != name);
                    }
                }
                let shown = |e: &Entry| e.folder || self.matches(&e.name);
                entries.retain(shown);
                // Folders first, then by name, case folded like a person reads.
                entries.sort_by(|a, b| {
                    b.folder
                        .cmp(&a.folder)
                        .then_with(|| fold(&a.name).cmp(&fold(&b.name)))
                        .then_with(|| a.name.cmp(&b.name))
                });
                self.entries = entries;
                self.error = None;
                if !self.entries.is_empty() {
                    self.selected = Some(0);
                }
                true
            }
            Err(()) => {
                self.entries.clear();
                self.error = Some(ids::ERROR_LIST);
                false
            }
        }
    }

    /// Files a folder pick never lists; open and save show the filter's.
    fn matches(&self, name: &[u8]) -> bool {
        if self.kind == PickKind::OpenFolder {
            return false;
        }
        self.extensions.is_empty()
            || self.extensions.iter().any(|ext| {
                name.len() > ext.len() + 1
                    && name[name.len() - ext.len() - 1] == b'.'
                    && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes())
            })
    }

    fn enter(&mut self, index: usize) {
        let Some(entry) = self.entries.get(index).cloned() else {
            return;
        };
        if entry.folder {
            self.path.push(entry.name);
            if !self.load() {
                self.path.pop();
                self.load();
                self.error = Some(ids::ERROR_LIST);
            }
        } else {
            self.selected = Some(index);
            if self.kind == PickKind::SaveFile {
                self.name = display(&entry.name);
            }
        }
    }

    fn up(&mut self) {
        if self.path.pop().is_some() {
            self.load();
        }
    }

    fn confirm(&mut self) -> Task {
        let selected = self.selected.and_then(|i| self.entries.get(i)).cloned();
        match self.kind {
            PickKind::OpenFile => match selected {
                Some(entry) if entry.folder => {
                    self.enter(self.selected.unwrap_or(0));
                    Task::None
                }
                Some(entry) => self.finish(Outcome::File {
                    path: join(&self.path, Some(&entry.name)),
                    exists: true,
                }),
                None => Task::None,
            },
            PickKind::SaveFile => {
                if !pick::valid_name(&self.name) {
                    self.error = Some(ids::ERROR_NAME);
                    return Task::None;
                }
                let existing = self.entries.iter().find(|e| e.name == self.name.as_bytes());
                match existing {
                    Some(entry) if entry.folder => {
                        let index = self.entries.iter().position(|e| e == entry);
                        self.name.clear();
                        if let Some(index) = index {
                            self.enter(index);
                        }
                        Task::None
                    }
                    found => {
                        let exists = found.is_some();
                        self.finish(Outcome::File {
                            path: join(&self.path, Some(self.name.as_bytes())),
                            exists,
                        })
                    }
                }
            }
            PickKind::OpenFolder => self.finish(Outcome::Folder {
                path: self.folder_path(),
            }),
            // Answered without a dialog.
            PickKind::RecentFiles | PickKind::AppData | PickKind::Home => {
                self.finish(Outcome::Cancelled)
            }
        }
    }

    fn finish(&mut self, outcome: Outcome) -> Task {
        self.outcome = Some(outcome);
        Task::Close
    }

    /// Jump to the next entry after the selection whose name starts with
    /// `ch` (case folded).
    fn jump(&mut self, ch: char) {
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let start = self.selected.map_or(0, |i| i + 1);
        let count = self.entries.len();
        if let Some(found) = (0..count).map(|i| (start + i) % count.max(1)).find(|&i| {
            display(&self.entries[i].name)
                .chars()
                .next()
                .and_then(|c| c.to_lowercase().next())
                == Some(lower)
        }) {
            self.selected = Some(found);
        }
    }

    /// The first entry shown, so the selection stays in view.
    fn first_row(&self) -> usize {
        self.selected
            .unwrap_or(0)
            .saturating_sub(ROWS / 2)
            .min(self.entries.len().saturating_sub(ROWS))
    }
}

impl<F: Folders> App for Dialog<F> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(match self.kind {
            PickKind::SaveFile => ids::SAVE_TITLE,
            PickKind::OpenFolder => ids::FOLDER_TITLE,
            _ => ids::OPEN_TITLE,
        })
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Up => self.up(),
            Msg::Entry(index) => {
                // A second click on a file opens it, like a double click.
                let again = self.clicked.replace(index) == Some(index)
                    && self.entries.get(index).is_some_and(|e| !e.folder);
                if again && self.kind == PickKind::OpenFile {
                    return self.confirm();
                }
                self.enter(index);
            }
            Msg::Move(delta) => {
                self.clicked = None;
                if !self.entries.is_empty() {
                    let last = self.entries.len() as isize - 1;
                    let at = self.selected.map_or(-1, |i| i as isize);
                    let to = (at + delta).clamp(0, last) as usize;
                    self.selected = Some(to);
                    if self.kind == PickKind::SaveFile && !self.entries[to].folder {
                        self.name = display(&self.entries[to].name);
                    }
                }
            }
            Msg::Confirm => return self.confirm(),
            Msg::Cancel => return self.finish(Outcome::Cancelled),
            Msg::Type(ch) => {
                if self.kind == PickKind::SaveFile {
                    if self.name.len() + ch.len_utf8() <= pick::MAX_PICK_NAME_BYTES {
                        self.name.push(ch);
                        self.error = None;
                    }
                } else {
                    self.jump(ch);
                }
            }
            Msg::Erase => {
                if self.kind == PickKind::SaveFile && !self.name.is_empty() {
                    self.name.pop();
                } else {
                    self.up();
                }
            }
            Msg::Keep => {
                self.keep = !self.keep;
                // Enter right after ticking the box confirms the pick
                // instead of unticking it.
                return Task::Unfocus;
            }
            Msg::Page(_) => {}
        }
        Task::None
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        let alt = event.modifiers.contains(Modifiers::ALT);
        if event.modifiers.contains(Modifiers::CONTROL) {
            return None;
        }
        match event.key {
            Key::Named(Named::ArrowUp) if alt => return Some(Msg::Up),
            Key::Named(Named::ArrowUp) => return Some(Msg::Move(-1)),
            Key::Named(Named::ArrowDown) => return Some(Msg::Move(1)),
            Key::Named(Named::PageUp) => return Some(Msg::Move(-(ROWS as isize))),
            Key::Named(Named::PageDown) => return Some(Msg::Move(ROWS as isize)),
            Key::Named(Named::Home) => return Some(Msg::Move(isize::MIN / 2)),
            Key::Named(Named::End) => return Some(Msg::Move(isize::MAX / 2)),
            Key::Named(Named::Enter) => return Some(Msg::Confirm),
            Key::Named(Named::Escape) => return Some(Msg::Cancel),
            Key::Named(Named::Backspace) => return Some(Msg::Erase),
            _ => {}
        }
        match event.text? {
            '/' => None,
            ch if alt || ch.is_control() => None,
            ch => Some(Msg::Type(ch)),
        }
    }

    fn view(&self) -> Element<'_, Msg> {
        let hint = match (self.kind, self.write) {
            (PickKind::SaveFile, _) => ids::SAVE_HINT,
            (PickKind::OpenFolder, _) => ids::FOLDER_HINT,
            (_, true) => ids::OPEN_WRITE_HINT,
            _ => ids::OPEN_HINT,
        };
        let mut items = vec![label(Text::id(hint)).align(Align::Start)];
        let where_ = String::from_utf8_lossy(&self.folder_path()).into_owned();
        items.push(
            row(vec![
                button(Text::id(ids::UP)).on_press(Msg::Up).id("up"),
                // The path is data: names as the user gave them.
                label(Text::data(visible(&where_))) // i18n: data (path)
                    .align(Align::Start)
                    .fill(),
            ])
            .spacing(8),
        );
        if !self.extensions.is_empty() && self.kind != PickKind::OpenFolder {
            items.push(
                label(
                    Text::id(ids::FILTER)
                        .with("label", visible(&self.filter_label))
                        .with("extensions", self.extensions.join(", ")),
                )
                .color(Role::TextDim),
            );
        }
        // The list takes the room left between the header and the bottom
        // rows (a column fills), so the buttons sit at the window's bottom.
        let mut list = Vec::new();
        let first = self.first_row();
        if first > 0 {
            list.push(
                label(Text::id(ids::MORE_ABOVE).with("count", first as i64)).color(Role::TextDim),
            );
        }
        for (index, entry) in self.entries.iter().enumerate().skip(first).take(ROWS) {
            let name = display(&entry.name);
            let text = if entry.folder {
                Text::id(ids::ENTRY_FOLDER).with("name", visible(&name))
            } else {
                Text::data(visible(&name)) // i18n: data (file name)
            };
            list.push(
                button(text)
                    .on_press(Msg::Entry(index))
                    .align(Align::Start)
                    .selected(self.selected == Some(index)),
            );
        }
        let below = self.entries.len().saturating_sub(first + ROWS);
        if below > 0 {
            list.push(
                label(Text::id(ids::MORE_BELOW).with("count", below as i64)).color(Role::TextDim),
            );
        }
        if self.entries.is_empty() && self.error.is_none() {
            list.push(label(Text::id(ids::EMPTY_FOLDER)).color(Role::TextDim));
        }
        items.push(column(list).spacing(4));
        if self.kind == PickKind::SaveFile {
            items.push(label(
                Text::id(ids::FILE_NAME).with("name", alloc::format!("{}_", visible(&self.name))),
            ));
        }
        if self.kind == PickKind::OpenFolder {
            let warning = if self.write {
                ids::FOLDER_WRITE_WARNING
            } else {
                ids::FOLDER_READ_WARNING
            };
            items.push(
                label(Text::id(warning).with("folder", visible(&where_))).color(Role::Warning),
            );
        }
        if self.offer_keep {
            let text = if self.kind == PickKind::OpenFolder {
                Text::id(ids::KEEP_FOLDER)
                    .with("app", visible(&self.app))
                    .with("folder", visible(&where_))
            } else {
                Text::id(ids::KEEP_FILE).with("app", visible(&self.app))
            };
            items.push(checkbox(text, self.keep).on_press(Msg::Keep).id("keep"));
        }
        if let Some(error) = self.error {
            items.push(label(Text::id(error)).color(Role::Error).status());
        }
        let confirm = match self.kind {
            PickKind::SaveFile => ids::SAVE,
            PickKind::OpenFolder => ids::CHOOSE_FOLDER,
            _ => ids::OPEN,
        };
        items.push(
            row(vec![
                button(Text::id(ids::CANCEL)).on_press(Msg::Cancel),
                button(Text::id(confirm))
                    .on_press(Msg::Confirm)
                    .id("confirm"),
            ])
            .spacing(8),
        );
        column(items).padding(12).spacing(4)
    }

    fn window(&self) -> WindowSpec {
        // Tall enough for ROWS entries, both "more" lines, a filter, the
        // save name, the keep check box and an error at once; the list
        // area takes the rest.
        WindowSpec::new(520, 600).min(400, 600).uses_escape()
    }
}

fn split(path: &[u8]) -> Vec<Vec<u8>> {
    path.split(|&b| b == b'/')
        .filter(|p| !p.is_empty() && *p != b"." && *p != b"..")
        .map(<[u8]>::to_vec)
        .collect()
}

fn join(parts: &[Vec<u8>], last: Option<&[u8]>) -> Vec<u8> {
    let mut path = Vec::new();
    for part in parts.iter().map(Vec::as_slice).chain(last) {
        path.push(b'/');
        path.extend_from_slice(part);
    }
    if path.is_empty() {
        path.push(b'/');
    }
    path
}

fn fold(name: &[u8]) -> String {
    display(name).to_lowercase()
}

/// A stored name as text: bytes that are not UTF-8 show as U+FFFD.
pub fn display(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

/// The name for the app's `FileChosen`: the display name, cut to the
/// protocol's limit on a character boundary.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub fn chosen_name(name: &[u8]) -> String {
    let mut text = display(name);
    while text.len() > pick::MAX_PICK_NAME_BYTES {
        text.pop();
    }
    if !pick::valid_name(&text) {
        // Only `.`/`..` or empty after the cut, which TFS never stores.
        text = String::from("\u{fffd}");
    }
    text
}

/// A name as the dialog shows it: characters that draw nothing or reorder
/// text (controls, and Unicode's default ignorables, which include every
/// bidi control) become a visible `[U+XXXX]`, so two names that would look
/// the same never do (GUI-057, ADR-0037 section 8).
pub fn visible(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_control() || default_ignorable(ch) || matches!(ch, '\u{2028}' | '\u{2029}') {
            out.push_str(&alloc::format!("[U+{:04X}]", ch as u32));
        } else {
            out.push(ch);
        }
    }
    out
}

// Unicode 16.0 Default_Ignorable_Code_Point, as the compositor's title
// filter (user/gui-control-server/src/title.rs).
fn default_ignorable(ch: char) -> bool {
    matches!(
        ch,
        '\u{00ad}'
            | '\u{034f}'
            | '\u{061c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}
