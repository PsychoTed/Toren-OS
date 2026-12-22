// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app: which folder is open, what is selected, and what happens on each
//! message. `view.rs` draws it.

use crate::format::{self, Column};
use crate::icons::Icon;
use crate::ids;
use crate::work::{Work, inside, join};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{
    Activity, App, Element, EntryKind, FileError, Home, HomeEntry, Key, KeyEvent, Modifiers, MsgId,
    Named, PickError, Task, Text, Timer, WindowSpec, every,
};

/// A place in the sidebar.
pub struct Place {
    /// Its name in the Apps menu ([`Home::place`]).
    pub id: &'static str,
    pub label: MsgId,
    pub icon: Icon,
    /// The folder below the home. `None`: there is nothing there yet.
    pub folder: Option<&'static [u8]>,
}

const fn place(id: &'static str, label: MsgId, icon: Icon, folder: Option<&'static [u8]>) -> Place {
    Place {
        id,
        label,
        icon,
        folder,
    }
}

/// The sidebar. The folders' names on the disk are the same in every language
/// (ADR-0038). Network waits for the network stack.
pub const PLACES: [Place; 7] = [
    place("home", ids::PLACE_HOME, Icon::Home, Some(b"")),
    place(
        "documents",
        ids::PLACE_DOCUMENTS,
        Icon::Documents,
        Some(b"Documents"),
    ),
    place(
        "pictures",
        ids::PLACE_PICTURES,
        Icon::Pictures,
        Some(b"Pictures"),
    ),
    place(
        "downloads",
        ids::PLACE_DOWNLOADS,
        Icon::Downloads,
        Some(b"Downloads"),
    ),
    place("music", ids::PLACE_MUSIC, Icon::Music, Some(b"Music")),
    place("videos", ids::PLACE_VIDEOS, Icon::Videos, Some(b"Videos")),
    place("network", ids::PLACE_NETWORK, Icon::Network, None),
];

/// The longest name TFS stores, in bytes.
const MAX_NAME: usize = 255;
/// Folders remembered for Back.
const HISTORY: usize = 64;
/// How often the next step of a long copy or removal runs.
const STEP: Duration = Duration::from_millis(1);

#[derive(Clone, Debug)]
pub enum Msg {
    Opened(Result<Home, PickError>),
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
    Open(usize),
    Sort(Column),
    NewFolder,
    Rename,
    Type(char),
    Erase,
    Remove,
    Cut,
    Copy,
    Paste,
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

/// What the strip below the list asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Name {
        /// The entry to rename; `None` for a new folder.
        old: Option<Vec<u8>>,
        text: String,
    },
    Remove {
        name: Vec<u8>,
        kind: EntryKind,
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
    /// The open folder below the home, empty for the home itself.
    pub folder: Vec<u8>,
    /// Network is shown instead of the folder.
    pub network: bool,
    pub entries: Vec<HomeEntry>,
    pub selected: Option<usize>,
    pub column: Column,
    pub descending: bool,
    pub ask: Option<Ask>,
    pub clip: Option<Clip>,
    pub job: Option<Job>,
    /// The answer to the last thing the user did, and whether it is an error.
    pub notice: Option<(Text, bool)>,
    pub back: Vec<Vec<u8>>,
    pub forward: Vec<Vec<u8>>,
    /// The place the user chose in the Apps menu was shown.
    started: bool,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            home: None,
            access: Access::Waiting,
            folder: Vec::new(),
            network: false,
            entries: Vec::new(),
            selected: None,
            column: Column::Name,
            descending: false,
            ask: None,
            clip: None,
            job: None,
            notice: None,
            back: Vec::new(),
            forward: Vec::new(),
            started: false,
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
        _ => ids::ERROR_FAILED,
    })
}

/// The folder a path is in.
fn parent(path: &[u8]) -> &[u8] {
    path.iter()
        .rposition(|&b| b == b'/')
        .map_or(&[], |cut| &path[..cut])
}

/// The last name of a path.
pub fn leaf(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or_default()
}

impl Files {
    pub fn writable(&self) -> bool {
        self.home.as_ref().is_some_and(Home::writable) && !self.network
    }

    /// Commands that change something can be used now.
    pub fn ready(&self) -> bool {
        self.writable() && self.job.is_none() && self.ask.is_none()
    }

    pub fn chosen(&self) -> Option<&HomeEntry> {
        self.entries.get(self.selected?).filter(|_| !self.network)
    }

    /// The place in the sidebar that is open.
    pub fn place(&self) -> Option<usize> {
        PLACES.iter().position(|place| match place.folder {
            Some(folder) => !self.network && folder == self.folder,
            None => self.network,
        })
    }

    /// Say what went wrong. When the user took the access away, ask again: it
    /// may be allowed to look without changing.
    fn failed(&mut self, error: FileError) -> Task {
        if error == FileError::Revoked {
            self.home = None;
            self.access = Access::Waiting;
            self.entries.clear();
            self.selected = None;
            self.ask = None;
            self.job = None;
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
        let Some(home) = &self.home else {
            return Task::None;
        };
        let selected = self
            .selected
            .and_then(|i| self.entries.get(i))
            .map(|e| e.name.clone());
        match home.list(&self.folder) {
            Ok(entries) => {
                self.entries = entries;
                self.sort(selected);
                Task::None
            }
            // Somebody removed the open folder: show the nearest that is left.
            Err(FileError::NotFound | FileError::WrongKind) if !self.folder.is_empty() => {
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

    fn sort(&mut self, select: Option<Vec<u8>>) {
        format::sort(&mut self.entries, self.column, self.descending);
        self.select(select.as_deref());
    }

    fn select(&mut self, name: Option<&[u8]>) {
        self.selected = name.and_then(|name| self.entries.iter().position(|e| e.name == name));
    }

    /// Open `folder` if it can be read; if not, stay.
    fn show(&mut self, folder: Vec<u8>) -> Task {
        let Some(home) = &self.home else {
            return Task::None;
        };
        self.notice = None;
        match home.list(&folder) {
            Ok(entries) => {
                self.network = false;
                self.ask = None;
                self.folder = folder;
                self.entries = entries;
                self.sort(None);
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
        let Some(folder) = place.folder else {
            self.network = true;
            self.ask = None;
            self.notice = None;
            return Task::None;
        };
        // The usual folders exist from the first time somebody opens them.
        if let Some(home) = &self.home
            && !folder.is_empty()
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

    fn confirm(&mut self) -> Task {
        let (Some(ask), Some(home)) = (self.ask.take(), &self.home) else {
            return Task::None;
        };
        match ask {
            Ask::Name { old, text } => {
                let name = text.as_bytes();
                if old.as_deref() == Some(name) {
                    return Task::Focus("files");
                }
                let to = join(&self.folder, name);
                // A path would put it in another folder.
                let result = match &old {
                    _ if name.contains(&b'/') => Err(FileError::InvalidName),
                    Some(old) => home.rename(&join(&self.folder, old), &to),
                    None => home.make_folder(&to),
                };
                if let Err(error) = result
                    && error != FileError::Revoked
                {
                    // Let the user change the name instead of typing it again.
                    self.ask = Some(Ask::Name { old, text });
                    return self.failed(error);
                }
                match self.after(result) {
                    Task::None => {
                        self.select(Some(name));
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
        }
    }

    fn open(&mut self, index: usize) -> Task {
        let Some(entry) = self.entries.get(index) else {
            return Task::None;
        };
        match entry.kind {
            EntryKind::Folder => {
                let folder = join(&self.folder, &entry.name);
                self.go(folder)
            }
            // No app can take a file yet (GUI-172). A program must never start here only
            // because it was clicked (ADR-0045 section 7).
            EntryKind::File => {
                let text = Text::id(ids::NO_APP).with("name", format::name(&entry.name));
                self.notice = Some((text, false));
                Task::None
            }
            EntryKind::Link => {
                self.notice = Some((Text::id(ids::LINK_CLOSED), false));
                Task::None
            }
        }
    }
}

impl App for Files {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::FILES_TITLE)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Opened(Ok(home)) => {
                self.access = Access::Open;
                let place = PLACES.iter().position(|p| p.id == home.place());
                self.home = Some(home);
                if core::mem::replace(&mut self.started, true) {
                    return match self.refresh() {
                        Task::None => Task::Focus("files"),
                        task => task,
                    };
                }
                let task = self.go_place(place.unwrap_or(0));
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
            Msg::Retry => {
                self.access = Access::Waiting;
                return Task::OpenHome;
            }
            Msg::Place(index) => return self.go_place(index),
            Msg::Go(folder) => return self.go(folder),
            Msg::Back => {
                if self.network {
                    self.network = false;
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
                if !self.folder.is_empty() && !self.network {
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
                if self.selected.is_none() && !self.entries.is_empty() {
                    self.selected = Some(0);
                }
                return Task::Focus("files");
            }
            Msg::Open(index) => return self.open(index),
            Msg::Sort(column) => {
                self.descending = self.column == column && !self.descending;
                self.column = column;
                let selected = self.chosen().map(|e| e.name.clone());
                self.sort(selected);
            }
            Msg::NewFolder if self.ready() => {
                self.notice = None;
                self.ask = Some(Ask::Name {
                    old: None,
                    text: String::new(),
                });
                return Task::Unfocus;
            }
            Msg::Rename if self.ready() => {
                if let Some(entry) = self.chosen() {
                    // A name that is not text cannot be edited; the new one
                    // starts empty.
                    let text = String::from_utf8(entry.name.clone()).unwrap_or_default();
                    self.ask = Some(Ask::Name {
                        old: Some(entry.name.clone()),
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
            Msg::Remove if self.ready() => {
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
            Msg::Copy if self.job.is_none() => self.take(false),
            Msg::Paste if self.ready() => return self.paste(),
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
            // A command that cannot be used now.
            Msg::NewFolder | Msg::Rename | Msg::Remove | Msg::Cut | Msg::Copy | Msg::Paste => {}
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        crate::view::view(self)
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

    fn timers(&self) -> Vec<Timer<Msg>> {
        match self.job {
            Some(_) => vec![every("step", STEP, Msg::Step)],
            None => Vec::new(),
        }
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(860, 540).min(640, 360).uses_escape()
    }
}
