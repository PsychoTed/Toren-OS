// SPDX-License-Identifier: MIT OR Apache-2.0
//! A file the user picked, as the toolkit's [`FileAccess`]: the capability
//! the powerbox handed over, for that file and nothing around it.

extern crate alloc;

use alloc::vec::Vec;
use toren_fs::FileHandle;
use toren_gui::app::{FileAccess, FileError};

pub(crate) struct Granted(pub FileHandle);

fn error(error: toren_fs::FileError) -> FileError {
    use toren_fs::FileError as Fs;
    match error {
        Fs::NotFound => FileError::NotFound,
        Fs::Revoked => FileError::Revoked,
        Fs::Denied => FileError::Denied,
        Fs::Locked => FileError::Locked,
        Fs::TooLarge => FileError::TooLarge,
        Fs::NoSpace => FileError::NoSpace,
        Fs::Busy => FileError::Busy,
        _ => FileError::Failed,
    }
}

impl FileAccess for Granted {
    fn read(&self, max: usize) -> Result<Vec<u8>, FileError> {
        let mut out = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let (n, size) = self
                .0
                .read_at(out.len() as u64, &mut chunk)
                .map_err(error)?;
            // Asked every time: another program may grow the file meanwhile.
            if size > max as u64 || out.len() + n > max {
                return Err(FileError::TooLarge);
            }
            out.extend_from_slice(&chunk[..n]);
            if out.len() as u64 >= size {
                return Ok(out);
            }
            if n == 0 {
                // Short of the size the service just gave.
                return Err(FileError::Failed);
            }
        }
    }

    fn replace(&self, bytes: &[u8]) -> Result<(), FileError> {
        self.0.replace(bytes).map_err(error)
    }

    fn share(&self) -> Option<u32> {
        let handle = self
            .0
            .handle()
            .derive(libtoren::rights::SEND, libtoren::flags::TRANSFERABLE);
        let handle = handle.ok()?;
        let raw = handle.handle().raw();
        // The caller owns it now.
        core::mem::forget(handle);
        Some(raw)
    }
}
