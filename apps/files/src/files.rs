// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app: which folder is open, what is selected, and what happens on each
//! message. `view.rs` draws it.

use crate::desk;
use crate::format::{self, Column, Thrown, in_system, leaf, parent};
use crate::icons::Icon;
use crate::ids;
use crate::work::{Work, inside, join};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{
    Activity, App, Element, EntryKind, FileError, Header, Home, HomeEntry, Image, Key, KeyEvent,
    Modifiers, MsgId, Named, PickError, SystemLock, SystemSaved, Task, Text, Timer, WindowSpec,
    after, every,
};
use toren_gui_proto::clip::valid_path;
use toren_gui_proto::installed::{EDGE, is_windows_program};
use toren_gui_proto::shortcut::{self, Shortcut};

/// What a place in the sidebar shows, and what the window shows now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// In a place: this folder below the home, or with a `/` in front from
    /// the root. In the window: the open folder, whatever it is.
    Folder(&'static [u8]),
    Trash,
    /// The states of the system's changes to go back to. Not a place.
    Saved,
    /// There is nothing there yet.
    Network,
}

/// The window shows a folder ([`Files::folder`]).
pub const FOLDER: Shown = Shown::Folder(b"");

/// A place in the sidebar.
pub struct Place {
    /// Its name in the Apps menu ([`Home::place`]).
    pub id: &'static str,
    pub label: MsgId,
    pub icon: Icon,
    pub shows: Shown,
}

const fn place(id: &'static str, label: MsgId, icon: Icon, shows: Shown) -> Place {
    Place {
        id,
        label,
        icon,
        shows,
    }
}

const fn folder(id: &'static str, label: MsgId, icon: Icon, folder: &'static [u8]) -> Place {
    place(id, label, icon, Shown::Folder(folder))
}

/// The sidebar. The folders' names on the disk are the same in every language
/// (ADR-0038). Network waits for the network stack.
pub const PLACES: [Place; 11] = [
    folder("home", ids::PLACE_HOME, Icon::Home, b""),
    folder("desktop", ids::PLACE_DESKTOP, Icon::Desktop, desk::FOLDER),
    folder(
        "documents",
        ids::PLACE_DOCUMENTS,
        Icon::Documents,
        b"Documents",
    ),
    folder("pictures", ids::PLACE_PICTURES, Icon::Pictures, b"Pictures"),
    folder(
        "downloads",
        ids::PLACE_DOWNLOADS,
        Icon::Downloads,
        b"Downloads",
    ),
    folder("music", ids::PLACE_MUSIC, Icon::Music, b"Music"),
    folder("videos", ids::PLACE_VIDEOS, Icon::Videos, b"Videos"),
    place("trash", ids::PLACE_TRASH, Icon::Trash, Shown::Trash),
    folder("system", ids::PLACE_SYSTEM, Icon::System, SYSTEM),
    folder("apps", ids::PLACE_APPS, Icon::Apps, APPS),
    place("network", ids::PLACE_NETWORK, Icon::Network, Shown::Network),
];

/// The system's root folder.
pub const SYSTEM: &[u8] = b"/";
/// The folder of the system whose files the user can replace with their own (ADR-0064).
pub const ASSETS: &[u8] = b"/system/assets";
/// How often to look whether the user has answered, and how long the system stays unlocked.
const LOOK: Duration = Duration::from_secs(1);
/// The apps' private data, below the home. It opens only while the system is unlocked.
pub const APPS: &[u8] = b"apps";
/// The home as a path from the root.
const HOME: &[u8] = b"/user";
/// The longest name TFS stores, in bytes.
const MAX_NAME: usize = 255;
/// Folders remembered for Back.
const HISTORY: usize = 64;
/// How often the next step of a long copy or removal runs.
const STEP: Duration = Duration::from_millis(1);
/// How often the desktop looks whether another program has put something there, and how long it shows an answer.
const WATCH: Duration = Duration::from_secs(3);
const NOTICE: Duration = Duration::from_secs(6);

#[derive(Clone, Debug)]
pub enum Msg {
    Opened(Result<Home, PickError>),
    /// The system to look at, asked for the first time somebody goes there.
    SystemOpened(Result<Home, PickError>),
    /// The app for a file starts, or why not.
    OpenedInApp(Result<(), PickError>),
    /// Open the selected file in an app that the user chooses, which the system asks for.
    OpenWith,
    /// Start the selected file as a program, after a question by the system.
    Start,
    /// Ask for the home again.
    Retry,
    /// Show the place with this number.
    Place(usize),
    /// Show this folder.
    Go(Vec<u8>),
    Back,
    Forward,
    Up,
    Refresh,
    Focused,
    Select(usize),
    /// An arrow key while a button has the keyboard: go to the entries.
    Entries,
    /// Nothing is selected.
    Unselect,
    /// This window is the desktop itself, and has this room.
    Desktop(Size),
    /// The desktop's folder in a window.
    ShowInFiles,
    /// The desktop has shown the answer long enough.
    NoticeOver,
    Open(usize),
    Sort(Column),
    NewFolder,
    NewDocument,
    /// Have the user choose a program for a shortcut.
    NewShortcut,
    /// It is made: the program's name, and what the file holds.
    Shortcut(String, Vec<u8>),
    /// What is cut or copied in another window, or that there is nothing any more.
    Clip(Option<Clip>),
    Rename,
    Type(char),
    Erase,
    /// To the trash; in the trash: for good.
    Remove,
    /// For good, past the trash.
    RemoveForGood,
    /// Out of the trash, to where it was.
    Restore,
    /// Everything in the trash, for good.
    Empty,
    Cut,
    Copy,
    Paste,
    /// Ask the user to unlock the system for changes.
    Unlock,
    /// Lock it again, or take the question back.
    Lock,
    LookAtLock,
    /// Use the copied file instead of the chosen one of the system.
    Replace,
    /// The original of the chosen file of the system again.
    RestoreOriginal,
    /// Show the states of the system's changes to go back to.
    Saved,
    /// Go back to the chosen one.
    Undo,
    /// Use the changes again that the desktop did not start with.
    UseAgain,
    /// Yes to the name being typed or the question asked.
    Confirm,
    Cancel,
    Step,
}

/// Whether there is a home to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Waiting,
    Open,
    /// The user turned it off.
    Off,
    /// No file service, or a locked disk.
    Unavailable,
}

/// What gets the name that is typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Naming {
    NewFolder,
    /// An empty text document.
    NewDocument,
    /// This entry.
    Old(Vec<u8>),
}

/// What the strip below the list asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Name {
        what: Naming,
        text: String,
    },
    Remove {
        name: Vec<u8>,
        kind: EntryKind,
    },
    /// Remove these entries of the trash for good: the one with this name, or
    /// all of them.
    Purge {
        name: Option<Vec<u8>>,
        ids: Vec<u64>,
    },
    /// Go back to this state of the system's changes: number and time, 0 for the originals.
    Undo {
        state: (u64, u64),
        /// Later states are lost.
        later: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub path: Vec<u8>,
    pub kind: EntryKind,
    pub cut: bool,
}

pub struct Job {
    pub work: Work,
    /// What to say while it runs.
    pub label: MsgId,
}

pub struct Files {
    pub home: Option<Home>,
    pub access: Access,
    /// Everything from the root, only to look at (ADR-0045 section 10).
    system: Option<Home>,
    /// Whether files of the system can be changed.
    pub lock: SystemLock,
    /// The names in [`ASSETS`] with a file of the user's, and whether it is used.
    pub changes: Vec<(Vec<u8>, bool)>,
    /// What the changes can go back to, and whether they are left out.
    pub saved: SystemSaved,
    /// The folder of the system to show once it is there.
    wanted: Vec<u8>,
    /// The open folder below the home, empty for the home itself. With a `/`
    /// in front it is a folder of the system.
    pub folder: Vec<u8>,
    /// Not always the folder.
    pub shown: Shown,
    /// What is in the trash, while it is shown.
    pub thrown: Vec<Thrown>,
    pub entries: Vec<HomeEntry>,
    pub selected: Option<usize>,
    pub column: Column,
    pub descending: bool,
    /// The same for the trash: the last removed first.
    pub trash_order: (Column, bool),
    pub ask: Option<Ask>,
    pub clip: Option<Clip>,
    pub job: Option<Job>,
    /// The answer to the last thing the user did, and whether it is an error.
    pub notice: Option<(Text, bool)>,
    /// The name of the file last opened in its app, for a notice.
    opening: Vec<u8>,
    pub back: Vec<Vec<u8>>,
    pub forward: Vec<Vec<u8>>,
    /// The place the user chose in the Apps menu was shown.
    started: bool,
    /// The window is the desktop itself, and this large. It stays in its folder.
    pub desktop: Option<Size>,
    /// What the shortcuts on the desktop show, by name.
    pub shortcuts: BTreeMap<Vec<u8>, Seen>,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            home: None,
            access: Access::Waiting,
            system: None,
            lock: SystemLock::Locked,
            changes: Vec::new(),
            saved: SystemSaved::default(),
            wanted: Vec::new(),
            folder: Vec::new(),
            shown: FOLDER,
            thrown: Vec::new(),
            entries: Vec::new(),
            selected: None,
            column: Column::Name,
            descending: false,
            trash_order: (Column::Modified, true),
            ask: None,
            clip: None,
            job: None,
            notice: None,
            opening: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            started: false,
            desktop: None,
            shortcuts: BTreeMap::new(),
        }
    }
}

fn error_text(error: FileError) -> Text {
    Text::id(match error {
        FileError::NotFound => ids::ERROR_NOT_FOUND,
        FileError::Denied => ids::ERROR_DENIED,
        FileError::NoSpace => ids::ERROR_NO_SPACE,
        FileError::Exists => ids::ERROR_EXISTS,
        FileError::InvalidName => ids::ERROR_NAME,
        FileError::IntoItself => ids::ERROR_INTO_ITSELF,
        FileError::Busy => ids::ERROR_BUSY,
        FileError::TooLarge => ids::ERROR_TOO_LARGE,
        FileError::SystemLocked => ids::SYSTEM_LOCKED_AGAIN,
        _ => ids::ERROR_FAILED,
    })
}

impl Files {
    /// Nothing else is going on, and the user lets Files change things.
    fn free(&self) -> bool {
        self.home.as_ref().is_some_and(Home::writable) && self.job.is_none() && self.ask.is_none()
    }

    /// Commands that change something in the folder can be used now.
    pub fn ready(&self) -> bool {
        self.free() && self.shown == FOLDER && !self.looking() && !self.closed()
    }

    /// The apps' private data is shown.
    pub fn private(&self) -> bool {
        self.shown == FOLDER && inside(&self.folder, APPS)
    }

    /// It would be, but the user has not unlocked it.
    pub fn closed(&self) -> bool {
        self.private() && !matches!(self.lock, SystemLock::Unlocked(_))
    }

    /// The system is shown: no command of the home works in it.
    pub fn looking(&self) -> bool {
        self.shown == FOLDER && in_system(&self.folder)
    }

    /// The user can be asked to unlock the system.
    pub fn may_unlock(&self) -> bool {
        self.free() && (self.looking() || self.private()) && self.lock == SystemLock::Locked
    }

    /// The chosen file of the system, if files of it can be changed now.
    fn changeable(&self) -> Option<&HomeEntry> {
        let now = self.free() && matches!(self.lock, SystemLock::Unlocked(_));
        let entry = self.chosen().filter(|e| e.kind == EntryKind::File)?;
        (now && self.folder == ASSETS).then_some(entry)
    }

    /// The copied file can be used instead of the chosen one.
    pub fn may_replace(&self) -> bool {
        let file = |clip: &Clip| clip.kind == EntryKind::File;
        self.changeable().is_some() && self.clip.as_ref().is_some_and(file)
    }

    pub fn may_restore_original(&self) -> bool {
        self.changeable()
            .is_some_and(|entry| self.changed(&entry.name).is_some())
    }

    /// Whether the user has a file instead of `name` in [`ASSETS`], and if so whether it is used.
    pub fn changed(&self, name: &[u8]) -> Option<bool> {
        let of = |(changed, _): &&(Vec<u8>, bool)| changed == name;
        self.changes.iter().find(of).map(|(_, used)| *used)
    }

    /// The user can go back in the system's changes now.
    pub fn may_undo(&self) -> bool {
        self.free()
            && (self.looking() || self.shown == Shown::Saved)
            && matches!(self.lock, SystemLock::Unlocked(_))
    }

    /// The states in the order of the list: the latest first, and last the originals.
    pub fn states(&self) -> impl Iterator<Item = (u64, u64)> {
        self.saved.states.iter().rev().copied().chain([(0, 0)])
    }

    /// The chosen state.
    pub fn chosen_state(&self) -> Option<(u64, u64)> {
        self.states()
            .nth(self.selected?)
            .filter(|_| self.shown == Shown::Saved)
    }

    fn show_saved(&mut self) -> Task {
        self.shown = Shown::Saved;
        self.selected = None;
        self.ask = None;
        self.notice = None;
        match self.refresh() {
            Task::None => Task::ScrollTo("files", 0),
            task => task,
        }
    }

    /// The end of a change to all of the system's changes: back to the folder, which says so.
    fn all_changed(&mut self, result: Result<(), FileError>, done: Text) -> Task {
        self.shown = FOLDER;
        self.selected = None;
        let task = self.after(result);
        if result.is_ok() {
            self.notice = Some((done, false));
        }
        task
    }

    /// Ask for an unlock, or only look whether there is one.
    fn look_at_lock(&mut self, ask: bool) -> Task {
        let Some(home) = &self.home else {
            return Task::None;
        };
        match home.system(ask) {
            Ok(lock) => {
                if matches!(self.lock, SystemLock::Unlocked(_)) && lock == SystemLock::Locked {
                    self.notice = Some((Text::id(ids::SYSTEM_LOCKED_AGAIN), false));
                }
                let was = self.closed();
                self.lock = lock;
                if self.shown == Shown::Saved && !matches!(lock, SystemLock::Unlocked(_)) {
                    self.shown = FOLDER;
                    self.selected = None;
                    self.ask = None;
                    return self.refresh();
                }
                // The apps' data opens or closes. A question about it is over.
                if self.closed() != was {
                    self.ask = None;
                    return self.refresh();
                }
                Task::None
            }
            Err(error) => {
                self.lock = SystemLock::Locked;
                self.failed(error)
            }
        }
    }

    fn lock_again(&mut self) -> Task {
        self.notice = None;
        self.lock = SystemLock::Locked;
        match self.home.as_ref().map(Home::lock_system) {
            Some(Err(error)) => self.failed(error),
            _ if self.private() || self.shown == Shown::Saved => {
                self.shown = FOLDER;
                self.refresh()
            }
            _ => Task::None,
        }
    }

    /// Use the copied file instead of the chosen one, or with `original` the original again.
    fn change_system(&mut self, original: bool) -> Task {
        self.notice = None;
        let (Some(entry), Some(home)) = (self.changeable(), &self.home) else {
            return Task::None;
        };
        let (result, done) = match &self.clip {
            _ if original => (home.restore_system(&entry.name), ids::ORIGINAL_BACK),
            Some(clip) => (
                home.change_system(&entry.name, &clip.path),
                // The system's own wallpaper has the logo painted in it.
                match entry.name.as_slice() {
                    b"logo.png" => ids::REPLACED_LOGO,
                    _ => ids::REPLACED,
                },
            ),
            None => return Task::None,
        };
        let done = Text::id(done).with("name", format::name(&entry.name));
        let task = self.after(result);
        if result.is_ok() {
            self.notice = Some((done, false));
        }
        task
    }

    /// There is no folder above the open one.
    pub fn at_top(&self) -> bool {
        self.folder.is_empty() || self.folder == SYSTEM
    }

    /// A copy can be taken of the chosen entry. Not from the system yet: a
    /// copy needs one grant that reaches both places.
    pub fn may_copy(&self) -> bool {
        self.job.is_none() && !self.looking() && !self.closed()
    }

    /// The entries of `folder`, or `None` if its grant is not there.
    fn list(&self, folder: &[u8]) -> Option<Result<Vec<HomeEntry>, FileError>> {
        match folder.strip_prefix(SYSTEM) {
            Some(below) => self.system.as_ref().map(|system| system.list(below)),
            None if inside(folder, APPS) => {
                let home = self.home.as_ref()?;
                if !matches!(self.lock, SystemLock::Unlocked(_)) {
                    return Some(Ok(Vec::new()));
                }
                Some(match home.list(folder) {
                    // The first app that saves something makes it.
                    Err(FileError::NotFound) if folder == APPS => Ok(Vec::new()),
                    // The time is over, and the next look says so.
                    Err(FileError::Denied) => Ok(Vec::new()),
                    listed => listed,
                })
            }
            None => self.home.as_ref().map(|home| home.list(folder)),
        }
    }

    /// Ask for the system, to show `folder` of it.
    fn ask_system(&mut self, folder: Vec<u8>) -> Task {
        self.wanted = folder;
        Task::OpenSystem
    }

    /// Commands for the trash can be used now.
    pub fn trash_ready(&self) -> bool {
        self.free() && self.shown == Shown::Trash
    }

    pub fn chosen(&self) -> Option<&HomeEntry> {
        self.entries
            .get(self.selected?)
            .filter(|_| self.shown == FOLDER)
    }

    pub fn chosen_thrown(&self) -> Option<&Thrown> {
        self.thrown
            .get(self.selected?)
            .filter(|_| self.shown == Shown::Trash)
    }

    /// The place in the sidebar that is open.
    pub fn place(&self) -> Option<usize> {
        PLACES.iter().position(|place| match place.shows {
            Shown::Folder(folder) => self.shown == FOLDER && folder == self.folder,
            shows => shows == self.shown,
        })
    }

    /// How the list that is shown is sorted.
    pub fn order(&self) -> (Column, bool) {
        match self.shown {
            Shown::Trash => self.trash_order,
            _ => (self.column, self.descending),
        }
    }

    /// Say what went wrong. When the user took the access away, ask again: it
    /// may be allowed to look without changing.
    fn failed(&mut self, error: FileError) -> Task {
        if error == FileError::Revoked {
            self.home = None;
            self.system = None;
            self.access = Access::Waiting;
            self.entries.clear();
            self.thrown.clear();
            self.selected = None;
            self.ask = None;
            self.job = None;
            self.lock = SystemLock::Locked;
            return Task::OpenHome;
        }
        self.notice = Some((error_text(error), true));
        Task::None
    }

    /// Show the folder as it is after a change, and why the change failed.
    fn after(&mut self, result: Result<(), FileError>) -> Task {
        match (self.refresh(), result) {
            (Task::None, Err(error)) => self.failed(error),
            (task, _) => task,
        }
    }

    /// Read the open folder again and keep the selection by name.
    fn refresh(&mut self) -> Task {
        if self.shown == Shown::Trash {
            return self.refresh_trash();
        }
        if self.shown == Shown::Saved {
            self.read_changes();
            return Task::None;
        }
        if self.home.is_none() {
            return Task::None;
        }
        let Some(listed) = self.list(&self.folder) else {
            return self.ask_system(self.folder.clone());
        };
        let selected = self
            .selected
            .and_then(|i| self.entries.get(i))
            .map(|e| e.name.clone());
        match listed {
            Ok(entries) => {
                self.entries = entries;
                self.sort(selected);
                self.read_changes();
                self.read_shortcuts();
                Task::None
            }
            Err(FileError::NotFound) if self.desktop.is_some() && !self.at_top() => {
                // It comes back with the next thing that is put there.
                self.entries.clear();
                self.selected = None;
                let home = self.home.as_ref();
                let made = home.map_or(Ok(()), |home| home.make_folder(&self.folder));
                made.map_or_else(|error| self.failed(error), |()| Task::None)
            }
            // Somebody removed the open folder: show the nearest that is left.
            Err(FileError::NotFound | FileError::WrongKind) if !self.at_top() => {
                self.folder = parent(&self.folder).to_vec();
                self.selected = None;
                self.ask = None;
                self.refresh()
            }
            Err(error) => {
                self.entries.clear();
                self.selected = None;
                self.failed(error)
            }
        }
    }

    /// The pictures of the shortcuts on the desktop, of those that are new or have changed.
    fn read_shortcuts(&mut self) {
        let Some(home) = self.home.as_ref().filter(|_| self.desktop.is_some()) else {
            return;
        };
        let mut old = core::mem::take(&mut self.shortcuts);
        for entry in self.entries.iter().filter(|entry| is_shortcut(entry)) {
            let state = (entry.size, entry.modified_ns);
            let seen = old.remove(&entry.name).filter(|seen| seen.state == state);
            let seen = seen.unwrap_or_else(|| {
                let file = home.read_file(&join(&self.folder, &entry.name), shortcut::MOST);
                let picture = file.ok().and_then(|file| {
                    let picture = Shortcut::decode(&file)?.0.picture;
                    Image::from_rgba(EDGE as u32, EDGE as u32, picture.to_vec())
                });
                Seen { state, picture }
            });
            self.shortcuts.insert(entry.name.clone(), seen);
        }
    }

    /// Put a shortcut that the system made in the folder.
    fn make_shortcut(&mut self, name: &str, bytes: &[u8]) -> Task {
        let Some(home) = self.home.as_ref() else {
            return Task::None;
        };
        let name = [name, shortcut::ENDING].concat();
        let name = format::free_name(name.as_bytes(), &self.entries);
        let made = home.make_file(&join(&self.folder, &name), bytes);
        let is_made = made.is_ok();
        let task = self.after(made);
        if is_made {
            self.select(Some(&name));
        }
        task
    }

    /// Start the program that a shortcut is to.
    fn start_shortcut(&mut self, index: usize) -> Task {
        let (Some(home), Some(entry)) = (self.home.as_ref(), self.entries.get(index)) else {
            return Task::None;
        };
        self.opening = entry.name.clone();
        let file = home.read_file(&join(&self.folder, &entry.name), shortcut::MOST);
        let id = file
            .ok()
            .and_then(|file| Shortcut::decode(&file).map(|(shortcut, _)| shortcut.id.into()));
        match id {
            Some(id) => Task::StartProgram(id),
            None => {
                self.not_opened(PickError::Failed);
                Task::None
            }
        }
    }

    /// Which of the shown files are the user's own, and what there is to go back to. Without an answer
    /// none is marked.
    fn read_changes(&mut self) {
        self.changes = match &self.home {
            Some(home) if self.folder == ASSETS => home.system_changes().unwrap_or_default(),
            _ => Vec::new(),
        };
        self.saved = match &self.home {
            Some(home) if in_system(&self.folder) => home.system_saved().unwrap_or_default(),
            _ => SystemSaved::default(),
        };
    }

    fn refresh_trash(&mut self) -> Task {
        let Some(home) = &self.home else {
            return Task::None;
        };
        let selected = self.chosen_thrown().map(|t| t.id);
        let (thrown, task) = match home.list_trash() {
            Ok(thrown) => (thrown, Task::None),
            Err(error) => (Vec::new(), self.failed(error)),
        };
        self.thrown = thrown
            .into_iter()
            .map(|t| Thrown {
                id: t.id,
                entry: HomeEntry {
                    name: leaf(&t.from).to_vec(),
                    kind: t.kind,
                    size: t.size,
                    modified_ns: t.removed_ns,
                },
                from: t.from,
            })
            .collect();
        self.sort_trash(selected);
        task
    }

    fn sort_trash(&mut self, select: Option<u64>) {
        format::sort(&mut self.thrown, self.trash_order.0, self.trash_order.1);
        self.selected = select.and_then(|id| self.thrown.iter().position(|t| t.id == id));
    }

    fn sort(&mut self, select: Option<Vec<u8>>) {
        format::sort(&mut self.entries, self.column, self.descending);
        self.select(select.as_deref());
    }

    fn select(&mut self, name: Option<&[u8]>) {
        self.selected = name.and_then(|name| self.entries.iter().position(|e| e.name == name));
    }

    /// Open `folder` if it can be read; if not, stay.
    fn show(&mut self, mut folder: Vec<u8>) -> Task {
        // The home is one place, where the user can change things.
        if inside(&folder, HOME) {
            folder.drain(..folder.len().min(HOME.len() + 1));
        }
        if self.home.is_none() {
            return Task::None;
        }
        let Some(listed) = self.list(&folder) else {
            return self.ask_system(folder);
        };
        self.notice = None;
        match listed {
            Ok(entries) => {
                self.shown = FOLDER;
                self.ask = None;
                self.folder = folder;
                self.entries = entries;
                self.sort(None);
                self.read_changes();
                self.read_shortcuts();
                Task::ScrollTo("files", 0)
            }
            Err(error) => self.after(Err(error)),
        }
    }

    fn go(&mut self, folder: Vec<u8>) -> Task {
        let from = self.folder.clone();
        let task = self.show(folder);
        if self.folder != from && self.home.is_some() {
            if self.back.len() == HISTORY {
                self.back.remove(0);
            }
            self.back.push(from);
            self.forward.clear();
        }
        task
    }

    fn go_place(&mut self, index: usize) -> Task {
        let Some(place) = PLACES.get(index) else {
            return Task::None;
        };
        let Shown::Folder(folder) = place.shows else {
            self.shown = place.shows;
            self.selected = None;
            self.ask = None;
            self.notice = None;
            return match self.refresh() {
                Task::None => Task::ScrollTo("files", 0),
                task => task,
            };
        };
        // The usual folders exist from the first time somebody opens them.
        if let Some(home) = &self.home
            && !folder.is_empty()
            && !in_system(folder)
            && folder != APPS
            && home.writable()
        {
            match home.make_folder(folder) {
                Ok(()) | Err(FileError::Exists) => {}
                Err(error) => return self.failed(error),
            }
        }
        self.go(folder.to_vec())
    }

    fn start(&mut self, label: MsgId, work: Work) -> Task {
        self.job = Some(Job { work, label });
        self.step()
    }

    fn step(&mut self) -> Task {
        let (Some(home), Some(job)) = (&self.home, &mut self.job) else {
            return Task::None;
        };
        match job.work.step(home) {
            Ok(false) => Task::None,
            Ok(true) => {
                if job.work.skipped > 0 {
                    let text = Text::id(ids::LINKS_SKIPPED).with("n", job.work.skipped as i64);
                    self.notice = Some((text, false));
                }
                self.job = None;
                self.refresh()
            }
            Err(error) => {
                self.job = None;
                self.after(Err(error))
            }
        }
    }

    fn paste(&mut self) -> Task {
        self.notice = None;
        let (Some(clip), Some(home)) = (self.clip.clone(), &self.home) else {
            return Task::None;
        };
        let name = leaf(&clip.path);
        if clip.kind == EntryKind::Folder && inside(&self.folder, &clip.path) {
            return self.failed(FileError::IntoItself);
        }
        if clip.cut {
            if parent(&clip.path) == self.folder {
                self.clip = None;
                return Task::None;
            }
            let result = home.rename(&clip.path, &join(&self.folder, name));
            let task = self.after(result);
            if result.is_ok() {
                self.clip = None;
                self.select(Some(name));
            }
            return task;
        }
        let to = format::free_name(name, &self.entries);
        let to = join(&self.folder, &to);
        self.start(ids::COPYING, Work::copy(clip.path, to, clip.kind))
    }

    fn take(&mut self, cut: bool) {
        if let Some(entry) = self.chosen() {
            let clip = Clip {
                path: join(&self.folder, &entry.name),
                kind: entry.kind,
                cut,
            };
            let text = Text::id(if cut { ids::CUT_DONE } else { ids::COPY_DONE })
                .with("name", format::name(&entry.name));
            self.clip = Some(clip);
            self.notice = Some((text, false));
        }
    }

    /// Move the chosen entry to the trash. No question: it can come back.
    fn trash(&mut self) -> Task {
        self.notice = None;
        let (Some(entry), Some(home)) = (self.chosen(), &self.home) else {
            return Task::None;
        };
        let path = join(&self.folder, &entry.name);
        let done = Text::id(ids::TRASHED).with("name", format::name(&entry.name));
        let result = home.trash(&path);
        let task = self.after(result);
        match result {
            Ok(()) => {
                self.clip.take_if(|clip| inside(&clip.path, &path));
                self.notice = Some((done, false));
            }
            Err(FileError::NoSpace) => {
                self.notice = Some((Text::id(ids::TRASH_NO_SPACE), true));
            }
            Err(_) => {}
        }
        task
    }

    /// Put the chosen entry of the trash back where it was. The folders it was
    /// in are made again if they are gone, and a taken name gets a number. If
    /// that place cannot be made, it goes to the home itself.
    fn restore(&mut self) -> Task {
        self.notice = None;
        let (Some(thrown), Some(home)) = (self.chosen_thrown(), &self.home) else {
            return Task::None;
        };
        let mut folder = parent(&thrown.from);
        let cuts = (0..folder.len()).filter(|&i| folder[i] == b'/');
        for end in cuts.chain((!folder.is_empty()).then_some(folder.len())) {
            match home.make_folder(&folder[..end]) {
                Ok(()) | Err(FileError::Exists) => {}
                Err(FileError::Revoked) => return self.failed(FileError::Revoked),
                Err(_) => {
                    folder = &[];
                    break;
                }
            }
        }
        let there = home.list(folder).or_else(|error| {
            // A file has the folder's name now.
            folder = &[];
            if error == FileError::WrongKind {
                home.list(folder)
            } else {
                Err(error)
            }
        });
        let result = there.and_then(|there| {
            let name = format::free_name(leaf(&thrown.from), &there);
            home.restore(thrown.id, &join(folder, &name))?;
            let text = Text::id(match folder {
                [] => ids::RESTORED_HOME,
                _ => ids::RESTORED,
            });
            Ok(text
                .with("name", format::name(&name))
                .with("folder", format::name(folder)))
        });
        match result {
            Ok(text) => {
                self.notice = Some((text, false));
                self.refresh()
            }
            Err(error) => self.after(Err(error)),
        }
    }

    fn confirm(&mut self) -> Task {
        let (Some(ask), Some(home)) = (self.ask.take(), &self.home) else {
            return Task::None;
        };
        match ask {
            Ask::Name { what, text } => {
                let mut name = text.clone().into_bytes();
                if what == Naming::Old(name.clone()) {
                    return Task::Focus("files");
                }
                // The end says which app opens it.
                if what == Naming::NewDocument && !name.contains(&b'.') {
                    name.extend(b".txt");
                }
                // The desktop does not show it, so it did not ask for it either.
                if let Naming::Old(old) = &what
                    && self.desktop.is_some()
                    && without_ending(old).is_some()
                    && without_ending(&name).is_none()
                {
                    name.extend(shortcut::ENDING.as_bytes());
                }
                let to = join(&self.folder, &name);
                // A path would put it in another folder.
                let result = match &what {
                    _ if name.contains(&b'/') => Err(FileError::InvalidName),
                    Naming::Old(old) => home.rename(&join(&self.folder, old), &to),
                    Naming::NewFolder => home.make_folder(&to),
                    Naming::NewDocument => home.make_file(&to, &[]),
                };
                if let Err(error) = result
                    && error != FileError::Revoked
                {
                    // Let the user change the name instead of typing it again.
                    self.ask = Some(Ask::Name { what, text });
                    return self.failed(error);
                }
                match self.after(result) {
                    Task::None => {
                        self.select(Some(&name));
                        Task::Focus("files")
                    }
                    task => task,
                }
            }
            Ask::Remove { name, kind } => {
                let path = join(&self.folder, &name);
                // What was cut or copied may be what goes now.
                self.clip.take_if(|clip| inside(&clip.path, &path));
                match self.start(ids::REMOVING, Work::remove(path, kind)) {
                    Task::None => Task::Focus("files"),
                    task => task,
                }
            }
            Ask::Undo { state, .. } => {
                let done = match state {
                    (0, _) => Text::id(ids::UNDONE_ALL),
                    (_, at) => Text::id(ids::UNDONE).with("time", format::time(at)),
                };
                let result = home.undo_system(state.0);
                self.all_changed(result, done)
            }
            Ask::Purge { ids: purged, .. } => {
                match self.start(ids::REMOVING, Work::purge(purged.into_iter())) {
                    Task::None => Task::Focus("files"),
                    task => task,
                }
            }
        }
    }

    fn ask_undo(&mut self) -> Task {
        let Some(state) = self.chosen_state().filter(|_| self.may_undo()) else {
            return Task::None;
        };
        let later = state.0 != 0 && self.selected != Some(0);
        self.ask = Some(Ask::Undo { state, later });
        self.notice = None;
        Task::Unfocus
    }

    /// Say why the file [`Self::open`] asked for did not open.
    fn not_opened(&mut self, why: PickError) {
        let (id, error) = match why {
            PickError::NoApp => (ids::NO_APP, false),
            _ if self.opening.is_empty() => (ids::NO_CHOICE, true),
            _ => (ids::NOT_OPENED, true),
        };
        let text = Text::id(id).with("name", format::name(&self.opening));
        self.notice = Some((text, error));
    }

    /// Send the path of an entry to the system.
    fn open_with(&mut self, index: usize, task: fn(String) -> Task) -> Task {
        let Some(entry) = self.entries.get(index) else {
            return Task::None;
        };
        self.opening = entry.name.clone();
        match String::from_utf8(join(&self.folder, &entry.name)) {
            Ok(path) => task(path),
            Err(_) => {
                self.not_opened(PickError::Failed);
                Task::None
            }
        }
    }

    /// The selected entry is a file that an app could open, which a program for Windows is not: it starts.
    pub fn may_open_with(&self) -> bool {
        self.may_start() && !self.may_start_in_wine()
    }

    /// The selected entry is a file that could be a program. Only starting it tells whether it is one.
    pub fn may_start(&self) -> bool {
        let entry = self.selected.and_then(|index| self.entries.get(index));
        let is_file = |entry: &HomeEntry| entry.kind == EntryKind::File && !is_shortcut(entry);
        self.ready() && !self.private() && entry.is_some_and(is_file)
    }

    /// Its start is not locked in as that of others is, and a double click asks for it too.
    pub fn may_start_in_wine(&self) -> bool {
        let entry = self.selected.and_then(|index| self.entries.get(index));
        self.may_start() && entry.is_some_and(starts_in_wine)
    }

    fn open(&mut self, index: usize) -> Task {
        if self.shown == Shown::Trash {
            self.notice = Some((Text::id(ids::RESTORE_FIRST), false));
            return Task::None;
        }
        if self.shown == Shown::Saved {
            return self.ask_undo();
        }
        let Some(entry) = self.entries.get(index) else {
            return Task::None;
        };
        match entry.kind {
            EntryKind::Folder if self.desktop.is_some() => self.open_with(index, Task::ShowFolder),
            EntryKind::Folder => {
                let folder = join(&self.folder, &entry.name);
                self.go(folder)
            }
            // The system chooses the app, and gives it this file as data to read. A program
            // never starts here only because it was clicked (ADR-0045 section 7).
            EntryKind::File if self.private() => {
                let text = Text::id(ids::APPS_COPY_FIRST);
                self.notice = Some((text.with("name", format::name(&entry.name)), false));
                Task::None
            }
            EntryKind::File if is_shortcut(entry) => self.start_shortcut(index),
            // The system asks first.
            EntryKind::File if starts_in_wine(entry) => self.open_with(index, Task::StartFile),
            EntryKind::File => self.open_with(index, Task::OpenInApp),
            EntryKind::Link => {
                self.notice = Some((Text::id(ids::LINK_CLOSED), false));
                Task::None
            }
        }
    }
}

/// A shortcut as it was read.
pub struct Seen {
    /// The file's size and time then.
    state: (u64, u64),
    pub picture: Option<Image>,
}

/// It has the name of a shortcut.
pub fn is_shortcut(entry: &HomeEntry) -> bool {
    entry.kind == EntryKind::File && entry.name.ends_with(shortcut::ENDING.as_bytes())
}

/// The name without the end that says what it is, which the desktop leaves out.
pub fn without_ending(name: &[u8]) -> Option<&[u8]> {
    let name = name.strip_suffix(shortcut::ENDING.as_bytes())?;
    (!name.is_empty()).then_some(name)
}

fn starts_in_wine(entry: &HomeEntry) -> bool {
    core::str::from_utf8(&entry.name).is_ok_and(is_windows_program)
}

impl App for Files {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::FILES_TITLE)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Desktop(size) => self.desktop = Some(size),
            // The desktop stays where it is.
            Msg::Place(_) | Msg::Go(_) | Msg::Back | Msg::Forward | Msg::Up
                if self.desktop.is_some() => {}
            Msg::ShowInFiles => match String::from_utf8(self.folder.clone()) {
                Ok(folder) => return Task::ShowFolder(folder),
                Err(_) => self.not_opened(PickError::Failed),
            },
            Msg::NoticeOver if self.ask.is_none() => self.notice = None,
            Msg::NoticeOver => {}
            Msg::Unselect => {
                self.selected = None;
                self.notice = None;
                self.ask = None;
            }
            Msg::Opened(Ok(home)) => {
                self.access = Access::Open;
                // An app shows a folder of its own in one of the places.
                let (place, folder) = match home.place().split_once(':') {
                    Some((place, folder)) => (place, Some(folder.as_bytes().to_vec())),
                    None => (home.place(), None),
                };
                let place = PLACES.iter().position(|p| p.id == place);
                self.home = Some(home);
                if core::mem::replace(&mut self.started, true) {
                    return match self.refresh() {
                        Task::None => Task::Focus("files"),
                        task => task,
                    };
                }
                let mut task = self.go_place(place.unwrap_or(0));
                // Another window of Files asked for it, by its path.
                if place == Some(0)
                    && let Some(folder) = &folder
                {
                    task = self.go(folder.clone());
                }
                let is_there = |folder: &Vec<u8>| {
                    let is_it = |e: &HomeEntry| e.kind == EntryKind::Folder && e.name == *folder;
                    self.entries.iter().any(is_it)
                };
                if let Some(folder) = folder.filter(|folder| place != Some(0) && is_there(folder)) {
                    task = self.go(join(&self.folder, &folder));
                }
                self.back.clear();
                return match task {
                    Task::ScrollTo(..) => Task::Focus("files"),
                    task => task,
                };
            }
            Msg::Opened(Err(why)) => {
                self.access = match why {
                    PickError::NotAllowed => Access::Off,
                    _ => Access::Unavailable,
                }
            }
            Msg::SystemOpened(Ok(system)) => {
                self.system = Some(system);
                let wanted = core::mem::take(&mut self.wanted);
                return match self.go(wanted) {
                    Task::ScrollTo(..) => Task::Focus("files"),
                    task => task,
                };
            }
            Msg::SystemOpened(Err(_)) => {
                // Not a folder whose contents nobody can see.
                let task = if in_system(&self.folder) {
                    self.show(Vec::new())
                } else {
                    Task::None
                };
                self.notice = Some((Text::id(ids::SYSTEM_CLOSED), true));
                return task;
            }
            Msg::Start if self.may_start() => {
                let index = self.selected.unwrap_or_default();
                return self.open_with(index, Task::StartFile);
            }
            Msg::OpenWith if self.may_open_with() => {
                let index = self.selected.unwrap_or_default();
                return self.open_with(index, Task::OpenWith);
            }
            Msg::OpenedInApp(Ok(())) => self.notice = None,
            Msg::OpenedInApp(Err(why)) => self.not_opened(why),
            Msg::Retry => {
                self.access = Access::Waiting;
                return Task::OpenHome;
            }
            Msg::Place(index) => return self.go_place(index),
            Msg::Go(folder) => return self.go(folder),
            Msg::Back => {
                if self.shown != FOLDER {
                    self.shown = FOLDER;
                    self.selected = None;
                    self.ask = None;
                    self.notice = None;
                    return self.refresh();
                } else if let Some(folder) = self.back.pop() {
                    let from = self.folder.clone();
                    let task = self.show(folder);
                    if self.folder != from {
                        self.forward.push(from);
                    }
                    return task;
                }
            }
            Msg::Forward => {
                if let Some(folder) = self.forward.pop() {
                    let from = self.folder.clone();
                    let task = self.show(folder);
                    if self.folder != from {
                        self.back.push(from);
                    }
                    return task;
                }
            }
            Msg::Up => {
                if !self.at_top() && self.shown == FOLDER {
                    let child = leaf(&self.folder).to_vec();
                    let task = self.go(parent(&self.folder).to_vec());
                    self.select(Some(&child));
                    // The selection brings itself into view.
                    return match task {
                        Task::ScrollTo(..) if self.selected.is_some() => Task::None,
                        task => task,
                    };
                }
            }
            Msg::Refresh => {
                self.notice = None;
                return self.refresh();
            }
            Msg::Focused => {
                if self.job.is_none() {
                    return self.refresh();
                }
            }
            Msg::Select(index) => {
                self.selected = Some(index);
                self.notice = None;
                // A question about another entry is no longer meant.
                self.ask = None;
            }
            Msg::Entries => {
                let empty = match self.shown {
                    Shown::Trash => self.thrown.is_empty(),
                    Shown::Saved => false,
                    _ => self.entries.is_empty(),
                };
                if self.selected.is_none() && !empty {
                    self.selected = Some(0);
                }
                return Task::Focus("files");
            }
            Msg::Open(index) => return self.open(index),
            Msg::Sort(column) if self.shown == Shown::Trash => {
                let (old, descending) = self.trash_order;
                self.trash_order = (column, old == column && !descending);
                let selected = self.chosen_thrown().map(|t| t.id);
                self.sort_trash(selected);
            }
            Msg::Sort(column) => {
                self.descending = self.column == column && !self.descending;
                self.column = column;
                let selected = self.chosen().map(|e| e.name.clone());
                self.sort(selected);
            }
            Msg::NewShortcut if self.ready() => {
                // A refusal is about this.
                self.opening = Vec::new();
                return Task::ChooseProgram;
            }
            Msg::Shortcut(name, bytes) if self.desktop.is_some() => {
                return self.make_shortcut(&name, &bytes);
            }
            Msg::Shortcut(..) => {}
            Msg::Clip(clip) => self.clip = clip,
            Msg::NewFolder | Msg::NewDocument if self.ready() => {
                self.notice = None;
                let what = match message {
                    Msg::NewDocument => Naming::NewDocument,
                    _ => Naming::NewFolder,
                };
                self.ask = Some(Ask::Name {
                    what,
                    text: String::new(),
                });
                return Task::Unfocus;
            }
            Msg::Rename if self.ready() => {
                if let Some(entry) = self.chosen() {
                    // A name that is not text cannot be edited; the new one
                    // starts empty.
                    let name = match without_ending(&entry.name) {
                        Some(name) if self.desktop.is_some() => name,
                        _ => &entry.name,
                    };
                    let text = String::from_utf8(name.to_vec()).unwrap_or_default();
                    self.ask = Some(Ask::Name {
                        what: Naming::Old(entry.name.clone()),
                        text,
                    });
                    self.notice = None;
                    return Task::Unfocus;
                }
            }
            Msg::Type(ch) => {
                if let Some(Ask::Name { text, .. }) = &mut self.ask
                    && text.len() + ch.len_utf8() <= MAX_NAME
                {
                    text.push(ch);
                    self.notice = None;
                }
            }
            Msg::Erase => {
                if let Some(Ask::Name { text, .. }) = &mut self.ask {
                    text.pop();
                    self.notice = None;
                }
            }
            Msg::Remove if self.ready() => return self.trash(),
            Msg::Restore if self.trash_ready() => return self.restore(),
            Msg::Remove | Msg::RemoveForGood if self.trash_ready() => {
                if let Some(thrown) = self.chosen_thrown() {
                    self.ask = Some(Ask::Purge {
                        name: Some(thrown.entry.name.clone()),
                        ids: vec![thrown.id],
                    });
                    self.notice = None;
                    return Task::Unfocus;
                }
            }
            Msg::Empty if self.trash_ready() && !self.thrown.is_empty() => {
                self.ask = Some(Ask::Purge {
                    name: None,
                    ids: self.thrown.iter().map(|t| t.id).collect(),
                });
                self.notice = None;
                return Task::Unfocus;
            }
            Msg::RemoveForGood if self.ready() => {
                if let Some(entry) = self.chosen() {
                    self.ask = Some(Ask::Remove {
                        name: entry.name.clone(),
                        kind: entry.kind,
                    });
                    self.notice = None;
                    return Task::Unfocus;
                }
            }
            Msg::Cut if self.ready() => self.take(true),
            Msg::Copy if self.may_copy() => self.take(false),
            Msg::Paste if self.ready() => return self.paste(),
            Msg::Paste | Msg::Replace if self.may_replace() => return self.change_system(false),
            Msg::RestoreOriginal if self.may_restore_original() => return self.change_system(true),
            Msg::Saved if self.may_undo() => return self.show_saved(),
            Msg::Undo => return self.ask_undo(),
            Msg::UseAgain if self.may_undo() && self.saved.skipped => {
                if let Some(home) = &self.home {
                    let result = home.use_system();
                    return self.all_changed(result, Text::id(ids::USED_AGAIN));
                }
            }
            Msg::Unlock if self.may_unlock() => {
                self.notice = None;
                return self.look_at_lock(true);
            }
            Msg::Lock => return self.lock_again(),
            Msg::LookAtLock => return self.look_at_lock(false),
            Msg::Confirm => return self.confirm(),
            Msg::Cancel => {
                self.notice = None;
                if let (Some(job), Some(home)) = (self.job.take(), &self.home) {
                    job.work.stop(home);
                    self.notice = Some((Text::id(ids::STOPPED), false));
                    return self.refresh();
                }
                if self.ask.take().is_some() {
                    return Task::Focus("files");
                }
            }
            Msg::Step => return self.step(),
            Msg::NewFolder
            | Msg::NewDocument
            | Msg::NewShortcut
            | Msg::Rename
            | Msg::Remove
            | Msg::RemoveForGood
            | Msg::Cut
            | Msg::Copy
            | Msg::Paste
                if self.looking() =>
            {
                let text = match self.lock {
                    SystemLock::Unlocked(_) => ids::SYSTEM_ONLY_REPLACE,
                    _ => ids::SYSTEM_ONLY_LOOK,
                };
                self.notice = Some((Text::id(text), false));
            }
            // A command that cannot be used now.
            Msg::NewFolder
            | Msg::NewDocument
            | Msg::NewShortcut
            | Msg::OpenWith
            | Msg::Start
            | Msg::Rename
            | Msg::Remove
            | Msg::RemoveForGood
            | Msg::Restore
            | Msg::Empty
            | Msg::Cut
            | Msg::Copy
            | Msg::Paste
            | Msg::Unlock
            | Msg::Saved
            | Msg::UseAgain
            | Msg::Replace
            | Msg::RestoreOriginal => {}
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        match self.desktop {
            Some(size) => desk::view(self, size),
            None => crate::view::view(self),
        }
    }

    fn desktop(&self, size: Size) -> Option<Msg> {
        Some(Msg::Desktop(size))
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        let held = |modifier| event.modifiers.contains(modifier);
        let (control, alt) = (held(Modifiers::CONTROL), held(Modifiers::ALT));
        match event.key {
            Key::Named(Named::Escape) => return Some(Msg::Cancel),
            Key::Named(Named::ArrowLeft) if alt => return Some(Msg::Back),
            Key::Named(Named::ArrowRight) if alt => return Some(Msg::Forward),
            Key::Named(Named::ArrowUp) if alt => return Some(Msg::Up),
            Key::Named(Named::F(5)) => return Some(Msg::Refresh),
            _ => {}
        }
        if self.ask.is_some() {
            return match event.key {
                Key::Named(Named::Enter) => Some(Msg::Confirm),
                Key::Named(Named::Backspace) => Some(Msg::Erase),
                _ => event.text.filter(|ch| !ch.is_control()).map(Msg::Type),
            };
        }
        match event.key {
            Key::Named(Named::Backspace) => Some(Msg::Up),
            Key::Named(Named::ArrowUp | Named::ArrowDown) => Some(Msg::Entries),
            Key::Named(Named::Delete) if held(Modifiers::SHIFT) => Some(Msg::RemoveForGood),
            Key::Named(Named::Delete) => Some(Msg::Remove),
            Key::Named(Named::F(2)) => Some(Msg::Rename),
            Key::Character('n') if control && held(Modifiers::SHIFT) => Some(Msg::NewFolder),
            Key::Character('x') if control => Some(Msg::Cut),
            Key::Character('c') if control => Some(Msg::Copy),
            Key::Character('v') if control => Some(Msg::Paste),
            _ => None,
        }
    }

    fn activity(&self, activity: Activity) -> Option<Msg> {
        // Another program may have changed the folder meanwhile.
        activity.focused.then_some(Msg::Focused)
    }

    /// The window is up, and its one other wish is answered: ask for the home.
    fn data_ready(&self, _available: bool) -> Option<Msg> {
        (self.access == Access::Waiting).then_some(Msg::Retry)
    }

    fn home_opened(&self, result: Result<Home, PickError>) -> Option<Msg> {
        Some(Msg::Opened(result))
    }

    fn clip(&self) -> Option<(String, bool)> {
        let clip = self.clip.as_ref()?;
        let mut path = String::from_utf8(clip.path.clone()).ok()?;
        match clip.kind {
            EntryKind::File => {}
            EntryKind::Folder => path.push('/'),
            // Only here.
            EntryKind::Link => return None,
        }
        valid_path(&path).then_some((path, clip.cut))
    }

    fn clip_changed(&self, clip: Option<(String, bool)>) -> Option<Msg> {
        Some(Msg::Clip(clip.map(|(path, cut)| {
            let (path, kind) = match path.strip_suffix('/') {
                Some(folder) => (folder.into(), EntryKind::Folder),
                None => (path, EntryKind::File),
            };
            Clip {
                path: path.into_bytes(),
                kind,
                cut,
            }
        })))
    }

    fn shortcut(&self, name: String, bytes: Vec<u8>) -> Option<Msg> {
        Some(Msg::Shortcut(name, bytes))
    }

    fn system_opened(&self, result: Result<Home, PickError>) -> Option<Msg> {
        Some(Msg::SystemOpened(result))
    }

    fn opened_in_app(&self, result: Result<(), PickError>) -> Option<Msg> {
        Some(Msg::OpenedInApp(result))
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        let mut timers = Vec::new();
        if self.job.is_some() {
            timers.push(every("step", STEP, Msg::Step));
        }
        if self.lock != SystemLock::Locked {
            timers.push(every("lock", LOOK, Msg::LookAtLock));
        }
        if self.desktop.is_some() && self.home.is_some() {
            if self.job.is_none() && self.ask.is_none() {
                timers.push(every("watch", WATCH, Msg::Focused));
            }
            if self.notice.is_some() && self.ask.is_none() {
                timers.push(after("notice", NOTICE, Msg::NoticeOver));
            }
        }
        timers
    }

    fn header(&self) -> Option<Header<'_, Msg>> {
        Some(crate::view::header(self))
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(860, 500).min(720, 320).uses_escape()
    }
}
