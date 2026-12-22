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

/// What a backend (or a test's fake) does for a [`Home`].
pub trait HomeAccess: Send + Sync {
    fn writable(&self) -> bool;
    fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError>;
    fn make_folder(&self, path: &[u8]) -> Result<(), FileError>;
    fn remove(&self, path: &[u8]) -> Result<(), FileError>;
    fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError>;
    fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError>;
}

/// The user's whole home folder, for the file manager alone
/// ([`Task::OpenHome`](super::Task::OpenHome), ADR-0045). The settings and
/// other apps' private data are not in it. Paths are relative: names
/// separated by `/`, the home itself empty. Each call is short, but the
/// window waits meanwhile. Every call fails with [`FileError::Revoked`] from
/// the moment the user turns the access off.
#[derive(Clone)]
pub struct Home(Arc<dyn HomeAccess>);

impl Home {
    /// For backends, and for tests.
    pub fn new(access: impl HomeAccess + 'static) -> Self {
        Self(Arc::new(access))
    }

    /// False if the user turned changing off: only [`Home::list`] works.
    pub fn writable(&self) -> bool {
        self.0.writable()
    }

    /// Everything in a folder, in no order worth showing.
    pub fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError> {
        self.0.list(folder)
    }

    pub fn make_folder(&self, path: &[u8]) -> Result<(), FileError> {
        self.0.make_folder(path)
    }

    /// Remove a file, a link or an empty folder, for good.
    pub fn remove(&self, path: &[u8]) -> Result<(), FileError> {
        self.0.remove(path)
    }

    /// Move or rename in one step. Never replaces anything.
    pub fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError> {
        self.0.rename(from, to)
    }

    /// Copy the next part of a file. Start at `offset` 0, which makes `to`
    /// and never replaces anything; go on with the offset returned until it
    /// reaches the size, returned second. Remove `to` if you give up.
    pub fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError> {
        self.0.copy(from, to, offset)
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
    /// Read-write instead of read only. Always set for a save.
    pub write: bool,
    /// The suggested name of a save, as the app gave it.
    pub name: String,
    /// The filter's label, empty without a filter.
    pub label: String,
    pub extensions: &'static [&'static str],
}
