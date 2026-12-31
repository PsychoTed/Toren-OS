// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files that the user picked, for a Linux app (ADR-0065, step 9). They appear in a folder of the app's own tree that is not
//! on the disk: `/picked/<number>/<name>`. All processes of an app have that tree, so none needs a capability more.
//!
//! The grant decides, at every request. So a file that is taken back is gone at once, also for a program that has it open,
//! and one that the user picked to be read is never written. Only what a program had mapped before stays in its memory. And
//! the file does not get a name on the disk where the app has its own files, which would last longer than the grant.

use super::objects::Grants;
use super::trees::{Fields, put, put_entry, put_numbers};
use super::{Code, Service, code};
use crate::protocol::{
    ERR_DENIED, ERR_EXISTS, ERR_GRANTS_FULL, ERR_INTERNAL, ERR_IS_A_DIRECTORY, ERR_LOST,
    ERR_MALFORMED, ERR_NOT_FOUND, ERR_REVOKED, FIRST_OFF_DISK, KIND_DIR, KIND_FILE, PICKED,
    RIGHT_WRITE, TREE_ADD_NAME, TREE_CLOSE_DOOR, TREE_DOOR, TREE_DOOR_FILE, TREE_HOLD, TREE_LIST,
    TREE_LOOKUP, TREE_MAKE_ROOM, TREE_MAP, TREE_MODIFIED, TREE_PAGES, TREE_PICKS, TREE_READ,
    TREE_READ_SHARED, TREE_RELEASE, TREE_RENAME, TREE_SIZE, TREE_SPACE, TREE_STAT, TREE_SYNC,
    TREE_WALK, TREE_WRITE, TREE_WRITE_SHARED,
};
use alloc::collections::BTreeMap;
use alloc::string::ToString;
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use tfs::fs::ObjKind;

/// The number of the folder with the picks, and after it those of the folders in it. The disk's objects count up from 1.
const FOLDER: u64 = FIRST_OFF_DISK;
/// One for the desktop's worker, which brings files that an app is started with, and one for the app's own service.
const MAX_KEYS: usize = 2;
/// Picks of one app while it runs.
pub const MAX_PICKS: usize = 4096;

/// One app's picks.
pub(super) struct Picks {
    /// Only who knows one can bring files here.
    keys: Vec<[u8; 16]>,
    /// What is in each folder: the file, and its name when it was picked.
    folders: Vec<(u64, Vec<u8>)>,
    /// The grants of each file, the latest last: the user can pick one twice, once to be read and once to be written. One
    /// without grants stays here, or it would count as a file of the app's own.
    files: BTreeMap<u64, Vec<u64>>,
    /// Whether the client may write each, as it could be told last, and `Grants::changes` then.
    told: BTreeMap<u64, Option<bool>>,
    told_at: Option<u64>,
}

impl Picks {
    /// Whether it is one of those that are not on the disk.
    pub(super) fn is_folder(node: u64) -> bool {
        node >= FOLDER
    }

    /// See [`Service::is_writable`].
    fn is_writable(&self, grants: &Grants, file: u64) -> Option<bool> {
        let badges = self.files.get(&file)?.iter();
        let mut found = badges.rev().filter_map(|badge| grants.file(*badge));
        found.next().map(|(_, _, write)| write)
    }

    /// The files where that is another than the last time.
    pub(super) fn changed(&mut self, grants: &Grants) -> Vec<u64> {
        if self.told_at.replace(grants.changes) == Some(grants.changes) {
            return Vec::new();
        }
        let files = self.files.keys();
        let now = files.map(|file| (*file, self.is_writable(grants, *file)));
        let now: BTreeMap<_, _> = now.collect();
        let is_new = |(file, now): &(&u64, &Option<bool>)| self.told.get(file) != Some(now);
        let changed = now.iter().filter(is_new).map(|(file, _)| *file).collect();
        self.told = now;
        changed
    }
}

impl<D: BlockDevice> Service<D> {
    /// `TREE_PICKS` from the client of tree `id`.
    pub(super) fn start_picks(&mut self, id: usize, key: &[u8]) -> Result<(), Code> {
        let key = *key.as_array().ok_or(ERR_MALFORMED)?;
        let mut picks = self.trees.list.values().filter_map(|t| t.picks.as_ref());
        if picks.any(|picks| picks.keys.contains(&key)) {
            return Err(ERR_EXISTS);
        }
        let tree = self.tree(id)?;
        // The folder [`PICKED`] comes.
        tree.tell(tree.root);
        let picks = &mut tree.picks;
        match picks {
            Some(picks) if picks.keys.len() >= MAX_KEYS => return Err(ERR_EXISTS),
            Some(picks) => picks.keys.push(key),
            None => {
                *picks = Some(Picks {
                    keys: [key].into(),
                    folders: Vec::new(),
                    files: BTreeMap::new(),
                    told: BTreeMap::new(),
                    told_at: None,
                });
            }
        }
        Ok(())
    }

    /// `PICKED_FILE` through the grant `badge`. Returns the number of the folder that has the file, and
    /// its name.
    pub(super) fn add_pick(&mut self, badge: u64, key: &[u8]) -> Result<(u32, Vec<u8>), Code> {
        let (file, name, _) = self.grants.file(badge).ok_or(ERR_REVOKED)?;
        let name = name.to_vec();
        let (fs, vol) = self.fs()?;
        // A folder leads to other files.
        if fs.stat(vol, file).map_err(code)?.kind != ObjKind::File {
            return Err(ERR_IS_A_DIRECTORY);
        }
        let mut picks = self
            .trees
            .list
            .values_mut()
            .filter_map(|t| t.picks.as_mut());
        let picks = picks
            .find(|picks| picks.keys.iter().any(|own| own[..] == *key))
            .ok_or(ERR_NOT_FOUND)?;
        let folder = match picks
            .folders
            .iter()
            .position(|f| *f == (file, name.clone()))
        {
            Some(folder) => folder,
            None if picks.folders.len() >= MAX_PICKS => return Err(ERR_GRANTS_FULL),
            None => {
                picks.folders.push((file, name.clone()));
                picks.folders.len() - 1
            }
        };
        let grants = picks.files.entry(file).or_default();
        grants.retain(|grant| self.grants.has(*grant) && *grant != badge);
        grants.push(badge);
        picks.told_at = None;
        let number = u32::try_from(folder + 1).map_err(|_| ERR_INTERNAL)?;
        Ok((number, name))
    }

    /// Whether `file` is there to be written, or only to be read: what the user said last counts. `None`: its grants are gone.
    fn is_writable(&self, picks: &Picks, file: u64) -> Option<bool> {
        picks.is_writable(&self.grants, file)
    }

    /// Whether the client of tree `id` may ask for this, or through `door` one that has only a part of it.
    pub fn check(&self, id: usize, door: Option<u64>, op: u32, payload: &[u8]) -> Result<(), Code> {
        if let Some(door) = door {
            self.check_door(id, door, op, payload)?;
        }
        let tree = self.trees.list.get(&id).ok_or(ERR_INTERNAL)?;
        if tree.lost {
            return Err(ERR_LOST);
        }
        if let Some(home) = &tree.home {
            home.check(tree.root, op, payload)?;
        }
        let Some(picks) = &tree.picks else {
            return Ok(());
        };
        let number = |at: usize| {
            let bytes = payload.get(at..)?.first_chunk()?;
            Some(u64::from_le_bytes(*bytes))
        };
        // Whatever is too short is refused later.
        let first = number(0).unwrap_or(0);
        let second = number(8).unwrap_or(0);
        let node = match op {
            // They are about no file, or give something back.
            TREE_SYNC | TREE_SPACE | TREE_MAKE_ROOM | TREE_DOOR | TREE_CLOSE_DOOR | TREE_PICKS
            | TREE_RELEASE => {
                return Ok(());
            }
            TREE_DOOR_FILE => second,
            // The other folder. A picked file gets no name beside the app's own, and none of those come here.
            TREE_ADD_NAME | TREE_RENAME if Picks::is_folder(second) => return Err(ERR_DENIED),
            _ => first,
        };
        if Picks::is_folder(node) {
            return match op {
                TREE_STAT | TREE_LOOKUP | TREE_WALK | TREE_LIST | TREE_HOLD => Ok(()),
                _ => Err(ERR_DENIED),
            };
        }
        if !picks.files.contains_key(&node) {
            return Ok(());
        }
        let third = payload.get(16).copied().unwrap_or(0);
        let write = match op {
            TREE_STAT | TREE_HOLD | TREE_READ | TREE_READ_SHARED | TREE_PAGES => false,
            TREE_WRITE | TREE_WRITE_SHARED | TREE_SIZE | TREE_MODIFIED => true,
            TREE_MAP => third == 1,
            // To close it is always possible.
            TREE_DOOR_FILE if third == 0 => return Ok(()),
            TREE_DOOR_FILE => third & RIGHT_WRITE != 0,
            _ => return Err(ERR_DENIED),
        };
        match self.is_writable(picks, node) {
            None => Err(ERR_REVOKED),
            Some(false) if write => Err(ERR_DENIED),
            Some(_) => Ok(()),
        }
    }

    /// The permissions that a program sees on a picked file. `None`: `node` is not one.
    pub(super) fn picked_permissions(&self, id: usize, node: u64) -> Option<u16> {
        let picks = self.trees.list.get(&id)?.picks.as_ref()?;
        picks.files.get(&node)?;
        Some(match self.is_writable(picks, node) {
            Some(true) => 0o644,
            _ => 0o444,
        })
    }

    /// Answer a request about the folders that are not on the disk. `None`: it is about something else.
    pub(super) fn picks_request(
        &mut self,
        id: usize,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Option<Result<usize, Code>> {
        // The others do not begin with a node, or were refused.
        if ![TREE_STAT, TREE_LOOKUP, TREE_LIST, TREE_HOLD, TREE_RELEASE].contains(&op) {
            return None;
        }
        let mut fields = Fields(payload);
        let node = fields.u64().ok()?;
        let tree = self.trees.list.get(&id)?;
        tree.picks.as_ref()?;
        match op {
            TREE_LOOKUP => self.find_pick(id, node, fields.0, out),
            _ if Picks::is_folder(node) => Some(self.in_picks(id, op, node, fields, out)),
            _ => None,
        }
    }

    /// `TREE_LOOKUP` in a folder that is not on the disk, or for the first of them. `None`: it is about something else.
    pub(super) fn find_pick(
        &mut self,
        id: usize,
        folder: u64,
        name: &[u8],
        out: &mut [u8],
    ) -> Option<Result<usize, Code>> {
        let tree = self.trees.list.get(&id)?;
        tree.picks.as_ref()?;
        if folder == tree.root && name == PICKED {
            return Some(put_folder(FOLDER, out));
        }
        Picks::is_folder(folder).then(|| self.in_picks(id, TREE_LOOKUP, folder, Fields(name), out))
    }

    fn in_picks(
        &mut self,
        id: usize,
        op: u32,
        node: u64,
        mut fields: Fields<'_>,
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let picks = self.trees.list.get(&id).and_then(|t| t.picks.as_ref());
        let picks = picks.ok_or(ERR_INTERNAL)?;
        // One whose file was taken back is empty for good, and is not shown.
        let folder = |number: u64| {
            let (file, name) = picks
                .folders
                .get(usize::try_from(number).ok()?.checked_sub(1)?)?;
            self.is_writable(picks, *file).map(|_| (*file, &name[..]))
        };
        let inside = match node - FOLDER {
            0 => None,
            number => Some(folder(number).ok_or(ERR_NOT_FOUND)?),
        };
        match op {
            TREE_HOLD | TREE_RELEASE => fields.end().map(|()| 0),
            TREE_STAT => fields.end().and_then(|()| put_folder(node, out)),
            TREE_LOOKUP => match inside {
                Some((file, name)) if name == fields.0 => self.found(id, file, out),
                Some(_) => Err(ERR_NOT_FOUND),
                None => {
                    let number = core::str::from_utf8(fields.0).ok();
                    let number = number.and_then(|text| text.parse::<u64>().ok());
                    let is_it =
                        |n: &u64| folder(*n).is_some() && n.to_string().as_bytes() == fields.0;
                    let number = number.filter(is_it).ok_or(ERR_NOT_FOUND)?;
                    put_folder(FOLDER + number, out)
                }
            },
            TREE_LIST => {
                let start = u32::from_le_bytes(fields.take()?) as usize;
                fields.end()?;
                let entries: Vec<(u64, u8, Vec<u8>)> = match inside {
                    Some((file, name)) => Vec::from([(file, KIND_FILE, name.to_vec())]),
                    None => (1..=picks.folders.len() as u64)
                        .filter(|number| folder(*number).is_some())
                        .map(|number| (FOLDER + number, KIND_DIR, number.to_string().into()))
                        .collect(),
                };
                let mut at = put(out, 0, &(entries.len() as u32).to_le_bytes())?;
                for (node, kind, name) in entries.iter().skip(start) {
                    match put_entry(out, at, *node, *kind, name)? {
                        Some(end) => at = end,
                        None => break,
                    }
                }
                Ok(at)
            }
            _ => Err(ERR_DENIED),
        }
    }
}

fn put_folder(node: u64, out: &mut [u8]) -> Result<usize, Code> {
    put_numbers(out, node, 0, 0, 1, 0o555, KIND_DIR)
}
