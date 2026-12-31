// SPDX-License-Identifier: MIT OR Apache-2.0
//! Doors to single files of a tree (`TREE_DOOR`), for processes that may not have the whole folder
//! (ADR-0063, point 4).
//!
//! The client of the tree says which files a door leads to, and for what. Whoever is behind it is not
//! trusted: it cannot find, make, rename or remove anything, and there is nothing it can ask for that gives
//! it another file. [`Service::check_door`] looks at each of its requests before anything else does.

use super::trees::kind_of;
use super::{Code, Service};
use crate::protocol::{
    ERR_DENIED, ERR_GRANTS_FULL, ERR_INTERNAL, ERR_LOST, ERR_MALFORMED, ERR_NOT_FOUND, RIGHT_READ,
    RIGHT_WRITE, TREE_MAP, TREE_MODIFIED, TREE_PAGES, TREE_PERMISSIONS, TREE_READ,
    TREE_READ_SHARED, TREE_SIZE, TREE_STAT, TREE_WRITE, TREE_WRITE_SHARED,
};
use alloc::collections::BTreeMap;
use tfs::dev::BlockDevice;
use tfs::fs::ObjKind;

/// Of one tree, which is a limit for the memory of this server.
pub const MAX_DOORS: usize = 256;
/// Behind all doors of one tree, counted once for each door.
pub const MAX_DOOR_FILES: usize = 16384;

/// The doors of one tree: what each leads to, and with which rights (`RIGHT_*`).
#[derive(Default)]
pub struct Doors {
    list: BTreeMap<u64, BTreeMap<u64, u8>>,
    /// Never used again, so that an old capability does not lead through a new door.
    last: u64,
}

impl<D: BlockDevice> Service<D> {
    /// `TREE_DOOR` from the client of tree `id`: a door that leads nowhere yet. Its number is the badge of the
    /// capability for it, and is not 0.
    #[allow(dead_code)] // the installer, which shares this file, serves nobody
    pub fn open_door(&mut self, id: usize) -> Result<u64, Code> {
        let doors = &mut self.tree(id)?.doors;
        if doors.list.len() >= MAX_DOORS {
            return Err(ERR_GRANTS_FULL);
        }
        doors.last = doors.last.checked_add(1).ok_or(ERR_GRANTS_FULL)?;
        doors.list.insert(doors.last, BTreeMap::new());
        Ok(doors.last)
    }

    /// `TREE_CLOSE_DOOR`.
    pub fn close_door(&mut self, id: usize, door: u64) -> Result<(), Code> {
        let closed = self.tree(id)?.doors.list.remove(&door);
        closed.map(drop).ok_or(ERR_NOT_FOUND)
    }

    /// `TREE_DOOR_FILE`: from now on `door` leads to `file` with these rights and no others.
    pub(super) fn set_door_file(
        &mut self,
        id: usize,
        door: u64,
        file: u64,
        rights: u8,
    ) -> Result<(), Code> {
        if rights & !(RIGHT_READ | RIGHT_WRITE) != 0 {
            return Err(ERR_MALFORMED);
        }
        if rights & RIGHT_WRITE != 0 {
            self.may_change(id)?;
        }
        if rights != 0 {
            self.trees.holds(id, file)?;
            // A folder leads to other files.
            if kind_of(self, file)? != ObjKind::File {
                return Err(ERR_DENIED);
            }
        }
        let doors = &mut self.tree(id)?.doors;
        let files: usize = doors.list.values().map(BTreeMap::len).sum();
        let files_here = doors.list.get_mut(&door).ok_or(ERR_NOT_FOUND)?;
        if rights == 0 {
            files_here.remove(&file);
        } else if files < MAX_DOOR_FILES || files_here.contains_key(&file) {
            files_here.insert(file, rights);
        } else {
            return Err(ERR_GRANTS_FULL);
        }
        Ok(())
    }

    /// Whether a request that came through `door` may be answered as if it came from the client of tree `id`.
    pub fn check_door(&self, id: usize, door: u64, op: u32, payload: &[u8]) -> Result<(), Code> {
        let tree = self.trees.list.get(&id).ok_or(ERR_INTERNAL)?;
        if tree.lost {
            return Err(ERR_LOST);
        }
        let needed = match op {
            TREE_STAT => 0,
            TREE_READ | TREE_READ_SHARED | TREE_PAGES => RIGHT_READ,
            TREE_WRITE | TREE_WRITE_SHARED | TREE_SIZE | TREE_PERMISSIONS | TREE_MODIFIED => {
                RIGHT_WRITE
            }
            // Memory that can be written can also be read.
            TREE_MAP if payload.get(16) == Some(&1) => RIGHT_READ | RIGHT_WRITE,
            TREE_MAP => RIGHT_READ,
            _ => return Err(ERR_DENIED),
        };
        let file = payload.first_chunk().ok_or(ERR_MALFORMED)?;
        let file = u64::from_le_bytes(*file);
        let files = tree.doors.list.get(&door).ok_or(ERR_DENIED)?;
        // The same answer for a file that is there and one that is not.
        let rights = files.get(&file).ok_or(ERR_DENIED)?;
        if rights & needed != needed {
            return Err(ERR_DENIED);
        }
        // The client may have let go of it.
        self.trees.holds(id, file).map_err(|_| ERR_DENIED)
    }
}
