// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app's private data folder (GUI-115, ADR-0038 section 5).
//!
//! Every app gets one folder of its own for small files it keeps between
//! runs: a high score, a draft, a window layout. The app never sees a path
//! and no other app can reach the folder; the file dialog never shows it.
//! `toren-app` asks the compositor for it when the window opens (a pick of
//! kind `AppData`, answered by the powerbox without a dialog, the folder
//! made on first use), and the toolkit calls
//! [`App::data_ready`](toren_gui::app::App::data_ready) once it is usable or
//! will not be. From then on, in `update`:
//!
//! ```ignore
//! fn update(&mut self, message: Msg) -> Task {
//!     match message {
//!         Msg::Load => {
//!             // First launch: no file yet, so `Ok(None)`.
//!             if let Ok(Some(bytes)) = toren_app::data::read("best") {
//!                 self.best = parse(&bytes);
//!             }
//!         }
//!         Msg::GameOver(score) if score > self.best => {
//!             self.best = score;
//!             // A failed save keeps the record in memory; nothing to undo.
//!             let _ = toren_app::data::write("best", self.best.to_string().as_bytes());
//!         }
//!         _ => {}
//!     }
//!     Task::None
//! }
//! ```
//!
//! A write replaces the whole file in one transaction (a crash leaves the
//! old or the new contents) and is at most [`MAX_FILE`] bytes. Names are one
//! level (no `/`), at most 255 bytes. Reads and writes block the window
//! for the round trip to the file service, so keep files small and write
//! when something changed, not every frame.

extern crate alloc;

use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU8, Ordering};
use libtoren::Handle;
use toren_fs::{Access, FileError, FileHandle, Kind};

/// The largest file [`write()`] takes (the file service's one-transaction
/// limit).
pub const MAX_FILE: usize = toren_fs::MAX_REPLACE as usize;

/// Why the data folder could not be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataError {
    /// Not answered yet: wait for `App::data_ready`.
    NotReady,
    /// There is none this session (no disk, a locked disk, no service).
    Unavailable,
    /// Not a plain file name: empty, `.`, `..`, a `/` or over 255 bytes.
    InvalidName,
    /// More than [`MAX_FILE`] bytes.
    TooLarge,
    /// The disk or the app's quota is full.
    NoSpace,
    /// Any other failure of the file service.
    Failed,
}

const ASKED: u8 = 1;
const READY: u8 = 2;
const UNAVAILABLE: u8 = 3;

static STATE: AtomicU8 = AtomicU8::new(0);
static FOLDER: Folder = Folder(UnsafeCell::new(None));

struct Folder(UnsafeCell<Option<FileHandle>>);

// SAFETY: written once, by the window thread, before STATE becomes READY
// (Release); read only after an Acquire load sees READY, and never written
// again.
unsafe impl Sync for Folder {}

/// The answer arrived: the folder's capability, or none.
pub(crate) fn arrived(handle: Option<Handle>) -> bool {
    if STATE.load(Ordering::Acquire) != ASKED {
        // A second answer (a reconnect): the first one stays.
        if let Some(handle) = handle {
            drop(FileHandle::from_received(handle));
        }
        return false;
    }
    match handle {
        Some(handle) => {
            // SAFETY: see `Folder`: only this thread writes, once, before READY.
            unsafe { *FOLDER.0.get() = Some(FileHandle::from_received(handle)) };
            STATE.store(READY, Ordering::Release);
            true
        }
        None => {
            STATE.store(UNAVAILABLE, Ordering::Release);
            false
        }
    }
}

/// The window asked for the folder (once per process).
pub(crate) fn asking() -> bool {
    STATE
        .compare_exchange(0, ASKED, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// Whether the folder was asked for and no answer has come.
pub(crate) fn pending() -> bool {
    STATE.load(Ordering::Acquire) == ASKED
}

/// No folder this session.
pub(crate) fn unavailable() -> bool {
    STATE.load(Ordering::Acquire) == UNAVAILABLE
}

fn folder() -> Result<&'static FileHandle, DataError> {
    match STATE.load(Ordering::Acquire) {
        // SAFETY: READY is stored after the one write (see `Folder`).
        READY => unsafe { (*FOLDER.0.get()).as_ref() }.ok_or(DataError::Unavailable),
        UNAVAILABLE => Err(DataError::Unavailable),
        _ => Err(DataError::NotReady),
    }
}

fn name(name: &str) -> Result<&[u8], DataError> {
    let plain = !name.is_empty() && name != "." && name != ".." && !name.contains('/');
    if plain && name.len() <= 255 {
        Ok(name.as_bytes())
    } else {
        Err(DataError::InvalidName)
    }
}

fn error(error: FileError) -> DataError {
    match error {
        FileError::NoSpace => DataError::NoSpace,
        FileError::TooLarge => DataError::TooLarge,
        FileError::InvalidName => DataError::InvalidName,
        FileError::Revoked | FileError::Locked => DataError::Unavailable,
        _ => DataError::Failed,
    }
}

/// The file `name` in the app's folder; `Ok(None)` if there is none yet
/// (the first launch).
pub fn read(file: &str) -> Result<Option<Vec<u8>>, DataError> {
    let name = name(file)?;
    match folder()?.open(name, Access::Read) {
        Ok((handle, Kind::File)) => handle.read_to_end().map(Some).map_err(error),
        Ok((_, Kind::Folder | Kind::Link)) => Err(DataError::Failed),
        Err(FileError::NotFound) => Ok(None),
        Err(e) => Err(error(e)),
    }
}

/// Replace (or create) the file `name` in the app's folder with `bytes`.
pub fn write(file: &str, bytes: &[u8]) -> Result<(), DataError> {
    let name = name(file)?;
    if bytes.len() > MAX_FILE {
        return Err(DataError::TooLarge);
    }
    let folder = folder()?;
    let handle = match folder.open(name, Access::ReadWrite) {
        Ok((handle, Kind::File)) => handle,
        Ok((_, Kind::Folder | Kind::Link)) => return Err(DataError::Failed),
        Err(FileError::NotFound) => folder
            .create(name, Kind::File, Access::ReadWrite)
            .map_err(error)?,
        Err(e) => return Err(error(e)),
    };
    handle.replace(bytes).map_err(error)
}
