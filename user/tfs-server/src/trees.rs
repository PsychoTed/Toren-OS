// SPDX-License-Identifier: MIT OR Apache-2.0
//! Folders served to clients that use files as Linux programs do (`TREE_*` in the protocol): by object
//! number, with partial writes, links, permissions, and files that stay while they are open.
//!
//! **What a client reaches.** Object numbers are easy to guess, so a request may only name objects
//! that this client found from its folder down ([`Tree::knows`]). Nothing protected is ever below such a
//! folder ([`access::check_tree`]).
//!
//! **When changes are saved.** One commit per request, as for the other clients, would make each small
//! write cost several flushes of the disk. Changes from here therefore wait in TFS's open transaction, for
//! at most [`SAVE_AFTER_NS`] and [`SAVE_AFTER_BYTES`]. There is only one transaction for everybody, and a
//! request that fails can drop it. So [`Service::settle`] saves what waits before anybody else changes
//! something, and nobody can lose the changes of others. When saving fails, or a failed request here has
//! dropped what waited, the clients were told that changes were done which are gone, and new objects may
//! get the numbers of lost ones. Every tree then ends: all its requests fail with `ERR_LOST`.

use super::doors::Doors;
use super::kept::Kept;
use super::mapped::Mapped;
use super::picked::Picks;
use super::{Code, Service, code};
use crate::access::{self, UNLINKED_ROOT};
use crate::protocol::{
    APPEND, ERR_BUSY, ERR_DENIED, ERR_GRANTS_FULL, ERR_INTERNAL, ERR_LOST, ERR_MALFORMED,
    ERR_NOT_A_DIRECTORY, ERR_NOT_FOUND, FAILURE, KIND_DIR, KIND_FILE, KIND_LINK, KIND_SOCKET,
    META_SIZE, NO_PERMISSIONS, TREE_ADD_NAME, TREE_CLOSE_DOOR, TREE_CREATE, TREE_CREATE_LINK,
    TREE_DOOR_FILE, TREE_HOLD, TREE_IN_USE, TREE_LIST, TREE_LOOKUP, TREE_MODIFIED,
    TREE_PERMISSIONS, TREE_PICKS, TREE_READ, TREE_READ_LINK, TREE_RELEASE, TREE_REMOVE,
    TREE_RENAME, TREE_SIZE, TREE_SPACE, TREE_STAT, TREE_SYNC, TREE_WALK, TREE_WRITE,
};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use tfs::format::BLOCK_SIZE;
use tfs::fs::{DirEntry, FsError, Inode, ObjKind, ROOT_OBJ};

/// Trees served at once: an installed app has four.
pub const MAX_TREES: usize = 24;
/// Objects that one client can hold.
const MAX_HELD: usize = 4096;
/// Objects that are known without being held: the ones that were used last. The client looks a path up again for each use, or
/// uses the same folder again and again.
const MAX_RECENT: usize = 4096;
/// Sockets with names.
const MAX_SOCKETS: usize = 4096;
/// The file in [`UNLINKED_ROOT`] with the numbers of the sockets, 8 bytes each. Programs leave their
/// sockets behind when they are ended, and the next ones look whether it is a socket that is in the way.
const SOCKETS: &[u8] = b"sockets";
/// The longest that a change waits.
pub const SAVE_AFTER_NS: u64 = 1_000_000_000;
/// The most that waits, which is memory of this server.
pub(super) const SAVE_AFTER_BYTES: u64 = 4 << 20;
/// What a request counts for besides its data: the parts of the tree that it changes.
const REQUEST_BYTES: u64 = 4096;

#[derive(Default)]
pub(super) struct Tree {
    /// The folder.
    pub(super) root: u64,
    /// From `TREE_TO_READ`.
    only_to_read: bool,
    /// Of an app, once it asked for them.
    pub(super) picks: Option<Picks>,
    held: BTreeSet<u64>,
    /// Folders that were removed while they were held, as they were.
    gone: BTreeMap<u64, Inode>,
    recent: VecDeque<u64>,
    pub(super) lost: bool,
    pub(super) doors: Doors,
}

#[derive(Default)]
pub struct Trees {
    pub(super) list: BTreeMap<usize, Tree>,
    /// Files without a name that some client holds.
    unlinked: BTreeSet<u64>,
    /// Files that are sockets, as [`SOCKETS`] says too after each save. For all others they are empty files.
    sockets: BTreeSet<u64>,
    /// Whether [`SOCKETS`] is out of date.
    sockets_changed: bool,
    /// When the oldest change was made that is not saved, and how many bytes wait.
    waiting: Option<(u64, u64)>,
    pub(super) mapped: Mapped,
    pub(super) kept: Kept,
}

impl Trees {
    /// Whether the client of tree `id` holds `node`.
    pub(super) fn holds(&self, id: usize, node: u64) -> Result<(), Code> {
        let tree = self.list.get(&id).ok_or(ERR_INTERNAL)?;
        if tree.lost {
            return Err(ERR_LOST);
        }
        if tree.held.contains(&node) {
            Ok(())
        } else {
            Err(ERR_NOT_FOUND)
        }
    }

    fn forget_socket(&mut self, obj: u64) {
        self.sockets_changed |= self.sockets.remove(&obj);
    }

    #[cfg(test)]
    pub(super) fn sockets(&self) -> Vec<u64> {
        self.sockets.iter().copied().collect()
    }

    pub(super) fn is_unlinked(&self, file: u64) -> bool {
        self.unlinked.contains(&file)
    }

    /// `bytes` more wait to be saved, since `now_ns`. Returns how many that is.
    pub(super) fn wait(&mut self, now_ns: u64, bytes: u64) -> u64 {
        let (_, waiting) = self.waiting.get_or_insert((now_ns, 0));
        *waiting = waiting.saturating_add(bytes).saturating_add(REQUEST_BYTES);
        *waiting
    }
}

impl Tree {
    /// Whether the client may name it. One that is used is not forgotten for the next half of [`MAX_RECENT`].
    fn uses(&mut self, node: u64) -> bool {
        if node == self.root || self.held.contains(&node) {
            return true;
        }
        let Some(at) = self.recent.iter().rposition(|n| *n == node) else {
            return false;
        };
        if at < self.recent.len() / 2 {
            self.recent.remove(at);
            self.recent.push_back(node);
        }
        true
    }

    fn learn(&mut self, node: u64) {
        if !self.uses(node) {
            if self.recent.len() >= MAX_RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back(node);
        }
    }

    fn forget(&mut self, node: u64) {
        self.recent.retain(|n| *n != node);
    }
}

/// A request's payload, read from the front.
pub(super) struct Fields<'a>(pub(super) &'a [u8]);

impl<'a> Fields<'a> {
    pub(super) fn take<const N: usize>(&mut self) -> Result<[u8; N], Code> {
        let (first, rest) = self.0.split_first_chunk().ok_or(ERR_MALFORMED)?;
        self.0 = rest;
        Ok(*first)
    }

    pub(super) fn u64(&mut self) -> Result<u64, Code> {
        self.take().map(u64::from_le_bytes)
    }

    fn u16(&mut self) -> Result<u16, Code> {
        self.take().map(u16::from_le_bytes)
    }

    /// `u8` length, and that many bytes.
    fn counted(&mut self) -> Result<&'a [u8], Code> {
        let [len] = self.take()?;
        let (first, rest) = self.0.split_at_checked(len.into()).ok_or(ERR_MALFORMED)?;
        self.0 = rest;
        Ok(first)
    }

    pub(super) fn end(&self) -> Result<(), Code> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ERR_MALFORMED)
        }
    }
}

fn kind_byte(kind: ObjKind, is_socket: bool) -> u8 {
    match kind {
        ObjKind::File if is_socket => KIND_SOCKET,
        ObjKind::File => KIND_FILE,
        ObjKind::Dir => KIND_DIR,
        ObjKind::Symlink => KIND_LINK,
    }
}

pub(super) fn put(out: &mut [u8], at: usize, bytes: &[u8]) -> Result<usize, Code> {
    let end = at + bytes.len();
    let room = out.get_mut(at..end).ok_or(ERR_INTERNAL)?;
    room.copy_from_slice(bytes);
    Ok(end)
}

fn put_meta(out: &mut [u8], node: u64, inode: &Inode, is_socket: bool) -> Result<usize, Code> {
    let permissions = inode.permissions.unwrap_or(NO_PERMISSIONS);
    let kind = kind_byte(inode.kind, is_socket);
    put_numbers(
        out,
        node,
        inode.size,
        inode.mtime_ns,
        inode.nlink,
        permissions,
        kind,
    )
}

/// Where `META` has the kind.
const META_KIND: usize = 30;

/// `META`.
pub(super) fn put_numbers(
    out: &mut [u8],
    node: u64,
    size: u64,
    modified: u64,
    links: u32,
    permissions: u16,
    kind: u8,
) -> Result<usize, Code> {
    let mut b = [0; META_SIZE];
    b[..8].copy_from_slice(&node.to_le_bytes());
    b[8..16].copy_from_slice(&size.to_le_bytes());
    b[16..24].copy_from_slice(&modified.to_le_bytes());
    b[24..28].copy_from_slice(&links.to_le_bytes());
    b[28..30].copy_from_slice(&permissions.to_le_bytes());
    b[META_KIND] = kind;
    put(out, 0, &b)
}

/// One entry of a list. `None`: there is no room for it.
pub(super) fn put_entry(
    out: &mut [u8],
    at: usize,
    node: u64,
    kind: u8,
    name: &[u8],
) -> Result<Option<usize>, Code> {
    if at + 10 + name.len() > out.len() {
        return Ok(None);
    }
    let len = u8::try_from(name.len()).map_err(|_| ERR_INTERNAL)?;
    let at = put(out, at, &node.to_le_bytes())?;
    let at = put(out, at, &[kind, len])?;
    put(out, at, name).map(Some)
}

pub(super) fn kind_of<D: BlockDevice>(
    service: &mut Service<D>,
    node: u64,
) -> Result<ObjKind, Code> {
    let (fs, vol) = service.fs()?;
    Ok(fs.stat(vol, node).map_err(code)?.kind)
}

/// The name of an object in [`UNLINKED_ROOT`].
fn unlinked_name(obj: u64) -> [u8; 16] {
    let digit = |i: usize| b"0123456789abcdef"[(obj >> (60 - 4 * i)) as usize & 15];
    core::array::from_fn(digit)
}

impl<D: BlockDevice> Service<D> {
    /// `TREE`, or `TREE_TO_READ` if `only_to_read`: serve the folder at `path` as tree `id`, which is not in use. Returns its
    /// number.
    pub fn open_tree(
        &mut self,
        id: usize,
        path: &[u8],
        now_ns: u64,
        only_to_read: bool,
    ) -> Result<u64, Code> {
        access::check_tree(super::path(path)?)?;
        if self.trees.list.len() >= MAX_TREES || self.trees.list.contains_key(&id) {
            return Err(ERR_GRANTS_FULL);
        }
        self.settle();
        let (fs, vol) = self.fs()?;
        fs.set_time(now_ns);
        let root = fs.resolve(vol, path).map_err(code)?;
        if fs.stat(vol, root).map_err(code)?.kind != ObjKind::Dir {
            return Err(ERR_NOT_A_DIRECTORY);
        }
        // Two that install at once would remove what the other has not finished.
        let is_apps = fs.resolve(vol, access::INSTALLED_ROOT) == Ok(root);
        if is_apps && self.trees.list.values().any(|tree| tree.root == root) {
            return Err(ERR_BUSY);
        }
        // Made now, so that removing a file later needs no room for it.
        let made = self.unlinked_folder(true).map(drop);
        self.finish(made)?;
        let tree = Tree {
            root,
            only_to_read,
            ..Tree::default()
        };
        self.trees.list.insert(id, tree);
        Ok(root)
    }

    /// The tree `id`, unless its changes were lost.
    pub(super) fn tree(&mut self, id: usize) -> Result<&mut Tree, Code> {
        let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
        if tree.lost { Err(ERR_LOST) } else { Ok(tree) }
    }

    /// Whether the client of tree `id` may change anything.
    pub(super) fn may_change(&mut self, id: usize) -> Result<(), Code> {
        if self.tree(id)?.only_to_read {
            return Err(ERR_DENIED);
        }
        Ok(())
    }

    /// The client of tree `id` is gone.
    pub fn close_tree(&mut self, id: usize) {
        self.forget_read();
        self.trees.kept.close(id);
        if let Some(tree) = self.trees.list.remove(&id) {
            for node in tree.held {
                // Nobody is left to tell.
                let _ = self.let_go(node);
                // If it cannot be removed now, the next mount does it.
                if matches!(self.drop_unlinked(node), Ok(true)) {
                    self.trees.waiting.get_or_insert((0, 0));
                }
            }
        }
        let _ = self.save();
    }

    /// Whether changes wait to be saved.
    pub fn is_waiting(&self) -> bool {
        self.trees.waiting.is_some()
    }

    /// Save what waits, and what programs changed in files that they map.
    pub fn save(&mut self) -> Result<(), Code> {
        let collected = self.collect();
        self.commit_waiting().and(collected)
    }

    pub(super) fn commit_waiting(&mut self) -> Result<(), Code> {
        if self.trees.waiting.take().is_none() {
            return Ok(());
        }
        if self.trees.sockets_changed {
            // Without room for it they are ordinary files after a restart.
            self.trees.sockets_changed = self.write_sockets().is_err();
        }
        let (fs, _) = self.fs()?;
        fs.commit().map(drop).map_err(|e| {
            self.lose();
            code(e)
        })
    }

    /// Before somebody else changes something: a failure of theirs drops only their own change.
    pub(super) fn settle(&mut self) {
        self.forget_read();
        // Those who lose something are told in their next request.
        let _ = self.save();
    }

    /// Changes that the clients count on are gone.
    pub(super) fn lose(&mut self) {
        self.drop_changes();
        self.trees.waiting = None;
        self.trees.mapped.clear();
        for tree in self.trees.list.values_mut() {
            *tree = Tree {
                lost: true,
                ..Tree::default()
            };
        }
        self.clean_up();
    }

    /// After a mount, or when changes were lost. What cannot be done only takes room.
    pub(super) fn clean_up(&mut self) {
        let _ = self.empty_unlinked();
        self.trees.sockets_changed = false;
        self.trees.sockets = self.read_sockets().unwrap_or_default();
    }

    fn read_sockets(&mut self) -> Result<BTreeSet<u64>, FsError> {
        let folder = self.unlinked_folder(false)?.ok_or(FsError::NoSuchName)?;
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let file = fs
            .lookup(vol, folder, SOCKETS)?
            .ok_or(FsError::NoSuchName)?;
        let list = fs.read(vol, file.obj, 0, MAX_SOCKETS * 8)?;
        let numbers = list.as_chunks().0.iter().map(|n| u64::from_le_bytes(*n));
        // Somebody else may have removed one, or written to it.
        let is_socket = |obj: &u64| {
            fs.stat(vol, *obj)
                .is_ok_and(|inode| inode.kind == ObjKind::File && inode.size == 0)
        };
        Ok(numbers.filter(is_socket).collect())
    }

    fn write_sockets(&mut self) -> Result<(), FsError> {
        let folder = self.unlinked_folder(true)?.ok_or(FsError::NoSuchName)?;
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let file = match fs.lookup(vol, folder, SOCKETS)? {
            Some(entry) => entry.obj,
            None => fs.create_at(vol, folder, SOCKETS, None)?,
        };
        let list: Vec<u8> = self
            .trees
            .sockets
            .iter()
            .flat_map(|obj| obj.to_le_bytes())
            .collect();
        fs.write(vol, file, 0, &list)?;
        fs.truncate(vol, file, list.len() as u64)
    }

    /// [`UNLINKED_ROOT`]'s object, if it exists or is to be created.
    fn unlinked_folder(&mut self, create: bool) -> Result<Option<u64>, FsError> {
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let mut at = ROOT_OBJ;
        for name in UNLINKED_ROOT.split(|b| *b == b'/').skip(1) {
            at = match fs.lookup(vol, at, name)? {
                Some(DirEntry {
                    kind: ObjKind::Dir,
                    obj,
                    ..
                }) => obj,
                Some(entry) => return Err(FsError::NotADirectory { obj: entry.obj }),
                None if create => fs.mkdir(vol, at, name)?,
                None => return Ok(None),
            };
        }
        Ok(Some(at))
    }

    /// Remove every file that nobody can hold any more.
    pub(super) fn empty_unlinked(&mut self) -> Result<(), FsError> {
        self.trees.unlinked.clear();
        let Some(folder) = self.unlinked_folder(false)? else {
            return Ok(());
        };
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Ok(());
        };
        let mut entries = fs.read_dir(vol, folder)?;
        entries.retain(|entry| entry.name != SOCKETS);
        if entries.is_empty() {
            return Ok(());
        }
        let removed = entries
            .iter()
            .try_for_each(|entry| fs.unlink(vol, folder, &entry.name));
        let done = removed.and_then(|()| fs.commit().map(drop));
        if done.is_err() {
            self.drop_changes();
        }
        done
    }

    /// After a client let go of `obj`: remove it if it has no name and nobody else holds it. Whether
    /// it did.
    fn drop_unlinked(&mut self, obj: u64) -> Result<bool, FsError> {
        if !self.trees.unlinked.contains(&obj) || self.is_held(obj) {
            return Ok(false);
        }
        let folder = self.unlinked_folder(false)?.ok_or(FsError::NoSuchName)?;
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        fs.unlink(vol, folder, &unlinked_name(obj))?;
        self.trees.unlinked.remove(&obj);
        self.trees.kept.forget(obj);
        self.trees.forget_socket(obj);
        Ok(true)
    }

    pub(super) fn is_held(&self, obj: u64) -> bool {
        self.trees.list.values().any(|t| t.held.contains(&obj))
    }

    /// Remove the name `name` of `obj`, a file or a link. If that was the last and some client holds
    /// it, it moves to [`UNLINKED_ROOT`].
    pub(super) fn unlink(&mut self, dir: u64, name: &[u8], obj: u64) -> Result<(), FsError> {
        let folder = if self.is_held(obj) {
            self.unlinked_folder(false)?
        } else {
            None
        };
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        match folder {
            Some(folder) if fs.stat(vol, obj)?.nlink == 1 => {
                fs.rename(vol, dir, name, folder, &unlinked_name(obj))?;
                self.trees.unlinked.insert(obj);
                Ok(())
            }
            _ => {
                let last = fs.stat(vol, obj)?.nlink == 1;
                fs.unlink(vol, dir, name)?;
                if last {
                    self.trees.kept.forget(obj);
                    self.trees.forget_socket(obj);
                }
                Ok(())
            }
        }
    }

    /// Remove an empty folder. Clients that hold it still see what it was.
    pub(super) fn remove_folder(&mut self, dir: u64, name: &[u8], obj: u64) -> Result<(), FsError> {
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let inode = fs.stat(vol, obj)?;
        fs.rmdir(vol, dir, name)?;
        self.mark_gone(obj, inode);
        Ok(())
    }

    fn mark_gone(&mut self, obj: u64, inode: Inode) {
        for tree in self.trees.list.values_mut() {
            if tree.held.contains(&obj) {
                tree.gone.insert(obj, Inode { nlink: 0, ..inode });
            }
        }
    }

    /// Rename, where a file that is replaced stays for those who hold it.
    pub(super) fn rename_held(
        &mut self,
        from: (u64, &[u8]),
        to: (u64, &[u8]),
    ) -> Result<(), FsError> {
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let source = fs.lookup(vol, from.0, from.1)?.ok_or(FsError::NoSuchName)?;
        let old = fs
            .lookup(vol, to.0, to.1)?
            .filter(|old| old.obj != source.obj);
        let Some(old) = old else {
            return fs.rename(vol, from.0, from.1, to.0, to.1);
        };
        if old.kind == ObjKind::Dir {
            let inode = fs.stat(vol, old.obj)?;
            fs.rename(vol, from.0, from.1, to.0, to.1)?;
            self.mark_gone(old.obj, inode);
            return Ok(());
        }
        // TFS refuses this, and nothing may have changed by then.
        if source.kind == ObjKind::Dir {
            return Err(FsError::NotADirectory { obj: old.obj });
        }
        self.unlink(to.0, to.1, old.obj)?;
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        fs.rename(vol, from.0, from.1, to.0, to.1)
    }

    /// Answer a request of the client of tree `id`.
    pub fn handle_tree(
        &mut self,
        id: usize,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
        now_ns: u64,
    ) -> (u32, usize) {
        match self.tree_request(id, op, payload, out, now_ns) {
            Ok(len) => (op, len),
            Err(code) => {
                let len = put(out, 0, &code.to_le_bytes()).unwrap_or(0);
                (FAILURE, len)
            }
        }
    }

    fn tree_request(
        &mut self,
        id: usize,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
        now_ns: u64,
    ) -> Result<usize, Code> {
        if self.tree(id)?.picks.is_some()
            && let Some(answer) = self.picks_request(id, op, payload, out)
        {
            return answer;
        }
        let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
        let (fs, vol) = (self.fs.as_mut().ok_or(ERR_INTERNAL)?, self.vol);
        fs.set_time(now_ns);
        let mut fields = Fields(payload);
        let has_picks = tree.picks.is_some();
        let mut known = |node: u64| {
            if tree.uses(node) || (has_picks && op == TREE_WALK && Picks::is_folder(node)) {
                Ok(node)
            } else {
                Err(ERR_NOT_FOUND)
            }
        };
        match op {
            TREE_PICKS => return self.start_picks(id, payload).map(|()| 0),
            TREE_SYNC => {
                fields.end()?;
                self.save()?;
                return Ok(0);
            }
            TREE_SPACE => {
                fields.end()?;
                let reserve = fs.pool_reserve();
                let space = fs.tree().space();
                let blocks = [
                    space.region().len,
                    space.free_blocks().saturating_sub(reserve),
                ];
                let [all, free] = blocks.map(|n| (n * BLOCK_SIZE as u64).to_le_bytes());
                return put(out, 0, &all).and_then(|at| put(out, at, &free));
            }
            TREE_IN_USE => {
                let folder = known(fields.u64()?)?;
                fields.end()?;
                let others = self.trees.list.iter().filter(|(other, _)| **other != id);
                let mut used = false;
                for (_, tree) in others {
                    // Its folder and every folder above that. One that was removed is in no other.
                    let mut at = tree.root;
                    while at != folder && at != ROOT_OBJ {
                        let Ok(above) = fs.parent(vol, at) else { break };
                        at = above;
                    }
                    used |= at == folder;
                }
                return put(out, 0, &[u8::from(used)]);
            }
            TREE_DOOR_FILE => {
                let (door, file, [rights]) = (fields.u64()?, fields.u64()?, fields.take()?);
                fields.end()?;
                return self.set_door_file(id, door, file, rights).map(|()| 0);
            }
            TREE_CLOSE_DOOR => {
                let door = fields.u64()?;
                fields.end()?;
                return self.close_door(id, door).map(|()| 0);
            }
            _ => {}
        }
        let node = known(fields.u64()?)?;
        match op {
            TREE_LOOKUP => {
                let entry = fs.lookup(vol, node, fields.0).map_err(code)?;
                let obj = entry.ok_or(ERR_NOT_FOUND)?.obj;
                self.found(id, obj, out)
            }
            TREE_WALK => self.found_on_the_way(id, node, fields.0, out),
            TREE_STAT => {
                fields.end()?;
                self.found(id, node, out)
            }
            TREE_LIST => {
                let start = u32::from_le_bytes(fields.take()?) as usize;
                fields.end()?;
                let mut entries = if tree.gone.contains_key(&node) {
                    Vec::new()
                } else {
                    fs.read_dir(vol, node).map_err(code)?
                };
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                let sockets = &self.trees.sockets;
                let total = u32::try_from(entries.len()).map_err(|_| ERR_INTERNAL)?;
                let mut at = put(out, 0, &total.to_le_bytes())?;
                for e in entries.iter().skip(start) {
                    let kind = kind_byte(e.kind, sockets.contains(&e.obj));
                    match put_entry(out, at, e.obj, kind, &e.name)? {
                        Some(end) => at = end,
                        None => break,
                    }
                }
                Ok(at)
            }
            TREE_READ => {
                let offset = fields.u64()?;
                let len = u32::from_le_bytes(fields.take()?) as usize;
                fields.end()?;
                let len = len.min(out.len());
                self.read_for(id, node, offset, &mut out[..len])
            }
            TREE_READ_LINK => {
                fields.end()?;
                let target = fs.read_link(vol, node).map_err(code)?;
                put(out, 0, &target)
            }
            TREE_HOLD => {
                fields.end()?;
                fs.stat(vol, node).map_err(code)?;
                let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
                if tree.held.len() >= MAX_HELD {
                    return Err(ERR_GRANTS_FULL);
                }
                tree.held.insert(node);
                tree.forget(node);
                Ok(0)
            }
            TREE_RELEASE => {
                fields.end()?;
                let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
                tree.held.remove(&node);
                if tree.gone.remove(&node).is_none() && !self.trees.unlinked.contains(&node) {
                    tree.learn(node);
                }
                let let_go = self.let_go(node);
                match self.drop_unlinked(node) {
                    Ok(false) => {}
                    result => self.changed(result.map(drop), 0, now_ns)?,
                }
                let_go.map(|()| 0)
            }
            _ => self.tree_change(id, op, node, fields, out, now_ns),
        }
    }

    /// Reply with an object's `META`, and let the client use it from now on.
    pub(super) fn found(&mut self, id: usize, obj: u64, out: &mut [u8]) -> Result<usize, Code> {
        let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
        let mut inode = match tree.gone.get(&obj) {
            Some(inode) => *inode,
            None => {
                let fs = self.fs.as_mut().ok_or(ERR_INTERNAL)?;
                fs.stat(self.vol, obj).map_err(code)?
            }
        };
        tree.learn(obj);
        if self.trees.unlinked.contains(&obj) {
            inode.nlink = 0;
        }
        if let Some(permissions) = self.picked_permissions(id, obj) {
            inode.permissions = Some(permissions);
        }
        put_meta(out, obj, &inode, self.trees.sockets.contains(&obj))
    }

    /// [`TREE_WALK`].
    fn found_on_the_way(
        &mut self,
        id: usize,
        from: u64,
        names: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let mut folder = from;
        let mut at = match self.picks_request(id, TREE_STAT, &from.to_le_bytes(), out) {
            Some(found) => found?,
            None => self.found(id, from, out)?,
        };
        for (i, name) in names.split(|byte| *byte == b'/').enumerate() {
            // One byte less than there is, for the end.
            let room = out.len().saturating_sub(1);
            let rest = out.get_mut(at..room).unwrap_or_default();
            let found = match self.find_pick(id, folder, name, rest) {
                Some(found) => found,
                None => {
                    let (fs, vol) = self.fs()?;
                    match fs.lookup(vol, folder, name) {
                        Ok(Some(entry)) => self.found(id, entry.obj, rest),
                        Ok(None) => Err(ERR_NOT_FOUND),
                        Err(e) => Err(code(e)),
                    }
                }
            };
            let len = match found {
                Ok(len) => len,
                Err(ERR_NOT_FOUND) => return put(out, at, &[0]),
                Err(e) if i == 0 => return Err(e),
                Err(_) => break,
            };
            at += len;
            let mut fields = Fields(rest);
            folder = fields.u64()?;
            if rest.get(META_KIND) != Some(&KIND_DIR) {
                break;
            }
        }
        Ok(at)
    }

    fn tree_change(
        &mut self,
        id: usize,
        op: u32,
        node: u64,
        mut fields: Fields<'_>,
        out: &mut [u8],
        now_ns: u64,
    ) -> Result<usize, Code> {
        self.may_change(id)?;
        self.forget_read();
        let (fs, vol) = (self.fs.as_mut().ok_or(ERR_INTERNAL)?, self.vol);
        let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
        let mut bytes = 0;
        // What a write or a new size changed.
        let mut range = None;
        // The new object, or the end of what was written.
        let mut answer = 0;
        let result = match op {
            TREE_WRITE => {
                let mut offset = fields.u64()?;
                let size = fs.stat(vol, node).map_err(code)?.size;
                if offset == APPEND {
                    offset = size;
                }
                bytes = fields.0.len() as u64;
                answer = offset.checked_add(bytes).ok_or(ERR_MALFORMED)?;
                range = Some((size.min(offset), answer));
                fs.write(vol, node, offset, fields.0)
            }
            TREE_SIZE => {
                let size = fields.u64()?;
                fields.end()?;
                let before = fs.stat(vol, node).map_err(code)?.size;
                range = Some((size.min(before), u64::MAX));
                fs.truncate(vol, node, size)
            }
            TREE_CREATE => {
                let [kind] = fields.take()?;
                let permissions = fields.u16()?;
                let name = fields.0;
                if kind == KIND_SOCKET && self.trees.sockets.len() >= MAX_SOCKETS {
                    return Err(ERR_GRANTS_FULL);
                }
                let made = match kind {
                    KIND_FILE | KIND_SOCKET => {
                        fs.create_at(vol, node, name, Some(super::CHUNK_LOG2))
                    }
                    KIND_DIR => fs.mkdir(vol, node, name),
                    _ => return Err(ERR_MALFORMED),
                };
                made.and_then(|obj| {
                    answer = obj;
                    let set = fs.set_permissions(vol, obj, permissions);
                    if set.is_err() && !fs.is_aborted() {
                        match kind {
                            KIND_DIR => fs.rmdir(vol, node, name)?,
                            _ => fs.unlink(vol, node, name)?,
                        }
                    }
                    if set.is_ok() && kind == KIND_SOCKET {
                        self.trees.sockets.insert(obj);
                        self.trees.sockets_changed = true;
                    }
                    set
                })
            }
            TREE_CREATE_LINK => {
                let name = fields.counted()?;
                fs.symlink(vol, node, name, fields.0)
                    .map(|obj| answer = obj)
            }
            TREE_ADD_NAME => {
                let folder = fields.u64()?;
                if !tree.uses(folder) {
                    return Err(ERR_NOT_FOUND);
                }
                // One without a name does not get one again, as on Linux.
                if self.trees.unlinked.contains(&node) {
                    return Err(ERR_NOT_FOUND);
                }
                fs.link(vol, folder, fields.0, node)
            }
            TREE_REMOVE => {
                let entry = fs.lookup(vol, node, fields.0).map_err(code)?;
                let entry = entry.ok_or(ERR_NOT_FOUND)?;
                match entry.kind {
                    ObjKind::Dir => self.remove_folder(node, fields.0, entry.obj),
                    _ => self.unlink(node, fields.0, entry.obj),
                }
            }
            TREE_RENAME => {
                let to = fields.u64()?;
                if !tree.uses(to) {
                    return Err(ERR_NOT_FOUND);
                }
                let name = fields.counted()?;
                self.rename_held((node, name), (to, fields.0))
            }
            TREE_PERMISSIONS => {
                let permissions = fields.u16()?;
                fields.end()?;
                fs.set_permissions(vol, node, permissions)
            }
            TREE_MODIFIED => {
                let time = fields.u64()?;
                fields.end()?;
                fs.set_mtime(vol, node, time)
            }
            _ => return Err(ERR_MALFORMED),
        };
        self.changed(result, bytes, now_ns)?;
        if let Some((from, to)) = range {
            self.reload(node, from, to);
        }
        match op {
            TREE_WRITE => put(out, 0, &answer.to_le_bytes()),
            TREE_CREATE | TREE_CREATE_LINK => self.found(id, answer, out),
            _ => Ok(0),
        }
    }

    /// After a change of a client here: it waits with the others, or is saved with them.
    fn changed(
        &mut self,
        result: Result<(), FsError>,
        bytes: u64,
        now_ns: u64,
    ) -> Result<(), Code> {
        result.map_err(|e| self.failed(e))?;
        let waiting = self.trees.wait(now_ns, bytes);
        let since = self.trees.waiting.map_or(now_ns, |(since, _)| since);
        // The clock may have been set back.
        if waiting >= SAVE_AFTER_BYTES || now_ns.abs_diff(since) >= SAVE_AFTER_NS {
            self.save()?;
        }
        Ok(())
    }

    /// A change of a client here failed, which may have dropped all that waited.
    pub(super) fn failed(&mut self, e: FsError) -> Code {
        if self.fs.as_ref().is_none_or(|fs| fs.is_aborted()) {
            self.lose();
        }
        code(e)
    }
}

#[cfg(test)]
mod tests {
    use super::Tree;

    /// Whoever fills a folder names it for each file, and it is the oldest thing that the server knows of.
    #[test]
    fn a_folder_in_use_is_not_forgotten() {
        let mut tree = Tree::default();
        let (used, unused) = (1, 2);
        tree.learn(used);
        tree.learn(unused);
        for file in 100..5100 {
            tree.learn(file);
            assert!(tree.uses(used), "at {file}");
        }
        assert!(!tree.uses(unused));
    }
}
