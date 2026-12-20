// SPDX-License-Identifier: MIT OR Apache-2.0
//! File picks (ADR-0037 section 2, protocol version 12).
//!
//! An app asks for a pick on its own window session; the compositor checks
//! the app's manifest grants and the user-action rule and answers
//! `PickStarted { serial }` or a rejection. The pick's results arrive later
//! as events on the same session: zero or more `FileChosen`, each with one
//! capability for the chosen object, then exactly one `PickEnded`.
//! The app never names a path; it sees display names only.

use libtoren::wire::DecodeError;

/// The longest file name a pick carries, in bytes (TFS `MAX_NAME`).
pub const MAX_PICK_NAME_BYTES: usize = 255;
/// The longest filter label (already translated by the app) in bytes.
pub const MAX_FILTER_LABEL_BYTES: usize = 64;
/// The longest extension list in bytes: up to [`MAX_EXTENSIONS`]
/// extensions of 1-16 of `a-z`, `0-9`, separated by single spaces.
pub const MAX_FILTER_BYTES: usize = 64;
pub const MAX_EXTENSIONS: usize = 8;
const MAX_EXTENSION_BYTES: usize = 16;

/// Bounded UTF-8 text stored inline, so protocol events stay `Copy`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Text<const N: usize> {
    bytes: [u8; N],
    len: u16,
}

impl<const N: usize> Text<N> {
    pub const EMPTY: Self = Self {
        bytes: [0; N],
        len: 0,
    };

    pub fn new(text: &str) -> Result<Self, DecodeError> {
        Self::from_bytes(text.as_bytes())
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() > N || core::str::from_utf8(bytes).is_err() {
            return Err(DecodeError::Value);
        }
        let mut text = Self::EMPTY;
        text.bytes[..bytes.len()].copy_from_slice(bytes);
        text.len = bytes.len() as u16;
        Ok(text)
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).expect("Text stores validated UTF-8")
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// A display name: a single TFS name, never a path.
pub type PickName = Text<MAX_PICK_NAME_BYTES>;
pub type FilterLabel = Text<MAX_FILTER_LABEL_BYTES>;
pub type Filter = Text<MAX_FILTER_BYTES>;

/// A valid file or folder name: 1-255 bytes, not `.` or `..`, no `/` and
/// no NUL (the TFS rule).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PICK_NAME_BYTES
        && name != "."
        && name != ".."
        && !name.bytes().any(|b| b == b'/' || b == 0)
}

/// A valid extension list: empty, or 1-8 extensions of 1-16 of `a-z`,
/// `0-9`, separated by single spaces (`"txt md"`).
pub fn valid_filter(filter: &str) -> bool {
    filter.is_empty()
        || (filter.split(' ').count() <= MAX_EXTENSIONS
            && filter.split(' ').all(|ext| {
                (1..=MAX_EXTENSION_BYTES).contains(&ext.len())
                    && ext
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            }))
}

/// The four pick operations (ADR-0037 section 2 and 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum PickKind {
    /// Op 35: one or more existing files.
    OpenFile = 35,
    /// Op 36: a file to save to; the powerbox creates it if it is new.
    SaveFile = 36,
    /// Op 37: a folder and everything below it.
    OpenFolder = 37,
    /// Op 38: the files the app has a persistent grant to; no dialog.
    RecentFiles = 38,
}

impl PickKind {
    pub(crate) fn from_op(op: u32) -> Option<Self> {
        Some(match op {
            35 => Self::OpenFile,
            36 => Self::SaveFile,
            37 => Self::OpenFolder,
            38 => Self::RecentFiles,
            _ => return None,
        })
    }

    /// A dialog the user sees, so only in answer to a user action.
    pub fn shows_dialog(self) -> bool {
        self != Self::RecentFiles
    }
}

/// What an app asks for. Build it with the constructors; the codec and the
/// compositor reject any combination they would not produce.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PickRequest {
    pub kind: PickKind,
    /// Read-write instead of read. Always set for a save.
    pub write: bool,
    /// More than one file (open only).
    pub multiple: bool,
    /// The suggested name of a save; empty otherwise.
    pub name: PickName,
    /// The filter's label, shown by the dialog as given; empty without a
    /// filter.
    pub label: FilterLabel,
    /// The extensions the dialog shows (see [`valid_filter`]).
    pub filter: Filter,
}

impl PickRequest {
    const fn new(kind: PickKind, write: bool) -> Self {
        Self {
            kind,
            write,
            multiple: false,
            name: PickName::EMPTY,
            label: FilterLabel::EMPTY,
            filter: Filter::EMPTY,
        }
    }

    pub const fn open_file(write: bool, multiple: bool) -> Self {
        let mut request = Self::new(PickKind::OpenFile, write);
        request.multiple = multiple;
        request
    }

    /// A save, with an optional suggested name (empty for none).
    pub fn save_file(suggested: &str) -> Result<Self, DecodeError> {
        let request = Self {
            name: PickName::new(suggested)?,
            ..Self::new(PickKind::SaveFile, true)
        };
        request.valid().then_some(request).ok_or(DecodeError::Value)
    }

    pub const fn open_folder(write: bool) -> Self {
        Self::new(PickKind::OpenFolder, write)
    }

    pub const fn recent_files() -> Self {
        Self::new(PickKind::RecentFiles, false)
    }

    /// Show only these extensions (open and save).
    pub fn with_filter(self, label: &str, extensions: &str) -> Result<Self, DecodeError> {
        let request = Self {
            label: FilterLabel::new(label)?,
            filter: Filter::new(extensions)?,
            ..self
        };
        request.valid().then_some(request).ok_or(DecodeError::Value)
    }

    /// The combinations the protocol allows.
    pub fn valid(&self) -> bool {
        let filter = valid_filter(self.filter.as_str())
            && self.label.is_empty() == self.filter.is_empty()
            && !self.label.as_str().chars().any(char::is_control);
        let no_name = self.name.is_empty();
        let no_filter = self.label.is_empty() && self.filter.is_empty();
        match self.kind {
            PickKind::OpenFile => no_name && filter,
            PickKind::SaveFile => {
                self.write
                    && !self.multiple
                    && (no_name || valid_name(self.name.as_str()))
                    && filter
            }
            PickKind::OpenFolder => !self.multiple && no_name && no_filter,
            PickKind::RecentFiles => !self.write && !self.multiple && no_name && no_filter,
        }
    }
}

/// What a chosen capability refers to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum ObjectKind {
    File = 0,
    Folder = 1,
}

/// Why a pick ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u64)]
pub enum PickEnd {
    /// Every chosen object was delivered (possibly none, for recent files).
    Done = 0,
    /// The user cancelled, or the window closed.
    Cancelled = 1,
    /// The user turned the permission off on the app's Permissions page.
    NotAllowed = 2,
    /// The powerbox failed or went away during the pick.
    Unavailable = 3,
}

impl PickEnd {
    pub(crate) fn from_word(word: u64) -> Result<Self, DecodeError> {
        Ok(match word {
            0 => Self::Done,
            1 => Self::Cancelled,
            2 => Self::NotAllowed,
            3 => Self::Unavailable,
            _ => return Err(DecodeError::Value),
        })
    }
}
