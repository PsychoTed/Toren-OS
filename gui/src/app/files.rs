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

/// Why reading or replacing a picked file failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileError {
    /// The file was deleted.
    NotFound,
    /// The user took the app's access back.
    Revoked,
    /// The file was opened read only.
    Denied,
    /// The disk is locked.
    Locked,
    /// Over the limit given to [`PickedFile::read`], or too much to save.
    TooLarge,
    /// The disk is full.
    NoSpace,
    /// The file service is busy with other saves; try again.
    Busy,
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

/// A pick the app asked for, its texts in the user's language: what the
/// backend sends on ([`Ui::take_pick`](super::Ui::take_pick)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedPick {
    /// The save dialog instead of the open dialog.
    pub save: bool,
    /// Read-write instead of read only. Always set for a save.
    pub write: bool,
    /// The suggested name of a save, as the app gave it.
    pub name: String,
    /// The filter's label, empty without a filter.
    pub label: String,
    pub extensions: &'static [&'static str],
}
