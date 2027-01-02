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
//! at most [`Limit::USUAL`], or [`Limit::APPS`] for what the package service does. There is only one transaction for everybody, and a
//! request that fails can drop it. So [`Service::settle`] saves what waits before anybody else changes
//! something, and nobody can lose the changes of others. When saving fails, or a failed request here has
//! dropped what waited, the clients were told that changes were done which are gone, and new objects may
//! get the numbers of lost ones. Every tree then ends: all its requests fail with `ERR_LOST`.

use super::doors::Doors;
use super::home::Home;
use super::kept::{Kept, Reader};
use super::mapped::Mapped;
use super::picked::Picks;
use super::told::Counts;
use super::{Code, Service, code};
use crate::access::{self, UNLINKED_ROOT};
use crate::protocol::{
    APPEND, ERR_BUSY, ERR_DENIED, ERR_GRANTS_FULL, ERR_INTERNAL, ERR_LOST, ERR_MALFORMED,
    ERR_NO_SPACE, ERR_NOT_A_DIRECTORY, ERR_NOT_FOUND, FAILURE, KIND_DIR, KIND_FILE, KIND_LINK,
    KIND_SOCKET, META_SIZE, NO_PERMISSIONS, TREE_ADD_NAME, TREE_CLOSE_DOOR, TREE_CREATE,
    TREE_CREATE_LINK, TREE_DOOR_FILE, TREE_HOLD, TREE_IN_USE, TREE_LIST, TREE_LOOKUP,
    TREE_MAKE_ROOM, TREE_MODIFIED, TREE_PERMISSIONS, TREE_PICKS, TREE_READ, TREE_READ_LINK,
    TREE_RELEASE, TREE_REMOVE, TREE_RENAME, TREE_SIZE, TREE_SPACE, TREE_STAT, TREE_SYNC,
    TREE_TO_READ, TREE_WALK, TREE_WRITE, TREE_WRITE_SHARED,
};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use tfs::format::BLOCK_SIZE;
use tfs::fs::{DirEntry, Fs, FsError, Inode, ObjKind, ROOT_OBJ, VolId};

/// Trees served at once: an installed app has up to six. Only Toren's shell opens any, so no app can take them from the others.
pub const MAX_TREES: usize = 1024;
/// Objects that one client can hold.
const MAX_HELD: usize = 65_536;
/// Objects that are known without being held: the ones that were used last. The client looks a path up again for each use, or
/// uses the same folder again and again.
const MAX_RECENT: usize = if cfg!(test) { 256 } else { 4096 };
/// Sockets with names.
const MAX_SOCKETS: usize = 4096;
/// The file in [`UNLINKED_ROOT`] with the numbers of the sockets, 8 bytes each. Programs leave their
/// sockets behind when they are ended, and the next ones look whether it is a socket that is in the way.
const SOCKETS: &[u8] = b"sockets";

/// So many are for a request without room, even if the last one had none after that either.
const SOME_ROOM: u64 = (256 << 10) / BLOCK_SIZE as u64;

/// How long a change waits, and how many bytes of them, which is memory of this server.
#[derive(Clone, Copy)]
struct Limit {
    ns: u64,
    bytes: u64,
}

impl Limit {
    const USUAL: Limit = Limit {
        ns: 1_000_000_000,
        bytes: 4 << 20,
    };
    /// In [`access::INSTALLED_ROOT`]. Nobody misses the last seconds of an app that was not installed to its end: what there is of
    /// it is removed. The package service says itself when all must be on the disk. A USB stick can need a tenth of a second for
    /// each time, and Firefox with its runtime was saved more than 500 times.
    const APPS: Limit = Limit {
        ns: 10_000_000_000,
        bytes: 16 << 20,
    };
}

/// Changes that are not saved.
#[derive(Clone, Copy)]
struct Waiting {
    /// When the oldest was made.
    since: u64,
    bytes: u64,
    /// The usual one, unless all are of the package service.
    limit: Limit,
}

/// So many blocks that wait to be free are worth saves of their own ([`Service::wants_room`]).
const MUCH_ROOM: u64 = (16 << 20) / BLOCK_SIZE as u64;

/// How much of the files' content one transaction takes away (TFS-029). It remembers every block that it frees,
/// so without a limit the memory would grow with the files. A larger file is removed in steps
/// ([`Service::remove_step`]).
pub(super) const REMOVE_STEP: u64 = 64 << 20;
/// The same on a full disk, where a transaction has little room for its own blocks.
const SMALL_STEP: u64 = 1 << 20;
/// Files that one step removes at most.
const FILES_IN_STEP: usize = 64;
/// What a request counts for besides its data: the parts of the tree that it changes.
const REQUEST_BYTES: u64 = 4096;

#[derive(Default)]
pub(super) struct Tree {
    /// The folder.
    pub(super) root: u64,
    /// From `TREE_TO_READ`.
    only_to_read: bool,
    /// As whose what it reads is kept (`kept.rs`).
    pub(super) reader: Reader,
    /// Whether it is [`access::INSTALLED_ROOT`], for the package service.
    is_apps: bool,
    /// Of an app, once it asked for them.
    pub(super) picks: Option<Picks>,
    /// From `TREE_OF_HOME`.
    pub(super) home: Option<Home>,
    held: BTreeSet<u64>,
    /// Folders that were removed while they were held, as they were.
    gone: BTreeMap<u64, Inode>,
    /// The nodes that were used last, up to half of [`MAX_RECENT`], and those before them.
    recent: BTreeSet<u64>,
    older: BTreeSet<u64>,
    /// From `TREE_COUNTS`.
    pub(super) counts: Option<Box<dyn Counts>>,
    pub(super) lost: bool,
    pub(super) doors: Doors,
}

#[derive(Default)]
pub struct Trees {
    pub(super) list: BTreeMap<usize, Tree>,
    /// Files without a name that some client holds.
    unlinked: BTreeSet<u64>,
    /// Files in [`UNLINKED_ROOT`] that nobody holds, with their names there: what is left of them is removed in
    /// steps. For the clients they are gone.
    removing: Vec<(u64, Vec<u8>)>,
    /// There is more in `removing` than when somebody last asked.
    more_to_remove: bool,
    /// Files that are sockets, as [`SOCKETS`] says too after each save. For all others they are empty files.
    sockets: BTreeSet<u64>,
    /// Whether [`SOCKETS`] is out of date.
    sockets_changed: bool,
    waiting: Option<Waiting>,
    /// So many blocks, free or waiting to be, were not enough for the last request that found no room.
    too_few: Option<u64>,
    pub(super) mapped: Mapped,
    pub(super) kept: Kept,
    pub(super) lists: Lists,
}

/// What a few folders contain, in the order of `TREE_LIST`, until it changes. A client gets a long list in many answers, and
/// several clients ask for the same ones.
#[derive(Default)]
pub(super) struct Lists(pub(super) Vec<(u64, Vec<DirEntry>)>);

/// So many entries in all, or one folder if that has more.
const MAX_LISTED: usize = if cfg!(test) { 64 } else { 16_384 };

impl Lists {
    fn get<D: BlockDevice>(
        &mut self,
        fs: &mut Fs<D>,
        vol: VolId,
        folder: u64,
    ) -> Result<&[DirEntry], FsError> {
        let list = match self.0.iter().position(|(listed, _)| *listed == folder) {
            Some(at) => self.0.remove(at),
            None => {
                let mut entries = fs.read_dir(vol, folder)?;
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                fs.note_changes(vol);
                (folder, entries)
            }
        };
        let mut room = MAX_LISTED.saturating_sub(list.1.len());
        let newest = self.0.iter().rev();
        let stay = newest.take_while(|(_, entries)| {
            let left = room.checked_sub(entries.len().max(1));
            room = left.unwrap_or(0);
            left.is_some()
        });
        let gone = self.0.len() - stay.count();
        self.0.drain(..gone);
        self.0.push(list);
        Ok(self.0.last().map_or(&[], |(_, entries)| entries))
    }

    /// Something about these is different.
    pub(super) fn changed(&mut self, nodes: &[u64]) {
        self.0.retain(|(folder, _)| !nodes.contains(folder));
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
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

    /// Whether `obj` is gone for everybody, though not all of it has been removed.
    pub(super) fn is_removing(&self, obj: u64) -> bool {
        self.removing.iter().any(|(gone, _)| *gone == obj)
    }

    pub(super) fn remove_later(&mut self, obj: u64) {
        self.removing.push((obj, unlinked_name(obj).to_vec()));
        self.more_to_remove = true;
        for tree in self.list.values_mut() {
            tree.forget(obj);
        }
    }

    pub(super) fn is_unlinked(&self, file: u64) -> bool {
        self.unlinked.contains(&file)
    }

    /// `bytes` more wait to be saved, since `now_ns`. Returns whether it is so much that it is time.
    pub(super) fn wait(&mut self, now_ns: u64, bytes: u64) -> bool {
        self.wait_for(Limit::USUAL, now_ns, bytes)
    }

    fn wait_for(&mut self, limit: Limit, now_ns: u64, bytes: u64) -> bool {
        let waiting = self.waiting.get_or_insert(Waiting {
            since: now_ns,
            bytes: 0,
            limit,
        });
        waiting.bytes = waiting
            .bytes
            .saturating_add(bytes)
            .saturating_add(REQUEST_BYTES);
        if limit.ns < waiting.limit.ns {
            waiting.limit = limit;
        }
        waiting.bytes >= waiting.limit.bytes
    }
}

impl Tree {
    /// Whether the client may name it.
    pub(super) fn knows(&self, node: u64) -> bool {
        node == self.root
            || [&self.held, &self.recent, &self.older]
                .iter()
                .any(|nodes| nodes.contains(&node))
    }

    /// The same for one that it names now, which is then not forgotten for the next half of [`MAX_RECENT`].
    fn uses(&mut self, node: u64) -> bool {
        let known = self.knows(node);
        if self.older.contains(&node) {
            self.remember(node);
        }
        known
    }

    fn remember(&mut self, node: u64) {
        if self.recent.len() >= MAX_RECENT / 2 {
            self.older = core::mem::take(&mut self.recent);
            // The client is not told of changes to what is forgotten. It must not use its answers about that any more, and has
            // the time until the next half is full to be done with those that it uses now.
            self.tell_all();
        }
        self.older.remove(&node);
        self.recent.insert(node);
    }

    /// What the client holds.
    pub(super) fn held(&self) -> impl Iterator<Item = u64> {
        self.held.iter().copied()
    }

    fn learn(&mut self, node: u64) {
        if !self.uses(node) {
            self.remember(node);
        }
    }

    fn forget(&mut self, node: u64) {
        self.tell(node);
        self.recent.remove(&node);
        self.older.remove(&node);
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

/// What a change counts for that takes away `taken` bytes of content: [`REMOVE_STEP`] fills a transaction.
fn cost(taken: u64) -> u64 {
    taken / (REMOVE_STEP / Limit::USUAL.bytes)
}

/// The name of an object in [`UNLINKED_ROOT`].
fn unlinked_name(obj: u64) -> [u8; 16] {
    let digit = |i: usize| b"0123456789abcdef"[(obj >> (60 - 4 * i)) as usize & 15];
    core::array::from_fn(digit)
}

/// Write `data` to `node` from `offset` with `write`, which takes the payload of a `TREE_WRITE` and answers as that does. The
/// answer is that of `TREE_WRITE_SHARED`. If something fails after the first piece it tells how much was written, so that nobody
/// appends it again (DOS-354), and before that it is the failure.
#[allow(dead_code)] // the installer, which shares this file, has no trees
pub fn write_pieces<E>(
    node: u64,
    offset: u64,
    data: &[u8],
    out: &mut [u8],
    mut write: impl FnMut(&[u8], &mut [u8]) -> Result<(u32, usize), E>,
) -> Result<(u32, usize), E> {
    const PIECE: u64 = 1 << super::CHUNK_LOG2;
    // The caller chooses how long its answer may be. Nothing is written that it cannot be told of.
    if out.len() < 12 {
        let len = put(out, 0, &ERR_MALFORMED.to_le_bytes()).unwrap_or(0);
        return Ok((FAILURE, len));
    }
    let mut rest = data;
    // Where the last piece ends.
    let mut end = None;
    let mut request = Vec::with_capacity(16 + PIECE as usize);
    while !rest.is_empty() || end.is_none() {
        // Others can append between two pieces, so each goes to the end that there is then.
        let at = match offset {
            APPEND => APPEND,
            offset => end.unwrap_or(offset),
        };
        // Up to where one of the file's pieces ends, which makes the least work.
        let room = match (at, end) {
            (APPEND, None) => PIECE,
            (APPEND, Some(end)) => PIECE - end % PIECE,
            (at, _) => PIECE - at % PIECE,
        };
        let (piece, more) = rest.split_at(rest.len().min(room as usize));
        request.clear();
        request.extend_from_slice(&node.to_le_bytes());
        request.extend_from_slice(&at.to_le_bytes());
        request.extend_from_slice(piece);
        let (op, len) = write(&request, out)?;
        match out.first_chunk().filter(|_| op == TREE_WRITE) {
            Some(now) => end = Some(u64::from_le_bytes(*now)),
            None if end.is_none() => return Ok((op, len)),
            None => break,
        }
        rest = more;
    }
    let written = (data.len() - rest.len()) as u32;
    out[..8].copy_from_slice(&end.unwrap_or_default().to_le_bytes());
    out[8..12].copy_from_slice(&written.to_le_bytes());
    Ok((TREE_WRITE_SHARED, 12))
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
        self.add_tree(id, path, now_ns, only_to_read)
    }

    /// `TREE_FOR_APP`: as [`Self::open_tree`].
    #[allow(dead_code)] // the installer, which shares this file, starts no apps
    pub fn open_app_tree(&mut self, id: usize, payload: &[u8], now_ns: u64) -> Result<u64, Code> {
        let (app, op, path) = access::for_app(payload).ok_or(ERR_MALFORMED)?;
        access::check_tree(super::path(app)?)?;
        let (fs, vol) = self.fs()?;
        let own = fs.resolve(vol, app).map_err(code)?;
        let root = self.open_tree(id, path, now_ns, op == TREE_TO_READ)?;
        // Its number, which nothing else ever gets, also when the app goes and another gets its folder.
        self.tree(id)?.reader = Reader::App(own);
        Ok(root)
    }

    /// `path` was checked.
    pub(super) fn add_tree(
        &mut self,
        id: usize,
        path: &[u8],
        now_ns: u64,
        only_to_read: bool,
    ) -> Result<u64, Code> {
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
            reader: Reader::Tree(id),
            only_to_read,
            is_apps,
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
                if let Ok(Some(taken)) = self.drop_unlinked(node)
                    && self.trees.wait(0, cost(taken))
                {
                    let _ = self.commit_waiting();
                }
            }
        }
        let _ = self.save();
    }

    /// How long the changes that wait to be saved may do so, if there are any.
    pub fn may_wait_ns(&self) -> Option<u64> {
        self.trees.waiting.map(|waiting| waiting.limit.ns)
    }

    /// Save what waits, and what programs changed in files that they map. All of it is on the disk afterwards, also what
    /// [`start_saving`](Self::start_saving) began with.
    pub fn save(&mut self) -> Result<(), Code> {
        let collected = self.collect();
        self.commit_waiting().and(collected)
    }

    pub(super) fn commit_waiting(&mut self) -> Result<(), Code> {
        if self.trees.waiting.is_some() {
            return self.commit_with(|fs| fs.commit().map(drop));
        }
        // What was changed before that may still be on its way.
        let Some(fs) = self.fs.as_mut().filter(|fs| fs.is_committing()) else {
            return Ok(());
        };
        fs.finish_commit().map_err(|e| {
            self.lose();
            code(e)
        })
    }

    fn commit_with(
        &mut self,
        commit: impl FnOnce(&mut Fs<D>) -> Result<(), FsError>,
    ) -> Result<(), Code> {
        if self.trees.waiting.take().is_none() {
            return Ok(());
        }
        if self.trees.sockets_changed {
            // Without room for it they are ordinary files after a restart.
            self.trees.sockets_changed = self.write_sockets().is_err();
        }
        let (fs, _) = self.fs()?;
        commit(fs).map_err(|e| {
            self.lose();
            code(e)
        })
    }

    /// Like [`save`](Self::save), but the disk does the last part while others get their answers
    /// ([`go_on_saving`](Self::go_on_saving)). Who wants to know that what it changed is saved asks for that
    /// (`TREE_SYNC`).
    pub fn start_saving(&mut self) -> Result<(), Code> {
        let collected = self.collect();
        self.start_commit().and(collected)
    }

    pub(super) fn start_commit(&mut self) -> Result<(), Code> {
        self.commit_with(|fs| fs.start_commit())
    }

    /// After [`start_saving`](Self::start_saving), each time that the disk has done something. It does not wait for it.
    pub fn go_on_saving(&mut self) {
        if let Some(fs) = &mut self.fs
            && fs.is_committing()
            && fs.continue_commit().is_err()
        {
            self.lose();
        }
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
        self.trees.unlinked.clear();
        self.find_removed();
        // What a few open files left behind is gone at once. A mount does not wait for more.
        self.remove_step();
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

    /// Learn from the disk which files in [`UNLINKED_ROOT`] nobody holds.
    pub(super) fn find_removed(&mut self) {
        self.trees.removing = self.removed_files().unwrap_or_default();
        self.trees.more_to_remove = !self.trees.removing.is_empty();
    }

    fn removed_files(&mut self) -> Result<Vec<(u64, Vec<u8>)>, FsError> {
        let Some(folder) = self.unlinked_folder(false)? else {
            return Ok(Vec::new());
        };
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let mut entries = fs.read_dir(vol, folder)?;
        entries.retain(|entry| {
            entry.kind != ObjKind::Dir
                && entry.name != SOCKETS
                && !self.trees.unlinked.contains(&entry.obj)
        });
        Ok(entries.into_iter().map(|e| (e.obj, e.name)).collect())
    }

    /// Whether there is more to remove than at the last call.
    #[allow(dead_code)] // the installer removes nothing
    pub fn more_to_remove(&mut self) -> bool {
        core::mem::take(&mut self.trees.more_to_remove) && !self.trees.removing.is_empty()
            || self.trees.waiting.is_none() && self.wants_room()
    }

    /// Whether a large part of the room that is left was given back and is not free yet. What a save gives back stays as it is
    /// until every older state that a mount could choose is overwritten, `DEFER_TXGS` saves later. Without other changes those
    /// saves never come, and the disk stays full after an app was removed.
    fn wants_room(&mut self) -> bool {
        self.fs().is_ok_and(|(fs, _)| {
            let space = fs.tree().space();
            let waits = space.pending_blocks();
            waits >= MUCH_ROOM && waits > space.free_blocks().saturating_sub(fs.pool_reserve()) / 4
        })
    }

    /// One step towards that all room that was given back is free. Whether there is more to do.
    fn make_room(&mut self) -> Result<bool, Code> {
        self.save()?;
        if !self.trees.removing.is_empty() {
            self.remove_step();
            return Ok(true);
        }
        let waits = |service: &mut Self| Ok(service.fs()?.0.tree().space().pending_blocks() > 0);
        // A save without changes gives nothing back itself, so this ends.
        Ok(waits(self)? && self.finish(Ok(())).and_then(|_| waits(self))?)
    }

    /// Carry out a request that changes nothing when it fails. If there is no room for it, but some was given back that is not
    /// free yet, that is made free first. Others wait for this, and so only as much as is needed, and only on a full disk.
    ///
    /// A change gives back about what it takes, also one that needs no more room, such as a new name. So a program that goes on
    /// making those on a full disk does not cause the saves each time that something else fails ([`Service::may_help`]).
    pub(super) fn with_room(
        &mut self,
        out: &mut [u8],
        mut request: impl FnMut(&mut Self, &mut [u8]) -> (u32, usize),
    ) -> (u32, usize) {
        let mut may_help = None;
        loop {
            let (op, len) = request(self, out);
            if op != FAILURE || out.get(..len) != Some(&ERR_NO_SPACE.to_le_bytes()) {
                return (op, len);
            }
            let may_help = *may_help.get_or_insert_with(|| self.may_help());
            if !may_help || !self.make_some_room() {
                self.trees.too_few = self.room().map(|(free, waits)| free + waits);
                return (op, len);
            }
        }
    }

    /// The blocks that are free, and those that were given back and are not yet.
    fn room(&mut self) -> Option<(u64, u64)> {
        let space = self.fs().ok()?.0.tree().space();
        Some((space.free_blocks(), space.pending_blocks()))
    }

    /// Whether a request that found no room may have it once what waits is free: there is more than when the last one found none,
    /// or much waits.
    fn may_help(&mut self) -> bool {
        // What others have just removed counts too.
        let (Ok(()), Some((free, waits))) = (self.save(), self.room()) else {
            return false;
        };
        let is_more = self.trees.too_few.is_none_or(|few| free + waits > few);
        is_more || waits >= SOME_ROOM || !self.trees.removing.is_empty()
    }

    /// Whether there is more room than before.
    fn make_some_room(&mut self) -> bool {
        let free = |service: &mut Self| service.room().map_or(0, |(free, _)| free);
        let before = free(self);
        loop {
            let more = self.make_room() == Ok(true);
            if free(self) > before {
                return true;
            }
            if !more {
                return false;
            }
        }
    }

    /// Remove the next part of the files that are gone, in a transaction of its own. Whether there is more.
    pub fn remove_step(&mut self) -> bool {
        if self.trees.removing.is_empty() && self.wants_room() {
            return self.make_room().is_ok() && self.wants_room();
        }
        // What waits is saved first: it must not be lost if this fails.
        if self.trees.removing.is_empty() || self.commit_waiting().is_err() {
            self.trees.removing.clear();
            return false;
        }
        let mut done = self.remove_some(REMOVE_STEP);
        if done == Err(ERR_NO_SPACE) {
            done = self.remove_some(SMALL_STEP);
        }
        if done.is_err() {
            // Nothing is wrong but the room that they take. The next mount tries again.
            self.trees.removing.clear();
        }
        !self.trees.removing.is_empty() || self.wants_room()
    }

    fn remove_some(&mut self, most: u64) -> Result<(), Code> {
        let mut finished = 0;
        let result = (|| {
            let folder = self.unlinked_folder(false)?.ok_or(FsError::NoSuchName)?;
            let (Some(fs), vol) = (&mut self.fs, self.vol) else {
                return Err(FsError::Aborted);
            };
            let mut left = most;
            for (obj, name) in self.trees.removing.iter().rev().take(FILES_IN_STEP) {
                // Only what lies there and is nobody's may lose its content.
                let entry = fs.lookup(vol, folder, name)?;
                if let Some(entry) = entry.filter(|entry| entry.obj == *obj)
                    && !self.trees.unlinked.contains(obj)
                {
                    if entry.kind == ObjKind::File {
                        let taken = fs.remove_content(vol, *obj, left)?;
                        if taken >= left {
                            break;
                        }
                        left -= taken;
                    }
                    fs.unlink(vol, folder, name)?;
                }
                finished += 1;
            }
            Ok(())
        })();
        self.finish(result)?;
        let kept = self.trees.removing.len() - finished;
        self.trees.removing.truncate(kept);
        Ok(())
    }

    /// Make the file `obj` as small as `size` in steps, but for the last one, which the caller takes with
    /// its own change. Nothing may wait to be saved.
    pub(super) fn shrink(&mut self, obj: u64, size: u64) -> Result<(), Code> {
        loop {
            let (fs, vol) = self.fs()?;
            if fs.stat(vol, obj).map_err(code)?.size.saturating_sub(size) <= REMOVE_STEP {
                return Ok(());
            }
            let mut done = false;
            let step = fs.truncate_step(vol, obj, size, REMOVE_STEP);
            let result = self.finish(step.map(|last| done = last));
            self.reload(obj, size, u64::MAX);
            result?;
            if done {
                return Ok(());
            }
        }
    }

    /// After a client let go of `obj`: remove it if it has no name and nobody else holds it. How much of its
    /// content this transaction took away, if any was.
    fn drop_unlinked(&mut self, obj: u64) -> Result<Option<u64>, FsError> {
        if !self.trees.unlinked.contains(&obj) || self.is_held(obj) {
            return Ok(None);
        }
        let folder = self.unlinked_folder(false)?.ok_or(FsError::NoSuchName)?;
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let size = fs.stat(vol, obj)?.size;
        let now = size <= REMOVE_STEP;
        if now {
            fs.unlink(vol, folder, &unlinked_name(obj))?;
        }
        self.trees.unlinked.remove(&obj);
        self.trees.kept.forget(obj);
        self.trees.forget_socket(obj);
        if now {
            return Ok(Some(size));
        }
        self.trees.remove_later(obj);
        Ok(None)
    }

    pub(super) fn is_held(&self, obj: u64) -> bool {
        self.trees.list.values().any(|t| t.held.contains(&obj))
    }

    /// Remove the name `name` of `obj`, a file or a link. If that was the last and some client holds
    /// it, it moves to [`UNLINKED_ROOT`]. So does a large file, to be removed in steps. Returns how much
    /// content this transaction takes away.
    pub(super) fn unlink(&mut self, dir: u64, name: &[u8], obj: u64) -> Result<u64, FsError> {
        let held = self.is_held(obj);
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let inode = fs.stat(vol, obj)?;
        let last = inode.nlink == 1;
        let large = inode.kind == ObjKind::File && inode.size > REMOVE_STEP;
        let folder = match (last, held, large) {
            (true, true, _) => self.unlinked_folder(false)?,
            // `open_tree` has made it, unless there was no tree yet. Without room for it, all at once.
            (true, false, true) => match self.unlinked_folder(true) {
                Err(FsError::PoolFull | FsError::QuotaExceeded { .. }) => None,
                folder => folder?,
            },
            _ => None,
        };
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        if let Some(folder) = folder {
            fs.rename(vol, dir, name, folder, &unlinked_name(obj))?;
            if held {
                self.trees.unlinked.insert(obj);
                return Ok(0);
            }
            self.trees.remove_later(obj);
        } else {
            fs.unlink(vol, dir, name)?;
        }
        if last {
            self.trees.kept.forget(obj);
            self.trees.forget_socket(obj);
        }
        let all = last && folder.is_none() && inode.kind == ObjKind::File;
        Ok(if all { inode.size } else { 0 })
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

    /// Rename, where a file that is replaced stays for those who hold it. Returns the same as [`Self::unlink`]
    /// for that file.
    pub(super) fn rename_held(
        &mut self,
        from: (u64, &[u8]),
        to: (u64, &[u8]),
    ) -> Result<u64, FsError> {
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        let source = fs.lookup(vol, from.0, from.1)?.ok_or(FsError::NoSuchName)?;
        let old = fs
            .lookup(vol, to.0, to.1)?
            .filter(|old| old.obj != source.obj);
        let Some(old) = old else {
            fs.rename(vol, from.0, from.1, to.0, to.1)?;
            return Ok(0);
        };
        if old.kind == ObjKind::Dir {
            let inode = fs.stat(vol, old.obj)?;
            fs.rename(vol, from.0, from.1, to.0, to.1)?;
            self.mark_gone(old.obj, inode);
            return Ok(0);
        }
        // TFS refuses this, and nothing may have changed by then.
        if source.kind == ObjKind::Dir {
            return Err(FsError::NotADirectory { obj: old.obj });
        }
        let taken = self.unlink(to.0, to.1, old.obj)?;
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return Err(FsError::Aborted);
        };
        fs.rename(vol, from.0, from.1, to.0, to.1)?;
        Ok(taken)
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
        self.with_room(out, |service, out| {
            match service.tree_request(id, op, payload, out, now_ns) {
                Ok(len) => (op, len),
                Err(code) => {
                    let len = put(out, 0, &code.to_le_bytes()).unwrap_or(0);
                    (FAILURE, len)
                }
            }
        })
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
        if op == TREE_LIST {
            // The installer has this service without the loop that tells changes, and the lists that are kept must know of them.
            self.tell_changes();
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
            TREE_MAKE_ROOM => {
                fields.end()?;
                let more = self.make_room()?;
                return put(out, 0, &[u8::from(more)]);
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
                let entries = if tree.gone.contains_key(&node) {
                    &[]
                } else {
                    self.trees.lists.get(fs, vol, node).map_err(code)?
                };
                let hides = tree.home.is_some() && node == tree.root;
                let entries = entries.iter().filter(|e| !hides || !Home::hides(&e.name));
                let sockets = &self.trees.sockets;
                let total = u32::try_from(entries.clone().count()).map_err(|_| ERR_INTERNAL)?;
                let mut at = put(out, 0, &total.to_le_bytes())?;
                for e in entries.skip(start) {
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
                Ok(0)
            }
            TREE_RELEASE => {
                fields.end()?;
                let tree = self.trees.list.get_mut(&id).ok_or(ERR_INTERNAL)?;
                tree.held.remove(&node);
                if tree.gone.remove(&node).is_none() && !self.trees.unlinked.contains(&node) {
                    tree.learn(node);
                } else {
                    tree.forget(node);
                }
                let let_go = self.let_go(node);
                match self.drop_unlinked(node) {
                    Ok(None) => {}
                    result => {
                        let bytes = cost(result.unwrap_or_default().unwrap_or(0));
                        self.changed(id, result.map(drop), bytes, now_ns)?;
                    }
                }
                let_go.map(|()| 0)
            }
            _ => self.tree_change(id, op, node, fields, out, now_ns),
        }
    }

    /// Reply with an object's `META`, and let the client use it from now on.
    pub(super) fn found(&mut self, id: usize, obj: u64, out: &mut [u8]) -> Result<usize, Code> {
        // One that is not removed whole yet. A grant can still say its number.
        if self.trees.is_removing(obj) {
            return Err(ERR_NOT_FOUND);
        }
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
            let tree = self.tree(id)?;
            let is_hidden = tree.home.is_some() && folder == tree.root && Home::hides(name);
            let found = match self.find_pick(id, folder, name, rest) {
                _ if is_hidden => Err(ERR_NOT_FOUND),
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
        if op == TREE_SIZE {
            self.shrink_first(id, node, fields.0)?;
        }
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
                bytes = cost(before.saturating_sub(size));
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
                    _ => self
                        .unlink(node, fields.0, entry.obj)
                        .map(|taken| bytes = cost(taken)),
                }
            }
            TREE_RENAME => {
                let to = fields.u64()?;
                if !tree.uses(to) {
                    return Err(ERR_NOT_FOUND);
                }
                let name = fields.counted()?;
                self.rename_held((node, name), (to, fields.0))
                    .map(|taken| bytes = cost(taken))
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
        self.changed(id, result, bytes, now_ns)?;
        if let Some((from, to)) = range {
            self.reload(node, from, to);
        }
        match op {
            TREE_WRITE => put(out, 0, &answer.to_le_bytes()),
            TREE_CREATE | TREE_CREATE_LINK => self.found(id, answer, out),
            _ => Ok(0),
        }
    }

    /// `TREE_SIZE` that makes a large file much smaller, up to the last step.
    fn shrink_first(&mut self, id: usize, node: u64, size: &[u8]) -> Result<(), Code> {
        let (fs, vol) = self.fs()?;
        let before = fs.stat(vol, node).map_err(code)?;
        let size = u64::from_le_bytes(size.try_into().map_err(|_| ERR_MALFORMED)?);
        if before.kind != ObjKind::File || before.size.saturating_sub(size) <= REMOVE_STEP {
            return Ok(());
        }
        // The steps are saved one by one, and what waits must not be lost with them.
        self.save()?;
        self.tree(id)?;
        self.shrink(node, size)
    }

    /// After a change of a client here: it waits with the others, or is saved with them.
    fn changed(
        &mut self,
        id: usize,
        result: Result<(), FsError>,
        bytes: u64,
        now_ns: u64,
    ) -> Result<(), Code> {
        result.map_err(|e| self.failed(e))?;
        let is_apps = self.trees.list.get(&id).is_some_and(|tree| tree.is_apps);
        let limit = if is_apps { Limit::APPS } else { Limit::USUAL };
        let is_full = self.trees.wait_for(limit, now_ns, bytes);
        // The clock may have been set back.
        let is_time = |w: Waiting| now_ns.abs_diff(w.since) >= w.limit.ns;
        if is_full || self.trees.waiting.is_some_and(is_time) {
            self.start_saving()?;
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
