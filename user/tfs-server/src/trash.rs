// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's trash can (ADR-0045 section 9), for the file manager's grant alone.
//!
//! [`TRASH_ROOT`] holds one folder per removed thing, named by its number as 16 hexadecimal
//! digits: `item` is the thing itself, moved there whole, and `info` is the path it had below the
//! home. The folder's time is when it was removed. Putting something in the trash and taking it out
//! again are each one transaction, so a crash leaves it in one place or the other, never without
//! its path. No folder grant reaches the trash (`objects.rs`, `closed_roots`).

use super::{Code, Service, code};
use crate::access::{HOME_ROOT, TRASH_ROOT};
use crate::protocol::{
    ERR_DENIED, ERR_EXISTS, ERR_INTERNAL, ERR_INVALID_NAME, ERR_MALFORMED, ERR_NO_SPACE,
    ERR_NOT_A_DIRECTORY, ERR_NOT_FOUND, KIND_FILE, TRASH_BELOW, TRASH_ENTRY_HEADER, TRASH_LIST,
    TRASH_PURGE, TRASH_RESTORE,
};
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use tfs::fs::{DirEntry, FsError, ObjKind};

use super::objects::{kind_byte, put};
use super::trees::REMOVE_STEP;

const ITEM: &[u8] = b"item";
const INFO: &[u8] = b"info";
/// The longest path `info` keeps: an entry of `TRASH_LIST` must fit in one reply.
pub const MAX_FROM: usize = super::MAX_REPLY - 4 - TRASH_ENTRY_HEADER;
/// Most files and folders one `TRASH_PURGE` removes.
const PURGE_STEP: usize = 64;

/// The name of the folder for number `id`.
fn id_name(id: u64) -> [u8; 16] {
    core::array::from_fn(|i| b"0123456789abcdef"[(id >> (60 - 4 * i)) as usize & 15])
}

/// The number a folder in the trash is named by; `None` for a name this module does not make.
fn parse_id(name: &[u8]) -> Option<u64> {
    let id = u64::from_str_radix(core::str::from_utf8(name).ok()?, 16).ok()?;
    (id_name(id) == name).then_some(id)
}

fn is_ours(entry: &DirEntry) -> bool {
    entry.kind == ObjKind::Dir && parse_id(&entry.name).is_some()
}

/// A folder that is being emptied: what is left in it, the last first.
struct Emptying {
    parent: u64,
    name: Vec<u8>,
    obj: u64,
    left: Vec<DirEntry>,
}

impl<D: BlockDevice> Service<D> {
    /// The `TRASH_*` ops, through a grant on the folder `home` that may write.
    pub(super) fn trash(
        &mut self,
        home: u64,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let (fs, vol) = self.fs()?;
        if fs.resolve(vol, HOME_ROOT).map_err(code)? != home {
            return Err(ERR_DENIED);
        }
        if op == TRASH_BELOW {
            return self.trash_below(home, payload);
        }
        // Without a trash there is nothing in it.
        let trash = match fs.resolve(vol, TRASH_ROOT) {
            Ok(trash) => trash,
            Err(FsError::NotFound { .. } | FsError::NoSuchName) if op == TRASH_LIST => {
                return put(out, 0, &0u32.to_le_bytes());
            }
            Err(e) => return Err(code(e)),
        };
        if op == TRASH_LIST {
            let start = <[u8; 4]>::try_from(payload).map_err(|_| ERR_MALFORMED)?;
            return self.trash_list(trash, u32::from_le_bytes(start) as usize, out);
        }
        let (id, rest) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
        let name = id_name(u64::from_le_bytes(*id));
        let (fs, vol) = self.fs()?;
        let folder = fs
            .lookup(vol, trash, &name)
            .map_err(code)?
            .filter(is_ours)
            .ok_or(ERR_NOT_FOUND)?
            .obj;
        match op {
            TRASH_RESTORE => self.trash_restore(home, (trash, &name, folder), rest),
            TRASH_PURGE if rest.is_empty() => {
                let done = self.purge((trash, &name, folder))?;
                put(out, 0, &[u8::from(done)])
            }
            _ => Err(ERR_MALFORMED),
        }
    }

    /// `CLEAR`: remove the folder at `path` with what is in it, a part at a time.
    pub(super) fn clear(&mut self, path: &[u8], out: &mut [u8]) -> Result<usize, Code> {
        let (parent, name) = super::split(path)?;
        let (fs, vol) = self.fs()?;
        let folder = match fs.resolve(vol, parent) {
            Ok(parent) => {
                let entry = fs.lookup(vol, parent, name).map_err(code)?;
                entry.map(|entry| (parent, entry))
            }
            Err(FsError::NotFound { .. } | FsError::NoSuchName) => None,
            Err(e) => return Err(code(e)),
        };
        let done = match folder {
            None => true,
            Some((parent, e)) if e.kind == ObjKind::Dir => self.purge((parent, name, e.obj))?,
            Some(_) => return Err(ERR_NOT_A_DIRECTORY),
        };
        put(out, 0, &[u8::from(done)])
    }

    /// One part of removing a folder. True when it is gone.
    fn purge(&mut self, folder: (u64, &[u8], u64)) -> Result<bool, Code> {
        match self.trash_purge(folder, PURGE_STEP) {
            // On a full disk a smaller step may fit where a large one does not.
            Err(ERR_NO_SPACE) => self.trash_purge(folder, 1),
            done => done,
        }
    }

    fn trash_below(&mut self, home: u64, path: &[u8]) -> Result<usize, Code> {
        if path.len() > MAX_FROM {
            return Err(ERR_INVALID_NAME);
        }
        let from = self.place(home, path)?;
        let (fs, vol) = self.fs()?;
        let source = fs
            .lookup(vol, from.0, from.1)
            .map_err(code)?
            .ok_or(ERR_NOT_FOUND)?;
        let trash_name = TRASH_ROOT.rsplit(|&b| b == b'/').next().unwrap_or_default();
        let result = (|| {
            let trash = match fs.lookup(vol, home, trash_name)? {
                Some(e) if e.kind == ObjKind::Dir => e.obj,
                Some(e) => return Err(FsError::NotADirectory { obj: e.obj }),
                None => fs.mkdir(vol, home, trash_name)?,
            };
            // An object's number is never used again, but a file may have several names, and each
            // can be removed.
            let mut id = source.obj;
            while fs.lookup(vol, trash, &id_name(id))?.is_some() {
                id = id.wrapping_add(1 << 48);
            }
            let folder = fs.mkdir(vol, trash, &id_name(id))?;
            let info = fs.create_at(vol, folder, INFO, None)?;
            fs.write(vol, info, 0, path)?;
            fs.rename(vol, from.0, from.1, folder, ITEM)
        })();
        self.finish(result)
    }

    fn trash_list(&mut self, trash: u64, start: usize, out: &mut [u8]) -> Result<usize, Code> {
        let kept = (self.last_list.dir == trash)
            .then(|| self.last_list.entries.take())
            .flatten();
        let (fs, vol) = self.fs()?;
        let entries = match kept {
            Some(entries) => entries,
            None => {
                let mut entries = fs.read_dir(vol, trash).map_err(code)?;
                entries.retain(is_ours);
                entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                entries
            }
        };
        let total = u32::try_from(entries.len()).map_err(|_| ERR_INTERNAL)?;
        let mut at = put(out, 0, &total.to_le_bytes())?;
        let mut from = alloc::vec![0; MAX_FROM];
        for e in entries.iter().skip(start) {
            let id = parse_id(&e.name).ok_or(ERR_INTERNAL)?;
            // Someone at the shell may have been here: without its item or path an entry is
            // still shown, so that it can be removed.
            let (kind, size) = match fs.lookup(vol, e.obj, ITEM).map_err(code)? {
                Some(item) if item.kind == ObjKind::Dir => (kind_byte(item.kind), 0),
                Some(item) => {
                    let size = fs.stat(vol, item.obj).map_err(code)?.size;
                    (kind_byte(item.kind), size)
                }
                None => (KIND_FILE, 0),
            };
            let len = match fs.lookup(vol, e.obj, INFO).map_err(code)? {
                Some(info) if info.kind == ObjKind::File => {
                    fs.read_into(vol, info.obj, 0, &mut from).map_err(code)?
                }
                _ => 0,
            };
            if at + TRASH_ENTRY_HEADER + len > out.len() {
                break;
            }
            let removed = fs.stat(vol, e.obj).map_err(code)?.mtime_ns;
            at = put(out, at, &id.to_le_bytes())?;
            at = put(out, at, &[kind])?;
            at = put(out, at, &size.to_le_bytes())?;
            at = put(out, at, &removed.to_le_bytes())?;
            at = put(out, at, &(len as u16).to_le_bytes())?;
            at = put(out, at, &from[..len])?;
        }
        self.last_list = super::LastList {
            dir: trash,
            entries: Some(entries),
        };
        Ok(at)
    }

    fn trash_restore(
        &mut self,
        home: u64,
        (trash, name, folder): (u64, &[u8], u64),
        to: &[u8],
    ) -> Result<usize, Code> {
        let to = self.place(home, to)?;
        let (fs, vol) = self.fs()?;
        if fs.lookup(vol, folder, ITEM).map_err(code)?.is_none() {
            return Err(ERR_NOT_FOUND);
        }
        if fs.lookup(vol, to.0, to.1).map_err(code)?.is_some() {
            return Err(ERR_EXISTS);
        }
        let result = (|| {
            fs.rename(vol, folder, ITEM, to.0, to.1)?;
            if fs.lookup(vol, folder, INFO)?.is_some() {
                fs.unlink(vol, folder, INFO)?;
            }
            fs.rmdir(vol, trash, name)
        })();
        self.finish(result)
    }

    /// Remove at most `step` files and folders of an entry in one transaction, from the deepest
    /// up, and about [`REMOVE_STEP`] bytes. True when the entry itself is gone.
    fn trash_purge(
        &mut self,
        (trash, name, folder): (u64, &[u8], u64),
        step: usize,
    ) -> Result<bool, Code> {
        let mut open = Vec::new();
        let mut done = false;
        let result = (|| {
            let mut left = self.trash_entries(folder)?;
            // The path goes last: until then the entry is shown as what it is.
            left.sort_unstable_by_key(|e| e.name != INFO);
            open.push(Emptying {
                parent: trash,
                name: name.to_vec(),
                obj: folder,
                left,
            });
            let (mut removed, mut taken) = (0, 0);
            while removed < step && taken < REMOVE_STEP {
                let Some(at) = open.last_mut() else {
                    done = true;
                    break;
                };
                match at.left.pop() {
                    Some(e) if e.kind == ObjKind::Dir => {
                        let parent = at.obj;
                        let left = self.trash_entries(e.obj)?;
                        open.push(Emptying {
                            parent,
                            name: e.name,
                            obj: e.obj,
                            left,
                        });
                    }
                    Some(e) => {
                        let dir = at.obj;
                        taken += self.unlink(dir, &e.name, e.obj)?;
                        removed += 1;
                    }
                    None => {
                        let (parent, obj) = (at.parent, at.obj);
                        let name = core::mem::take(&mut at.name);
                        open.pop();
                        self.remove_folder(parent, &name, obj)?;
                        removed += 1;
                    }
                }
            }
            done |= open.is_empty();
            Ok(())
        })();
        self.finish(result)?;
        Ok(done)
    }

    fn trash_entries(&mut self, dir: u64) -> Result<Vec<DirEntry>, FsError> {
        match &mut self.fs {
            Some(fs) => fs.read_dir(self.vol, dir),
            None => Err(FsError::Aborted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        ERR_REVOKED, FAILURE, GRANT, KIND_DIR, LIST_BELOW, MKDIR, MKDIR_BELOW, OPEN, REMOVE_BELOW,
        RENAME_BELOW, REVOKE, RIGHT_READ, RIGHT_WRITE, WRITE,
    };
    use crate::service::MAX_REPLY;
    use alloc::{format, vec};

    const NOW: u64 = 5_000;

    fn call(s: &mut Service, badge: u64, op: u32, payload: &[u8]) -> Result<Vec<u8>, u32> {
        let mut out = vec![0; MAX_REPLY];
        let answer = s.handle_powerbox(badge, op, payload, &mut out, NOW);
        out.truncate(answer.len);
        if answer.op == FAILURE {
            return Err(u32::from_le_bytes(out[..4].try_into().unwrap()));
        }
        Ok(out)
    }

    fn write(s: &mut Service, path: &str, data: &[u8]) {
        let head = [&[0; 8][..], &(path.len() as u16).to_le_bytes()].concat();
        call(s, 0, WRITE, &[&head, path.as_bytes(), data].concat()).unwrap();
    }

    fn grant(s: &mut Service, rights: u8, path: &[u8]) -> u64 {
        let payload = [&[rights][..], &3u64.to_le_bytes(), path].concat();
        let reply = call(s, 0, GRANT, &payload).unwrap();
        u64::from_le_bytes(reply[..8].try_into().unwrap())
    }

    /// A home with `a.txt` and `Documents/work/b.txt`, granted whole.
    fn home() -> (Service, u64) {
        let mut s = Service::new(crate::service::POOL_BLOCKS, [7; 32], 1).unwrap();
        for folder in ["/user", "/user/Documents", "/user/Documents/work"] {
            call(&mut s, 0, MKDIR, folder.as_bytes()).unwrap();
        }
        write(&mut s, "/user/a.txt", b"hello");
        write(&mut s, "/user/Documents/work/b.txt", b"b");
        let badge = grant(&mut s, RIGHT_READ | RIGHT_WRITE, b"/user");
        (s, badge)
    }

    /// Number, kind, size, time removed, path it had.
    type Entry = (u64, u8, u64, u64, Vec<u8>);

    fn list(s: &mut Service, badge: u64) -> Vec<Entry> {
        let mut all: Vec<Entry> = Vec::new();
        loop {
            let reply = call(s, badge, TRASH_LIST, &(all.len() as u32).to_le_bytes()).unwrap();
            let total = u32::from_le_bytes(reply[..4].try_into().unwrap()) as usize;
            let mut rest = &reply[4..];
            while !rest.is_empty() {
                let word = |at: usize| u64::from_le_bytes(rest[at..at + 8].try_into().unwrap());
                let end = TRASH_ENTRY_HEADER + u16::from_le_bytes([rest[25], rest[26]]) as usize;
                let from = rest[TRASH_ENTRY_HEADER..end].to_vec();
                all.push((word(0), rest[8], word(9), word(17), from));
                rest = &rest[end..];
            }
            if all.len() >= total {
                return all;
            }
        }
    }

    fn restore(s: &mut Service, badge: u64, id: u64, to: &[u8]) -> Result<(), u32> {
        call(s, badge, TRASH_RESTORE, &[&id.to_le_bytes(), to].concat()).map(drop)
    }

    /// Purge to the end; how many calls it took.
    fn purge(s: &mut Service, badge: u64, id: u64) -> usize {
        let mut calls = 1;
        while call(s, badge, TRASH_PURGE, &id.to_le_bytes()).unwrap() != [1] {
            calls += 1;
        }
        calls
    }

    fn shows(s: &mut Service, badge: u64, folder: &[u8]) -> Vec<u8> {
        call(s, badge, LIST_BELOW, &[&[0; 4], folder].concat()).unwrap()
    }

    #[test]
    fn it_goes_in_whole_and_comes_back_where_the_user_wants() {
        let (mut s, b) = home();
        assert!(list(&mut s, b).is_empty());
        call(&mut s, b, TRASH_BELOW, b"a.txt").unwrap();
        call(&mut s, b, TRASH_BELOW, b"Documents/work").unwrap();
        assert_eq!(call(&mut s, b, TRASH_BELOW, b"a.txt"), Err(ERR_NOT_FOUND));
        let mut entries = list(&mut s, b);
        entries.sort_by(|a, b| a.4.cmp(&b.4));
        let (folder, file) = (entries[0].clone(), entries[1].clone());
        assert_eq!(
            (folder.1, folder.2, folder.3, &folder.4[..]),
            (KIND_DIR, 0, NOW, &b"Documents/work"[..])
        );
        assert_eq!((file.1, file.2, &file.4[..]), (KIND_FILE, 5, &b"a.txt"[..]));
        // Nothing is replaced, and nothing gets out into a closed folder.
        write(&mut s, "/user/a.txt", b"new");
        assert_eq!(restore(&mut s, b, file.0, b"a.txt"), Err(ERR_EXISTS));
        assert_eq!(restore(&mut s, b, file.0, b"apps"), Err(ERR_DENIED));
        assert_eq!(restore(&mut s, b, file.0, b"gone/a"), Err(ERR_NOT_FOUND));
        assert_eq!(restore(&mut s, b, file.0, b"a (2).txt"), Ok(()));
        assert_eq!(restore(&mut s, b, file.0, b"x"), Err(ERR_NOT_FOUND));
        assert_eq!(restore(&mut s, b, folder.0, b"Documents/work"), Ok(()));
        assert!(list(&mut s, b).is_empty());
        let inside = shows(&mut s, b, b"Documents/work");
        assert!(inside.ends_with(b"b.txt"));
    }

    #[test]
    fn what_a_program_left_is_cleared_in_steps() {
        use crate::{
            access::Access,
            protocol::{CLEAR, READ},
        };
        const FOLDER: &str = "/user/apps/linux/.files/0";
        let (mut s, _) = home();
        let clear = |s: &mut Service, path: &str| {
            let mut out = [0; 16];
            let (op, len) = s.handle(Access::Apps, CLEAR, path.as_bytes(), &mut out, NOW);
            (op == CLEAR).then(|| out[..len].to_vec())
        };
        // Neither it nor what it is in.
        assert_eq!(clear(&mut s, FOLDER), Some(vec![1]));
        for (end, _) in FOLDER.match_indices('/').skip(2) {
            call(&mut s, 0, MKDIR, &FOLDER.as_bytes()[..end]).unwrap();
        }
        call(&mut s, 0, MKDIR, FOLDER.as_bytes()).unwrap();
        for i in 0..100 {
            write(&mut s, &format!("{FOLDER}/{i}"), b"x");
        }
        write(&mut s, "/user/apps/linux/.files/kept", b"x");
        assert_eq!(clear(&mut s, FOLDER), Some(vec![0]));
        assert_eq!(clear(&mut s, FOLDER), Some(vec![1]));
        assert_eq!(clear(&mut s, FOLDER), Some(vec![1]));
        // A file, and what is no such folder.
        assert_eq!(clear(&mut s, "/user/apps/linux/.files/kept"), None);
        assert_eq!(clear(&mut s, "/user/Documents"), None);
        assert!(call(&mut s, 0, READ, &[&[0; 8], &b"/user/a.txt"[..]].concat()).is_ok());
    }

    #[test]
    fn a_large_folder_is_purged_in_steps_and_stays_listed_until_it_is_gone() {
        let (mut s, b) = home();
        for i in 0..40 {
            let folder = format!("Documents/work/{i}");
            call(&mut s, b, MKDIR_BELOW, folder.as_bytes()).unwrap();
            write(&mut s, &format!("/user/{folder}/x"), b"x");
        }
        // Deeper than one step removes.
        let mut deep = String::from("Documents/work/d");
        for _ in 0..60 {
            call(&mut s, b, MKDIR_BELOW, deep.as_bytes()).unwrap();
            deep.push_str("/d");
        }
        call(&mut s, b, TRASH_BELOW, b"Documents/work").unwrap();
        call(&mut s, b, TRASH_BELOW, b"a.txt").unwrap();
        let id = |s: &mut Service, from: &[u8]| {
            let found = list(s, b).into_iter().find(|e| e.4 == from);
            found.map(|e| e.0)
        };
        let work = id(&mut s, b"Documents/work").unwrap();
        assert_eq!(
            call(&mut s, b, TRASH_PURGE, &work.to_le_bytes()),
            Ok(vec![0])
        );
        assert_eq!(id(&mut s, b"Documents/work"), Some(work));
        assert!((2..5).contains(&purge(&mut s, b, work)));
        assert_eq!(id(&mut s, b"Documents/work"), None);
        assert_eq!(
            call(&mut s, b, TRASH_PURGE, &work.to_le_bytes()),
            Err(ERR_NOT_FOUND)
        );
        // The other one is untouched.
        let file = id(&mut s, b"a.txt").unwrap();
        assert_eq!(purge(&mut s, b, file), 1);
        assert!(list(&mut s, b).is_empty());
    }

    /// TFS-029: a step ends when it has taken much, however few files that was.
    #[test]
    fn large_files_are_purged_a_few_at_a_time() {
        let (mut s, b) = home();
        for i in 0..6 {
            let path = format!("/user/Documents/work/{i}");
            write(&mut s, &path, b"x");
            let grow = |fs: &mut tfs::fs::Fs<_>, vol, dir, name: &[u8]| {
                let file = fs.lookup(vol, dir, name)?.ok_or(FsError::NoSuchName)?;
                fs.truncate(vol, file.obj, REMOVE_STEP / 2)
            };
            s.mutate(path.as_bytes(), grow).unwrap();
        }
        call(&mut s, b, TRASH_BELOW, b"Documents/work").unwrap();
        let id = list(&mut s, b)[0].0;
        assert!((3..=4).contains(&purge(&mut s, b, id)));
        assert!(list(&mut s, b).is_empty());
    }

    #[test]
    fn many_entries_list_whole_also_with_long_paths() {
        let (mut s, b) = home();
        let long = "n".repeat(200);
        let mut path = String::from("Documents");
        for _ in 0..15 {
            path = format!("{path}/{long}");
            call(&mut s, b, MKDIR_BELOW, path.as_bytes()).unwrap();
        }
        let folder = path;
        for i in 0..5 {
            let file = format!("{folder}/{i}");
            call(&mut s, b, MKDIR_BELOW, file.as_bytes()).unwrap();
            call(&mut s, b, TRASH_BELOW, file.as_bytes()).unwrap();
        }
        let entries = list(&mut s, b);
        assert_eq!(entries.len(), 5);
        assert!(entries.iter().all(|e| e.4.starts_with(folder.as_bytes())));
        let too_long = vec![b'n'; MAX_FROM + 1];
        assert_eq!(
            call(&mut s, b, TRASH_BELOW, &too_long),
            Err(ERR_INVALID_NAME)
        );
    }

    #[test]
    fn only_a_home_that_may_be_changed_reaches_the_trash() {
        let (mut s, b) = home();
        call(&mut s, b, TRASH_BELOW, b"a.txt").unwrap();
        let id = list(&mut s, b)[0].0.to_le_bytes();
        // Not by name, through any folder grant.
        assert!(!shows(&mut s, b, b"").windows(6).any(|w| w == b".trash"));
        let list_it = [&[0; 4][..], b".trash"].concat();
        for (op, payload) in [
            (LIST_BELOW, &list_it[..]),
            (OPEN, &[&[RIGHT_READ][..], b".trash"].concat()),
            (REMOVE_BELOW, b".trash"),
            (MKDIR_BELOW, b".trash/x"),
            (TRASH_BELOW, b".trash"),
            (RENAME_BELOW, &[&[6, 0][..], b".trash", b"x"].concat()),
        ] {
            assert_eq!(call(&mut s, b, op, payload), Err(ERR_DENIED), "{op}");
        }
        for (rights, folder) in [
            (RIGHT_READ, &b"/user"[..]),
            (RIGHT_READ | RIGHT_WRITE, b"/user/Documents"),
        ] {
            let other = grant(&mut s, rights, folder);
            for (op, payload) in [
                (TRASH_BELOW, &b"work"[..]),
                (TRASH_LIST, &[0; 4]),
                (TRASH_RESTORE, &[&id[..], b"x"].concat()),
                (TRASH_PURGE, &id),
            ] {
                assert_eq!(call(&mut s, other, op, payload), Err(ERR_DENIED), "{op}");
            }
        }
        for (op, payload) in [
            (TRASH_LIST, &b""[..]),
            (TRASH_RESTORE, &id[..7]),
            (TRASH_PURGE, &[&id[..], b"x"].concat()),
        ] {
            assert_eq!(call(&mut s, b, op, payload), Err(ERR_MALFORMED), "{op}");
        }
        call(&mut s, 0, REVOKE, &b.to_le_bytes()).unwrap();
        assert_eq!(call(&mut s, b, TRASH_LIST, &[0; 4]), Err(ERR_REVOKED));
    }

    #[test]
    fn an_entry_that_somebody_broke_can_still_be_purged() {
        let (mut s, b) = home();
        call(&mut s, b, TRASH_BELOW, b"a.txt").unwrap();
        let id = list(&mut s, b)[0].0;
        let folder = format!("/user/.trash/{id:016x}");
        for name in ["item", "info"] {
            let path = format!("{folder}/{name}");
            call(&mut s, 0, crate::protocol::REMOVE, path.as_bytes()).unwrap();
        }
        call(&mut s, 0, MKDIR, b"/user/.trash/other").unwrap();
        let entries = list(&mut s, b);
        assert_eq!((entries.len(), entries[0].4.len()), (1, 0));
        assert_eq!(restore(&mut s, b, id, b"x"), Err(ERR_NOT_FOUND));
        assert_eq!(purge(&mut s, b, id), 1);
        assert!(list(&mut s, b).is_empty());
    }
}
