// SPDX-License-Identifier: MIT OR Apache-2.0
//! Per-object access (ADR-0037): the grant table behind the `tfs-powerbox` endpoint.
//!
//! The powerbox asks for a grant on a path it showed the user (`GRANT`); the server records
//! `{object, kind, rights, app, name}` under a new badge and the caller mints a send capability
//! carrying that badge (main.rs). Calls through it name no path: the badge selects the row, the
//! row names a TFS object number. TFS never reuses object numbers, so a grant follows its file
//! through renames and moves and fails with `ERR_NOT_FOUND` once the file is gone. Badges are
//! never reused either, so a capability whose row was removed (`REVOKE`, `REVOKE_APP`) fails
//! with `ERR_REVOKED` forever.
//!
//! A save (`REPLACE_*`) stages the new contents in memory, then truncates and rewrites the file
//! in one TFS transaction: the file keeps its object number (and with it every grant), and a
//! crash leaves the old or the new contents. A temporary file and `RENAME` would give it a new
//! object number instead.

use super::shipped::is_shipped;
use super::{Code, Service, code};
use crate::access::{self, APPS_ROOT, Access, PROTECTED_ROOTS, TRASH_ROOT};
use crate::protocol::{
    COPY_STEP, ERR_BUSY, ERR_DENIED, ERR_EXISTS, ERR_GRANTS_FULL, ERR_INTERNAL, ERR_INVALID_NAME,
    ERR_IS_A_DIRECTORY, ERR_IS_A_LINK, ERR_MALFORMED, ERR_NOT_A_DIRECTORY, ERR_NOT_FOUND,
    ERR_REPLACE_STATE, ERR_REVOKED, ERR_TOO_LARGE, KIND_DIR, KIND_FILE, KIND_LINK, LIST,
    MAX_REPLACE, READ, RIGHT_READ, RIGHT_WRITE, TIMED_ENTRY_HEADER, WRITE,
};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use tfs::fs::{FsError, ObjKind, ROOT_OBJ, check_name};

/// Most grants the server keeps, over all apps. A row is about 100 bytes plus its name.
pub const MAX_GRANTS: usize = 4096;
/// Most grants one app may have, so one app opening everything below a folder cannot use up
/// the table for the others.
pub const MAX_GRANTS_PER_APP: usize = 1024;
/// Most bytes all unfinished saves may stage at once.
pub const REPLACE_BUDGET: usize = 2 * MAX_REPLACE as usize;
/// What no grant on a folder above it reaches.
fn closed_roots() -> impl Iterator<Item = &'static [u8]> {
    PROTECTED_ROOTS
        .iter()
        .copied()
        .chain([APPS_ROOT, TRASH_ROOT])
}

/// Longest relative path `OPEN` takes, in names.
const MAX_OPEN_DEPTH: usize = 64;
/// Most folders `GRANT_OBJECT` climbs to reach the root; deeper is refused.
const MAX_DEPTH: usize = 4096;

/// One grant: what a badge may reach.
struct Grant {
    obj: u64,
    kind: ObjKind,
    write: bool,
    app: u64,
    /// The `GRANT` (or `GRANT_OBJECT`) this was opened or created through, 0 for one of those
    /// itself: `REVOKE` of that grant removes this row too.
    origin: u64,
    /// The name it was granted, opened or created under (`STAT`).
    name: Vec<u8>,
    /// An unfinished `REPLACE_*`: the announced size and the bytes so far.
    staged: Option<(u64, Vec<u8>)>,
}

/// The grant table.
#[derive(Default)]
pub struct Grants {
    rows: BTreeMap<u64, Grant>,
    /// The last badge given out; badges count up from 1 and are never reused.
    last: u64,
    /// Bytes reserved by unfinished saves.
    staged: usize,
    /// Goes up when one comes or goes.
    pub(super) changes: u64,
}

impl Grants {
    fn insert(&mut self, grant: Grant) -> Result<u64, Code> {
        let of_app = self.rows.values().filter(|g| g.app == grant.app).count();
        if self.rows.len() >= MAX_GRANTS || of_app >= MAX_GRANTS_PER_APP {
            return Err(ERR_GRANTS_FULL);
        }
        let badge = self.last.checked_add(1).ok_or(ERR_GRANTS_FULL)?;
        self.last = badge;
        self.changes += 1;
        self.rows.insert(badge, grant);
        Ok(badge)
    }

    /// Remove the row of `badge` and every row opened or created through it. `false` if there
    /// was none.
    pub fn revoke(&mut self, badge: u64) -> bool {
        if !self.rows.contains_key(&badge) {
            return false;
        }
        let below: Vec<u64> = self
            .rows
            .iter()
            .filter(|(_, g)| g.origin == badge)
            .map(|(&b, _)| b)
            .collect();
        for b in below {
            self.remove(b);
        }
        self.remove(badge)
    }

    /// What the grant `badge` is for: the object, its name then, and whether it may be written.
    pub(super) fn file(&self, badge: u64) -> Option<(u64, &[u8], bool)> {
        let grant = self.rows.get(&badge)?;
        Some((grant.obj, &grant.name, grant.write))
    }

    pub(super) fn has(&self, badge: u64) -> bool {
        self.rows.contains_key(&badge)
    }

    /// Remove the row of `badge` alone. `false` if there was none.
    pub fn remove(&mut self, badge: u64) -> bool {
        match self.rows.remove(&badge) {
            Some(g) => {
                self.changes += 1;
                self.unstage(&g);
                true
            }
            None => false,
        }
    }

    /// Remove every row of `app`. Returns how many.
    fn remove_app(&mut self, app: u64) -> u32 {
        let gone: Vec<u64> = self
            .rows
            .iter()
            .filter(|(_, g)| g.app == app)
            .map(|(&b, _)| b)
            .collect();
        for badge in &gone {
            self.remove(*badge);
        }
        gone.len() as u32
    }

    fn unstage(&mut self, grant: &Grant) {
        if let Some((total, _)) = &grant.staged {
            self.staged -= *total as usize;
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.rows.len()
    }
}

/// A request through `tfs-powerbox` answered, maybe with a new grant whose capability the
/// caller must mint and attach. If that fails, the caller removes the row again
/// ([`Grants::remove`]).
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub op: u32,
    pub len: usize,
    pub mint: Option<u64>,
}

fn u64_at(b: &[u8], at: usize) -> Result<u64, Code> {
    super::u64_at(b, at).ok_or(ERR_MALFORMED)
}

fn write_right(rights: u8) -> Result<bool, Code> {
    match rights {
        RIGHT_READ => Ok(false),
        r if r == RIGHT_READ | RIGHT_WRITE => Ok(true),
        _ => Err(ERR_MALFORMED),
    }
}

pub(super) fn kind_byte(kind: ObjKind) -> u8 {
    match kind {
        ObjKind::File => KIND_FILE,
        ObjKind::Dir => KIND_DIR,
        ObjKind::Symlink => KIND_LINK,
    }
}

impl<D: BlockDevice> Service<D> {
    /// The grants, for the caller to remove a row whose capability it could not hand over.
    pub fn grants(&mut self) -> &mut Grants {
        &mut self.grants
    }

    /// Handle one request on `tfs-powerbox`. `badge` 0 is the powerbox itself: the path ops of
    /// an ordinary client (and its private directory) plus `GRANT`, `GRANT_OBJECT`, `REVOKE`,
    /// `REVOKE_APP` and the `CHANGES_*` ops. Any other badge may only use the object ops, on its own row.
    pub fn handle_powerbox(
        &mut self,
        badge: u64,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
        now_ns: u64,
    ) -> Answer {
        use crate::protocol::{
            CHANGES_BACK, CHANGES_FORGET, CHANGES_LIST, CHANGES_SAVE, GRANT, GRANT_OBJECT,
            LIST_BELOW, REVOKE, REVOKE_APP, TRASH_LIST,
        };
        let done = |(op, len)| Answer {
            op,
            len,
            mint: None,
        };
        let own = matches!(op, GRANT | GRANT_OBJECT | REVOKE | REVOKE_APP);
        let changes = matches!(
            op,
            CHANGES_SAVE | CHANGES_LIST | CHANGES_BACK | CHANGES_FORGET
        );
        if badge == 0 && !own && !changes {
            return done(self.handle(Access::Powerbox, op, payload, out, now_ns));
        }
        // A list changes nothing, and what it kept for its next part must stay.
        if badge == 0 || !matches!(op, LIST_BELOW | TRASH_LIST) {
            self.settle();
        }
        if let Some(fs) = &mut self.fs {
            fs.set_time(now_ns);
        }
        let result = if badge == 0 {
            match op {
                _ if changes => self.changes(op, payload, out).map(|len| (len, None)),
                GRANT => self.grant(payload, out),
                GRANT_OBJECT => self.grant_object(payload, out),
                REVOKE => match <[u8; 8]>::try_from(payload) {
                    Ok(b) if self.grants.revoke(u64::from_le_bytes(b)) => Ok((0, None)),
                    Ok(_) => Err(ERR_NOT_FOUND),
                    Err(_) => Err(ERR_MALFORMED),
                },
                _ => match <[u8; 8]>::try_from(payload) {
                    Ok(app) => {
                        let n = self.grants.remove_app(u64::from_le_bytes(app));
                        put(out, 0, &n.to_le_bytes()).map(|len| (len, None))
                    }
                    Err(_) => Err(ERR_MALFORMED),
                },
            }
        } else {
            self.object(badge, op, payload, out)
        };
        match result {
            Ok((len, mint)) => Answer { op, len, mint },
            Err(code) => done(super::failure(out, code)),
        }
    }

    /// `GRANT`: record a grant on a path, checked as an ordinary client's request.
    fn grant(&mut self, payload: &[u8], out: &mut [u8]) -> Result<(usize, Option<u64>), Code> {
        let rights = *payload.first().ok_or(ERR_MALFORMED)?;
        let write = write_right(rights)?;
        let app = u64_at(payload, 1)?;
        let path = super::path(&payload[9..])?;
        let obj = self.look(path)?;
        let kind = self.info(obj)?.kind;
        if write && is_shipped(obj) {
            return Err(ERR_DENIED);
        }
        // A file as `tfs` would read or write it; a folder as `tfs` would list it. What is
        // opened or created below a folder is checked against the settings directories by
        // object ([`Self::protected_objects`]).
        let as_op = match (kind, write) {
            (ObjKind::Dir, _) => LIST,
            (ObjKind::File, false) => READ,
            (ObjKind::File, true) => WRITE,
            (ObjKind::Symlink, _) => return Err(ERR_IS_A_LINK),
        };
        access::check(Access::General, as_op, &[path])?;
        let (parent, name) = match super::split(path) {
            Ok((folder, name)) => (self.look(folder)?, name.to_vec()),
            Err(_) => (obj, b"/".to_vec()),
        };
        self.granted(obj, parent, kind, write, app, name, out)
    }

    /// `GRANT_OBJECT`: grant an object again that an earlier `GRANT` reply named, found by
    /// number inside the folder it was in. The folder's chain up to the root is checked
    /// against the protected directories, as `OPEN` checks a path down from a granted folder.
    fn grant_object(
        &mut self,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<(usize, Option<u64>), Code> {
        if payload.len() != 25 {
            return Err(ERR_MALFORMED);
        }
        let write = write_right(payload[0])?;
        let app = u64_at(payload, 1)?;
        let obj = u64_at(payload, 9)?;
        let parent = u64_at(payload, 17)?;
        let protected = self.protected_objects()?;
        let (fs, vol) = self.fs()?;
        let (kind, name) = if obj == ROOT_OBJ && parent == ROOT_OBJ {
            (ObjKind::Dir, b"/".to_vec())
        } else {
            let entry = fs
                .read_dir(vol, parent)
                .map_err(code)?
                .into_iter()
                .find(|e| e.obj == obj)
                .ok_or(ERR_NOT_FOUND)?;
            if entry.kind == ObjKind::Symlink {
                return Err(ERR_IS_A_LINK);
            }
            (entry.kind, entry.name)
        };
        // The object itself, its folder and every folder above it.
        let mut at = parent;
        let mut seen = 0;
        if protected.contains(&obj) {
            return Err(ERR_DENIED);
        }
        loop {
            if protected.contains(&at) {
                return Err(ERR_DENIED);
            }
            if at == ROOT_OBJ {
                break;
            }
            seen += 1;
            if seen > MAX_DEPTH {
                return Err(ERR_DENIED);
            }
            at = fs.parent(vol, at).map_err(code)?;
        }
        self.granted(obj, parent, kind, write, app, name, out)
    }

    /// Record a checked grant and write the `GRANT` reply.
    #[allow(clippy::too_many_arguments)]
    fn granted(
        &mut self,
        obj: u64,
        parent: u64,
        kind: ObjKind,
        write: bool,
        app: u64,
        name: Vec<u8>,
        out: &mut [u8],
    ) -> Result<(usize, Option<u64>), Code> {
        let badge = self.grants.insert(Grant {
            obj,
            kind,
            write,
            app,
            origin: 0,
            name: name.clone(),
            staged: None,
        })?;
        put(out, 0, &badge.to_le_bytes())?;
        put(out, 8, &[kind_byte(kind)])?;
        put(out, 9, &obj.to_le_bytes())?;
        put(out, 17, &parent.to_le_bytes())?;
        match put(out, 25, &name) {
            Ok(len) => Ok((len, Some(badge))),
            Err(e) => {
                self.grants.remove(badge);
                Err(e)
            }
        }
    }

    /// An object op through the capability carrying `badge`.
    fn object(
        &mut self,
        badge: u64,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<(usize, Option<u64>), Code> {
        use crate::protocol::{
            COPY_BELOW, CREATE, LIST_AT, LIST_BELOW, MKDIR_BELOW, OPEN, PICKED_FILE, READ_AT,
            REMOVE_BELOW, RENAME_BELOW, REPLACE_BEGIN, REPLACE_CHUNK, REPLACE_COMMIT, STAT,
            SYSTEM_ASK, SYSTEM_CHANGE, SYSTEM_CHANGES, SYSTEM_LOCK, SYSTEM_RESTORE, SYSTEM_SAVED,
            SYSTEM_UNDO, SYSTEM_USE, TRASH_BELOW, TRASH_LIST, TRASH_PURGE, TRASH_RESTORE,
        };
        let row = self.grants.rows.get(&badge).ok_or(ERR_REVOKED)?;
        let (obj, kind, write, app) = (row.obj, row.kind, row.write, row.app);
        if self.trees.is_removing(obj) {
            return Err(ERR_NOT_FOUND);
        }
        // What is opened or created here goes with the grant it came through.
        let origin = if row.origin == 0 { badge } else { row.origin };
        let need_file = |k| {
            if k == ObjKind::File {
                Ok(())
            } else {
                Err(ERR_IS_A_DIRECTORY)
            }
        };
        let need_dir = |k| {
            if k == ObjKind::Dir {
                Ok(())
            } else {
                Err(ERR_NOT_A_DIRECTORY)
            }
        };
        let need_write = if write { Ok(()) } else { Err(ERR_DENIED) };
        // The owner opens the apps' private data with the unlock for system files (ADR-0045 section 10).
        // Not `OPEN` and `CREATE`: what they give would last longer than the unlock.
        let below = matches!(
            op,
            LIST_BELOW | REMOVE_BELOW | RENAME_BELOW | COPY_BELOW | MKDIR_BELOW | TRASH_BELOW
        );
        self.apps_open = below && self.unlocked(badge).is_ok();
        match op {
            PICKED_FILE => {
                let (folder, name) = self.add_pick(badge, payload)?;
                let at = put(out, 0, &folder.to_le_bytes())?;
                put(out, at, &name).map(|len| (len, None))
            }
            STAT if payload.is_empty() => {
                let name = row.name.clone();
                let info = self.info(obj)?;
                let rights = if write {
                    RIGHT_READ | RIGHT_WRITE
                } else {
                    RIGHT_READ
                };
                let size = if info.kind == ObjKind::File {
                    info.size
                } else {
                    0
                };
                put(out, 0, &[kind_byte(info.kind), rights])?;
                put(out, 2, &size.to_le_bytes())?;
                put(out, 10, &info.mtime_ns.to_le_bytes())?;
                Ok((put(out, 18, &name)?, None))
            }
            READ_AT => {
                need_file(kind)?;
                let offset = <[u8; 8]>::try_from(payload).map_err(|_| ERR_MALFORMED)?;
                Ok((self.read_obj(u64::from_le_bytes(offset), obj, out)?, None))
            }
            LIST_AT => {
                need_dir(kind)?;
                let start = <[u8; 4]>::try_from(payload).map_err(|_| ERR_MALFORMED)?;
                Ok((
                    self.list_obj(u32::from_le_bytes(start) as usize, obj, out)?,
                    None,
                ))
            }
            OPEN => {
                need_dir(kind)?;
                let rights = *payload.first().ok_or(ERR_MALFORMED)?;
                let child_write = write_right(rights)?;
                if child_write && !write {
                    return Err(ERR_DENIED);
                }
                let (child, child_kind, name) = self.walk(obj, &payload[1..])?;
                if child_write && is_shipped(child) {
                    return Err(ERR_DENIED);
                }
                let badge = self.grants.insert(Grant {
                    obj: child,
                    kind: child_kind,
                    write: child_write,
                    app,
                    origin,
                    name,
                    staged: None,
                })?;
                Ok((put(out, 0, &[kind_byte(child_kind)])?, Some(badge)))
            }
            CREATE => {
                need_dir(kind)?;
                need_write?;
                let (&new_kind, rest) = payload.split_first().ok_or(ERR_MALFORMED)?;
                let (&rights, name) = rest.split_first().ok_or(ERR_MALFORMED)?;
                let child_write = write_right(rights)?;
                check_name(name).map_err(|_| ERR_INVALID_NAME)?;
                if self.settings_link(obj, name)? {
                    return Err(ERR_DENIED);
                }
                let (fs, vol) = self.fs()?;
                let (made, child_kind) = match new_kind {
                    KIND_FILE => (
                        fs.create_at(vol, obj, name, Some(super::CHUNK_LOG2)),
                        ObjKind::File,
                    ),
                    KIND_DIR => (fs.mkdir(vol, obj, name), ObjKind::Dir),
                    _ => return Err(ERR_MALFORMED),
                };
                let mut child = 0;
                self.finish(made.map(|c| child = c))?;
                let badge = self.grants.insert(Grant {
                    obj: child,
                    kind: child_kind,
                    write: child_write,
                    app,
                    origin,
                    name: name.to_vec(),
                    staged: None,
                })?;
                Ok((0, Some(badge)))
            }
            REPLACE_BEGIN => {
                need_file(kind)?;
                need_write?;
                let total =
                    u64::from_le_bytes(<[u8; 8]>::try_from(payload).map_err(|_| ERR_MALFORMED)?);
                if total > MAX_REPLACE {
                    return Err(ERR_TOO_LARGE);
                }
                let grants = &mut self.grants;
                let row = grants.rows.get_mut(&badge).ok_or(ERR_REVOKED)?;
                if let Some((old, _)) = row.staged.take() {
                    grants.staged -= old as usize;
                }
                if grants.staged + total as usize > REPLACE_BUDGET {
                    return Err(ERR_BUSY);
                }
                let mut data = Vec::new();
                data.try_reserve_exact(total as usize)
                    .map_err(|_| ERR_BUSY)?;
                grants.staged += total as usize;
                row.staged = Some((total, data));
                Ok((0, None))
            }
            REPLACE_CHUNK => {
                let grants = &mut self.grants;
                let row = grants.rows.get_mut(&badge).ok_or(ERR_REVOKED)?;
                let fits = match &mut row.staged {
                    Some((total, data)) if data.len() + payload.len() <= *total as usize => {
                        data.extend_from_slice(payload);
                        true
                    }
                    _ => false,
                };
                if fits {
                    return Ok((0, None));
                }
                if let Some((total, _)) = row.staged.take() {
                    grants.staged -= total as usize;
                }
                Err(ERR_REPLACE_STATE)
            }
            REPLACE_COMMIT if payload.is_empty() => {
                let grants = &mut self.grants;
                let row = grants.rows.get_mut(&badge).ok_or(ERR_REVOKED)?;
                let staged = row.staged.take();
                let (total, data) = staged.ok_or(ERR_REPLACE_STATE)?;
                grants.staged -= total as usize;
                if data.len() as u64 != total {
                    return Err(ERR_REPLACE_STATE);
                }
                let (fs, vol) = self.fs()?;
                let result = fs
                    .truncate(vol, obj, 0)
                    .and_then(|()| fs.write(vol, obj, 0, &data));
                let done = self.finish(result)?;
                self.reload(obj, 0, u64::MAX);
                Ok((done, None))
            }
            LIST_BELOW => {
                need_dir(kind)?;
                let (start, rel) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
                let start = u32::from_le_bytes(*start) as usize;
                Ok((self.list_below(obj, start, rel, out)?, None))
            }
            REMOVE_BELOW | RENAME_BELOW | COPY_BELOW | MKDIR_BELOW => {
                need_dir(kind)?;
                need_write?;
                let len = match op {
                    REMOVE_BELOW => {
                        let (dir, name) = self.place(obj, payload)?;
                        self.remove_at(dir, name)?
                    }
                    RENAME_BELOW => self.rename_below(obj, payload)?,
                    COPY_BELOW => {
                        let (offset, paths) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
                        self.copy_below(obj, u64::from_le_bytes(*offset), paths, out)?
                    }
                    _ => {
                        let (dir, name) = self.place(obj, payload)?;
                        let (fs, vol) = self.fs()?;
                        let made = fs.mkdir(vol, dir, name).map(drop);
                        self.finish(made)?
                    }
                };
                Ok((len, None))
            }
            SYSTEM_CHANGE | SYSTEM_RESTORE | SYSTEM_CHANGES | SYSTEM_ASK | SYSTEM_LOCK
            | SYSTEM_SAVED | SYSTEM_UNDO | SYSTEM_USE => {
                need_dir(kind)?;
                need_write?;
                Ok((self.system_files(badge, obj, op, payload, out)?, None))
            }
            TRASH_BELOW | TRASH_LIST | TRASH_RESTORE | TRASH_PURGE => {
                need_dir(kind)?;
                need_write?;
                Ok((self.trash(obj, op, payload, out)?, None))
            }
            _ => Err(ERR_MALFORMED),
        }
    }

    /// The folder that the last name of `rel` is in, below `dir`, and that name: for changing
    /// what is there. Refused if that is a closed directory or one above it, so that none of them
    /// can be moved, replaced or removed.
    pub(super) fn place<'a>(&mut self, dir: u64, rel: &'a [u8]) -> Result<(u64, &'a [u8]), Code> {
        let (folder, name) = match rel.iter().rposition(|&b| b == b'/') {
            Some(cut) => (Some(&rel[..cut]), &rel[cut + 1..]),
            None => (None, rel),
        };
        check_name(name).map_err(|_| ERR_INVALID_NAME)?;
        let dir = match folder {
            Some(folder) => match self.walk(dir, folder)? {
                (obj, ObjKind::Dir, _) => obj,
                _ => return Err(ERR_NOT_A_DIRECTORY),
            },
            None => dir,
        };
        if self.settings_link(dir, name)? {
            return Err(ERR_DENIED);
        }
        Ok((dir, name))
    }

    fn list_below(
        &mut self,
        dir: u64,
        start: usize,
        rel: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let dir = match rel {
            b"" => dir,
            rel => match self.walk(dir, rel)? {
                (obj, ObjKind::Dir, _) => obj,
                _ => return Err(ERR_NOT_A_DIRECTORY),
            },
        };
        let kept = (self.last_list.dir == dir)
            .then(|| self.last_list.entries.take())
            .flatten();
        let entries = match kept {
            Some(entries) => entries,
            None => {
                let closed = self.protected_objects()?;
                let mut entries = self.entries(dir)?;
                entries.retain(|e| !closed.contains(&e.obj));
                entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                entries
            }
        };
        let total = u32::try_from(entries.len()).map_err(|_| ERR_INTERNAL)?;
        let mut at = put(out, 0, &total.to_le_bytes())?;
        for e in entries.iter().skip(start) {
            if at + TIMED_ENTRY_HEADER + e.name.len() > out.len() {
                break;
            }
            let info = self.info(e.obj)?;
            let size = if e.kind == ObjKind::Dir { 0 } else { info.size };
            let name_len = u8::try_from(e.name.len()).map_err(|_| ERR_INTERNAL)?;
            at = put(out, at, &[kind_byte(e.kind), name_len])?;
            at = put(out, at, &size.to_le_bytes())?;
            at = put(out, at, &info.mtime_ns.to_le_bytes())?;
            at = put(out, at, &e.name)?;
        }
        self.last_list = super::LastList {
            dir,
            entries: Some(entries),
        };
        Ok(at)
    }

    fn rename_below(&mut self, dir: u64, paths: &[u8]) -> Result<usize, Code> {
        let (from, to) = two_paths(paths)?;
        let from = self.place(dir, from)?;
        let to = self.place(dir, to)?;
        let (fs, vol) = self.fs()?;
        if fs.lookup(vol, from.0, from.1).map_err(code)?.is_none() {
            return Err(ERR_NOT_FOUND);
        }
        if fs.lookup(vol, to.0, to.1).map_err(code)?.is_some() {
            return Err(ERR_EXISTS);
        }
        let result = self.rename_held(from, to);
        self.finish(result.map(drop))
    }

    /// One part of a copy. The data never leaves the server, and each part is a transaction, so a
    /// large file neither needs its size in memory nor blocks the service until it is done.
    fn copy_below(
        &mut self,
        dir: u64,
        offset: u64,
        paths: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let (from, to) = two_paths(paths)?;
        let (source, kind, _) = self.walk(dir, from)?;
        if kind != ObjKind::File {
            return Err(ERR_IS_A_DIRECTORY);
        }
        let (to_dir, name) = self.place(dir, to)?;
        let (fs, vol) = self.fs()?;
        let inode = fs.stat(vol, source).map_err(code)?;
        let there = fs.lookup(vol, to_dir, name).map_err(code)?;
        let target = match there {
            Some(_) if offset == 0 => return Err(ERR_EXISTS),
            Some(e)
                if e.kind == ObjKind::File
                    && e.obj != source
                    && fs.stat(vol, e.obj).map_err(code)?.size == offset =>
            {
                Some(e.obj)
            }
            None if offset == 0 => None,
            _ => return Err(ERR_REPLACE_STATE),
        };
        let mut chunk = Vec::new();
        chunk
            .try_reserve_exact(1 << super::CHUNK_LOG2)
            .map_err(|_| ERR_BUSY)?;
        chunk.resize(1 << super::CHUNK_LOG2, 0);
        let end = inode.size.min(offset.saturating_add(COPY_STEP));
        let mut at = offset;
        let copied = (|| {
            // A new file is nobody's yet.
            let target = match target {
                Some(obj) => obj,
                None => fs.create_at(vol, to_dir, name, Some(super::CHUNK_LOG2))?,
            };
            while at < end {
                let want = (end - at).min(chunk.len() as u64) as usize;
                let len = fs.read_into(vol, source, at, &mut chunk[..want])?;
                if len == 0 {
                    break;
                }
                fs.write(vol, target, at, &chunk[..len])?;
                at += len as u64;
            }
            if at >= inode.size {
                fs.set_mtime(vol, target, inode.mtime_ns)?;
            }
            Ok(())
        })();
        self.finish(copied)?;
        if let Some(target) = target {
            self.reload(target, offset, at);
        }
        put(out, 0, &at.to_le_bytes())?;
        put(out, 8, &inode.size.to_le_bytes())
    }

    /// `OPEN`: follow `rel` from the folder `dir`, name by name, never into a protected
    /// directory, but into the apps' private data while the user has unlocked it. Returns the object, its kind and its last name.
    pub(super) fn walk(&mut self, dir: u64, rel: &[u8]) -> Result<(u64, ObjKind, Vec<u8>), Code> {
        let settings = self.protected_objects()?;
        let mut at = (dir, ObjKind::Dir);
        let mut last: &[u8] = &[];
        for (i, name) in rel.split(|&b| b == b'/').enumerate() {
            if i >= MAX_OPEN_DEPTH {
                return Err(ERR_MALFORMED);
            }
            check_name(name).map_err(|_| ERR_INVALID_NAME)?;
            if at.1 != ObjKind::Dir {
                return Err(ERR_NOT_A_DIRECTORY);
            }
            let entry = self.find(at.0, name)?.ok_or(ERR_NOT_FOUND)?;
            if settings.contains(&entry.obj) && !(self.apps_open && self.is_apps_root(entry.obj)?) {
                return Err(ERR_DENIED);
            }
            at = (entry.obj, entry.kind);
            last = name;
        }
        if at.1 == ObjKind::Symlink {
            return Err(ERR_IS_A_LINK);
        }
        Ok((at.0, at.1, last.to_vec()))
    }

    fn is_apps_root(&mut self, obj: u64) -> Result<bool, Code> {
        let (fs, vol) = self.fs()?;
        Ok(fs.resolve(vol, APPS_ROOT).map_err(code)? == obj)
    }

    /// The objects of the directories no folder grant reaches ([`closed_roots`]) that exist now:
    /// the settings (ADR-0028), the powerbox's private directory, the apps' private data and the
    /// trash.
    fn protected_objects(&mut self) -> Result<Vec<u64>, Code> {
        let (fs, vol) = self.fs()?;
        let mut objs = Vec::new();
        for root in closed_roots() {
            match fs.resolve(vol, root) {
                Ok(obj) => objs.push(obj),
                Err(
                    FsError::NotFound { .. } | FsError::NoSuchName | FsError::NotADirectory { .. },
                ) => {}
                Err(e) => return Err(code(e)),
            }
        }
        Ok(objs)
    }

    /// Would `name` in `dir` be a protected directory or one above it (`/system`, `/user`,
    /// `/user/settings`, `/config`, `/config/powerbox`)? `CREATE` must not put anything there,
    /// as `tfs` may not (`access::check`). The same for what comes with Toren (`shipped.rs`).
    fn settings_link(&mut self, dir: u64, name: &[u8]) -> Result<bool, Code> {
        if is_shipped(dir) {
            return Ok(true);
        }
        let (fs, vol) = self.fs()?;
        for root in closed_roots().chain([access::ASSETS_ROOT]) {
            let mut at = ROOT_OBJ;
            for part in root.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
                if at == dir && part == name {
                    return Ok(true);
                }
                match fs.lookup(vol, at, part).map_err(code)? {
                    Some(e) if e.kind == ObjKind::Dir => at = e.obj,
                    _ => break,
                }
            }
        }
        Ok(false)
    }
}

/// `u16 from_len`, from path, to path.
fn two_paths(payload: &[u8]) -> Result<(&[u8], &[u8]), Code> {
    let (len, rest) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
    rest.split_at_checked(u16::from_le_bytes(*len) as usize)
        .ok_or(ERR_MALFORMED)
}

/// Copy `bytes` to `out[at..]`; returns the end.
pub(super) fn put(out: &mut [u8], at: usize, bytes: &[u8]) -> Result<usize, Code> {
    let end = at + bytes.len();
    out.get_mut(at..end)
        .ok_or(ERR_INTERNAL)?
        .copy_from_slice(bytes);
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        COPY_BELOW, CREATE, FAILURE, GRANT, GRANT_OBJECT, LIST_AT, LIST_BELOW, MKDIR, MKDIR_BELOW,
        OPEN, READ_AT, REMOVE_BELOW, RENAME, RENAME_BELOW, REPLACE_BEGIN, REPLACE_CHUNK,
        REPLACE_COMMIT, REVOKE, REVOKE_APP, STAT,
    };
    use crate::service::{MAX_REPLY, Service};
    use alloc::vec;

    const RW: u8 = RIGHT_READ | RIGHT_WRITE;

    fn service() -> Service {
        Service::new(crate::service::POOL_BLOCKS, [7; 32], 1).unwrap()
    }

    fn call(s: &mut Service, badge: u64, op: u32, payload: &[u8]) -> (Answer, Vec<u8>) {
        let mut out = vec![0; MAX_REPLY];
        let answer = s.handle_powerbox(badge, op, payload, &mut out, 2);
        out.truncate(answer.len);
        (answer, out)
    }

    fn code(reply: &(Answer, Vec<u8>)) -> Option<u32> {
        (reply.0.op == FAILURE).then(|| u32::from_le_bytes(reply.1[..4].try_into().unwrap()))
    }

    fn ok(s: &mut Service, badge: u64, op: u32, payload: &[u8]) -> Vec<u8> {
        let reply = call(s, badge, op, payload);
        assert_eq!(code(&reply), None, "op {op} failed");
        reply.1
    }

    fn path_op(s: &mut Service, op: u32, payload: &[u8]) {
        ok(s, 0, op, payload);
    }

    fn write_file(s: &mut Service, path: &[u8], data: &[u8]) {
        let mut p = 0u64.to_le_bytes().to_vec();
        p.extend_from_slice(&(path.len() as u16).to_le_bytes());
        p.extend_from_slice(path);
        p.extend_from_slice(data);
        path_op(s, crate::protocol::WRITE, &p);
    }

    fn grant_payload(rights: u8, app: u64, path: &[u8]) -> Vec<u8> {
        let mut p = vec![rights];
        p.extend_from_slice(&app.to_le_bytes());
        p.extend_from_slice(path);
        p
    }

    /// Grant `path` and return the badge the caller would mint.
    fn grant(s: &mut Service, rights: u8, app: u64, path: &[u8]) -> u64 {
        let reply = call(s, 0, GRANT, &grant_payload(rights, app, path));
        assert_eq!(code(&reply), None, "grant {path:?}");
        let badge = u64::from_le_bytes(reply.1[..8].try_into().unwrap());
        assert_eq!(reply.0.mint, Some(badge));
        badge
    }

    fn read_all(s: &mut Service, badge: u64) -> Vec<u8> {
        let mut data = Vec::new();
        loop {
            let reply = ok(s, badge, READ_AT, &(data.len() as u64).to_le_bytes());
            let size = u64::from_le_bytes(reply[..8].try_into().unwrap());
            data.extend_from_slice(&reply[8..]);
            if data.len() as u64 >= size || reply.len() == 8 {
                return data;
            }
        }
    }

    fn replace(s: &mut Service, badge: u64, data: &[u8]) -> Option<u32> {
        let begin = call(s, badge, REPLACE_BEGIN, &(data.len() as u64).to_le_bytes());
        if code(&begin).is_some() {
            return code(&begin);
        }
        for chunk in data.chunks(3000) {
            let c = call(s, badge, REPLACE_CHUNK, chunk);
            if code(&c).is_some() {
                return code(&c);
            }
        }
        code(&call(s, badge, REPLACE_COMMIT, &[]))
    }

    #[test]
    fn a_file_grant_reads_replaces_and_follows_renames() {
        let mut s = service();
        write_file(&mut s, b"/a.txt", b"old");
        let b = grant(&mut s, RW, 9, b"/a.txt");
        let stat = ok(&mut s, b, STAT, &[]);
        assert_eq!(stat[..2], [KIND_FILE, RW]);
        assert_eq!(u64::from_le_bytes(stat[2..10].try_into().unwrap()), 3);
        assert_eq!(&stat[18..], b"a.txt");
        assert_eq!(read_all(&mut s, b), b"old");
        // A save larger than one message, in one transaction.
        let new: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(replace(&mut s, b, &new), None);
        assert_eq!(read_all(&mut s, b), new);
        // Renamed and moved by someone else: the grant follows the file.
        path_op(&mut s, MKDIR, b"/docs");
        let mut mv = (6u16).to_le_bytes().to_vec();
        mv.extend_from_slice(b"/a.txt/docs/b.txt");
        path_op(&mut s, RENAME, &mv);
        assert_eq!(read_all(&mut s, b), new);
        // A shorter save truncates.
        assert_eq!(replace(&mut s, b, b"short"), None);
        assert_eq!(read_all(&mut s, b), b"short");
        // Deleted: gone, not some other file.
        path_op(&mut s, crate::protocol::REMOVE, b"/docs/b.txt");
        assert_eq!(code(&call(&mut s, b, STAT, &[])), Some(ERR_NOT_FOUND));
    }

    /// The `GRANT` reply after the badge: kind, object, parent and name.
    fn granted_object(reply: &[u8]) -> (u8, u64, u64, &[u8]) {
        (
            reply[8],
            u64::from_le_bytes(reply[9..17].try_into().unwrap()),
            u64::from_le_bytes(reply[17..25].try_into().unwrap()),
            &reply[25..],
        )
    }

    fn grant_object_payload(rights: u8, app: u64, obj: u64, parent: u64) -> Vec<u8> {
        let mut p = vec![rights];
        for word in [app, obj, parent] {
            p.extend_from_slice(&word.to_le_bytes());
        }
        p
    }

    #[test]
    fn a_kept_grant_is_found_again_by_object_after_a_rename() {
        let mut s = service();
        path_op(&mut s, MKDIR, b"/docs");
        write_file(&mut s, b"/docs/a.txt", b"kept");
        let reply = ok(&mut s, 0, GRANT, &grant_payload(RW, 4, b"/docs/a.txt"));
        let (kind, obj, parent, name) = granted_object(&reply);
        assert_eq!((kind, name), (KIND_FILE, &b"a.txt"[..]));
        let folder = ok(&mut s, 0, GRANT, &grant_payload(RIGHT_READ, 4, b"/docs"));
        assert_eq!(granted_object(&folder).1, parent);
        let root = ok(&mut s, 0, GRANT, &grant_payload(RIGHT_READ, 4, b"/"));
        assert_eq!(granted_object(&root).1, granted_object(&root).2);
        // Next session: renamed in its folder, found again under its new name.
        assert_eq!(s.grants().remove_app(4), 3);
        let mut mv = (11u16).to_le_bytes().to_vec();
        mv.extend_from_slice(b"/docs/a.txt/docs/b.txt");
        path_op(&mut s, RENAME, &mv);
        let again = call(
            &mut s,
            0,
            GRANT_OBJECT,
            &grant_object_payload(RW, 5, obj, parent),
        );
        assert_eq!(code(&again), None);
        assert_eq!(
            granted_object(&again.1),
            (KIND_FILE, obj, parent, &b"b.txt"[..])
        );
        let badge = again.0.mint.unwrap();
        assert_eq!(read_all(&mut s, badge), b"kept");
        // The root and a folder come back too.
        let root_obj = granted_object(&root).1;
        let r = call(
            &mut s,
            0,
            GRANT_OBJECT,
            &grant_object_payload(RIGHT_READ, 5, root_obj, root_obj),
        );
        assert_eq!(code(&r), None);
        assert_eq!(granted_object(&r.1).3, b"/");
        // Moved to another folder or removed: not found, never another object.
        path_op(&mut s, MKDIR, b"/other");
        let mut mv = (11u16).to_le_bytes().to_vec();
        mv.extend_from_slice(b"/docs/b.txt/other/b.txt");
        path_op(&mut s, RENAME, &mv);
        let moved = call(
            &mut s,
            0,
            GRANT_OBJECT,
            &grant_object_payload(RW, 5, obj, parent),
        );
        assert_eq!(code(&moved), Some(ERR_NOT_FOUND));
        // Malformed: wrong length, bad rights.
        let mut long = grant_object_payload(RW, 5, obj, parent);
        long.push(0);
        assert_eq!(
            code(&call(&mut s, 0, GRANT_OBJECT, &long)),
            Some(ERR_MALFORMED)
        );
        let bad = grant_object_payload(RIGHT_WRITE, 5, obj, parent);
        assert_eq!(
            code(&call(&mut s, 0, GRANT_OBJECT, &bad)),
            Some(ERR_MALFORMED)
        );
        // Only the powerbox's own sender may.
        assert_ne!(
            code(&call(
                &mut s,
                badge,
                GRANT_OBJECT,
                &grant_object_payload(RW, 5, obj, parent)
            )),
            None
        );
    }

    #[test]
    fn the_powerbox_private_directory_is_never_granted() {
        let mut s = service();
        // The powerbox's own sender keeps its records there.
        path_op(&mut s, MKDIR, b"/config");
        path_op(&mut s, MKDIR, b"/config/powerbox");
        write_file(&mut s, b"/config/powerbox/grants", b"records");
        let mut read = 0u64.to_le_bytes().to_vec();
        read.extend_from_slice(b"/config/powerbox/grants");
        assert!(ok(&mut s, 0, crate::protocol::READ, &read).ends_with(b"records"));
        // Ordinary clients do not reach it.
        let mut out = [0; 64];
        let (op, _) = s.handle(Access::General, crate::protocol::READ, &read, &mut out, 1);
        assert_eq!(op, FAILURE);
        // Neither by path, nor below a granted folder, nor by object number.
        for path in [&b"/config/powerbox"[..], b"/config/powerbox/grants"] {
            let g = call(&mut s, 0, GRANT, &grant_payload(RIGHT_READ, 1, path));
            assert_eq!(code(&g), Some(ERR_DENIED), "{path:?}");
        }
        let config = ok(&mut s, 0, GRANT, &grant_payload(RW, 1, b"/config"));
        let (_, config_obj, _, _) = granted_object(&config);
        let config_badge = u64::from_le_bytes(config[..8].try_into().unwrap());
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"powerbox/grants");
        assert_eq!(
            code(&call(&mut s, config_badge, OPEN, &p)),
            Some(ERR_DENIED)
        );
        let mut p = vec![KIND_DIR, RW];
        p.extend_from_slice(b"powerbox");
        assert_eq!(
            code(&call(&mut s, config_badge, CREATE, &p)),
            Some(ERR_DENIED)
        );
        let (fs, vol) = s.fs().unwrap();
        let private = fs.resolve(vol, b"/config/powerbox").unwrap();
        let grants = fs.resolve(vol, b"/config/powerbox/grants").unwrap();
        for (obj, parent) in [(private, config_obj), (grants, private)] {
            let g = call(
                &mut s,
                0,
                GRANT_OBJECT,
                &grant_object_payload(RIGHT_READ, 1, obj, parent),
            );
            assert_eq!(code(&g), Some(ERR_DENIED));
            assert_eq!(g.0.mint, None);
        }
    }

    #[test]
    fn read_only_grants_cannot_change_anything() {
        let mut s = service();
        let b = grant(&mut s, RIGHT_READ, 1, b"/readme.txt");
        assert_eq!(replace(&mut s, b, b"x"), Some(ERR_DENIED));
        assert!(read_all(&mut s, b).starts_with(b"Welcome"));
        let root = grant(&mut s, RIGHT_READ, 1, b"/");
        assert_eq!(
            code(&call(&mut s, root, CREATE, &[KIND_FILE, RIGHT_READ, b'n'])),
            Some(ERR_DENIED)
        );
        let mut open = vec![RW];
        open.extend_from_slice(b"readme.txt");
        assert_eq!(code(&call(&mut s, root, OPEN, &open)), Some(ERR_DENIED));
        // Rights other than read or read-write are malformed.
        for rights in [0, RIGHT_WRITE, 4, 0xff] {
            let g = call(&mut s, 0, GRANT, &grant_payload(rights, 1, b"/readme.txt"));
            assert_eq!(code(&g), Some(ERR_MALFORMED), "rights {rights}");
        }
    }

    #[test]
    fn folder_grants_list_open_and_create_below_only() {
        let mut s = service();
        path_op(&mut s, MKDIR, b"/proj");
        path_op(&mut s, MKDIR, b"/proj/src");
        write_file(&mut s, b"/proj/src/main.rs", b"fn main() {}");
        write_file(&mut s, b"/secret.txt", b"no");
        let dir = grant(&mut s, RW, 3, b"/proj");
        let list = ok(&mut s, dir, LIST_AT, &0u32.to_le_bytes());
        assert_eq!(u32::from_le_bytes(list[..4].try_into().unwrap()), 1);
        assert!(list.ends_with(b"src"));
        let mut open = vec![RIGHT_READ];
        open.extend_from_slice(b"src/main.rs");
        let reply = call(&mut s, dir, OPEN, &open);
        assert_eq!(reply.1, [KIND_FILE]);
        let file = reply.0.mint.unwrap();
        assert_eq!(read_all(&mut s, file), b"fn main() {}");
        // Opened read-only: no write through it, though the folder may.
        assert_eq!(replace(&mut s, file, b"x"), Some(ERR_DENIED));
        for bad in [
            &b"../secret.txt"[..],
            b"src/../../secret.txt",
            b"/secret.txt",
            b"./src",
            b"src//main.rs",
            b"",
            b"src/main.rs/x",
        ] {
            let mut p = vec![RIGHT_READ];
            p.extend_from_slice(bad);
            let r = call(&mut s, dir, OPEN, &p);
            assert!(code(&r).is_some() && r.0.mint.is_none(), "{bad:?}");
        }
        let reply = call(&mut s, dir, CREATE, &[KIND_FILE, RW, b'n', b'.', b't']);
        assert_eq!(code(&reply), None);
        let new = reply.0.mint.unwrap();
        assert_eq!(replace(&mut s, new, b"made"), None);
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"n.t");
        let again = call(&mut s, dir, OPEN, &p).0.mint.unwrap();
        assert_eq!(read_all(&mut s, again), b"made");
        assert_eq!(
            code(&call(
                &mut s,
                dir,
                CREATE,
                &[KIND_FILE, RW, b'n', b'.', b't']
            )),
            Some(ERR_EXISTS)
        );
        assert_eq!(
            code(&call(&mut s, dir, CREATE, &[KIND_DIR, RW, b'.', b'.'])),
            Some(ERR_INVALID_NAME)
        );
        // A file is not a folder and the other way round.
        assert_eq!(
            code(&call(&mut s, file, LIST_AT, &0u32.to_le_bytes())),
            Some(ERR_NOT_A_DIRECTORY)
        );
        assert_eq!(
            code(&call(&mut s, dir, READ_AT, &0u64.to_le_bytes())),
            Some(ERR_IS_A_DIRECTORY)
        );
    }

    #[test]
    fn settings_directories_stay_out_of_reach() {
        let mut s = service();
        // As the settings service would make them.
        for p in [
            &b"/system"[..],
            b"/system/settings",
            b"/user",
            b"/user/settings",
        ] {
            s.handle(Access::Settings, MKDIR, p, &mut [0; 64], 1);
        }
        let mut conf = 0u64.to_le_bytes().to_vec();
        conf.extend_from_slice(&26u16.to_le_bytes());
        conf.extend_from_slice(b"/user/settings/secret.conf");
        conf.extend_from_slice(b"k=v");
        s.handle(
            Access::Settings,
            crate::protocol::WRITE,
            &conf,
            &mut [0; 64],
            1,
        );
        for path in [
            &b"/user/settings/secret.conf"[..],
            b"/system/settings",
            b"/user/../user/settings",
        ] {
            for rights in [RIGHT_READ, RW] {
                let g = call(&mut s, 0, GRANT, &grant_payload(rights, 1, path));
                assert_eq!(code(&g), Some(ERR_DENIED), "{path:?}");
                assert_eq!(g.0.mint, None);
            }
        }
        // A folder above them may be granted, but not opened into them or used to block them.
        let root = grant(&mut s, RW, 1, b"/");
        let user = grant(&mut s, RW, 1, b"/user");
        for (dir, rel) in [
            (root, &b"user/settings/secret.conf"[..]),
            (root, b"system/settings"),
            (user, b"settings"),
        ] {
            let mut p = vec![RIGHT_READ];
            p.extend_from_slice(rel);
            assert_eq!(
                code(&call(&mut s, dir, OPEN, &p)),
                Some(ERR_DENIED),
                "{rel:?}"
            );
        }
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"user");
        assert_eq!(code(&call(&mut s, root, OPEN, &p)), None);
        assert_eq!(
            code(&call(&mut s, user, CREATE, &[KIND_FILE, RW, b's'])),
            None
        );
        let mut blocked = vec![KIND_FILE, RW];
        blocked.extend_from_slice(b"settings");
        assert_eq!(
            code(&call(&mut s, user, CREATE, &blocked)),
            Some(ERR_DENIED)
        );
        // Before the settings directories exist, neither they nor the ones above can be made
        // through a grant.
        let mut fresh = service();
        let root = grant(&mut fresh, RW, 1, b"/");
        for name in [&b"system"[..], b"user"] {
            for kind in [KIND_FILE, KIND_DIR] {
                let mut p = vec![kind, RW];
                p.extend_from_slice(name);
                assert_eq!(
                    code(&call(&mut fresh, root, CREATE, &p)),
                    Some(ERR_DENIED),
                    "{name:?}"
                );
            }
        }
    }

    #[test]
    fn badges_and_the_powerbox_ops_are_kept_apart() {
        let mut s = service();
        let b = grant(&mut s, RW, 5, b"/readme.txt");
        // A badge reaches no path op and no powerbox op.
        for op in [crate::protocol::LIST, READ, GRANT, REVOKE, REVOKE_APP] {
            let r = call(&mut s, b, op, &grant_payload(RW, 5, b"/"));
            assert_eq!(code(&r), Some(ERR_MALFORMED), "op {op}");
            assert_eq!(r.0.mint, None);
        }
        // The powerbox reaches no object op without a badge.
        for op in [STAT, READ_AT, REPLACE_BEGIN] {
            assert!(code(&call(&mut s, 0, op, &[])).is_some(), "op {op}");
        }
        // An unknown badge is revoked, not someone else's.
        assert_eq!(code(&call(&mut s, b + 1, STAT, &[])), Some(ERR_REVOKED));
        // The powerbox keeps the path ops of an ordinary client, never the settings.
        assert_eq!(
            code(&call(
                &mut s,
                0,
                crate::protocol::READ,
                b"\0\0\0\0\0\0\0\0/readme.txt"
            )),
            None
        );
        let mut bad = 0u64.to_le_bytes().to_vec();
        bad.extend_from_slice(b"/system/settings/a");
        assert_eq!(
            code(&call(&mut s, 0, crate::protocol::READ, &bad)),
            Some(ERR_DENIED)
        );
    }

    #[test]
    fn revoking_removes_rows_and_badges_are_never_reused() {
        let mut s = service();
        let a1 = grant(&mut s, RW, 1, b"/readme.txt");
        let a2 = grant(&mut s, RIGHT_READ, 1, b"/");
        let b1 = grant(&mut s, RIGHT_READ, 2, b"/readme.txt");
        ok(&mut s, 0, REVOKE, &a1.to_le_bytes());
        assert_eq!(code(&call(&mut s, a1, STAT, &[])), Some(ERR_REVOKED));
        assert_eq!(
            code(&call(&mut s, 0, REVOKE, &a1.to_le_bytes())),
            Some(ERR_NOT_FOUND)
        );
        // What a folder grant opened belongs to the same app.
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"readme.txt");
        let a3 = call(&mut s, a2, OPEN, &p).0.mint.unwrap();
        assert_eq!(
            ok(&mut s, 0, REVOKE_APP, &1u64.to_le_bytes()),
            2u32.to_le_bytes()
        );
        for b in [a2, a3] {
            assert_eq!(code(&call(&mut s, b, STAT, &[])), Some(ERR_REVOKED));
        }
        assert_eq!(code(&call(&mut s, b1, STAT, &[])), None);
        let next = grant(&mut s, RW, 1, b"/readme.txt");
        assert!(next > a3 && next > b1);
        assert_eq!(s.grants().len(), 2);
    }

    #[test]
    fn revoking_a_folder_grant_takes_what_was_opened_through_it() {
        let mut s = service();
        path_op(&mut s, MKDIR, b"/proj");
        path_op(&mut s, MKDIR, b"/proj/src");
        write_file(&mut s, b"/proj/src/a.rs", b"a");
        let dir = grant(&mut s, RW, 1, b"/proj");
        let other = grant(&mut s, RIGHT_READ, 1, b"/readme.txt");
        let mut p = vec![RW];
        p.extend_from_slice(b"src");
        let src = call(&mut s, dir, OPEN, &p).0.mint.unwrap();
        // Two levels down, and a file created there.
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"a.rs");
        let file = call(&mut s, src, OPEN, &p).0.mint.unwrap();
        let made = call(&mut s, src, CREATE, &[KIND_FILE, RW, b'n'])
            .0
            .mint
            .unwrap();
        ok(&mut s, 0, REVOKE, &dir.to_le_bytes());
        for b in [dir, src, file, made] {
            assert_eq!(code(&call(&mut s, b, STAT, &[])), Some(ERR_REVOKED), "{b}");
        }
        // Other grants of the same app stay.
        assert_eq!(code(&call(&mut s, other, STAT, &[])), None);
        assert_eq!(s.grants().len(), 1);
        // Revoking a row opened below a folder takes only that row.
        let dir = grant(&mut s, RW, 1, b"/proj");
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"src");
        let src = call(&mut s, dir, OPEN, &p).0.mint.unwrap();
        ok(&mut s, 0, REVOKE, &src.to_le_bytes());
        assert_eq!(code(&call(&mut s, dir, STAT, &[])), None);
    }

    #[test]
    fn grant_table_limits_hold() {
        let mut s = service();
        for _ in 0..MAX_GRANTS_PER_APP {
            grant(&mut s, RIGHT_READ, 1, b"/readme.txt");
        }
        let full = call(
            &mut s,
            0,
            GRANT,
            &grant_payload(RIGHT_READ, 1, b"/readme.txt"),
        );
        assert_eq!((code(&full), full.0.mint), (Some(ERR_GRANTS_FULL), None));
        let root = grant(&mut s, RIGHT_READ, 2, b"/");
        ok(&mut s, 0, REVOKE_APP, &1u64.to_le_bytes());
        for app in 3..6 {
            for _ in 0..MAX_GRANTS_PER_APP {
                grant(&mut s, RIGHT_READ, app, b"/readme.txt");
            }
        }
        let mut p = vec![RIGHT_READ];
        p.extend_from_slice(b"readme.txt");
        // App 2 holds 1, apps 3-5 hold 3072: the table has 1023 rows left.
        for _ in 0..MAX_GRANTS - 1 - 3 * MAX_GRANTS_PER_APP {
            assert!(call(&mut s, root, OPEN, &p).0.mint.is_some());
        }
        let r = call(&mut s, root, OPEN, &p);
        assert_eq!((code(&r), r.0.mint), (Some(ERR_GRANTS_FULL), None));
    }

    #[test]
    fn saves_are_checked_and_bounded() {
        let mut s = service();
        write_file(&mut s, b"/a", b"keep");
        let a = grant(&mut s, RW, 1, b"/a");
        // Out of order or with the wrong count: the file is untouched.
        assert_eq!(
            code(&call(&mut s, a, REPLACE_CHUNK, b"x")),
            Some(ERR_REPLACE_STATE)
        );
        assert_eq!(
            code(&call(&mut s, a, REPLACE_COMMIT, &[])),
            Some(ERR_REPLACE_STATE)
        );
        ok(&mut s, a, REPLACE_BEGIN, &4u64.to_le_bytes());
        ok(&mut s, a, REPLACE_CHUNK, b"abc");
        assert_eq!(
            code(&call(&mut s, a, REPLACE_COMMIT, &[])),
            Some(ERR_REPLACE_STATE)
        );
        ok(&mut s, a, REPLACE_BEGIN, &2u64.to_le_bytes());
        assert_eq!(
            code(&call(&mut s, a, REPLACE_CHUNK, b"abc")),
            Some(ERR_REPLACE_STATE)
        );
        assert_eq!(
            code(&call(&mut s, a, REPLACE_COMMIT, &[])),
            Some(ERR_REPLACE_STATE)
        );
        assert_eq!(read_all(&mut s, a), b"keep");
        // An empty save empties the file.
        assert_eq!(replace(&mut s, a, b""), None);
        assert_eq!(read_all(&mut s, a), b"");
        // Size limits, and the staging budget over all saves.
        assert_eq!(
            code(&call(
                &mut s,
                a,
                REPLACE_BEGIN,
                &(MAX_REPLACE + 1).to_le_bytes()
            )),
            Some(ERR_TOO_LARGE)
        );
        let b = grant(&mut s, RW, 2, b"/a");
        let c = grant(&mut s, RW, 3, b"/a");
        ok(&mut s, a, REPLACE_BEGIN, &MAX_REPLACE.to_le_bytes());
        ok(&mut s, b, REPLACE_BEGIN, &MAX_REPLACE.to_le_bytes());
        assert_eq!(
            code(&call(&mut s, c, REPLACE_BEGIN, &1u64.to_le_bytes())),
            Some(ERR_BUSY)
        );
        // Starting again, revoking and failing give the memory back.
        ok(&mut s, a, REPLACE_BEGIN, &1u64.to_le_bytes());
        ok(&mut s, 0, REVOKE, &b.to_le_bytes());
        ok(&mut s, c, REPLACE_BEGIN, &MAX_REPLACE.to_le_bytes());
        assert_eq!(
            code(&call(&mut s, a, REPLACE_CHUNK, b"xy")),
            Some(ERR_REPLACE_STATE)
        );
        assert_eq!(s.grants.staged, MAX_REPLACE as usize);
        ok(&mut s, 0, REVOKE_APP, &3u64.to_le_bytes());
        assert_eq!(s.grants.staged, 0);
    }

    #[test]
    fn a_full_pool_keeps_the_old_contents() {
        let mut s = Service::new(256, [3; 32], 1).unwrap();
        write_file(&mut s, b"/a", b"old");
        let a = grant(&mut s, RW, 1, b"/a");
        let big: Vec<u8> = (0..MAX_REPLACE as usize)
            .map(|i| (i * 7 % 255 + 1) as u8)
            .collect();
        assert_eq!(
            replace(&mut s, a, &big),
            Some(crate::protocol::ERR_NO_SPACE)
        );
        assert_eq!(read_all(&mut s, a), b"old");
        assert_eq!(s.grants.staged, 0);
        assert_eq!(replace(&mut s, a, b"new"), None);
        assert_eq!(read_all(&mut s, a), b"new");
    }

    /// Random requests on random badges (a seeded fuzz run, printed on failure): nothing
    /// panics, a capability is minted only for `GRANT`, `GRANT_OBJECT`, `OPEN` and `CREATE` that
    /// succeeded,
    /// the staging account matches the rows, and nothing reaches the settings file.
    #[test]
    fn random_requests_keep_the_invariants() {
        let seed = std::env::var("TFS_OBJECTS_SEED")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0x005e_ed0b_1ec7_u64);
        std::println!("seed {seed} (TFS_OBJECTS_SEED)");
        let mut x = seed | 1;
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut s = service();
        for p in [&b"/user"[..], b"/user/settings"] {
            s.handle(Access::Settings, MKDIR, p, &mut [0; 64], 1);
        }
        let mut conf = 0u64.to_le_bytes().to_vec();
        conf.extend_from_slice(&21u16.to_le_bytes());
        conf.extend_from_slice(b"/user/settings/a.conf");
        conf.extend_from_slice(b"secret");
        s.handle(
            Access::Settings,
            crate::protocol::WRITE,
            &conf,
            &mut [0; 64],
            1,
        );
        path_op(&mut s, MKDIR, b"/d");
        write_file(&mut s, b"/d/f", b"data");
        let conf_obj = s
            .fs()
            .map(|(fs, vol)| fs.resolve(vol, b"/user/settings/a.conf").unwrap())
            .unwrap();
        let names: [&[u8]; 8] = [
            b"/",
            b"/d",
            b"/d/f",
            b"/user",
            b"user/settings",
            b"f",
            b"d",
            b"a.conf",
        ];
        let objs: Vec<u64> = {
            let (fs, vol) = s.fs().unwrap();
            [&b"/"[..], b"/d", b"/d/f", b"/user", b"/user/settings"]
                .iter()
                .map(|p| fs.resolve(vol, p).unwrap())
                .chain([conf_obj, 0, 999])
                .collect()
        };
        let ops = [
            GRANT,
            GRANT_OBJECT,
            REVOKE,
            REVOKE_APP,
            STAT,
            READ_AT,
            LIST_AT,
            OPEN,
            CREATE,
            REPLACE_BEGIN,
            REPLACE_CHUNK,
            REPLACE_COMMIT,
            0,
            99,
        ];
        let mut badges = vec![0u64];
        for i in 0..20_000 {
            let op = ops[rnd() as usize % ops.len()];
            let badge = match rnd() % 4 {
                0 => 0,
                1 => rnd() % 64,
                _ => badges[rnd() as usize % badges.len()],
            };
            let mut payload = Vec::new();
            match rnd() % 4 {
                3 => {
                    payload.push([RIGHT_READ, RW][rnd() as usize % 2]);
                    payload.extend_from_slice(&(rnd() % 4).to_le_bytes());
                    for _ in 0..2 {
                        let obj = objs[rnd() as usize % objs.len()];
                        payload.extend_from_slice(&obj.to_le_bytes());
                    }
                }
                0 => {
                    for _ in 0..rnd() % 24 {
                        payload.push(rnd() as u8);
                    }
                }
                _ => {
                    payload.push([RIGHT_READ, RW, KIND_FILE, KIND_DIR][rnd() as usize % 4]);
                    if rnd() % 2 == 0 {
                        payload.push([RIGHT_READ, RW][rnd() as usize % 2]);
                    } else {
                        payload.extend_from_slice(&(rnd() % 4).to_le_bytes());
                    }
                    payload.extend_from_slice(names[rnd() as usize % names.len()]);
                }
            }
            let (answer, reply) = call(&mut s, badge, op, &payload);
            if let Some(minted) = answer.mint {
                assert!(
                    matches!(op, GRANT | GRANT_OBJECT | OPEN | CREATE),
                    "seed {seed} step {i}"
                );
                assert_eq!(code(&(answer, reply)), None, "seed {seed} step {i}");
                let row = &s.grants.rows[&minted];
                assert_ne!(row.obj, conf_obj, "seed {seed} step {i}: settings granted");
                assert_ne!(row.obj, objs[4], "seed {seed} step {i}: settings granted");
                badges.push(minted);
            }
            let staged: usize = s
                .grants
                .rows
                .values()
                .filter_map(|g| g.staged.as_ref())
                .map(|(t, _)| *t as usize)
                .sum();
            assert_eq!(staged, s.grants.staged, "seed {seed} step {i}");
        }
        // The run reached the object ops, not only the parser's refusals.
        assert!(
            badges.len() > 40,
            "seed {seed}: only {} grants",
            badges.len()
        );
    }

    fn two(from: &[u8], to: &[u8]) -> Vec<u8> {
        [&(from.len() as u16).to_le_bytes(), from, to].concat()
    }

    /// Everything `LIST_BELOW` gives for `rel`, over as many calls as it takes: kind, size,
    /// time, name.
    fn list_below(s: &mut Service, badge: u64, rel: &[u8]) -> Vec<(u8, u64, u64, Vec<u8>)> {
        let mut all = Vec::new();
        loop {
            let start = (all.len() as u32).to_le_bytes();
            let reply = ok(s, badge, LIST_BELOW, &[&start, rel].concat());
            let total = u32::from_le_bytes(reply[..4].try_into().unwrap()) as usize;
            let mut rest = &reply[4..];
            while !rest.is_empty() {
                let end = TIMED_ENTRY_HEADER + rest[1] as usize;
                let word = |at: usize| u64::from_le_bytes(rest[at..at + 8].try_into().unwrap());
                let name = rest[TIMED_ENTRY_HEADER..end].to_vec();
                all.push((rest[0], word(2), word(10), name));
                rest = &rest[end..];
            }
            if all.len() >= total {
                return all;
            }
        }
    }

    fn names(s: &mut Service, badge: u64, rel: &[u8]) -> Vec<Vec<u8>> {
        list_below(s, badge, rel).into_iter().map(|e| e.3).collect()
    }

    /// Copy to the end. Returns the number of calls.
    fn copy(s: &mut Service, badge: u64, from: &[u8], to: &[u8]) -> Result<usize, u32> {
        let mut offset = 0u64;
        for calls in 1.. {
            let payload = [&offset.to_le_bytes()[..], &two(from, to)].concat();
            let reply = call(s, badge, COPY_BELOW, &payload);
            if let Some(e) = code(&reply) {
                return Err(e);
            }
            offset = u64::from_le_bytes(reply.1[..8].try_into().unwrap());
            if offset >= u64::from_le_bytes(reply.1[8..16].try_into().unwrap()) {
                return Ok(calls);
            }
        }
        unreachable!()
    }

    /// A home as it is in use, granted whole.
    fn home(s: &mut Service, rights: u8) -> u64 {
        for folder in [
            &b"/user"[..],
            b"/user/apps",
            b"/user/apps/game",
            b"/user/Documents",
        ] {
            path_op(s, MKDIR, folder);
        }
        let mut out = vec![0; MAX_REPLY];
        s.handle(Access::Settings, MKDIR, b"/user/settings", &mut out, 2);
        write_file(s, b"/user/apps/game/best", b"42");
        write_file(s, b"/user/a.txt", b"hello");
        grant(s, rights, 3, b"/user")
    }

    #[test]
    fn a_home_grant_lists_without_the_closed_folders_and_leaves_no_rows() {
        let mut s = service();
        let b = home(&mut s, RW);
        assert_eq!(names(&mut s, b, b""), [&b"Documents"[..], b"a.txt"]);
        let entry = &list_below(&mut s, b, b"")[1];
        assert_eq!((entry.0, entry.1, entry.2), (KIND_FILE, 5, 2));
        for rel in [&b"settings"[..], b"apps", b"apps/game", b"apps/game/best"] {
            let reply = call(&mut s, b, LIST_BELOW, &[&[0; 4], rel].concat());
            assert_eq!(code(&reply), Some(ERR_DENIED), "{rel:?}");
            let open = call(&mut s, b, OPEN, &[&[RIGHT_READ], rel].concat());
            assert_eq!(code(&open), Some(ERR_DENIED), "{rel:?}");
        }
        for (rel, want) in [
            (&b"a.txt"[..], ERR_NOT_A_DIRECTORY),
            (b"gone", ERR_NOT_FOUND),
            (b"..", ERR_INVALID_NAME),
            (b"/Documents", ERR_INVALID_NAME),
            (b"Documents/", ERR_INVALID_NAME),
        ] {
            let reply = call(&mut s, b, LIST_BELOW, &[&[0; 4], rel].concat());
            assert_eq!(code(&reply), Some(want), "{rel:?}");
        }
        assert_eq!(s.grants().len(), 1);
    }

    #[test]
    fn the_unlock_opens_app_data_for_the_file_manager_alone_and_only_while_it_lasts() {
        use crate::protocol::{SYSTEM_ASK, SYSTEM_LOCK, TRASH_BELOW};
        let mut s = service();
        s.set_clock(|| 1);
        let b = home(&mut s, RW);
        let other = grant(&mut s, RW, 4, b"/user");
        call(&mut s, b, SYSTEM_ASK, &[1]);
        let attempt = s.unlock_begin().unwrap();
        s.unlock_end(&attempt, Ok(())).unwrap();

        // The home looks as before: the folder has a place of its own.
        assert_eq!(names(&mut s, b, b""), [&b"Documents"[..], b"a.txt"]);
        assert_eq!(names(&mut s, b, b"apps"), [&b"game"[..]]);
        assert_eq!(names(&mut s, b, b"apps/game"), [&b"best"[..]]);
        copy(&mut s, b, b"apps/game/best", b"Documents/best").unwrap();
        ok(&mut s, b, MKDIR_BELOW, b"apps/game/new");
        ok(&mut s, b, TRASH_BELOW, b"apps/game/new");

        let denied = |s: &mut Service, badge, op, payload: &[u8]| {
            assert_eq!(code(&call(s, badge, op, payload)), Some(ERR_DENIED), "{op}");
        };
        let list = |rel: &[u8]| [&[0; 4], rel].concat();
        // Nothing that lasts, not the folder itself, and nothing else that is closed.
        denied(&mut s, b, OPEN, &[&[RIGHT_READ][..], b"apps/game"].concat());
        denied(&mut s, b, REMOVE_BELOW, b"apps");
        denied(&mut s, b, RENAME_BELOW, &two(b"apps", b"mine"));
        denied(&mut s, b, LIST_BELOW, &list(b"settings"));
        denied(&mut s, b, LIST_BELOW, &list(b".trash"));
        denied(&mut s, other, LIST_BELOW, &list(b"apps"));

        call(&mut s, b, SYSTEM_LOCK, b"");
        denied(&mut s, b, LIST_BELOW, &list(b"apps"));
        denied(&mut s, b, LIST_BELOW, &list(b"apps/game"));
        denied(&mut s, b, REMOVE_BELOW, b"apps/game/best");
    }

    /// The file manager's look at the system (ADR-0045 section 10): the grant is on the root.
    #[test]
    fn a_read_grant_on_the_root_shows_no_closed_folder_and_changes_nothing() {
        let mut s = service();
        home(&mut s, RW);
        let mut out = vec![0; MAX_REPLY];
        for (access, folder) in [
            (Access::General, &b"/system"[..]),
            (Access::Settings, b"/system/settings"),
            (Access::General, b"/config"),
        ] {
            s.handle(access, MKDIR, folder, &mut out, 2);
        }
        let protected: Vec<_> = closed_roots().map(<[u8]>::to_vec).collect();
        let b = grant(&mut s, RIGHT_READ, 3, b"/");
        let top = names(&mut s, b, b"");
        for folder in [&b"config"[..], b"system", b"user"] {
            assert!(top.iter().any(|n| n == folder), "{folder:?}");
            for name in names(&mut s, b, folder) {
                let path = [b"/", folder, b"/", &name].concat();
                assert!(!protected.contains(&path), "{path:?} is listed");
            }
        }
        for (rel, want) in [
            (&b"user/a.txt"[..], None),
            (b"user/settings", Some(ERR_DENIED)),
            (b"user/apps", Some(ERR_DENIED)),
            (b"user/apps/game/best", Some(ERR_DENIED)),
            (b"system/settings", Some(ERR_DENIED)),
        ] {
            let open = call(&mut s, b, OPEN, &[&[RIGHT_READ], rel].concat());
            assert_eq!(code(&open), want, "{rel:?}");
            let write = call(&mut s, b, OPEN, &[&[RW], rel].concat());
            assert!(code(&write).is_some(), "{rel:?}");
        }
        for (op, payload) in [
            (MKDIR_BELOW, b"new".to_vec()),
            (REMOVE_BELOW, b"user/a.txt".to_vec()),
            (RENAME_BELOW, two(b"user/a.txt", b"b.txt")),
            (
                COPY_BELOW,
                [&[0; 8][..], &two(b"user/a.txt", b"b.txt")].concat(),
            ),
        ] {
            assert_eq!(
                code(&call(&mut s, b, op, &payload)),
                Some(ERR_DENIED),
                "{op}"
            );
        }
    }

    #[test]
    fn grants_reach_what_comes_with_toren_only_to_look() {
        let mut s = service();
        home(&mut s, RW);
        s.show_assets(vec![crate::service::shipped::Asset {
            name: b"logo.png",
            data: b"picture",
        }]);
        // Before and after the volume has a `/system` of its own.
        for _ in 0..2 {
            let b = grant(&mut s, RW, 3, b"/");
            assert!(names(&mut s, b, b"").contains(&b"system".to_vec()));
            assert_eq!(names(&mut s, b, b"system"), [b"assets"]);
            let logo = &list_below(&mut s, b, b"system/assets")[0];
            assert_eq!((logo.0, logo.1), (KIND_FILE, 7));
            let rel = &b"system/assets/logo.png"[..];
            let opened = call(&mut s, b, OPEN, &[&[RIGHT_READ], rel].concat());
            let stat = ok(&mut s, opened.0.mint.unwrap(), STAT, b"");
            assert_eq!(&stat[..2], [KIND_FILE, RIGHT_READ]);
            let file = grant(&mut s, RIGHT_READ, 4, b"/system/assets/logo.png");
            assert_eq!(&ok(&mut s, file, READ_AT, &[0; 8])[8..], b"picture");
            for (op, payload) in [
                (OPEN, [&[RW], rel].concat()),
                (OPEN, [&[RW], &b"system/assets"[..]].concat()),
                (MKDIR_BELOW, b"system/assets/new".to_vec()),
                (MKDIR_BELOW, b"system/assets".to_vec()),
                (REMOVE_BELOW, rel.to_vec()),
                (RENAME_BELOW, two(rel, b"mine.png")),
                (RENAME_BELOW, two(b"user/a.txt", rel)),
            ] {
                let reply = call(&mut s, b, op, &payload);
                assert_eq!(code(&reply), Some(ERR_DENIED), "{op}");
            }
            let assets = call(&mut s, 0, GRANT, &grant_payload(RW, 3, b"/system/assets"));
            assert_eq!(code(&assets), Some(ERR_DENIED));
            let file = call(
                &mut s,
                0,
                GRANT,
                &grant_payload(RW, 3, b"/system/assets/logo.png"),
            );
            assert_eq!(code(&file), Some(ERR_DENIED));
            let _ = call(&mut s, 0, MKDIR, b"/system");
        }
    }

    #[test]
    fn a_large_folder_lists_whole_and_shows_a_change_at_once() {
        let mut s = service();
        let b = home(&mut s, RW);
        for i in 0..300 {
            ok(
                &mut s,
                b,
                MKDIR_BELOW,
                format!("Documents/{i:03}").as_bytes(),
            );
        }
        let all = names(&mut s, b, b"Documents");
        assert_eq!(all.len(), 300);
        assert!(all.is_sorted());
        assert!(s.last_list.entries.is_some());
        // A change between two parts of a list, through this grant and by path.
        ok(&mut s, b, REMOVE_BELOW, b"Documents/000");
        assert_eq!(names(&mut s, b, b"Documents")[0], b"001");
        path_op(&mut s, crate::protocol::REMOVE, b"/user/Documents/001");
        assert_eq!(names(&mut s, b, b"Documents").len(), 298);
    }

    #[test]
    fn rename_moves_and_never_replaces() {
        let mut s = service();
        let b = home(&mut s, RW);
        let run = |s: &mut Service, from: &[u8], to: &[u8]| {
            code(&call(s, b, RENAME_BELOW, &two(from, to)))
        };
        assert_eq!(run(&mut s, b"a.txt", b"Documents/b.txt"), None);
        assert_eq!(names(&mut s, b, b"Documents"), [b"b.txt"]);
        write_file(&mut s, b"/user/c.txt", b"other");
        for (from, to, want) in [
            (&b"c.txt"[..], &b"Documents/b.txt"[..], ERR_EXISTS),
            (b"c.txt", b"c.txt", ERR_EXISTS),
            (b"gone", b"new", ERR_NOT_FOUND),
            (b"gone", b"c.txt", ERR_NOT_FOUND),
            (b"c.txt", b"gone/c.txt", ERR_NOT_FOUND),
            (b"c.txt", b"../c.txt", ERR_INVALID_NAME),
            (b"c.txt", b"", ERR_INVALID_NAME),
            // The closed folders stay where they are, and nothing gets in or out.
            (b"apps", b"mine", ERR_DENIED),
            (b"settings", b"mine", ERR_DENIED),
            (b"apps/game/best", b"best", ERR_DENIED),
            (b"c.txt", b"apps/game/c.txt", ERR_DENIED),
            (b"c.txt", b"settings/c.txt", ERR_DENIED),
        ] {
            assert_eq!(run(&mut s, from, to), Some(want), "{from:?} {to:?}");
        }
        ok(&mut s, b, MKDIR_BELOW, b"Documents/deep");
        assert_eq!(
            run(&mut s, b"Documents", b"Documents/deep/x"),
            Some(crate::protocol::ERR_INVALID_RENAME)
        );
        assert_eq!(
            code(&call(&mut s, b, RENAME_BELOW, &[9, 0, b'a'])),
            Some(ERR_MALFORMED)
        );
    }

    #[test]
    fn remove_and_mkdir_below() {
        let mut s = service();
        let b = home(&mut s, RW);
        let run = |s: &mut Service, op, rel: &[u8]| code(&call(s, b, op, rel));
        assert_eq!(run(&mut s, MKDIR_BELOW, b"Documents/new"), None);
        assert_eq!(run(&mut s, MKDIR_BELOW, b"Documents/new"), Some(ERR_EXISTS));
        assert_eq!(
            run(&mut s, REMOVE_BELOW, b"Documents"),
            Some(crate::protocol::ERR_NOT_EMPTY)
        );
        assert_eq!(run(&mut s, REMOVE_BELOW, b"Documents/new"), None);
        assert_eq!(run(&mut s, REMOVE_BELOW, b"a.txt"), None);
        assert_eq!(run(&mut s, REMOVE_BELOW, b"a.txt"), Some(ERR_NOT_FOUND));
        for rel in [&b"apps"[..], b"settings", b"apps/game/best"] {
            assert_eq!(run(&mut s, REMOVE_BELOW, rel), Some(ERR_DENIED));
            assert_eq!(run(&mut s, MKDIR_BELOW, rel), Some(ERR_DENIED));
        }
    }

    #[test]
    fn a_copy_takes_a_part_at_a_time_and_keeps_the_time() {
        let mut s = service();
        let b = home(&mut s, RW);
        let big: Vec<u8> = (0..COPY_STEP + 70_000).map(|i| (i % 251) as u8).collect();
        for (i, part) in big.chunks(60_000).enumerate() {
            let mut p = (i as u64 * 60_000).to_le_bytes().to_vec();
            p.extend_from_slice(&13u16.to_le_bytes());
            p.extend_from_slice(b"/user/big.bin");
            p.extend_from_slice(part);
            path_op(&mut s, crate::protocol::WRITE, &p);
        }
        let mut out = vec![0; MAX_REPLY];
        let first = [&0u64.to_le_bytes()[..], &two(b"big.bin", b"Documents/big")].concat();
        // Later than the original was written.
        let answer = s.handle_powerbox(b, COPY_BELOW, &first, &mut out, 99);
        assert_eq!((answer.op, answer.len), (COPY_BELOW, 16));
        assert_eq!(out[..8], COPY_STEP.to_le_bytes());
        // A wrong offset changes nothing; the right one goes on.
        for offset in [1, COPY_STEP - 1, u64::MAX] {
            let p = [&offset.to_le_bytes()[..], &first[8..]].concat();
            assert_eq!(
                code(&call(&mut s, b, COPY_BELOW, &p)),
                Some(ERR_REPLACE_STATE)
            );
        }
        let next = [&COPY_STEP.to_le_bytes()[..], &first[8..]].concat();
        ok(&mut s, b, COPY_BELOW, &next);
        let entry = list_below(&mut s, b, b"Documents").remove(0);
        assert_eq!((entry.1, entry.2), (big.len() as u64, 2));
        let copied = grant(&mut s, RIGHT_READ, 3, b"/user/Documents/big");
        assert!(read_all(&mut s, copied) == big);
        assert_eq!(copy(&mut s, b, b"big.bin", b"big2.bin"), Ok(2));
        write_file(&mut s, b"/user/empty", b"");
        assert_eq!(copy(&mut s, b, b"empty", b"empty2"), Ok(1));
        for (from, to, want) in [
            (&b"empty"[..], &b"empty"[..], ERR_EXISTS),
            (b"empty", b"empty2", ERR_EXISTS),
            (b"Documents", b"d", ERR_IS_A_DIRECTORY),
            (b"apps/game/best", b"best", ERR_DENIED),
            (b"empty", b"apps/game/empty", ERR_DENIED),
        ] {
            assert_eq!(copy(&mut s, b, from, to), Err(want), "{from:?} {to:?}");
        }
    }

    #[test]
    fn a_read_only_or_revoked_home_changes_nothing() {
        let mut s = service();
        let b = home(&mut s, RIGHT_READ);
        assert_eq!(names(&mut s, b, b"").len(), 2);
        let copy = [&0u64.to_le_bytes()[..], &two(b"a.txt", b"b.txt")].concat();
        let calls = [
            (MKDIR_BELOW, b"new".to_vec()),
            (REMOVE_BELOW, b"a.txt".to_vec()),
            (RENAME_BELOW, two(b"a.txt", b"b.txt")),
            (COPY_BELOW, copy),
        ];
        for (op, payload) in &calls {
            let reply = call(&mut s, b, *op, payload);
            assert_eq!(code(&reply), Some(ERR_DENIED), "{op}");
        }
        assert_eq!(names(&mut s, b, b"").len(), 2);
        let file = grant(&mut s, RW, 3, b"/user/a.txt");
        for (op, payload) in &calls {
            let reply = call(&mut s, file, *op, payload);
            assert_eq!(code(&reply), Some(ERR_NOT_A_DIRECTORY), "{op}");
        }
        ok(&mut s, 0, REVOKE, &b.to_le_bytes());
        let reply = call(&mut s, b, LIST_BELOW, &[0; 4]);
        assert_eq!(code(&reply), Some(ERR_REVOKED));
    }
}
