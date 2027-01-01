// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files the user picks for the app (ADR-0037 section 7). The app asks with
//! [`Task::OpenFile`](super::Task::OpenFile) or
//! [`Task::SaveFile`](super::Task::SaveFile), the system shows its own
//! dialog, and [`App::file_picked`](super::App::file_picked) brings the one
//! file the user chose, or why there is none. The app never sees a path.

use super::Text;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

/// Which files the dialog offers: a label the user reads, and extensions
/// without the dot, lower case (at most eight).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub label: Text,
    pub extensions: &'static [&'static str],
}

/// Ask the user for an existing file ([`Task::OpenFile`](super::Task::OpenFile)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenFile {
    pub(crate) write: bool,
    pub(crate) filter: Option<FileFilter>,
}

impl OpenFile {
    /// One file, read only (the manifest grant `files`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Also allow [`PickedFile::replace`] (the manifest grant `files-rw`).
    pub fn writable(mut self) -> Self {
        self.write = true;
        self
    }

    pub fn filter(mut self, label: Text, extensions: &'static [&'static str]) -> Self {
        self.filter = Some(FileFilter { label, extensions });
        self
    }
}

/// Ask the user where to save ([`Task::SaveFile`](super::Task::SaveFile);
/// the manifest grant `files`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveFile {
    pub(crate) name: String,
    pub(crate) filter: Option<FileFilter>,
}

impl SaveFile {
    pub fn new() -> Self {
        Self::default()
    }

    /// The file name the dialog starts with. The user can change it. A name
    /// no file can have (empty, with a `/`, over 255 bytes) is left out.
    pub fn suggested_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn filter(mut self, label: Text, extensions: &'static [&'static str]) -> Self {
        self.filter = Some(FileFilter { label, extensions });
        self
    }
}

/// Why a pick brought no file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PickError {
    /// The user closed the dialog. Not an error to show.
    Cancelled,
    /// The app's manifest does not ask for `files` (or `files-rw`), the user
    /// turned it off, or no click or key came within the last second.
    NotAllowed,
    /// Too many dialogs are open.
    Busy,
    /// There is no file dialog now (no file service, or it went away).
    Unavailable,
    /// No installed app opens this type of file ([`Task::OpenInApp`](super::Task::OpenInApp)).
    NoApp,
    /// The answer made no sense. Nothing was kept.
    Failed,
}

/// Why a file operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileError {
    /// The file or folder is gone.
    NotFound,
    /// The user took the app's access back.
    Revoked,
    /// Opened read only, or a place the app may not touch.
    Denied,
    /// The disk is locked.
    Locked,
    /// The user has not unlocked the system for changes ([`Home::system`]).
    SystemLocked,
    /// Over the limit given to [`PickedFile::read`], or too much to save.
    TooLarge,
    /// The disk is full.
    NoSpace,
    /// The file service is busy with other saves; try again.
    Busy,
    /// That name is taken ([`Home`]).
    Exists,
    /// The folder has something in it ([`Home::remove`]).
    NotEmpty,
    /// A name no file can have ([`Home`]).
    InvalidName,
    /// A folder cannot be moved into itself ([`Home::rename`]).
    IntoItself,
    /// A file where a folder is needed, or the other way round ([`Home`]).
    WrongKind,
    /// Any other failure.
    Failed,
}

/// What a backend (or a test's fake) does for a [`PickedFile`].
pub trait FileAccess: Send + Sync {
    /// The whole file, or [`FileError::TooLarge`] over `max` bytes.
    fn read(&self, max: usize) -> Result<Vec<u8>, FileError>;
    /// Replace the whole contents: afterwards the file has the old or the
    /// new bytes, never a mix.
    fn replace(&self, bytes: &[u8]) -> Result<(), FileError>;
    /// See [`PickedFile::share`]. A backend without capabilities has none.
    fn share(&self) -> Option<u32> {
        None
    }
}

/// The one file the user picked. Access ends when the last clone is
/// dropped, or when the app exits.
#[derive(Clone)]
pub struct PickedFile {
    name: String,
    access: Arc<dyn FileAccess>,
}

impl PickedFile {
    /// For backends, and for tests that act out the user's choice.
    pub fn new(name: impl Into<String>, access: impl FileAccess + 'static) -> Self {
        Self {
            name: name.into(),
            access: Arc::new(access),
        }
    }

    /// The file's name, to show. Data chosen by whoever named the file.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The whole file, at most `max` bytes. The window waits meanwhile, so
    /// keep `max` close to what the app can use.
    pub fn read(&self, max: usize) -> Result<Vec<u8>, FileError> {
        self.access.read(max)
    }

    /// Replace the whole file in one step. The window waits meanwhile.
    pub fn replace(&self, bytes: &[u8]) -> Result<(), FileError> {
        self.access.replace(bytes)
    }

    /// Another reference to this one file, for a system service that takes
    /// the file instead of its bytes (theme import). On Toren the raw number
    /// of a transferable `libtoren` handle, which the caller now owns and
    /// must send or close. `None` where files are no capabilities.
    pub fn share(&self) -> Option<u32> {
        self.access.share()
    }
}

impl fmt::Debug for PickedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PickedFile")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What a name in [`Home`] stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    /// A symbolic link. It can be moved and removed, not opened or copied.
    Link,
}

/// One name in a folder ([`Home::list`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeEntry {
    /// Data chosen by whoever named the file: any bytes but `/` and NUL,
    /// perhaps not UTF-8, perhaps with invisible characters.
    pub name: Vec<u8>,
    pub kind: EntryKind,
    /// Bytes; 0 for a folder.
    pub size: u64,
    /// Last change, nanoseconds since 1970 (UTC).
    pub modified_ns: u64,
}

/// One thing in the user's trash can ([`Home::list_trash`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashEntry {
    /// Its number, used once.
    pub id: u64,
    /// The path it had below the home, data as [`HomeEntry::name`]. Empty if
    /// that is lost.
    pub from: Vec<u8>,
    pub kind: EntryKind,
    /// Bytes; 0 for a folder.
    pub size: u64,
    /// When it was removed, nanoseconds since 1970 (UTC).
    pub removed_ns: u64,
}

/// Whether the user lets the file manager change system files, and for how many seconds more
/// (ADR-0064, [`Home::system`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SystemLock {
    #[default]
    Locked,
    /// Asked for: the user answers behind Ctrl+Alt+Del, where no program can listen.
    Waits(u32),
    Unlocked(u32),
}

/// What the user can go back to in the changes of system files ([`Home::system_saved`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemSaved {
    /// The changes are not used now: the desktop did not start with them.
    pub skipped: bool,
    /// Number and time (nanoseconds since 1970, UTC) of each saved state, the oldest first.
    pub states: Vec<(u64, u64)>,
}

/// What a backend (or a test's fake) does for a [`Home`].
pub trait HomeAccess: Send + Sync {
    fn writable(&self) -> bool;
    fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError>;
    fn make_folder(&self, path: &[u8]) -> Result<(), FileError>;
    /// See [`Home::make_file`]. A backend without it makes none.
    fn make_file(&self, _path: &[u8], _bytes: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    /// See [`Home::read_file`].
    fn read_file(&self, _path: &[u8], _max: usize) -> Result<Vec<u8>, FileError> {
        Err(FileError::Denied)
    }
    fn remove(&self, path: &[u8]) -> Result<(), FileError>;
    fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError>;
    fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError>;
    fn trash(&self, path: &[u8]) -> Result<(), FileError>;
    fn list_trash(&self) -> Result<Vec<TrashEntry>, FileError>;
    fn restore(&self, id: u64, to: &[u8]) -> Result<(), FileError>;
    fn purge(&self, id: u64) -> Result<bool, FileError>;
    /// This and the calls below: a backend without system files has none.
    fn system(&self, _ask: bool) -> Result<SystemLock, FileError> {
        Err(FileError::Denied)
    }
    fn lock_system(&self) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn system_changes(&self) -> Result<Vec<(Vec<u8>, bool)>, FileError> {
        Err(FileError::Denied)
    }
    fn change_system(&self, _name: &[u8], _from: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn restore_system(&self, _name: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn system_saved(&self) -> Result<SystemSaved, FileError> {
        Err(FileError::Denied)
    }
    fn undo_system(&self, _id: u64) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn use_system(&self) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
}

/// The user's whole home folder, for the file manager alone
/// ([`Task::OpenHome`](super::Task::OpenHome), ADR-0045), or everything from
/// the root, never [writable](Home::writable)
/// ([`Task::OpenSystem`](super::Task::OpenSystem)). The settings and
/// other apps' private data are not in it. Paths are relative: names
/// separated by `/`, the home itself empty. Each call is short, but the
/// window waits meanwhile. Every call fails with [`FileError::Revoked`] from
/// the moment the user turns the access off.
#[derive(Clone)]
pub struct Home {
    access: Arc<dyn HomeAccess>,
    place: String,
}

impl Home {
    /// For backends, and for tests.
    pub fn new(access: impl HomeAccess + 'static) -> Self {
        Self {
            access: Arc::new(access),
            place: String::new(),
        }
    }

    /// For backends: see [`Home::place`].
    pub fn at(mut self, place: impl Into<String>) -> Self {
        self.place = place.into();
        self
    }

    /// The place in the home that the user opened the app for in the Apps
    /// menu: `documents`, `pictures`, `downloads`, `music`, `videos`, or
    /// anything else for the home itself. After a colon the name of a folder
    /// in it, which may be missing (`downloads:Firefox`).
    pub fn place(&self) -> &str {
        &self.place
    }

    /// False if the user turned changing off: only [`Home::list`] works.
    pub fn writable(&self) -> bool {
        self.access.writable()
    }

    /// Everything in a folder, in no order worth showing.
    pub fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError> {
        self.access.list(folder)
    }

    pub fn make_folder(&self, path: &[u8]) -> Result<(), FileError> {
        self.access.make_folder(path)
    }

    /// A new file with these bytes. [`FileError::Exists`] if there is something with that name.
    pub fn make_file(&self, path: &[u8], bytes: &[u8]) -> Result<(), FileError> {
        self.access.make_file(path, bytes)
    }

    /// What a small file holds: at most `max` bytes, or [`FileError::TooLarge`].
    pub fn read_file(&self, path: &[u8], max: usize) -> Result<Vec<u8>, FileError> {
        self.access.read_file(path, max)
    }

    /// Remove a file, a link or an empty folder, for good.
    pub fn remove(&self, path: &[u8]) -> Result<(), FileError> {
        self.access.remove(path)
    }

    /// Move or rename in one step. Never replaces anything.
    pub fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError> {
        self.access.rename(from, to)
    }

    /// Copy the next part of a file. Start at `offset` 0, which makes `to`
    /// and never replaces anything; go on with the offset returned until it
    /// reaches the size, returned second. Remove `to` if you give up.
    pub fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError> {
        self.access.copy(from, to, offset)
    }

    /// Move a file, a link or a folder with everything in it to the user's
    /// trash can, in one step.
    pub fn trash(&self, path: &[u8]) -> Result<(), FileError> {
        self.access.trash(path)
    }

    /// Everything in the trash can, in no order worth showing. Like all that
    /// concerns the trash, only for a home that is [writable](Home::writable).
    pub fn list_trash(&self) -> Result<Vec<TrashEntry>, FileError> {
        self.access.list_trash()
    }

    /// Take an entry out of the trash can, to the path `to`, in one step.
    /// Never replaces anything, and makes no folders.
    pub fn restore(&self, id: u64, to: &[u8]) -> Result<(), FileError> {
        self.access.restore(id, to)
    }

    /// Remove some of an entry for good. True when all of it is gone; until
    /// then call again, so that the window can live meanwhile.
    pub fn purge(&self, id: u64) -> Result<bool, FileError> {
        self.access.purge(id)
    }

    /// Whether the user has unlocked the system for changes, and with `ask` a question to do so.
    /// It is locked again when the app ends. This and the calls below are for the home, not for
    /// the system that [`Task::OpenSystem`](super::Task::OpenSystem) gives to look at.
    pub fn system(&self, ask: bool) -> Result<SystemLock, FileError> {
        self.access.system(ask)
    }

    /// Lock the system again, or take the question back.
    pub fn lock_system(&self) -> Result<(), FileError> {
        self.access.lock_system()
    }

    /// The names in `/system/assets` that show a file of the user's instead of the original, and
    /// whether that file is used: an update may have brought a new original.
    pub fn system_changes(&self) -> Result<Vec<(Vec<u8>, bool)>, FileError> {
        self.access.system_changes()
    }

    /// Use a copy of the home's file `from` instead of `name` in `/system/assets`. The original
    /// stays. [`FileError::SystemLocked`] if the user has not unlocked the system.
    pub fn change_system(&self, name: &[u8], from: &[u8]) -> Result<(), FileError> {
        self.access.change_system(name, from)
    }

    /// The original of `name` again.
    pub fn restore_system(&self, name: &[u8]) -> Result<(), FileError> {
        self.access.restore_system(name)
    }

    /// The states of the changes to go back to, and whether the changes are used.
    pub fn system_saved(&self) -> Result<SystemSaved, FileError> {
        self.access.system_saved()
    }

    /// Go back to the saved state `id`; the later ones are gone then. 0 is the original of every
    /// file, and keeps them.
    pub fn undo_system(&self, id: u64) -> Result<(), FileError> {
        self.access.undo_system(id)
    }

    /// Use the changes again after the desktop did not start with them.
    pub fn use_system(&self) -> Result<(), FileError> {
        self.access.use_system()
    }
}

impl fmt::Debug for Home {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Home").finish_non_exhaustive()
    }
}

/// A pick the app asked for, its texts in the user's language: what the
/// backend sends on ([`Ui::take_pick`](super::Ui::take_pick)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedPick {
    /// The save dialog instead of the open dialog.
    pub save: bool,
    /// The home folder without a dialog ([`Task::OpenHome`](super::Task::OpenHome));
    /// nothing else is set then.
    pub home: bool,
    /// The whole system to look at ([`Task::OpenSystem`](super::Task::OpenSystem));
    /// nothing else is set then.
    pub system: bool,
    /// Open the file at the path `name` in the app for its type
    /// ([`Task::OpenInApp`](super::Task::OpenInApp)); nothing else is set then.
    pub in_app: bool,
    /// As `in_app`, but start the file as a program ([`Task::StartFile`](super::Task::StartFile)).
    pub start: bool,
    /// As `in_app`, but the user chooses the app ([`Task::OpenWith`](super::Task::OpenWith)).
    pub choose: bool,
    /// Another window of the file manager, at the folder `name`
    /// ([`Task::ShowFolder`](super::Task::ShowFolder)); nothing else is set then.
    pub show: bool,
    /// Start the program with the id `name` ([`Task::StartProgram`](super::Task::StartProgram)); nothing else is set then.
    pub program: bool,
    /// The user chooses a program for a shortcut ([`Task::ChooseProgram`](super::Task::ChooseProgram)); nothing else is set
    /// then.
    pub choose_program: bool,
    /// The list of what every app may do ([`Task::ShowRights`](super::Task::ShowRights)); nothing else is set then.
    pub rights: bool,
    /// Read-write instead of read only. Always set for a save.
    pub write: bool,
    /// The suggested name of a save, as the app gave it.
    pub name: String,
    /// The filter's label, empty without a filter.
    pub label: String,
    pub extensions: &'static [&'static str],
}

impl WantedPick {
    /// The answer is only whether it was done ([`App::opened_in_app`](super::App::opened_in_app)).
    pub fn is_order(&self) -> bool {
        self.in_app
            || self.start
            || self.choose
            || self.show
            || self.program
            || self.choose_program
            || self.rights
    }

    /// One that asks for nothing yet.
    pub(super) const NONE: Self = Self {
        save: false,
        home: false,
        system: false,
        in_app: false,
        start: false,
        choose: false,
        show: false,
        program: false,
        choose_program: false,
        rights: false,
        write: false,
        name: String::new(),
        label: String::new(),
        extensions: &[],
    };
}

/// A name that somebody else chose, as an app shows it: characters that draw nothing or reorder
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
