// SPDX-License-Identifier: MIT OR Apache-2.0
//! One theme import: read the picked file, let the isolated reader parse it,
//! save the checked values as a new theme. Never activates a theme.
#![no_std]

use libtoren::{Deadline, Handle, clock_get};
use theme_reader::{ImportFailed, Rejection};
use toren_fs::{FileError, FileHandle};
use toren_settings::{Client, ThemeResult, import::Outcome};

/// How long the file may take to arrive. The reader has its own two seconds.
const READ_NS: u64 = 4_000_000_000;
const SAVE_NS: u64 = 9_000_000_000;

/// The rights the worker imports with. Nothing here can change a setting,
/// replace a theme or open a file by name.
#[derive(Clone, Copy)]
pub struct Rights {
    /// The `theme-reader` boot module and its exact length.
    pub image: Handle,
    pub image_len: u64,
    pub spawner: Handle,
    /// `settings-import`.
    pub settings: Client,
}

/// Import `file`. Consumes the capability, and releases it before any of the
/// file's bytes are parsed. `buf` receives the file.
///
/// # Safety
/// As [`theme_reader::read`]: its mapping window is free, and `rights.image`
/// is the system's `theme-reader`.
pub unsafe fn import(
    file: FileHandle,
    rights: Rights,
    buf: &mut [u8; theme_reader::MAX_BYTES],
) -> Outcome {
    let Ok(now) = clock_get() else {
        return Outcome::Failed;
    };
    let len = match file.read_all(buf, now.saturating_add(READ_NS)) {
        Ok(len) => len,
        Err(FileError::TooLarge) => return Outcome::Rejected(Rejection::FileTooLarge),
        Err(_) => return Outcome::Unreadable,
    };
    drop(file);
    // SAFETY: the caller's promise.
    let (id, candidate) = match unsafe {
        theme_reader::read(rights.image, rights.image_len, rights.spawner, &buf[..len])
    } {
        Ok(theme) => theme,
        Err(ImportFailed::Rejected(reason)) => return Outcome::Rejected(reason),
        Err(_) => return Outcome::Failed,
    };
    let Ok(now) = clock_get() else {
        return Outcome::Failed;
    };
    let deadline = Deadline::At(now.saturating_add(SAVE_NS).min(u64::MAX - 1));
    match rights.settings.import_theme(id, &candidate, deadline) {
        Ok(report) => match report.result {
            ThemeResult::Ok => Outcome::Saved(id),
            ThemeResult::Exists => Outcome::Exists(id),
            ThemeResult::Full => Outcome::Full,
            _ => Outcome::Failed,
        },
        Err(_) => Outcome::Failed,
    }
}
