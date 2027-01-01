// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, on a home folder in memory, with
//! the real Fluent files.

use crate::files::{Access, Ask, FOLDER, Files, PLACES, Shown};
use crate::format::{self, Column};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use std::sync::{Arc, Mutex};
use toren_gui::app::{
    Button, EntryKind, Environment, FileError, Home, HomeAccess, HomeEntry, Layout, Palette,
    PickError, Pointer, Rect, SemanticRole, SystemLock, SystemSaved, TrashEntry, Ui,
};
use toren_gui::{Size, WindowState};

/// Bytes one call copies in [`Disk`].
const PART: usize = 4;

/// Number, path, and what was there by its path below that.
type Removed = (u64, Vec<u8>, BTreeMap<Vec<u8>, Option<Vec<u8>>>);

#[derive(Default)]
struct State {
    /// Path to content; `None` is a folder, and a link is content `->`.
    files: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    revoked: bool,
    read_only: bool,
    /// Every call that changes something fails with this.
    broken: Option<FileError>,
    copies: usize,
    trash: Vec<Removed>,
    lock: SystemLock,
    /// Name of a system file, and the file at home that is used instead.
    changes: Vec<(Vec<u8>, Vec<u8>)>,
    saved: SystemSaved,
    /// The last state gone back to.
    undone: Option<u64>,
    trashed: u64,
}

#[derive(Clone, Default)]
struct Disk(Arc<Mutex<State>>);

fn parent(path: &[u8]) -> &[u8] {
    let cut = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
    &path[..cut]
}

impl Disk {
    fn with(paths: &[&str]) -> Self {
        let disk = Self::default();
        for path in paths {
            disk.put(path);
        }
        disk
    }

    /// `a/` is a folder, `a->` a link, anything else a file of 10 bytes.
    fn put(&self, path: &str) {
        let (path, content) = if let Some(folder) = path.strip_suffix('/') {
            (folder, None)
        } else if let Some(link) = path.strip_suffix("->") {
            (link, Some(b"->".to_vec()))
        } else {
            (path, Some(b"0123456789".to_vec()))
        };
        self.0.lock().unwrap().files.insert(path.into(), content);
    }

    fn paths(&self) -> Vec<String> {
        let state = self.0.lock().unwrap();
        let text = |path: &Vec<u8>| String::from_utf8_lossy(path).into_owned();
        state.files.keys().map(text).collect()
    }

    fn unlocked(&self) -> Result<std::sync::MutexGuard<'_, State>, FileError> {
        let state = self.change()?;
        match state.lock {
            SystemLock::Unlocked(_) => Ok(state),
            _ => Err(FileError::SystemLocked),
        }
    }

    fn change(&self) -> Result<std::sync::MutexGuard<'_, State>, FileError> {
        let state = self.0.lock().unwrap();
        if state.revoked {
            return Err(FileError::Revoked);
        }
        assert!(!state.read_only, "the app changed a read-only home");
        match state.broken {
            Some(error) => Err(error),
            None => Ok(state),
        }
    }
}

impl State {
    /// Make a new name, as the file service does.
    fn make(&mut self, path: &[u8], content: Option<Vec<u8>>) -> Result<(), FileError> {
        let name = path.rsplit(|&b| b == b'/').next().unwrap();
        if name.is_empty() || name == b"." || name == b".." {
            return Err(FileError::InvalidName);
        }
        let folder = parent(path);
        if !folder.is_empty() && self.files.get(folder) != Some(&None) {
            return Err(FileError::NotFound);
        }
        if self.files.contains_key(path) {
            return Err(FileError::Exists);
        }
        self.files.insert(path.to_vec(), content);
        Ok(())
    }
}

/// What a path stands for, by its content.
fn kind_of(content: Option<&[u8]>) -> EntryKind {
    match content {
        None => EntryKind::Folder,
        Some(b"->") => EntryKind::Link,
        Some(_) => EntryKind::File,
    }
}

impl HomeAccess for Disk {
    fn writable(&self) -> bool {
        !self.0.lock().unwrap().read_only
    }

    fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError> {
        let state = self.0.lock().unwrap();
        if state.revoked {
            return Err(FileError::Revoked);
        }
        let open = matches!(state.lock, SystemLock::Unlocked(_));
        if folder.starts_with(b"apps") && !open {
            return Err(FileError::Denied);
        }
        if !folder.is_empty() {
            match state.files.get(folder) {
                None => return Err(FileError::NotFound),
                Some(Some(_)) => return Err(FileError::WrongKind),
                Some(None) => {}
            }
        }
        let shown = |p: &[u8]| parent(p) == folder && p != b"apps";
        let inside = state.files.iter().filter(|(p, _)| shown(p));
        Ok(inside
            .map(|(path, content)| HomeEntry {
                name: path.rsplit(|&b| b == b'/').next().unwrap().to_vec(),
                kind: kind_of(content.as_deref()),
                size: content.as_ref().map_or(0, |c| c.len() as u64),
                modified_ns: 1_798_055_100_000_000_000,
            })
            .collect())
    }

    fn make_folder(&self, path: &[u8]) -> Result<(), FileError> {
        self.change()?.make(path, None)
    }

    fn make_file(&self, path: &[u8], bytes: &[u8]) -> Result<(), FileError> {
        self.change()?.make(path, Some(bytes.to_vec()))
    }

    fn read_file(&self, path: &[u8], max: usize) -> Result<Vec<u8>, FileError> {
        match self.0.lock().unwrap().files.get(path) {
            Some(Some(bytes)) if bytes.len() > max => Err(FileError::TooLarge),
            Some(Some(bytes)) => Ok(bytes.clone()),
            Some(None) => Err(FileError::WrongKind),
            None => Err(FileError::NotFound),
        }
    }

    fn remove(&self, path: &[u8]) -> Result<(), FileError> {
        let mut state = self.change()?;
        if state.files.keys().any(|p| parent(p) == path) {
            return Err(FileError::NotEmpty);
        }
        state
            .files
            .remove(path)
            .map(drop)
            .ok_or(FileError::NotFound)
    }

    fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError> {
        let mut state = self.change()?;
        let content = state.files.get(from).cloned().ok_or(FileError::NotFound)?;
        state.make(to, content)?;
        state.files.remove(from);
        let below = [from, b"/"].concat();
        let moved: Vec<_> = state
            .files
            .keys()
            .filter(|p| p.starts_with(&below))
            .cloned()
            .collect();
        for path in moved {
            let content = state.files.remove(&path).unwrap();
            state
                .files
                .insert([to, &path[from.len()..]].concat(), content);
        }
        Ok(())
    }

    fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError> {
        let mut state = self.change()?;
        state.copies += 1;
        let content = state.files.get(from).cloned().ok_or(FileError::NotFound)?;
        let content = content.ok_or(FileError::WrongKind)?;
        if offset == 0 {
            state.make(to, Some(Vec::new()))?;
        }
        let next = content.len().min(offset as usize + PART);
        *state.files.get_mut(to).unwrap() = Some(content[..next].to_vec());
        Ok((next as u64, content.len() as u64))
    }

    fn trash(&self, path: &[u8]) -> Result<(), FileError> {
        let mut state = self.change()?;
        if !state.files.contains_key(path) {
            return Err(FileError::NotFound);
        }
        let mut gone = BTreeMap::new();
        state.files.retain(|p, content| match p.strip_prefix(path) {
            Some(below) if below.is_empty() || below[0] == b'/' => {
                gone.insert(below.to_vec(), content.clone());
                false
            }
            _ => true,
        });
        state.trashed += 1;
        let id = state.trashed;
        state.trash.push((id, path.to_vec(), gone));
        Ok(())
    }

    fn list_trash(&self) -> Result<Vec<TrashEntry>, FileError> {
        let state = self.change()?;
        let entry = |(id, from, what): &Removed| {
            let content = what[&b""[..]].as_deref();
            TrashEntry {
                id: *id,
                from: from.clone(),
                kind: kind_of(content),
                size: content.map_or(0, |c| c.len() as u64),
                removed_ns: *id * 60_000_000_000,
            }
        };
        Ok(state.trash.iter().map(entry).collect())
    }

    fn restore(&self, id: u64, to: &[u8]) -> Result<(), FileError> {
        let mut state = self.change()?;
        let at = state.trash.iter().position(|t| t.0 == id);
        let at = at.ok_or(FileError::NotFound)?;
        state.make(to, None)?;
        for (below, content) in state.trash.remove(at).2 {
            state.files.insert([to, &below].concat(), content);
        }
        Ok(())
    }

    /// One thing at a time, the deepest first.
    fn purge(&self, id: u64) -> Result<bool, FileError> {
        let mut state = self.change()?;
        let at = state.trash.iter().position(|t| t.0 == id);
        let at = at.ok_or(FileError::NotFound)?;
        state.trash[at].2.pop_last();
        let done = state.trash[at].2.is_empty();
        if done {
            state.trash.remove(at);
        }
        Ok(done)
    }

    fn system(&self, ask: bool) -> Result<SystemLock, FileError> {
        let mut state = self.change()?;
        if ask && state.lock == SystemLock::Locked {
            state.lock = SystemLock::Waits(120);
        }
        Ok(state.lock)
    }

    fn lock_system(&self) -> Result<(), FileError> {
        self.change()?.lock = SystemLock::Locked;
        Ok(())
    }

    fn system_changes(&self) -> Result<Vec<(Vec<u8>, bool)>, FileError> {
        let state = self.change()?;
        let used = |(name, _): &(Vec<u8>, Vec<u8>)| (name.clone(), true);
        Ok(state.changes.iter().map(used).collect())
    }

    fn change_system(&self, name: &[u8], from: &[u8]) -> Result<(), FileError> {
        let mut state = self.unlocked()?;
        state.changes.retain(|(changed, _)| changed != name);
        state.changes.push((name.to_vec(), from.to_vec()));
        Ok(())
    }

    fn restore_system(&self, name: &[u8]) -> Result<(), FileError> {
        let mut state = self.unlocked()?;
        state.changes.retain(|(changed, _)| changed != name);
        Ok(())
    }

    fn system_saved(&self) -> Result<SystemSaved, FileError> {
        Ok(self.change()?.saved.clone())
    }

    fn undo_system(&self, id: u64) -> Result<(), FileError> {
        let mut state = self.unlocked()?;
        state.changes.clear();
        state.saved.skipped = false;
        state.undone = Some(id);
        Ok(())
    }

    fn use_system(&self) -> Result<(), FileError> {
        self.unlocked()?.saved.skipped = false;
        Ok(())
    }
}

struct Window {
    ui: Ui<Files>,
    now: Duration,
}

/// The app as it is before the system has answered.
fn asked(language: &str) -> Window {
    let environment = Environment {
        language,
        translations: &crate::TRANSLATIONS,
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let size = Size {
        width: 860,
        height: 540,
    };
    let mut ui = Ui::new(Files::default(), environment, size).unwrap();
    assert!(ui.take_pick().is_none());
    ui.set_data_ready(false);
    assert!(ui.take_pick().unwrap().home);
    ui.tick(Duration::ZERO);
    Window {
        ui,
        now: Duration::ZERO,
    }
}

fn open_at(disk: &Disk, place: &str) -> Window {
    let mut window = asked("en");
    let home = Home::new(disk.clone()).at(place);
    window.ui.set_home_opened(Ok(home));
    window
}

fn open(disk: &Disk) -> Window {
    open_at(disk, "home")
}

const ENTER: u16 = 0x1c;
const ESC: u16 = 0x01;
const BACKSPACE: u16 = 0x0e;
const F2: u16 = 0x3c;
const F5: u16 = 0x3f;
const DELETE: u16 = 0x153;
const DOWN: u16 = 0x150;
const MENU: u16 = 0x15d;
const LEFT: u16 = 0x14b;
const RIGHT: u16 = 0x14d;
const UP: u16 = 0x148;
const CONTROL: u16 = 0x1d;
const ALT: u16 = 0x38;
const SHIFT: u16 = 0x2a;
const C: u16 = 0x2e;
const V: u16 = 0x2f;
const X: u16 = 0x2d;
const N: u16 = 0x31;
/// The scan code of each character the tests type.
const TYPED: [(char, u16); 8] = [
    ('a', 0x1e),
    ('b', 0x30),
    ('c', 0x2e),
    ('n', 0x31),
    ('.', 0x34),
    ('/', 0x35),
    (' ', 0x39),
    ('2', 0x03),
];

impl Window {
    fn tap(&mut self, code: u16) {
        self.ui.key(code, true);
        self.ui.key(code, false);
    }

    fn chord(&mut self, held: u16, code: u16) {
        self.ui.key(held, true);
        self.tap(code);
        self.ui.key(held, false);
    }

    fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            let (_, code) = TYPED.into_iter().find(|t| t.0 == ch).unwrap();
            self.tap(code);
        }
    }

    fn click_at(&mut self, x: i32, y: i32) {
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    fn place_of(&self, role: SemanticRole, name: &str) -> (i32, i32) {
        let nodes = self.ui.semantics();
        let node = nodes
            .iter()
            .find(|n| n.role == role && n.name == name && !n.disabled)
            .unwrap_or_else(|| panic!("no {role:?} {name:?} in {nodes:#?}"));
        let b = node.bounds;
        ((b.x + b.width / 2) as i32, (b.y + b.height / 2) as i32)
    }

    fn click(&mut self, name: &str) {
        let (x, y) = self.place_of(SemanticRole::Button, name);
        self.click_at(x, y);
    }

    /// Choose a command from the button that has them all.
    fn command(&mut self, name: &str) {
        self.click("Menu");
        let (x, y) = self.place_of(SemanticRole::MenuItem, name);
        self.click_at(x, y);
    }

    /// The items of the open menu, those that cannot be chosen in brackets.
    fn items(&self) -> Vec<String> {
        let nodes = self.ui.semantics().into_iter();
        nodes
            .filter(|n| n.role == SemanticRole::MenuItem)
            .map(|n| match n.disabled {
                true => format!("({})", n.name),
                false => n.name,
            })
            .collect()
    }

    fn status(&self) -> String {
        let nodes = self.ui.semantics();
        let lines: Vec<_> = nodes
            .iter()
            .filter(|n| n.role == SemanticRole::Status)
            .map(|n| n.name.clone())
            .collect();
        lines.join(" | ")
    }

    fn folder(&self) -> String {
        String::from_utf8_lossy(&self.ui.app().folder).into_owned()
    }

    fn names(&self) -> Vec<String> {
        let entries = self.ui.app().entries.iter();
        entries.map(|e| format::name(&e.name)).collect()
    }

    fn selected(&self) -> Option<String> {
        self.ui.app().chosen().map(|e| format::name(&e.name))
    }

    /// Click the entry, long enough after the last click.
    fn select(&mut self, name: &str) {
        self.now += Duration::from_secs(1);
        self.ui.tick(self.now);
        let index = self.names().iter().position(|n| n == name).unwrap();
        let nodes = self.ui.semantics();
        // The sidebar comes first in the tree.
        let row = nodes
            .iter()
            .rfind(|n| n.position.is_some_and(|p| p.0 == index));
        let b = row.unwrap().bounds;
        self.click_at(b.x as i32 + 60, (b.y + b.height / 2) as i32);
        assert_eq!(self.selected().as_deref(), Some(name));
    }

    /// Let the timers run until no work is left.
    fn finish(&mut self) {
        for _ in 0..10_000 {
            let Some(next) = self.ui.next_timer() else {
                return;
            };
            self.now = next;
            self.ui.tick(next);
        }
        panic!("the work never ends");
    }
}

fn everything() -> Disk {
    Disk::with(&[
        "Documents/",
        "Documents/work/",
        "b.txt",
        "A.png",
        "c",
        "old->",
    ])
}

#[test]
fn it_asks_for_the_home_and_shows_it_folders_first() {
    let disk = everything();
    let mut window = open(&disk);
    assert_eq!(window.names(), ["Documents", "A.png", "b.txt", "c", "old"]);
    assert_eq!(window.status(), "5 items");
    let nodes = window.ui.semantics();
    let named = |name: &str| nodes.iter().any(|n| n.name.contains(name));
    assert!(named("2026-12-23 19:45") && named("PNG file") && named("10 B") && named("Link"));
    assert!(disk.0.lock().unwrap().copies == 0);
    // The list has the keyboard: Down, Down, Up, Enter opens the folder.
    window.tap(DOWN);
    window.tap(DOWN);
    window.tap(UP);
    assert_eq!(window.selected().as_deref(), Some("Documents"));
    window.tap(ENTER);
    assert_eq!(window.folder(), "Documents");
    assert_eq!(window.names(), ["work"]);
}

#[test]
fn a_double_click_opens_a_folder_and_never_runs_a_file() {
    let mut window = open(&everything());
    let row = |window: &Window, name: &str| {
        let nodes = window.ui.semantics();
        let row = nodes
            .iter()
            .find(|n| n.position.is_some() && n.name.starts_with(name));
        let b = row.unwrap().bounds;
        ((b.x + 60) as i32, (b.y + b.height / 2) as i32)
    };
    for (name, says) in [
        ("b.txt", "No app can open “b.txt” yet."),
        ("b.txt", "“b.txt” could not be opened."),
        (
            "old",
            "This is a link made by a Linux program. Files does not follow links.",
        ),
    ] {
        let (x, y) = row(&window, name);
        window.click_at(x, y);
        window.click_at(x, y);
        // The system answers for the file: Files names it and nothing else.
        let wanted = window.ui.take_pick();
        assert_eq!(wanted.is_some(), name == "b.txt");
        if let Some(wanted) = wanted {
            assert!(wanted.in_app && !wanted.write && !wanted.home);
            assert_eq!(wanted.name, "b.txt");
            window
                .ui
                .set_opened_in_app(Err(if says.starts_with("No app") {
                    PickError::NoApp
                } else {
                    PickError::Busy
                }));
        }
        assert_eq!(
            (window.status().as_str(), window.folder().as_str()),
            (says, "")
        );
    }
    // The sidebar has a row with this name too, earlier in the tree.
    window.select("Documents");
    window.tap(ENTER);
    assert_eq!(window.folder(), "Documents");
    assert!(window.ui.take_pick().is_none());
}

#[test]
fn places_back_forward_and_up_move_between_folders() {
    let disk = everything();
    let mut window = open(&disk);
    window.command("Refresh");
    let sidebar = |window: &mut Window, index: i32| {
        let nodes = window.ui.semantics();
        let first = nodes
            .iter()
            .find(|n| n.position == Some((0, PLACES.len())) && n.name == "Home");
        let b = first.unwrap().bounds;
        window.click_at(b.x as i32 + 60, b.y as i32 + b.height as i32 * index + 5);
    };
    // Pictures does not exist before somebody opens it.
    sidebar(&mut window, 3);
    assert_eq!(window.folder(), "Pictures");
    assert!(disk.paths().contains(&"Pictures".to_string()));
    let nodes = window.ui.semantics();
    assert!(nodes.iter().any(|n| n.name == "This folder is empty."));
    sidebar(&mut window, 2);
    window.select("work");
    window.tap(ENTER);
    assert_eq!(window.folder(), "Documents/work");
    window.click("Back");
    assert_eq!(window.folder(), "Documents");
    window.chord(ALT, LEFT);
    assert_eq!(window.folder(), "Pictures");
    window.chord(ALT, RIGHT);
    window.click("Forward");
    assert_eq!(window.folder(), "Documents/work");
    // Up selects the folder it came from; Backspace is Up too.
    window.click("Up");
    assert_eq!(window.selected().as_deref(), Some("work"));
    window.tap(BACKSPACE);
    assert_eq!(
        (window.folder(), window.selected()),
        ("".into(), Some("Documents".into()))
    );
    // An arrow key goes back to the entries from a button.
    window.command("Refresh");
    window.tap(DOWN);
    window.tap(DOWN);
    assert_eq!(window.selected().as_deref(), Some("Pictures"));
    window.tap(UP);
    // The path's buttons.
    window.chord(ALT, LEFT);
    window.chord(ALT, LEFT);
    assert_eq!(window.folder(), "Documents/work");
    window.click("Documents");
    assert_eq!(window.folder(), "Documents");
    // Network is there, with nothing in it yet.
    sidebar(&mut window, 10);
    let nodes = window.ui.semantics();
    assert!(nodes.iter().any(|n| n.name == "Toren has no network yet"));
    assert!(!window.ui.app().ready());
    window.click("Back");
    assert_eq!(window.folder(), "Documents");
    assert!(window.ui.app().ready());
}

/// Click a place; the sidebar comes first in the tree.
fn open_place(window: &mut Window, name: &str) {
    let (x, y) = window.place_of(SemanticRole::ListItem, name);
    window.click_at(x, y);
}

/// The system as the file service shows it, only to look at.
fn system() -> Disk {
    let disk = Disk::with(&[
        "linux/",
        "system/",
        "system/assets/",
        "system/assets/logo.png",
        "user/",
        "user/Documents/",
        "readme.txt",
    ]);
    disk.0.lock().unwrap().read_only = true;
    disk
}

fn open_system(window: &mut Window, disk: &Disk) {
    open_place(window, "System");
    let wanted = window.ui.take_pick().unwrap();
    assert!(wanted.system && !wanted.home && !wanted.write);
    window.ui.set_home_opened(Ok(Home::new(disk.clone())));
    assert_eq!(window.folder(), "/");
}

#[test]
fn the_system_is_asked_for_once_and_only_looked_at() {
    let mut window = open(&everything());
    open_system(&mut window, &system());
    assert_eq!(window.names(), ["linux", "system", "user", "readme.txt"]);
    assert_eq!(
        window.status(),
        "4 items. You can look here, but not change anything."
    );
    // `Disk` panics if the app tries to change it.
    window.select("readme.txt");
    let nodes = window.ui.semantics();
    for name in ["New folder", "Rename", "Cut", "Copy", "Paste", "Delete"] {
        let named = nodes.iter().any(|n| button_named(n, name));
        assert!(!named, "{name}");
    }
    for (held, key) in [(SHIFT, DELETE), (CONTROL, X), (CONTROL, C), (CONTROL, V)] {
        window.chord(held, key);
        assert_eq!(
            window.status(),
            "You can look at the system here, but not change it."
        );
    }
    window.tap(F2);
    window.tap(DELETE);
    assert!(window.ui.app().ask.is_none() && window.ui.app().clip.is_none());
    // Down to a file, which opens by its path from the root.
    for (name, folder) in [("system", "/system"), ("assets", "/system/assets")] {
        window.select(name);
        window.tap(ENTER);
        assert_eq!(window.folder(), folder);
    }
    window.select("logo.png");
    window.tap(ENTER);
    let wanted = window.ui.take_pick().unwrap();
    assert!(wanted.in_app && !wanted.write);
    assert_eq!(wanted.name, "/system/assets/logo.png");
    window.ui.set_opened_in_app(Ok(()));
    // Back up to the root, and no further.
    window.click("system");
    assert_eq!(window.folder(), "/system");
    window.tap(BACKSPACE);
    window.tap(BACKSPACE);
    assert_eq!(
        (window.folder().as_str(), window.selected().as_deref()),
        ("/", Some("system"))
    );
    window.chord(ALT, LEFT);
    assert_eq!(window.folder(), "/system");
    open_place(&mut window, "Home");
    assert!(window.ui.app().ready());
    open_place(&mut window, "System");
    assert!(window.ui.take_pick().is_none(), "asked once");
    assert_eq!(window.folder(), "/");
}

fn button_named(node: &toren_gui::app::SemanticNode, name: &str) -> bool {
    node.role == SemanticRole::Button && node.name == name
}

/// Let one second pass.
fn wait(window: &mut Window) {
    window.now += Duration::from_secs(1);
    window.ui.tick(window.now);
}

#[test]
fn a_system_file_is_replaced_after_an_unlock_and_comes_back() {
    let home = everything();
    let set = |lock| home.0.lock().unwrap().lock = lock;
    let mut window = open(&home);
    window.select("A.png");
    window.chord(CONTROL, C);
    open_system(&mut window, &system());
    for name in ["system", "assets"] {
        window.select(name);
        window.tap(ENTER);
    }
    window.select("logo.png");
    window.chord(CONTROL, V);
    assert!(window.status().contains("not change it"));
    // The question can be taken back.
    window.click("Change system files…");
    assert!(window.status().starts_with("Press Ctrl+Alt+Del"));
    window.click("Cancel");
    assert_eq!(home.0.lock().unwrap().lock, SystemLock::Locked);
    window.click("Change system files…");
    wait(&mut window);
    assert!(window.status().starts_with("Press Ctrl+Alt+Del"));
    set(SystemLock::Unlocked(599));
    wait(&mut window);
    assert!(window.status().starts_with("Unlocked for 10 more min."));
    window.select("logo.png");
    window.click("Replace");
    assert!(
        window
            .status()
            .starts_with("“logo.png” is now your own file.")
    );
    let changes = [(b"logo.png".to_vec(), b"A.png".to_vec())];
    assert_eq!(home.0.lock().unwrap().changes, changes);
    let marked = |window: &Window| {
        let nodes = window.ui.semantics();
        nodes.iter().any(|n| n.name.contains("Your own"))
    };
    assert!(marked(&window));
    window.click("Restore the original");
    assert_eq!(window.status(), "“logo.png” is the original again.");
    assert!(!marked(&window));
    // Nothing else can be done to it.
    window.tap(DELETE);
    assert!(window.status().contains("Nothing else in the system"));
    window.chord(CONTROL, V);
    // The time is over.
    set(SystemLock::Locked);
    wait(&mut window);
    assert_eq!(window.status(), "The system is locked again.");
    assert!(marked(&window), "a change stays");
    window.click("Change system files…");
    set(SystemLock::Unlocked(599));
    wait(&mut window);
    window.click("Lock now");
    assert_eq!(home.0.lock().unwrap().lock, SystemLock::Locked);
}

/// The system, unlocked, with two saved states of its changes.
fn unlocked_system(home: &Disk) -> Window {
    let mut window = open(home);
    open_system(&mut window, &system());
    home.0.lock().unwrap().saved.states = vec![(7, 1_000_000_000), (9, 86_400_000_000_000)];
    home.0.lock().unwrap().lock = SystemLock::Unlocked(599);
    window.click("Change system files…");
    window
}

#[test]
fn the_systems_changes_go_back_after_a_question() {
    let home = everything();
    let mut window = unlocked_system(&home);
    let undone = || home.0.lock().unwrap().undone.take();
    // Nothing is chosen at first, and the list can be left.
    window.click("Undo changes…");
    assert_eq!(window.ui.app().states().count(), 3);
    assert_eq!(window.ui.app().chosen_state(), None);
    window.click("Cancel");
    assert_eq!(window.folder(), "/");

    // The latest first; an older one says that the later are lost.
    for (down, id, later) in [(1, 9, false), (2, 7, true)] {
        window.click("Undo changes…");
        for _ in 0..down {
            window.tap(DOWN);
        }
        window.click("Go back");
        assert_eq!(window.status().contains("Later states are lost"), later);
        assert_eq!(undone(), None);
        window.tap(ENTER);
        assert_eq!(undone(), Some(id));
        assert!(window.status().starts_with("Your system files are as they"));
        assert_eq!(window.folder(), "/");
    }
    window.click("Undo changes…");
    for _ in 0..3 {
        window.tap(DOWN);
    }
    window.tap(ENTER);
    assert!(window.status().starts_with("Use the original of every"));
    window.tap(ESC);
    assert_eq!(undone(), None);
    window.click("Go back");
    window.tap(ENTER);
    assert_eq!(undone(), Some(0));

    // The time is over while the question stands.
    window.click("Undo changes…");
    window.tap(DOWN);
    window.click("Go back");
    home.0.lock().unwrap().lock = SystemLock::Locked;
    wait(&mut window);
    assert_eq!(window.status(), "The system is locked again.");
    assert_eq!((window.folder().as_str(), undone()), ("/", None));
}

#[test]
fn changes_that_were_left_out_are_used_again() {
    let home = everything();
    home.0.lock().unwrap().saved.skipped = true;
    let mut window = open(&home);
    open_system(&mut window, &system());
    assert!(window.status().contains("stopped early twice"));
    // What to do for the unlock is said instead, once it is asked for.
    window.click("Change system files…");
    assert!(window.status().starts_with("Press Ctrl+Alt+Del"));
    home.0.lock().unwrap().lock = SystemLock::Unlocked(599);
    wait(&mut window);
    assert!(window.status().starts_with("Unlocked for 10 more min."));
    window.click("Use them again");
    assert!(window.status().contains("used again"));
    assert!(!home.0.lock().unwrap().saved.skipped);
    let nodes = window.ui.semantics();
    assert!(!nodes.iter().any(|n| button_named(n, "Use them again")));
}

#[test]
fn app_data_opens_after_an_unlock_and_closes_with_it() {
    let home = everything();
    for path in ["apps/", "apps/game/", "apps/game/best"] {
        home.put(path);
    }
    let set = |lock| home.0.lock().unwrap().lock = lock;
    let says = |window: &Window, text: &str| {
        let nodes = window.ui.semantics();
        nodes.iter().any(|n| n.name == text)
    };
    let mut window = open(&home);
    assert!(!window.names().contains(&"apps".to_string()));
    open_place(&mut window, "App data");
    assert!(says(&window, "Here is what your apps have saved"));
    assert!(window.names().is_empty() && !window.ui.app().ready());
    window.click("Open app data…");
    assert!(window.status().starts_with("Press Ctrl+Alt+Del"));
    set(SystemLock::Unlocked(599));
    wait(&mut window);
    assert_eq!(window.names(), ["game"]);
    assert!(window.status().starts_with("Unlocked for 10 more min."));
    window.select("game");
    window.tap(ENTER);
    window.select("best");
    // No app gets it as it lies here.
    window.tap(ENTER);
    assert!(window.ui.take_pick().is_none());
    assert!(window.status().starts_with("Copy “best” to a folder"));
    window.chord(CONTROL, C);
    // The time is over while it is shown.
    set(SystemLock::Locked);
    wait(&mut window);
    assert_eq!(window.status(), "The system is locked again.");
    assert!(window.names().is_empty() && !window.ui.app().ready());
    window.click("Open app data…");
    set(SystemLock::Unlocked(599));
    wait(&mut window);
    assert_eq!(window.names(), ["best"]);
    window.click("Lock now");
    assert!(window.names().is_empty());
    assert_eq!(home.0.lock().unwrap().lock, SystemLock::Locked);
}

#[test]
fn a_folder_or_a_folder_elsewhere_replaces_nothing() {
    let home = everything();
    let mut window = open(&home);
    window.select("Documents");
    window.chord(CONTROL, C);
    open_system(&mut window, &system());
    home.0.lock().unwrap().lock = SystemLock::Unlocked(599);
    window.click("Change system files…");
    window.select("readme.txt");
    assert!(!window.ui.app().may_replace());
    for name in ["system", "assets"] {
        window.select(name);
        window.tap(ENTER);
    }
    window.select("logo.png");
    assert!(!window.ui.app().may_replace() && !window.ui.app().may_restore_original());
    window.chord(CONTROL, V);
    assert!(home.0.lock().unwrap().changes.is_empty());
}

#[test]
fn the_home_inside_the_system_is_the_home() {
    let home = everything();
    let mut window = open(&home);
    open_system(&mut window, &system());
    window.select("user");
    window.tap(ENTER);
    assert_eq!(
        (window.folder().as_str(), window.ui.app().ready()),
        ("", true)
    );
    assert_eq!(window.ui.app().place(), Some(0));
    window.chord(ALT, LEFT);
    assert_eq!(window.folder(), "/");
}

#[test]
fn the_system_closes_with_the_same_switch() {
    let (home, disk) = (everything(), system());
    let mut window = open(&home);
    // Refused: it stays where it was, and says so.
    open_place(&mut window, "System");
    window.ui.take_pick().unwrap();
    window.ui.set_home_opened(Err(PickError::Unavailable));
    assert_eq!(window.folder(), "");
    assert_eq!(window.status(), "The system cannot be shown right now.");
    open_system(&mut window, &disk);
    window.select("system");
    window.tap(ENTER);
    disk.0.lock().unwrap().revoked = true;
    window.tap(F5);
    assert!(window.names().is_empty(), "nothing stays on the screen");
    // The home first, then the system again, in the same folder.
    assert!(window.ui.take_pick().unwrap().home);
    window.ui.set_home_opened(Ok(Home::new(home.clone())));
    assert!(window.ui.take_pick().unwrap().system);
    disk.0.lock().unwrap().revoked = false;
    window.ui.set_home_opened(Ok(Home::new(disk.clone())));
    assert_eq!(window.folder(), "/system");
    assert_eq!(window.names(), ["assets"]);
    // Refused this time: the home is shown, not an empty system.
    disk.0.lock().unwrap().revoked = true;
    window.tap(F5);
    window.ui.take_pick().unwrap();
    window.ui.set_home_opened(Ok(Home::new(home)));
    window.ui.take_pick().unwrap();
    window.ui.set_home_opened(Err(PickError::NotAllowed));
    assert_eq!(window.folder(), "");
    assert!(window.names().contains(&"b.txt".to_string()));
}

#[test]
fn the_apps_menu_opens_it_at_a_place() {
    let mut window = open_at(&everything(), "music");
    assert_eq!(window.folder(), "Music");
    assert!(window.ui.app().back.is_empty());
    window.tap(BACKSPACE);
    assert_eq!(window.folder(), "");
}

#[test]
fn an_app_shows_its_folder() {
    // Of a folder that is not there, and of a file, the place is shown.
    let disk = everything();
    for (place, folder) in [
        ("documents:work", "Documents/work"),
        ("documents:None", "Documents"),
        ("documents:", "Documents"),
        ("home:b.txt", ""),
        ("nowhere:work", ""),
    ] {
        let window = open_at(&disk, place);
        assert_eq!(window.folder(), folder, "{place}");
        assert!(window.ui.app().back.is_empty());
    }
}

#[test]
fn a_new_folder_and_a_new_name_are_typed() {
    let disk = everything();
    let mut window = open(&disk);
    window.command("New folder");
    // The letters go to the name, not to the commands.
    window.type_text("a c.");
    window.tap(BACKSPACE);
    assert_eq!(window.status(), "Name of the new folder: a c|");
    window.tap(ENTER);
    assert_eq!(window.selected().as_deref(), Some("a c"));
    // A taken name or a slash: say so, and keep what was typed.
    window.tap(F2);
    assert_eq!(window.status(), "New name: a c|");
    for _ in 0..3 {
        window.tap(BACKSPACE);
    }
    window.type_text("c");
    window.tap(ENTER);
    assert_eq!(
        window.status(),
        "That name is already taken here. | New name: c|"
    );
    window.type_text("/n");
    window.tap(ENTER);
    assert_eq!(
        window.status(),
        "A name cannot contain / or be longer than 255 bytes. | New name: c/n|"
    );
    assert!(matches!(window.ui.app().ask, Some(Ask::Name { .. })));
    window.tap(BACKSPACE);
    window.tap(BACKSPACE);
    window.type_text("2");
    window.click("Rename");
    assert_eq!(window.selected().as_deref(), Some("c2"));
    assert!(disk.paths().contains(&"c2".to_string()));
    // Ctrl+Shift+N, then Escape: nothing happens, and the list has the keys.
    let before = disk.paths();
    window.ui.key(SHIFT, true);
    window.chord(CONTROL, N);
    window.ui.key(SHIFT, false);
    window.type_text("b");
    window.tap(ESC);
    assert_eq!(disk.paths(), before);
    window.tap(DOWN);
    assert!(window.ui.app().ask.is_none());
}

#[test]
fn removing_past_the_trash_asks_first_and_takes_everything_below() {
    let disk = everything();
    for n in 0..50 {
        disk.put(&format!("Documents/work/{n}/"));
        disk.put(&format!("Documents/work/{n}/x"));
    }
    let mut window = open(&disk);
    window.select("Documents");
    window.chord(SHIFT, DELETE);
    assert_eq!(
        window.status(),
        "Delete “Documents” and everything in it for good?"
    );
    window.click("Cancel");
    assert_eq!(disk.paths().len(), 106);
    window.chord(SHIFT, DELETE);
    window.click("Delete for good");
    // It is not one long call: the window lives, and other work must wait.
    assert!(
        window.status().starts_with("Deleting…"),
        "{}",
        window.status()
    );
    assert!(!window.ui.app().ready());
    window.finish();
    assert_eq!(disk.paths(), ["A.png", "b.txt", "c", "old"]);
    assert_eq!(window.names().len(), 4);
}

#[test]
fn copy_and_paste_make_a_second_one_and_never_replace() {
    let disk = everything();
    disk.put("Documents/work/x");
    disk.put("Documents/link->");
    let mut window = open(&disk);
    window.select("b.txt");
    window.chord(CONTROL, C);
    assert_eq!(window.status(), "“b.txt” is copied when you paste it.");
    for _ in 0..2 {
        window.chord(CONTROL, V);
        window.finish();
    }
    assert_eq!(window.status(), "7 items");
    let paths = disk.paths();
    assert!(paths.contains(&"b (2).txt".into()) && paths.contains(&"b (3).txt".into()));
    let state = disk.0.lock().unwrap();
    assert_eq!(state.files[&b"b (3).txt"[..]], state.files[&b"b.txt"[..]]);
    drop(state);
    window.select("Documents");
    window.command("Copy");
    window.command("Paste");
    window.finish();
    assert_eq!(window.status(), "Copied, but without a link.");
    let paths = disk.paths();
    assert!(paths.contains(&"Documents (2)/work/x".into()));
    assert!(!paths.contains(&"Documents (2)/link".into()));
    // Never into itself: that would not end.
    window.select("Documents");
    window.command("Copy");
    window.select("Documents");
    window.tap(ENTER);
    let before = disk.paths();
    window.command("Paste");
    window.finish();
    assert_eq!(window.status(), "A folder cannot be put inside itself.");
    assert_eq!(disk.paths(), before);
}

#[test]
fn cut_and_paste_move_and_a_taken_name_stays() {
    let disk = everything();
    disk.put("Documents/c");
    let mut window = open(&disk);
    window.select("b.txt");
    window.chord(CONTROL, X);
    window.select("Documents");
    window.tap(ENTER);
    window.command("Paste");
    assert_eq!(window.selected().as_deref(), Some("b.txt"));
    assert!(!disk.paths().contains(&"b.txt".into()));
    // Moved once: there is nothing more to paste.
    assert!(window.ui.app().clip.is_none());
    window.tap(BACKSPACE);
    window.select("c");
    window.command("Cut");
    window.select("Documents");
    window.tap(ENTER);
    window.command("Paste");
    assert_eq!(window.status(), "That name is already taken here.");
    assert!(disk.paths().contains(&"c".into()));
}

#[test]
fn a_stopped_or_failed_copy_leaves_no_half_file() {
    for stop in [true, false] {
        let disk = Disk::default();
        let long = |c: u8| Some([c].repeat(PART * 40));
        disk.0
            .lock()
            .unwrap()
            .files
            .insert(b"a".to_vec(), long(b'a'));
        let mut window = open(&disk);
        window.select("a");
        window.chord(CONTROL, C);
        window.chord(CONTROL, V);
        assert_eq!(disk.paths(), ["a", "a (2)"]);
        if stop {
            window.click("Stop");
            assert_eq!(window.status(), "Stopped. What was finished stays.");
        } else {
            // The other file goes away while it is copied.
            disk.0.lock().unwrap().files.remove(&b"a"[..]);
            window.finish();
            assert_eq!(window.status(), "It is no longer there.");
        }
        assert!(window.ui.app().job.is_none());
        assert!(!disk.paths().contains(&"a (2)".into()));
    }
    let disk = everything();
    let mut window = open(&disk);
    window.select("b.txt");
    window.chord(CONTROL, C);
    disk.0.lock().unwrap().broken = Some(FileError::NoSpace);
    window.chord(CONTROL, V);
    assert_eq!(window.status(), "The disk is full.");
}

#[test]
fn the_user_can_turn_it_off_while_it_is_open() {
    let disk = everything();
    let mut window = open(&disk);
    disk.0.lock().unwrap().revoked = true;
    window.tap(F5);
    assert_eq!(window.ui.app().access, Access::Waiting);
    assert!(window.names().is_empty(), "nothing stays on the screen");
    // Only changing was turned off: it may still look.
    assert!(window.ui.take_pick().unwrap().home);
    {
        let mut state = disk.0.lock().unwrap();
        (state.revoked, state.read_only) = (false, true);
    }
    window.ui.set_home_opened(Ok(Home::new(disk.clone())));
    window.select("b.txt");
    for key in [F2, DELETE] {
        window.tap(key);
        window.chord(SHIFT, key);
        assert!(window.ui.app().ask.is_none());
    }
    window.chord(CONTROL, C);
    window.chord(CONTROL, V);
    window.chord(CONTROL, X);
    // Everything was turned off.
    disk.0.lock().unwrap().revoked = true;
    window.tap(F5);
    window.ui.take_pick().unwrap();
    window.ui.set_home_opened(Err(PickError::NotAllowed));
    let nodes = window.ui.semantics();
    assert!(
        nodes
            .iter()
            .any(|n| n.name == "Files may not see your files")
    );
    window.click("Try again");
    assert!(window.ui.take_pick().unwrap().home);
}

#[test]
fn a_folder_removed_by_another_program_shows_the_nearest_left() {
    let disk = everything();
    let mut window = open(&disk);
    window.select("Documents");
    window.tap(ENTER);
    window.select("work");
    window.tap(ENTER);
    disk.0
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with(b"Documents"));
    window.ui.set_activity(false, false);
    window.ui.set_activity(true, false);
    assert_eq!((window.folder().as_str(), window.names().len()), ("", 4));
}

#[test]
fn names_cannot_hide_what_they_are() {
    let disk = Disk::default();
    // Right-to-left override: shown as is, this would read "photoexe.png".
    disk.0
        .lock()
        .unwrap()
        .files
        .insert("photo\u{202e}gnp.exe".into(), Some(Vec::new()));
    disk.0
        .lock()
        .unwrap()
        .files
        .insert(b"bad\xff".to_vec(), Some(Vec::new()));
    let window = open(&disk);
    let nodes = window.ui.semantics();
    assert!(nodes.iter().all(|n| !n.name.contains('\u{202e}')));
    assert!(nodes.iter().any(|n| n.name.contains("EXE file")));
    assert_eq!(window.names()[0], "bad\u{fffd}");
}

#[test]
fn the_headings_sort() {
    let entry = |name: &str, kind, size, modified_ns| HomeEntry {
        name: name.into(),
        kind,
        size,
        modified_ns,
    };
    let mut entries = [
        entry("b.txt", EntryKind::File, 3, 5),
        entry("a.zip", EntryKind::File, 1, 9),
        entry("Å.txt", EntryKind::File, 2, 7),
        entry("z", EntryKind::Folder, 0, 1),
    ];
    let mut order = |column, descending| {
        format::sort(&mut entries, column, descending);
        entries
            .iter()
            .map(|e| format::name(&e.name))
            .collect::<Vec<_>>()
    };
    assert_eq!(order(Column::Name, false), ["z", "a.zip", "b.txt", "Å.txt"]);
    assert_eq!(order(Column::Name, true), ["z", "Å.txt", "b.txt", "a.zip"]);
    assert_eq!(
        order(Column::Modified, true),
        ["z", "a.zip", "Å.txt", "b.txt"]
    );
    assert_eq!(order(Column::Kind, false), ["z", "b.txt", "Å.txt", "a.zip"]);
    assert_eq!(order(Column::Size, false), ["z", "a.zip", "Å.txt", "b.txt"]);
    // Clicking the heading once more turns the order around.
    let mut window = open(&everything());
    window.click("Lowest first");
    assert_eq!(window.names(), ["Documents", "old", "c", "b.txt", "A.png"]);
    window.click("Size");
    window.place_of(SemanticRole::Button, "Lowest first");
}

#[test]
fn times_and_free_names() {
    assert_eq!(format::time(0), "");
    assert_eq!(format::time(951_782_400_000_000_000), "2000-02-29 00:00");
    assert_eq!(format::time(1_735_689_599_000_000_000), "2024-12-31 23:59");
    // Two of the same clock time, in winter and in summer.
    let stockholm = toren_time::Zone::from_name("Europe/Stockholm").unwrap();
    let time = |ns| format::time_in(stockholm, ns);
    assert_eq!(time(1_798_068_600_000_000_000), "2026-12-24 00:30");
    assert_eq!(time(1_782_945_000_000_000_000), "2026-07-02 00:30");
    let taken = |names: &[&str]| -> Vec<HomeEntry> {
        let entry = |name: &&str| HomeEntry {
            name: name.as_bytes().to_vec(),
            kind: EntryKind::File,
            size: 0,
            modified_ns: 0,
        };
        names.iter().map(entry).collect()
    };
    let free = |name: &str, names: &[&str]| {
        String::from_utf8(format::free_name(name.as_bytes(), &taken(names))).unwrap()
    };
    assert_eq!(free("a.txt", &[]), "a.txt");
    assert_eq!(free("a.txt", &["a.txt", "a (2).txt"]), "a (3).txt");
    assert_eq!(free(".conf", &[".conf"]), ".conf (2)");
}

/// Click the Trash in the sidebar.
fn open_trash(window: &mut Window) {
    let nodes = window.ui.semantics();
    let row = nodes
        .iter()
        .find(|n| n.name == "Trash" && n.position.is_some());
    let b = row.unwrap().bounds;
    window.click_at(b.x as i32 + 60, (b.y + b.height / 2) as i32);
    assert_eq!(window.ui.app().shown, Shown::Trash);
}

/// Click an entry of the trash.
fn select_thrown(window: &mut Window, name: &str) {
    window.now += Duration::from_secs(1);
    window.ui.tick(window.now);
    let nodes = window.ui.semantics();
    let row = nodes
        .iter()
        .rfind(|n| n.position.is_some() && n.name.starts_with(name));
    let b = row.unwrap().bounds;
    window.click_at(b.x as i32 + 60, (b.y + b.height / 2) as i32);
    let chosen = window.ui.app().chosen_thrown().unwrap();
    assert_eq!(format::name(&chosen.entry.name), name);
}

impl Window {
    /// The second button on a row of the open list, or below the last one.
    fn secondary(&mut self, row: Option<usize>) {
        let nodes = self.ui.semantics();
        let of_list = nodes.iter().filter(|n| n.position.is_some());
        let last = of_list.clone().next_back().unwrap().bounds;
        let bounds = match row {
            Some(row) => {
                let mut rows = of_list.rev();
                rows.find(|n| n.position.is_some_and(|p| p.0 == row))
                    .unwrap()
                    .bounds
            }
            None => Rect {
                y: last.y + last.height,
                ..last
            },
        };
        let (x, y) = bounds.center();
        self.ui.pointer(x, y, Pointer::Press(Button::Secondary));
        self.ui.pointer(x, y, Pointer::Release(Button::Secondary));
    }

    fn choose(&mut self, item: &str) {
        let (x, y) = self.place_of(SemanticRole::MenuItem, item);
        self.click_at(x, y);
    }
}

#[test]
fn a_secondary_click_opens_the_commands() {
    let disk = everything();
    let mut window = open(&disk);
    // No row of buttons above an ordinary folder.
    for name in ["New folder", "Rename", "Cut", "Copy", "Paste", "Delete"] {
        let nodes = window.ui.semantics();
        assert!(!nodes.iter().any(|n| button_named(n, name)), "{name}");
    }
    let file = window.names().iter().position(|n| n == "b.txt");
    window.secondary(file);
    assert_eq!(window.selected().as_deref(), Some("b.txt"));
    assert_eq!(
        window.items(),
        [
            "Open with…",
            "Start locked in…",
            "Rename",
            "Cut",
            "Copy",
            "Delete"
        ]
    );
    window.choose("Cut");
    window.secondary(None);
    assert_eq!(window.items(), ["New folder", "New text document", "Paste"]);
    window.choose("New folder");
    assert!(window.ui.app().ask.is_some());
    window.tap(ESC);
    // The keyboard opens the same menu.
    window.select("b.txt");
    window.tap(MENU);
    for _ in 0..4 {
        window.tap(DOWN);
    }
    window.tap(ENTER);
    assert_eq!(window.status(), "“b.txt” is copied when you paste it.");
    // One button reaches all of them.
    window.click("Menu");
    assert_eq!(
        window.items(),
        [
            "Open with…",
            "Start locked in…",
            "Rename",
            "Cut",
            "Copy",
            "Delete",
            "New folder",
            "New text document",
            "Paste",
            "Refresh"
        ]
    );
    window.tap(ESC);
    assert!(window.items().is_empty());
}

#[test]
fn a_program_is_started_by_its_command_alone() {
    let mut window = open(&everything());
    window.select("b.txt");
    window.command("Start locked in…");
    let wanted = window.ui.take_pick().unwrap();
    assert!(wanted.start && !wanted.in_app && !wanted.write);
    assert_eq!(wanted.name, "b.txt");
    window.ui.set_opened_in_app(Err(PickError::Busy));
    assert_eq!(window.status(), "“b.txt” could not be opened.");
    // A folder is no program.
    window.select("Documents");
    window.click("Menu");
    assert_eq!(window.items()[..2], ["(Open with…)", "(Start locked in…)"]);
}

/// The question that comes is the system's. Enter and a double click are the same here.
#[test]
fn a_windows_program_is_asked_about_when_it_is_opened() {
    let mut window = open(&Disk::with(&["npp Setup.EXE", "a.txt"]));
    for by_menu in [false, true] {
        window.select("npp Setup.EXE");
        match by_menu {
            true => window.command("Start…"),
            false => window.tap(ENTER),
        }
        let wanted = window.ui.take_pick().unwrap();
        assert!(wanted.start && !wanted.in_app && !wanted.write);
        assert_eq!(wanted.name, "npp Setup.EXE");
        window.ui.set_opened_in_app(Ok(()));
    }
    window.select("a.txt");
    window.click("Menu");
    assert_eq!(window.items()[..2], ["Open with…", "Start locked in…"]);
    window.choose("Open with…");
    let wanted = window.ui.take_pick().unwrap();
    assert!(wanted.choose && !wanted.start && !wanted.in_app && !wanted.write);
    assert_eq!(wanted.name, "a.txt");
    window.ui.set_opened_in_app(Ok(()));
    // One that Wine starts is not for another app.
    window.select("npp Setup.EXE");
    window.click("Menu");
    assert_eq!(window.items()[0], "(Open with…)");
}

#[test]
fn the_other_places_have_their_own_menus() {
    let mut window = open(&everything());
    open_system(&mut window, &system());
    window.secondary(Some(0));
    assert_eq!(window.items(), ["Change system files…"]);
    window.tap(ESC);
    open_place(&mut window, "Home");
    window.select("b.txt");
    window.tap(DELETE);
    open_trash(&mut window);
    window.secondary(Some(0));
    assert_eq!(window.items(), ["Restore", "Delete for good"]);
    window.choose("Restore");
    window.click("Menu");
    assert_eq!(
        window.items(),
        [
            "(Restore)",
            "(Delete for good)",
            "(Empty the Trash)",
            "Refresh"
        ]
    );
    window.tap(ESC);
    // Nothing to do where nothing is.
    open_place(&mut window, "Network");
    let nodes = window.ui.semantics();
    assert!(nodes.iter().any(|n| n.name == "Menu" && n.disabled));
}

fn thrown(window: &Window) -> Vec<String> {
    let thrown = window.ui.app().thrown.iter();
    thrown.map(|t| format::name(&t.entry.name)).collect()
}

#[test]
fn delete_moves_to_the_trash_and_restore_brings_it_back() {
    let disk = everything();
    disk.put("Documents/work/x");
    let mut window = open(&disk);
    window.select("b.txt");
    window.tap(DELETE);
    assert_eq!(window.status(), "“b.txt” is in the Trash.");
    assert!(!disk.paths().contains(&"b.txt".into()));
    // Nothing is selected, so a held key takes one thing only.
    window.tap(DELETE);
    window.select("Documents");
    window.tap(ENTER);
    window.select("work");
    window.command("Delete");
    window.tap(BACKSPACE);
    window.select("Documents");
    window.command("Delete");
    assert_eq!(disk.paths(), ["A.png", "c", "old"]);

    open_trash(&mut window);
    // The last removed first, folders before files.
    assert_eq!(thrown(&window), ["Documents", "work", "b.txt"]);
    let nodes = window.ui.semantics();
    assert!(
        nodes
            .iter()
            .any(|n| n.name.starts_with("work, 1970-01-01 00:02, Documents")),
        "{nodes:#?}"
    );
    select_thrown(&mut window, "work");
    window.tap(ENTER);
    assert_eq!(window.status(), "Restore it first, then open it.");
    // Its folder is gone too: that is made again.
    window.click("Restore");
    assert_eq!(window.status(), "“work” is back in Documents.");
    assert!(disk.paths().contains(&"Documents/work/x".into()));
    // Now that name is taken. Nothing is replaced.
    select_thrown(&mut window, "Documents");
    window.click("Restore");
    assert_eq!(window.status(), "“Documents (2)” is back in Home.");
    // A file has the name of the folder it was in: then to the home.
    window.click("Back");
    assert_eq!(window.ui.app().shown, FOLDER);
    disk.put("Documents/n");
    window.select("Documents");
    window.tap(ENTER);
    window.select("n");
    window.tap(DELETE);
    {
        let mut state = disk.0.lock().unwrap();
        state
            .files
            .retain(|path, _| !path.starts_with(b"Documents/") && path != b"Documents");
    }
    disk.put("Documents");
    open_trash(&mut window);
    select_thrown(&mut window, "n");
    window.click("Restore");
    assert_eq!(window.status(), "“n” is back in Home.");
    assert!(disk.paths().contains(&"n".into()));
}

#[test]
fn the_trash_is_emptied_only_after_a_question() {
    let disk = everything();
    disk.put("Documents/work/x");
    let mut window = open(&disk);
    for name in ["Documents", "b.txt", "c"] {
        window.select(name);
        window.tap(DELETE);
    }
    open_trash(&mut window);
    select_thrown(&mut window, "b.txt");
    window.tap(DELETE);
    assert_eq!(window.status(), "Delete “b.txt” for good?");
    window.click("Cancel");
    assert_eq!(thrown(&window).len(), 3);
    window.tap(DELETE);
    window.click("Delete for good");
    window.finish();
    assert_eq!(thrown(&window), ["Documents", "c"]);
    window.click("Empty the Trash");
    assert_eq!(
        window.status(),
        "Delete all 2 things in the Trash for good?"
    );
    window.click("Delete for good");
    window.finish();
    assert!(thrown(&window).is_empty());
    assert_eq!(window.status(), "The Trash is empty.");
    assert!(disk.0.lock().unwrap().trash.is_empty());
    // The keys for a folder do nothing here.
    for key in [F2, DELETE, BACKSPACE] {
        window.tap(key);
    }
    window.chord(CONTROL, V);
    assert!(window.ui.app().ask.is_none());
    assert_eq!(disk.paths(), ["A.png", "old"]);
}

#[test]
fn a_full_disk_says_how_to_delete_anyway() {
    let disk = everything();
    let mut window = open(&disk);
    window.select("c");
    disk.0.lock().unwrap().broken = Some(FileError::NoSpace);
    window.tap(DELETE);
    assert_eq!(
        window.status(),
        "The disk is full. Shift+Delete deletes without the Trash."
    );
    assert!(disk.paths().contains(&"c".into()));
}

/// Every text fits in every language, also at the smallest window.
#[test]
fn it_is_readable_in_every_language() {
    let disk = everything();
    for (language, _) in crate::TRANSLATIONS {
        for (width, height) in [(640, 360), (860, 540)] {
            let mut window = asked(language);
            window.ui.resize(Size { width, height });
            window.ui.set_home_opened(Ok(Home::new(disk.clone())));
            let nodes = window.ui.semantics();
            for node in &nodes {
                let b = node.bounds;
                let (right, bottom) = (b.x + b.width, b.y + b.height);
                assert!(
                    right as usize <= width && bottom as usize <= height,
                    "{language}: {node:?}"
                );
            }
            let list = nodes.iter().filter(|n| n.role == SemanticRole::List);
            assert!(list.clone().count() == 2 && list.clone().all(|n| n.bounds.height > 100));
        }
    }
}

/// Files as the desktop itself, with this many pixels.
fn desktop(disk: &Disk, width: usize, height: usize) -> Window {
    let mut window = asked("en");
    window.ui.set_window_state(WindowState::Desktop);
    window.ui.resize(Size { width, height });
    let home = Home::new(disk.clone()).at("desktop");
    window.ui.set_home_opened(Ok(home));
    window
}

impl Window {
    /// Click the icon, long enough after the last click or as its second half.
    fn icon(&mut self, name: &str, button: Button, again: bool) {
        if !again {
            self.now += Duration::from_secs(1);
            self.ui.tick(self.now);
        }
        let (x, y) = self.place_of(SemanticRole::Button, name);
        self.ui.pointer(x, y, Pointer::Press(button));
        self.ui.pointer(x, y, Pointer::Release(button));
    }

    fn background(&mut self, button: Button) {
        self.ui.pointer(700, 400, Pointer::Press(button));
        self.ui.pointer(700, 400, Pointer::Release(button));
    }
}

fn on_the_desktop() -> Disk {
    Disk::with(&[
        "Desktop/",
        "Desktop/Letters/",
        "Desktop/a.txt",
        "Documents/",
    ])
}

#[test]
fn the_desktop_shows_its_folder_over_the_background() {
    let disk = on_the_desktop();
    let mut window = desktop(&disk, 800, 600);
    assert_eq!(window.folder(), "Desktop");
    let nodes = window.ui.semantics();
    let named = |name: &str| nodes.iter().any(|n| n.name == name);
    assert!(named("Letters") && named("a.txt") && !named("Home") && !named("Close"));
    let mut pixels = vec![[9; 4]; 800 * 600];
    window.ui.paint(&mut pixels);
    // Nothing where there is no icon, and never a colour brighter than what it covers.
    assert_eq!(pixels[400 * 800 + 700], [0; 4]);
    assert!(pixels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
    assert!(pixels.iter().any(|p| p[3] == 255) && pixels.iter().any(|p| (1..255).contains(&p[3])));
}

#[test]
fn icons_open_with_two_clicks_and_folders_in_a_window() {
    let disk = on_the_desktop();
    let mut window = desktop(&disk, 800, 600);
    window.icon("a.txt", Button::Primary, false);
    assert_eq!(window.selected().as_deref(), Some("a.txt"));
    assert!(window.ui.take_pick().is_none());
    window.icon("a.txt", Button::Primary, true);
    let pick = window.ui.take_pick().unwrap();
    assert!(pick.in_app && pick.name == "Desktop/a.txt");
    window.ui.set_opened_in_app(Ok(()));
    window.icon("Letters", Button::Primary, false);
    window.icon("Letters", Button::Primary, true);
    let pick = window.ui.take_pick().unwrap();
    assert!(pick.show && !pick.in_app && pick.name == "Desktop/Letters");
    window.ui.set_opened_in_app(Ok(()));
    // One click on each is not a double click, and the keys do the same.
    window.icon("a.txt", Button::Primary, false);
    window.icon("Letters", Button::Primary, true);
    assert!(window.ui.take_pick().is_none());
    window.tap(DOWN);
    assert_eq!(window.selected().as_deref(), Some("a.txt"));
    window.tap(ENTER);
    assert!(window.ui.take_pick().unwrap().in_app);
    window.ui.set_opened_in_app(Ok(()));
    // It never leaves its folder.
    for code in [BACKSPACE, F5] {
        window.tap(code);
    }
    window.chord(ALT, UP);
    assert_eq!(window.folder(), "Desktop");
}

#[test]
fn the_desktop_has_the_menus_of_a_folder() {
    let disk = on_the_desktop();
    let mut window = desktop(&disk, 800, 600);
    window.icon("a.txt", Button::Secondary, false);
    assert_eq!(window.items()[..2], ["Open", "Open with…"]);
    window.choose("Cut");
    window.background(Button::Secondary);
    assert_eq!(window.selected(), None);
    let place = [
        "New folder",
        "New text document",
        "Paste",
        "New shortcut",
        "Show in Files",
    ];
    assert_eq!(window.items(), place);
    window.choose("New text document");
    window.type_text("b c");
    assert_eq!(window.status(), "Name of the new text document: b c|");
    window.tap(ENTER);
    assert_eq!(window.selected().as_deref(), Some("b c.txt"));
    assert!(disk.paths().contains(&"Desktop/b c.txt".to_string()));
    // The name is taken, and nothing is replaced.
    window.background(Button::Secondary);
    window.choose("New text document");
    window.type_text("a.");
    window.tap(BACKSPACE);
    window.tap(ENTER);
    assert!(window.status().contains("already taken"));
    window.tap(ESC);
    window.background(Button::Secondary);
    window.choose("Show in Files");
    assert_eq!(window.ui.take_pick().unwrap().name, "Desktop");
}

#[test]
fn the_desktop_sees_what_others_put_there_and_shows_the_rest_in_files() {
    let disk = on_the_desktop();
    // Room for three icons below each other, and one column.
    let mut window = desktop(&disk, 130, 310);
    for name in ["b.txt", "c.txt"] {
        let path = format!("Desktop/{name}");
        disk.0.lock().unwrap().make(path.as_bytes(), None).unwrap();
    }
    window.now += Duration::from_secs(4);
    window.ui.tick(window.now);
    assert_eq!(window.names().len(), 4);
    window.icon("2 more…", Button::Primary, false);
    window.icon("2 more…", Button::Primary, true);
    assert_eq!(window.ui.take_pick().unwrap().name, "Desktop");
    window.ui.set_opened_in_app(Ok(()));
    // Without its folder it is empty, and makes it again.
    disk.0
        .lock()
        .unwrap()
        .files
        .retain(|path, _| !path.starts_with(b"Desktop"));
    window.tap(F5);
    assert_eq!(
        (window.folder().as_str(), window.names().len()),
        ("Desktop", 0)
    );
    assert!(disk.paths().contains(&"Desktop".to_string()));
}

fn shortcut_to(id: &str) -> Vec<u8> {
    let mut bytes = vec![0; toren_gui_proto::shortcut::MOST];
    let red = Some(|_| [255, 0, 0, 255]);
    let length = toren_gui_proto::shortcut::encode(id, red, &mut bytes).unwrap();
    bytes.truncate(length);
    bytes
}

#[test]
fn what_is_cut_in_one_window_is_pasted_in_another() {
    let disk = Disk::with(&["a.txt", "b/", "c->", "d/"]);
    let (mut from, mut to) = (open(&disk), open(&disk));
    assert_eq!(from.ui.take_clip(), None);
    for (name, path) in [("a.txt", "a.txt"), ("b", "b/")] {
        from.select(name);
        from.chord(CONTROL, X);
        let clip = from.ui.take_clip().unwrap();
        assert_eq!(clip, Some((path.into(), true)));
        assert_eq!(from.ui.take_clip(), None);
        to.ui.set_clip(clip);
        // It has nothing to say about it itself.
        assert_eq!(to.ui.take_clip(), None);
        if to.folder().is_empty() {
            to.select("d");
            to.tap(ENTER);
        }
        to.chord(CONTROL, V);
        assert_eq!(to.ui.take_clip(), Some(None));
        from.ui.set_clip(None);
        assert!(from.ui.app().clip.is_none() && from.ui.take_clip().is_none());
    }
    assert_eq!(disk.paths(), ["c", "d", "d/a.txt", "d/b"]);
    // A link stays in its own window.
    from.select("c");
    from.chord(CONTROL, X);
    assert_eq!(from.ui.take_clip(), None);
    assert!(from.ui.app().clip.is_some());
}

#[test]
fn a_shortcut_starts_its_program_and_shows_its_picture() {
    let disk = on_the_desktop();
    let mut window = desktop(&disk, 800, 600);
    window.background(Button::Secondary);
    window.choose("New shortcut");
    assert!(window.ui.take_pick().unwrap().choose_program);
    window.ui.set_opened_in_app(Ok(()));
    for _ in 0..2 {
        let bytes = shortcut_to("org.example.Mines");
        window.ui.set_shortcut("Mines".into(), bytes);
    }
    assert!(disk.paths().contains(&"Desktop/Mines (2).shortcut".into()));
    assert_eq!(window.selected().as_deref(), Some("Mines (2).shortcut"));
    let mut pixels = vec![[0; 4]; 800 * 600];
    window.ui.paint(&mut pixels);
    let red = |p: &&[u8; 4]| p[3] == 255 && p[..3].iter().filter(|c| **c == 255).count() == 1;
    assert!(pixels.iter().filter(red).count() > 2 * 1500);
    // It is not a file to open in an app.
    window.icon("Mines", Button::Secondary, false);
    assert_eq!(window.items()[..2], ["Open", "(Open with…)"]);
    window.choose("Open");
    let pick = window.ui.take_pick().unwrap();
    assert!(pick.program && pick.name == "org.example.Mines");
    window.ui.set_opened_in_app(Ok(()));
    // The name goes without its end, which stays.
    window.icon("Mines", Button::Secondary, false);
    window.choose("Rename");
    assert!(window.status().ends_with("Mines|"));
    window.type_text("2");
    window.tap(ENTER);
    assert!(disk.paths().contains(&"Desktop/Mines2.shortcut".into()));
}

#[test]
fn what_is_no_shortcut_starts_nothing() {
    let disk = on_the_desktop();
    let long = vec![0; 1 << 20];
    for (name, bytes) in [("a", &b"hello"[..]), ("b", &[]), ("c", &long)] {
        let path = format!("Desktop/{name}.shortcut");
        let mut state = disk.0.lock().unwrap();
        state.make(path.as_bytes(), Some(bytes.to_vec())).unwrap();
    }
    let mut window = desktop(&disk, 800, 600);
    for name in ["a", "b", "c"] {
        window.icon(name, Button::Primary, false);
        window.icon(name, Button::Primary, true);
        assert!(window.ui.take_pick().is_none());
        assert!(window.status().contains("could not be opened"));
    }
    // In a window the whole name shows, and nothing is put there.
    let mut window = open_at(&disk, "home:Desktop");
    assert!(window.names().contains(&"a.shortcut".into()));
    window.ui.set_shortcut("Mines".into(), shortcut_to("files"));
    assert!(!disk.paths().contains(&"Desktop/Mines.shortcut".into()));
}

#[test]
fn a_folder_of_the_desktop_opens_in_a_window_by_its_path() {
    let window = open_at(&on_the_desktop(), "home:Desktop/Letters");
    assert_eq!(window.folder(), "Desktop/Letters");
    let gone = open_at(&on_the_desktop(), "home:Desktop/Gone");
    assert_eq!(gone.folder(), "");
}
