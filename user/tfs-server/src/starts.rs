// SPDX-License-Identifier: MIT OR Apache-2.0
//! Leaves the user's changes to the system out by itself when the desktop does not start with
//! them (ADR-0064 section 5).
//!
//! Each start of the desktop asks for the user's wallpaper first (`SYSTEM_OWN`). If the user has changed
//! any file, the start is counted, on the disk, before the desktop gets one. A desktop that has run for a while says so
//! (`SYSTEM_RAN`), and the count is gone. After [`MOST`] starts that never said it, the changes are not
//! used until the user has changed something or asks for them again. Nothing is deleted.

use super::changes::VOLUME;
use super::{Code, Service};
use tfs::dev::BlockDevice;
use tfs::fs::{FsError, ROOT_OBJ};

/// In [`VOLUME`], beside the folder of the changes: one byte, the starts so far.
const FILE: &[u8] = b"starts";
const MOST: u8 = 2;

impl<D: BlockDevice> Service<D> {
    fn starts(&mut self) -> u8 {
        let Some(fs) = &mut self.fs else { return 0 };
        let mut read = || {
            let Some(volume) = fs.volume_by_name(VOLUME)? else {
                return Ok(0);
            };
            let Some(file) = fs.lookup(volume, ROOT_OBJ, FILE)? else {
                return Ok(0);
            };
            let count = fs.read(volume, file.obj, 0, 1)?;
            Ok::<_, FsError>(count.first().copied().unwrap_or(0))
        };
        read().unwrap_or(0)
    }

    /// 0 removes the count.
    fn set_starts(&mut self, count: u8) -> Result<usize, Code> {
        let (fs, _) = self.fs()?;
        let result = (|| {
            let Some(volume) = fs.volume_by_name(VOLUME)? else {
                return Ok(());
            };
            let file = fs.lookup(volume, ROOT_OBJ, FILE)?;
            match (file, count) {
                (None, 0) => Ok(()),
                (Some(_), 0) => fs.unlink(volume, ROOT_OBJ, FILE),
                (Some(file), _) => fs.write(volume, file.obj, 0, &[count]),
                (None, _) => {
                    let file = fs.create_at(volume, ROOT_OBJ, FILE, None)?;
                    fs.write(volume, file, 0, &[count])
                }
            }
        })();
        self.finish(result)
    }

    /// When the service starts: the count is from earlier starts.
    pub(super) fn load_starts(&mut self) {
        self.skipped = false;
        if self.use_changes && self.starts() >= MOST {
            self.leave_out();
        }
    }

    fn leave_out(&mut self) {
        self.skipped = true;
        self.log(format_args!(
            "the desktop did not last a minute in {MOST} starts with the user's own system files: \
             they are left out"
        ));
    }

    /// The desktop starts, and is about to get a file of the user's.
    pub(super) fn desktop_starts(&mut self) {
        let count = self.starts();
        if count >= MOST {
            self.leave_out();
        // On a disk that is full or fails there is no count, and the changes are used.
        } else if self.set_starts(count + 1).is_err() {
            self.log(format_args!(
                "this start of the desktop could not be counted"
            ));
        }
    }

    /// `SYSTEM_RAN`: the desktop works with the changes.
    pub fn desktop_ran(&mut self) {
        if self.use_changes && !self.skipped && self.starts() != 0 {
            self.settle();
            let _ = self.set_starts(0);
        }
    }

    /// Whether the changes are left out because of the starts.
    pub fn changes_skipped(&self) -> bool {
        self.skipped
    }

    /// The user has done something about it: use the changes from now on.
    pub(super) fn try_changes_again(&mut self) -> Result<usize, Code> {
        if self.starts() != 0 {
            self.set_starts(0)?;
        }
        self.skipped = false;
        Ok(0)
    }
}
