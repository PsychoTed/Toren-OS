// SPDX-License-Identifier: MIT OR Apache-2.0
//! File picks (ADR-0037 section 2, protocol version 12).
//!
//! An app asks for a pick on its own window session; the compositor checks
//! the app's manifest grants and the user-action rule and answers
//! `PickStarted { serial }` or a rejection. The pick's results arrive later
//! as events on the same session: zero or more `FileChosen`, each with one
//! capability for the chosen object, then exactly one `PickEnded`.
//! The app never names a path; it sees display names only.
//!
//! Texts (names, the filter) stay in the message buffer and are read with
//! [`PickTexts::of`] and [`chosen_name`]: the protocol enums are copied
//! through the compositor's call chain on a 16 KiB stack, so they carry no
//! inline names.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet};

/// The longest file name a pick carries, in bytes (TFS `MAX_NAME`).
pub const MAX_PICK_NAME_BYTES: usize = 255;
/// The longest filter label (already translated by the app) in bytes.
pub const MAX_FILTER_LABEL_BYTES: usize = 64;
/// The longest extension list in bytes: up to [`MAX_EXTENSIONS`]
/// extensions of 1-16 of `a-z`, `0-9`, separated by single spaces.
pub const MAX_FILTER_BYTES: usize = 64;
pub const MAX_EXTENSIONS: usize = 8;
const MAX_EXTENSION_BYTES: usize = 16;
/// The longest path of [`PickKind::OpenInApp`] in bytes. With the longest
/// label it fills what the longest other request does.
pub const MAX_PICK_PATH_BYTES: usize = MAX_PICK_NAME_BYTES + MAX_FILTER_BYTES;

/// A valid file or folder name: 1-255 bytes, not `.` or `..`, no `/` and
/// no NUL (the TFS rule).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PICK_NAME_BYTES
        && name != "."
        && name != ".."
        && !name.bytes().any(|b| b == b'/' || b == 0)
}

/// A valid path below the home: names ([`valid_name`]) with single slashes
/// between them, so it never starts at the root or climbs with `..`.
pub fn valid_path(path: &str) -> bool {
    path.len() <= MAX_PICK_PATH_BYTES && path.split('/').all(valid_name)
}

/// A valid name of what was chosen ([`CompositorEvent::FileChosen`](crate::CompositorEvent::FileChosen)): one name, and for
/// a folder a path, since the home's is where the file manager starts.
pub(crate) fn valid_chosen(kind: ObjectKind, name: &str) -> bool {
    match kind {
        ObjectKind::File | ObjectKind::Shortcut | ObjectKind::Clip => valid_name(name),
        ObjectKind::Folder => name.len() <= MAX_PICK_NAME_BYTES && valid_path(name),
    }
}

/// A valid extension list: empty, or 1-8 extensions of 1-16 of `a-z`,
/// `0-9`, separated by single spaces (`"txt md"`).
pub fn valid_filter(filter: &str) -> bool {
    filter.is_empty()
        || (filter.len() <= MAX_FILTER_BYTES
            && filter.split(' ').count() <= MAX_EXTENSIONS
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
    /// Op 44 (protocol 13, GUI-115): the app's own private data folder,
    /// read-write, created on first use; no dialog and no manifest grant
    /// (ADR-0038 section 5). The answer is one `FileChosen` folder.
    AppData = 44,
    /// Op 47 (protocol 15): the user's whole home folder, read-write, or
    /// read-only if the user turned changing off; no dialog. Only for an app
    /// with the manifest grant `home` (ADR-0045). The answer is one
    /// `FileChosen` folder named after the place the user chose in the Apps
    /// menu (`documents`), or `home`.
    Home = 47,
    /// Op 51 (protocol 18): open a file of the home in the app for its type,
    /// which gets that one file, read only, as if the user had picked it
    /// (ADR-0045 section 7). Only for an app with the grant `home`. The name
    /// is the path below the home, or since protocol 19 with a `/` in front
    /// the path from the root ([`Self::System`]). The compositor chooses the app. The
    /// answer is `StateRequested` or a rejection, never `PickStarted`: the
    /// file goes to the other app, unasked, as one more pick there.
    OpenInApp = 51,
    /// Op 52 (protocol 19): everything that programs may see, from the root
    /// `/`, read only; no dialog. Only for an app with the grant `home`
    /// (ADR-0045 section 10). The answer is one `FileChosen` folder.
    System = 52,
    /// Op 55 (protocol 21): start the program in a file, locked in (ADR-0045
    /// section 8). The path, who may ask and the answer are as for
    /// [`Self::OpenInApp`]. The powerbox asks the user first. What came of it
    /// is the desktop's to tell the user, and never comes back here.
    StartFile = 55,
    /// Op 56 (protocol 23): as [`Self::OpenInApp`], but the user chooses the
    /// app, which the desktop asks for and remembers for that type.
    OpenWith = 56,
    /// Op 57 (protocol 24): show the user this folder of Downloads in Files.
    /// Only for an installed Linux app, whose own folder there it is. The name
    /// is the folder's; if there is none, Files shows Downloads. The answer is
    /// `StateRequested` or a rejection.
    ShowFolder = 57,
    /// Op 58 (protocol 25): open the list of what every app may do, a window
    /// of the powerbox. Only for Toren's Settings app, which gets nothing of
    /// it. The answer is `StateRequested` or a rejection.
    ShowRights = 58,
    /// Op 59 (protocol 27): start the program with this id, as if the user had chosen it in the menu. Only for the file
    /// manager, which has it from a shortcut ([`crate::shortcut`]). The answer is `StateRequested` or a rejection, and the
    /// desktop tells the user if there is no such program.
    StartProgram = 59,
    /// Op 60 (protocol 27): have the user choose a program in the menu for a new shortcut. Only for the file manager. The
    /// answer is `StateRequested` or a rejection, and the shortcut comes to the desktop's own window as a `FileChosen` with
    /// [`ObjectKind::Shortcut`], as one does that the user makes in the menu.
    ChooseProgram = 60,
    /// Op 61 (protocol 28): what the user has copied or cut, for the file manager's other windows ([`crate::clip`]). Only for the file
    /// manager. The name is the path, and [`PickRequest::write`] says that it was cut. Without a name there is nothing any more,
    /// which needs no key or button. The answer is `StateRequested` or a rejection.
    Clip = 61,
}

impl PickKind {
    pub(crate) fn from_op(op: u32) -> Option<Self> {
        Some(match op {
            35 => Self::OpenFile,
            36 => Self::SaveFile,
            37 => Self::OpenFolder,
            38 => Self::RecentFiles,
            44 => Self::AppData,
            47 => Self::Home,
            51 => Self::OpenInApp,
            52 => Self::System,
            55 => Self::StartFile,
            56 => Self::OpenWith,
            57 => Self::ShowFolder,
            58 => Self::ShowRights,
            59 => Self::StartProgram,
            60 => Self::ChooseProgram,
            61 => Self::Clip,
            _ => return None,
        })
    }

    /// A dialog the user sees.
    pub fn shows_dialog(self) -> bool {
        !matches!(
            self,
            Self::RecentFiles
                | Self::AppData
                | Self::Home
                | Self::OpenInApp
                | Self::OpenWith
                | Self::ShowFolder
                | Self::ShowRights
                | Self::StartProgram
                | Self::ChooseProgram
                | Self::Clip
                | Self::System
        )
    }

    /// Only in answer to a user action: a dialog, or another app's window.
    pub fn needs_input(self) -> bool {
        self.shows_dialog()
            || matches!(
                self,
                Self::OpenInApp
                    | Self::OpenWith
                    | Self::ShowFolder
                    | Self::ShowRights
                    | Self::StartProgram
                    | Self::ChooseProgram
            )
    }
}

/// What an app asks for, without its texts ([`PickTexts`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PickRequest {
    pub kind: PickKind,
    /// Read-write instead of read. Always set for a save.
    pub write: bool,
    /// More than one file (open only).
    pub multiple: bool,
}

impl PickRequest {
    pub const fn open_file(write: bool, multiple: bool) -> Self {
        Self {
            kind: PickKind::OpenFile,
            write,
            multiple,
        }
    }

    pub const fn save_file() -> Self {
        Self {
            kind: PickKind::SaveFile,
            write: true,
            multiple: false,
        }
    }

    pub const fn open_folder(write: bool) -> Self {
        Self {
            kind: PickKind::OpenFolder,
            write,
            multiple: false,
        }
    }

    pub const fn recent_files() -> Self {
        Self {
            kind: PickKind::RecentFiles,
            write: false,
            multiple: false,
        }
    }

    pub const fn app_data() -> Self {
        Self {
            kind: PickKind::AppData,
            write: true,
            multiple: false,
        }
    }

    pub const fn home() -> Self {
        Self {
            kind: PickKind::Home,
            write: true,
            multiple: false,
        }
    }

    pub const fn system() -> Self {
        Self {
            kind: PickKind::System,
            write: false,
            multiple: false,
        }
    }

    pub const fn start_file() -> Self {
        Self {
            kind: PickKind::StartFile,
            write: false,
            multiple: false,
        }
    }

    pub const fn open_with() -> Self {
        Self {
            kind: PickKind::OpenWith,
            write: false,
            multiple: false,
        }
    }

    pub const fn show_folder() -> Self {
        Self {
            kind: PickKind::ShowFolder,
            write: false,
            multiple: false,
        }
    }

    pub const fn show_rights() -> Self {
        Self {
            kind: PickKind::ShowRights,
            write: false,
            multiple: false,
        }
    }

    pub const fn start_program() -> Self {
        Self {
            kind: PickKind::StartProgram,
            write: false,
            multiple: false,
        }
    }

    pub const fn choose_program() -> Self {
        Self {
            kind: PickKind::ChooseProgram,
            write: false,
            multiple: false,
        }
    }

    pub const fn clip(cut: bool) -> Self {
        Self {
            kind: PickKind::Clip,
            write: cut,
            multiple: false,
        }
    }

    pub const fn open_in_app() -> Self {
        Self {
            kind: PickKind::OpenInApp,
            write: false,
            multiple: false,
        }
    }

    /// The combinations the protocol allows, with these texts.
    pub fn valid(&self, texts: &PickTexts<'_>) -> bool {
        let filter = valid_filter(texts.filter)
            && texts.label.len() <= MAX_FILTER_LABEL_BYTES
            && texts.label.is_empty() == texts.filter.is_empty()
            && !texts.label.chars().any(char::is_control);
        let no_name = texts.name.is_empty();
        let no_filter = texts.label.is_empty() && texts.filter.is_empty();
        match self.kind {
            PickKind::OpenFile => no_name && filter,
            PickKind::SaveFile => {
                self.write && !self.multiple && (no_name || valid_name(texts.name)) && filter
            }
            PickKind::OpenFolder => !self.multiple && no_name && no_filter,
            PickKind::RecentFiles | PickKind::System => {
                !self.write && !self.multiple && no_name && no_filter
            }
            PickKind::AppData => self.write && !self.multiple && no_name && no_filter,
            // The name is the compositor's word to the powerbox: a place.
            PickKind::Home => {
                // Where the file manager starts, which goes back with the folder.
                let place = no_name || valid_chosen(ObjectKind::Folder, texts.name);
                self.write && !self.multiple && place && no_filter
            }
            // A name in Downloads, or the file manager's path below the home.
            PickKind::ShowFolder => {
                !self.write && !self.multiple && valid_path(texts.name) && no_filter
            }
            PickKind::ShowRights | PickKind::ChooseProgram => {
                !self.write && !self.multiple && no_name && no_filter
            }
            PickKind::Clip => {
                let clip = no_name && !self.write || crate::clip::valid_path(texts.name);
                !self.multiple && clip && no_filter
            }
            PickKind::StartProgram => {
                !self.write && !self.multiple && crate::shortcut::valid_id(texts.name) && no_filter
            }
            // The label is the compositor's word to the powerbox: the ID of
            // the app that asked.
            PickKind::OpenInApp | PickKind::OpenWith | PickKind::StartFile => {
                !self.write
                    && !self.multiple
                    && valid_path(texts.name.strip_prefix('/').unwrap_or(texts.name))
                    && texts.filter.is_empty()
                    && texts.label.len() <= MAX_FILTER_LABEL_BYTES
                    && !texts.label.chars().any(char::is_control)
            }
        }
    }
}

/// The texts of a pick request: a save's suggested name (else empty), and
/// a filter label (shown by the dialog as given) with its extension list
/// (see [`valid_filter`]), both empty without a filter.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PickTexts<'a> {
    pub name: &'a str,
    pub label: &'a str,
    pub filter: &'a str,
}

impl<'a> PickTexts<'a> {
    pub const NONE: PickTexts<'static> = PickTexts {
        name: "",
        label: "",
        filter: "",
    };

    /// The texts of an encoded pick request (ops 35-38) that
    /// `ClientMessage::decode` accepts. Not a pick request: `None`.
    pub fn of(bytes: &'a [u8]) -> Option<Self> {
        let packet = Packet::decode(bytes).ok()?;
        let kind = PickKind::from_op(packet.op)?;
        decode_request(kind, packet.payload).ok()?;
        split_texts(packet.payload).ok().map(|(_, _, texts)| texts)
    }
}

/// Ops 35-38 after the header: generation, flags (bit 0 read-write, bit 1
/// multiple), the three text lengths (16 bits each), then the texts.
pub(crate) fn encode_request(
    output: &mut [u8],
    generation: u64,
    request: PickRequest,
    texts: &PickTexts<'_>,
) -> Result<usize, DecodeError> {
    if !request.valid(texts) {
        return Err(DecodeError::Value);
    }
    let parts = [texts.name, texts.label, texts.filter].map(str::as_bytes);
    let total: usize = parts.iter().map(|t| t.len()).sum();
    let len = libtoren::wire::header(
        output,
        crate::PROTOCOL,
        crate::VERSION,
        request.kind as u32,
        0,
        24 + total,
    )?;
    let flags = u64::from(request.write) | u64::from(request.multiple) << 1;
    let lengths = parts
        .iter()
        .enumerate()
        .fold(0u64, |acc, (i, t)| acc | (t.len() as u64) << (16 * i));
    put_words(&mut output[HEADER_SIZE..], &[generation, flags, lengths]);
    let mut at = HEADER_SIZE + 24;
    for part in parts {
        output[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    Ok(len)
}

pub(crate) fn decode_request(
    kind: PickKind,
    payload: &[u8],
) -> Result<(u64, PickRequest), DecodeError> {
    let (generation, flags, texts) = split_texts(payload)?;
    let request = PickRequest {
        kind,
        write: flags & 1 != 0,
        multiple: flags & 2 != 0,
    };
    if !request.valid(&texts) {
        return Err(DecodeError::Value);
    }
    Ok((generation, request))
}

fn split_texts(payload: &[u8]) -> Result<(u64, u64, PickTexts<'_>), DecodeError> {
    let (words, mut text) = payload.split_at_checked(24).ok_or(DecodeError::Length)?;
    let [generation, flags, lengths] = words_of(words)?;
    if flags & !0b11 != 0 || lengths >> 48 != 0 {
        return Err(DecodeError::Value);
    }
    let mut take = |index: u32| {
        let len = (lengths >> (16 * index)) as u16 as usize;
        let (head, rest) = text.split_at_checked(len).ok_or(DecodeError::Length)?;
        text = rest;
        core::str::from_utf8(head).map_err(|_| DecodeError::Value)
    };
    let texts = PickTexts {
        name: take(0)?,
        label: take(1)?,
        filter: take(2)?,
    };
    if !text.is_empty() {
        return Err(DecodeError::Length);
    }
    Ok((generation, flags, texts))
}

/// Op 40 after the header: generation, serial, kind and name length (two
/// u32), then the name.
pub(crate) fn encode_chosen(
    output: &mut [u8],
    generation: u64,
    serial: u64,
    kind: ObjectKind,
    name: &str,
) -> Result<usize, DecodeError> {
    if serial == 0 || !valid_chosen(kind, name) {
        return Err(DecodeError::Value);
    }
    let len = libtoren::wire::header(
        output,
        crate::PROTOCOL,
        crate::VERSION,
        40,
        0,
        24 + name.len(),
    )?;
    let shape = kind as u64 | (name.len() as u64) << 32;
    put_words(&mut output[HEADER_SIZE..], &[generation, serial, shape]);
    output[HEADER_SIZE + 24..len].copy_from_slice(name.as_bytes());
    Ok(len)
}

pub(crate) fn decode_chosen(payload: &[u8]) -> Result<(u64, u64, ObjectKind, &str), DecodeError> {
    let (words, text) = payload.split_at_checked(24).ok_or(DecodeError::Length)?;
    let [generation, serial, shape] = words_of(words)?;
    let kind = match shape as u32 {
        0 => ObjectKind::File,
        1 => ObjectKind::Folder,
        2 => ObjectKind::Shortcut,
        3 => ObjectKind::Clip,
        _ => return Err(DecodeError::Value),
    };
    if (shape >> 32) as usize != text.len() {
        return Err(DecodeError::Length);
    }
    let name = core::str::from_utf8(text).map_err(|_| DecodeError::Value)?;
    if serial == 0 || !valid_chosen(kind, name) {
        return Err(DecodeError::Value);
    }
    Ok((generation, serial, kind, name))
}

/// The display name of an encoded `FileChosen` (op 40) that
/// `CompositorMessage::decode` accepts. Anything else: `None`.
pub fn chosen_name(bytes: &[u8]) -> Option<&str> {
    let packet = Packet::decode(bytes).ok()?;
    if packet.op != 40 {
        return None;
    }
    decode_chosen(packet.payload)
        .ok()
        .map(|(_, _, _, name)| name)
}

fn put_words(output: &mut [u8], words: &[u64]) {
    for (out, word) in output.as_chunks_mut::<8>().0.iter_mut().zip(words) {
        *out = word.to_le_bytes();
    }
}

fn words_of<const N: usize>(bytes: &[u8]) -> Result<[u64; N], DecodeError> {
    let (words, rest) = bytes.as_chunks::<8>();
    let exact: &[[u8; 8]; N] = words.try_into().map_err(|_| DecodeError::Length)?;
    if !rest.is_empty() {
        return Err(DecodeError::Length);
    }
    Ok(exact.map(u64::from_le_bytes))
}

/// What a chosen capability refers to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum ObjectKind {
    File = 0,
    Folder = 1,
    /// A memory object with a shortcut ([`crate::shortcut`]), whose name is the program's. Only for the desktop's own window
    /// (protocol 27). No `PickEnded` follows.
    Shortcut = 2,
    /// What the user has copied or cut in another window ([`crate::clip`]), as a memory object to read. Nothing follows it.
    Clip = 3,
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
