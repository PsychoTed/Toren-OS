// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's own changes to the system (ADR-0064): the volume [`VOLUME`] and its snapshots, for
//! the powerbox alone, and the files in it, for the file manager.
//!
//! [`FOLDER`] holds the user's own copies of files in `/system/assets`, under the same names. Beside each,
//! with [`ORIGINAL`] after the name, is the SHA-256 of the original it stands for: when an update brings
//! another original, the user's file is set aside until the user has chosen (section 6). Whatever is
//! wrong with the volume, the original is shown.
//!
//! The system must be unlocked first (`gate.rs`).
//!
//! The volume is made with the first snapshot, so a disk where nothing was ever unlocked has none.
//! It is a volume of its own because going back returns a whole volume: the user's files are in
//! another one and stay as they are.

use super::objects::put;
use super::shipped::Asset;
use super::{CHUNK_LOG2, Code, Service, code, uuids};
use crate::access::HOME_ROOT;
use crate::protocol::{
    CHANGE_SET_ASIDE, CHANGE_USED, CHANGES_BACK, CHANGES_LIST, CHANGES_SAVE, ERR_BUSY, ERR_DENIED,
    ERR_INTERNAL, ERR_IS_A_DIRECTORY, ERR_IS_A_LINK, ERR_MALFORMED, ERR_NOT_FOUND, ERR_TOO_LARGE,
    MAX_CHANGES_KEPT, MAX_SYSTEM_FILE, SYSTEM_ASK, SYSTEM_CHANGES, SYSTEM_LOCK, SYSTEM_RESTORE,
    SYSTEM_SAVED, SYSTEM_UNDO, SYSTEM_USE,
};
use alloc::vec::Vec;
use sha2::{Digest, Sha256};
use tfs::dev::BlockDevice;
use tfs::fs::{Fs, FsError, ObjKind, ROOT_OBJ, SnapshotInfo, VolId, VolumeOptions};

/// The folder of the volume that stands for `/system/assets`.
const FOLDER: &[u8] = b"assets";
const ORIGINAL: &[u8] = b".original";

/// A file that the user has instead of a shipped one.
pub(super) struct Changed {
    volume: VolId,
    obj: u64,
    pub size: u64,
    pub mtime_ns: u64,
    /// The original is still the one that was changed.
    pub(super) used: bool,
}

pub const VOLUME: &[u8] = b"system-local";

/// What the desktop asks for first (`SYSTEM_OWN`), so once at each start.
const FIRST: &[u8] = b"/system/assets/wallpaper.png";

/// A name that no snapshot in `kept` has: one more than the highest number among them, and then what the
/// snapshot holds ([`Service::contents`]).
fn next_name(kept: &[SnapshotInfo], contents: &str) -> Vec<u8> {
    let last = kept
        .iter()
        .filter_map(|s| core::str::from_utf8(&s.name).ok())
        .filter_map(|name| name.split(' ').next()?.parse::<u64>().ok())
        .max();
    let number = last.map_or(1, |n| n.saturating_add(1));
    alloc::format!("{number} {contents}").into_bytes()
}

impl<D: BlockDevice> Service<D> {
    pub(super) fn changes(
        &mut self,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        if matches!(op, CHANGES_SAVE | CHANGES_LIST) {
            if !payload.is_empty() {
                return Err(ERR_MALFORMED);
            }
            return if op == CHANGES_SAVE {
                let id = self.save_changes()?;
                put(out, 0, &id.to_le_bytes())
            } else {
                let mut at = 0;
                for s in self.kept_changes()?.1 {
                    at = put(out, at, &s.id.to_le_bytes())?;
                    at = put(out, at, &s.created_ns.to_le_bytes())?;
                }
                Ok(at)
            };
        }
        let id = u64::from_le_bytes(payload.try_into().map_err(|_| ERR_MALFORMED)?);
        if op == CHANGES_BACK {
            return self.go_back(id);
        }
        let (vol, kept) = self.kept_changes()?;
        let vol = vol.ok_or(ERR_NOT_FOUND)?;
        if !kept.iter().any(|s| s.id == id) {
            return Err(ERR_NOT_FOUND);
        }
        let (fs, _) = self.fs()?;
        let result = fs.remove_snapshot(vol, id);
        self.finish(result)
    }

    /// The changes as they were in the snapshot `id`. The newer ones go.
    fn go_back(&mut self, id: u64) -> Result<usize, Code> {
        let (vol, kept) = self.kept_changes()?;
        let vol = vol.ok_or(ERR_NOT_FOUND)?;
        if !kept.iter().any(|s| s.id == id) {
            return Err(ERR_NOT_FOUND);
        }
        let (fs, _) = self.fs()?;
        // The library goes back to the latest one only.
        let result = kept
            .iter()
            .filter(|s| s.id > id)
            .try_for_each(|s| fs.remove_snapshot(vol, s.id))
            .and_then(|()| fs.rollback(vol));
        let done = self.finish(result);
        self.load_changed();
        done?;
        self.try_changes_again()
    }

    /// The original of every file again. The snapshots stay, and get one more where that can be made, so
    /// this can be undone too.
    fn all_originals(&mut self) -> Result<usize, Code> {
        let _ = self.save_new_changes();
        if let Some(vol) = self.kept_changes()?.0 {
            let (fs, _) = self.fs()?;
            let result = (|| {
                let Some(dir) = fs.lookup(vol, ROOT_OBJ, FOLDER)? else {
                    return Ok(());
                };
                for entry in fs.read_dir(vol, dir.obj)? {
                    fs.unlink(vol, dir.obj, &entry.name)?;
                }
                Ok(())
            })();
            let done = self.finish(result);
            self.load_changed();
            done?;
        }
        self.try_changes_again()
    }

    /// Tells the state of the changes from the one in the latest snapshot: a change always makes a new
    /// file, and its object number is higher than all that the volume had then.
    fn contents(&mut self, vol: VolId) -> Result<alloc::string::String, FsError> {
        let mut hash = Sha256::new();
        if let Some(fs) = &mut self.fs
            && let Some(dir) = fs.lookup(vol, ROOT_OBJ, FOLDER)?
        {
            let mut files = fs.read_dir(vol, dir.obj)?;
            files.sort_by(|a, b| a.name.cmp(&b.name));
            for file in files {
                let mtime = fs.stat(vol, file.obj)?.mtime_ns;
                for number in [file.name.len() as u64, file.obj, mtime] {
                    hash.update(number.to_le_bytes());
                }
                hash.update(&file.name);
            }
        }
        Ok(hash.finalize()[..8]
            .iter()
            .fold(alloc::string::String::new(), |text, byte| {
                alloc::format!("{text}{byte:02x}")
            }))
    }

    /// A snapshot, unless the latest one holds the same.
    pub(super) fn save_new_changes(&mut self) -> Result<(), Code> {
        if let (Some(vol), kept) = self.kept_changes()?
            && let Some(last) = kept.last()
            && let Ok(name) = core::str::from_utf8(&last.name)
            && let Ok(contents) = self.contents(vol)
            && name.split(' ').nth(1) == Some(&contents)
        {
            return Ok(());
        }
        self.save_changes().map(drop)
    }

    /// The volume, if there is one, and its snapshots, the oldest first.
    fn kept_changes(&mut self) -> Result<(Option<VolId>, Vec<SnapshotInfo>), Code> {
        let (fs, _) = self.fs()?;
        let Some(vol) = fs.volume_by_name(VOLUME).map_err(code)? else {
            return Ok((None, Vec::new()));
        };
        let mut kept = fs.snapshots(vol).map_err(code)?;
        kept.sort_by_key(|s| s.id);
        Ok((Some(vol), kept))
    }

    pub(super) fn save_changes(&mut self) -> Result<u64, Code> {
        let (vol, kept) = self.kept_changes()?;
        let vol = match vol {
            Some(vol) => vol,
            None => self.create_changes()?,
        };
        let contents = self.contents(vol).map_err(code)?;
        let (fs, _) = self.fs()?;
        let mut id = 0;
        let result = fs
            .snapshot(vol, &next_name(&kept, &contents))
            .and_then(|new| {
                id = new;
                let too_many = (kept.len() + 1).saturating_sub(MAX_CHANGES_KEPT);
                kept.iter()
                    .take(too_many)
                    .try_for_each(|s| fs.remove_snapshot(vol, s.id))
            });
        self.finish(result)?;
        Ok(id)
    }

    /// In a transaction of its own: a new volume's key must be on the disk before other changes.
    fn create_changes(&mut self) -> Result<VolId, Code> {
        let seed = (self.random)().ok_or(ERR_INTERNAL)?;
        let salt = (self.random)().ok_or(ERR_INTERNAL)?;
        // As with the home volume: in an encrypted pool it can never be switched to unencrypted.
        let options = VolumeOptions {
            system: self.sealed,
            ..VolumeOptions::default()
        };
        let (fs, _) = self.fs()?;
        let made = fs.create_volume_with(VOLUME, uuids(&seed).0, salt, options);
        let vol = made.as_ref().ok().copied();
        self.finish(made.map(drop))?;
        vol.ok_or(ERR_INTERNAL)
    }
    /// `SYSTEM_*`, through a grant with the number `badge` on the folder `home` that may write.
    pub(super) fn system_files(
        &mut self,
        badge: u64,
        home: u64,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let (fs, vol) = self.fs()?;
        if fs.resolve(vol, HOME_ROOT).map_err(code)? != home {
            return Err(ERR_DENIED);
        }
        if op == SYSTEM_CHANGES {
            if !payload.is_empty() {
                return Err(ERR_MALFORMED);
            }
            let mut at = 0;
            for (asset, changed) in self.assets.iter().zip(&self.changed) {
                let Some(changed) = changed else { continue };
                let state = match changed.used && self.use_changes && !self.skipped {
                    true => CHANGE_USED,
                    false => CHANGE_SET_ASIDE,
                };
                let len = u8::try_from(asset.name.len()).map_err(|_| ERR_INTERNAL)?;
                at = put(out, at, &[state, len])?;
                at = put(out, at, asset.name)?;
            }
            return Ok(at);
        }
        if op == SYSTEM_SAVED {
            if !payload.is_empty() {
                return Err(ERR_MALFORMED);
            }
            let mut at = put(out, 0, &[self.skipped.into()])?;
            for s in self.kept_changes()?.1 {
                at = put(out, at, &s.id.to_le_bytes())?;
                at = put(out, at, &s.created_ns.to_le_bytes())?;
            }
            return Ok(at);
        }
        if op == SYSTEM_ASK {
            let now = (self.clock)();
            match payload {
                [0] => {}
                [1] => self.gate.ask(badge, now),
                _ => return Err(ERR_MALFORMED),
            }
            let (state, seconds) = self.gate.state(badge, now);
            put(out, 0, &[state])?;
            return put(out, 1, &seconds.to_le_bytes());
        }
        if op == SYSTEM_LOCK {
            if !payload.is_empty() {
                return Err(ERR_MALFORMED);
            }
            self.gate.lock(badge);
            return Ok(0);
        }
        self.unlocked(badge)?;
        if op == SYSTEM_USE {
            if !payload.is_empty() {
                return Err(ERR_MALFORMED);
            }
            self.try_changes_again()?;
            self.log(format_args!("the user's own system files are used again"));
            return Ok(0);
        }
        if op == SYSTEM_UNDO {
            let id = u64::from_le_bytes(payload.try_into().map_err(|_| ERR_MALFORMED)?);
            if id == 0 {
                self.all_originals()?;
                self.log(format_args!("every system file is the original again"));
            } else {
                self.go_back(id)?;
                self.log(format_args!(
                    "the user went back to earlier system files of their own"
                ));
            }
            return Ok(0);
        }
        if op == SYSTEM_RESTORE {
            return self.restore(payload);
        }
        let (&len, rest) = payload.split_first().ok_or(ERR_MALFORMED)?;
        let (name, from) = rest.split_at_checked(len.into()).ok_or(ERR_MALFORMED)?;
        let (source, kind, _) = self.walk(home, from)?;
        match kind {
            ObjKind::File => self.change(name, source),
            ObjKind::Dir => Err(ERR_IS_A_DIRECTORY),
            ObjKind::Symlink => Err(ERR_IS_A_LINK),
        }
    }

    /// Which of the shipped files is called `name`.
    fn asset_named(&self, name: &[u8]) -> Result<usize, Code> {
        let at = self.assets.iter().position(|asset| asset.name == name);
        at.ok_or(ERR_NOT_FOUND)
    }

    /// Show a copy of the user's file `source` instead of the shipped file `name`.
    fn change(&mut self, name: &[u8], source: u64) -> Result<usize, Code> {
        let original = Sha256::digest(self.assets[self.asset_named(name)?].data);
        let volume = match self.kept_changes()?.0 {
            Some(volume) => volume,
            None => self.create_changes()?,
        };
        let (fs, home) = self.fs()?;
        let size = fs.stat(home, source).map_err(code)?.size;
        if size > MAX_SYSTEM_FILE {
            return Err(ERR_TOO_LARGE);
        }
        let mut chunk = Vec::new();
        chunk
            .try_reserve_exact(1 << CHUNK_LOG2)
            .map_err(|_| ERR_BUSY)?;
        chunk.resize(1 << CHUNK_LOG2, 0);
        let result = (|| {
            let dir = match fs.lookup(volume, ROOT_OBJ, FOLDER)? {
                Some(dir) => dir.obj,
                None => fs.mkdir(volume, ROOT_OBJ, FOLDER)?,
            };
            remove(fs, volume, dir, name)?;
            let file = fs.create_at(volume, dir, name, Some(CHUNK_LOG2))?;
            let mut at = 0;
            while at < size {
                let len = fs.read_into(home, source, at, &mut chunk)?;
                if len == 0 {
                    break;
                }
                fs.write(volume, file, at, &chunk[..len])?;
                at += len as u64;
            }
            let of = fs.create_at(volume, dir, &original_name(name), Some(CHUNK_LOG2))?;
            fs.write(volume, of, 0, &original)
        })();
        self.changed_file_done(name, "a file of the user's is used instead", result)
    }

    /// Show the shipped file `name` again.
    fn restore(&mut self, name: &[u8]) -> Result<usize, Code> {
        let index = self.asset_named(name)?;
        if !matches!(self.changed.get(index), Some(Some(_))) {
            return Err(ERR_NOT_FOUND);
        }
        let volume = self.kept_changes()?.0.ok_or(ERR_NOT_FOUND)?;
        let (fs, _) = self.fs()?;
        let result = match fs.lookup(volume, ROOT_OBJ, FOLDER) {
            Ok(Some(dir)) => remove(fs, volume, dir.obj, name),
            Ok(None) => Ok(()),
            Err(e) => Err(e),
        };
        self.changed_file_done(name, "the original is used again", result)
    }

    /// The end of a change of the file `name`: on the disk, in use and in the system log.
    fn changed_file_done(
        &mut self,
        name: &[u8],
        what: &str,
        result: Result<(), FsError>,
    ) -> Result<usize, Code> {
        let done = self.finish(result);
        self.load_changed();
        done?;
        // The name is one of a shipped file, never a text of the user's.
        let name = core::str::from_utf8(name).unwrap_or("?");
        self.log(format_args!("/system/assets/{name}: {what}"));
        self.try_changes_again()
    }

    /// Find out which shipped files the user has changed. What cannot be read is not changed.
    pub(super) fn load_changed(&mut self) {
        self.changed.clear();
        let Ok((Some(volume), _)) = self.kept_changes() else {
            return;
        };
        let Some(fs) = &mut self.fs else { return };
        let Ok(Some(dir)) = fs.lookup(volume, ROOT_OBJ, FOLDER) else {
            return;
        };
        for asset in &self.assets {
            let changed = find_changed(fs, volume, dir.obj, asset).ok().flatten();
            self.changed.push(changed);
        }
    }

    /// The user's file that is shown for the shipped file `obj`.
    pub(super) fn changed_file(&self, obj: u64) -> Option<&Changed> {
        let changed = self.changed.get(Self::asset_index(obj)?)?.as_ref()?;
        (self.use_changes && !self.skipped && changed.used).then_some(changed)
    }

    /// `SYSTEM_OWN`: the size of the user's file that is shown at `path`, 0 for an original.
    pub(super) fn own_size(
        &mut self,
        access: crate::access::Access,
        path: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        use crate::access::Access;
        if !matches!(access, Access::General | Access::Powerbox) {
            return Err(ERR_DENIED);
        }
        let file = self.look(path)?;
        let any = self.changed.iter().flatten().any(|changed| changed.used);
        if path == FIRST && any && self.use_changes && !self.skipped {
            self.desktop_starts();
        }
        let size = self.changed_file(file).map_or(0, |changed| changed.size);
        out.get_mut(..8)
            .ok_or(ERR_INTERNAL)?
            .copy_from_slice(&size.to_le_bytes());
        Ok(8)
    }

    /// Read the user's file that is shown for `obj`. `None` if there is none.
    pub(super) fn read_changed(
        &mut self,
        obj: u64,
        offset: u64,
        out: &mut [u8],
    ) -> Option<Result<usize, Code>> {
        let (volume, file) = self.changed_file(obj).map(|c| (c.volume, c.obj))?;
        let fs = self.fs.as_mut()?;
        Some(fs.read_into(volume, file, offset, out).map_err(code))
    }
}

fn original_name(name: &[u8]) -> Vec<u8> {
    [name, ORIGINAL].concat()
}

/// Remove the user's file `name` and what is beside it, as far as they are there.
fn remove<D: BlockDevice>(
    fs: &mut Fs<D>,
    volume: VolId,
    dir: u64,
    name: &[u8],
) -> Result<(), FsError> {
    for name in [name, &original_name(name)] {
        if fs.lookup(volume, dir, name)?.is_some() {
            fs.unlink(volume, dir, name)?;
        }
    }
    Ok(())
}

fn find_changed<D: BlockDevice>(
    fs: &mut Fs<D>,
    volume: VolId,
    dir: u64,
    asset: &Asset,
) -> Result<Option<Changed>, FsError> {
    let Some(file) = fs.lookup(volume, dir, asset.name)? else {
        return Ok(None);
    };
    let inode = fs.stat(volume, file.obj)?;
    if inode.kind != ObjKind::File {
        return Ok(None);
    }
    let of = match fs.lookup(volume, dir, &original_name(asset.name))? {
        Some(of) => fs.read(volume, of.obj, 0, 33)?,
        None => Vec::new(),
    };
    Ok(Some(Changed {
        volume,
        obj: file.obj,
        size: inode.size,
        mtime_ns: inode.mtime_ns,
        used: of == Sha256::digest(asset.data)[..],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Access;
    use crate::protocol::{
        CHANGES_FORGET, ERR_NO_SPACE, ERR_SYSTEM_LOCKED, FAILURE, GRANT, LIST, MKDIR, READ, REMOVE,
        REVOKE, RIGHT_READ, RIGHT_WRITE, SYSTEM_CHANGE, SYSTEM_OWN, SYSTEM_RAN, WRITE,
    };
    use crate::service::{NewKeys, unlock_limits};
    use alloc::boxed::Box;
    use tfs::dev::MemDevice;
    use tfs::keys::{Argon2Params, Secret, UnlockLimits};

    fn service(blocks: u64) -> Service {
        let mut s = Service::new(blocks, [7; 32], 1).unwrap();
        s.set_random(|| Some([3; 32]));
        s
    }

    fn ask<D: BlockDevice>(
        s: &mut Service<D>,
        badge: u64,
        op: u32,
        payload: &[u8],
        now: u64,
    ) -> Result<Vec<u64>, Code> {
        let mut out = [0; crate::service::MAX_REPLY];
        let answer = s.handle_powerbox(badge, op, payload, &mut out, now);
        if answer.op == FAILURE {
            return Err(u32::from_le_bytes(out[..4].try_into().unwrap()));
        }
        let (words, rest) = out[..answer.len].as_chunks::<8>();
        assert!(rest.is_empty());
        Ok(words.iter().map(|w| u64::from_le_bytes(*w)).collect())
    }

    fn save<D: BlockDevice>(s: &mut Service<D>, now: u64) -> u64 {
        ask(s, 0, CHANGES_SAVE, b"", now).unwrap()[0]
    }

    /// Number and time of each snapshot.
    fn list<D: BlockDevice>(s: &mut Service<D>) -> Vec<u64> {
        ask(s, 0, CHANGES_LIST, b"", 1).unwrap()
    }

    fn add<D: BlockDevice>(s: &mut Service<D>, name: &[u8]) {
        let (vol, _) = s.kept_changes().unwrap();
        let (fs, _) = s.fs().unwrap();
        let made = fs.mkdir(vol.unwrap(), ROOT_OBJ, name).map(drop);
        s.finish(made).unwrap();
    }

    fn names<D: BlockDevice>(s: &mut Service<D>) -> Vec<Vec<u8>> {
        let (vol, _) = s.kept_changes().unwrap();
        let (fs, _) = s.fs().unwrap();
        let mut names: Vec<_> = fs.read_dir(vol.unwrap(), ROOT_OBJ).unwrap();
        names.sort_by(|a, b| a.name.cmp(&b.name));
        names.into_iter().map(|e| e.name).collect()
    }

    #[test]
    fn going_back_undoes_the_changes_and_leaves_the_users_files() {
        let mut s = service(2048);
        assert_eq!(list(&mut s), []);
        let empty = save(&mut s, 100);
        add(&mut s, b"a");
        let one = save(&mut s, 200);
        add(&mut s, b"b");
        let two = save(&mut s, 300);
        assert_eq!(list(&mut s), [empty, 100, one, 200, two, 300]);
        let made = s.handle(Access::General, MKDIR, b"/mine", &mut [0; 64], 400);
        assert_eq!(made.0, MKDIR);

        assert_eq!(
            ask(&mut s, 0, CHANGES_BACK, &one.to_le_bytes(), 500),
            Ok(Vec::new())
        );
        assert_eq!(names(&mut s), [b"a"]);
        assert_eq!(list(&mut s), [empty, 100, one, 200]);
        assert!(s.look(b"/mine").is_ok());

        // It can be done again, also from the same snapshot, and new ones can follow.
        add(&mut s, b"c");
        ask(&mut s, 0, CHANGES_BACK, &one.to_le_bytes(), 600).unwrap();
        assert_eq!(names(&mut s), [b"a"]);
        let three = save(&mut s, 700);
        assert_eq!(list(&mut s), [empty, 100, one, 200, three, 700]);

        ask(&mut s, 0, CHANGES_FORGET, &one.to_le_bytes(), 800).unwrap();
        assert_eq!(list(&mut s), [empty, 100, three, 700]);
        assert_eq!(names(&mut s), [b"a"]);

        // All of it is on the disk, and what is freed is freed right.
        let mut s = Service::mount(s.fs.take().unwrap().into_device(), 900).unwrap();
        assert_eq!(list(&mut s), [empty, 100, three, 700]);
        ask(&mut s, 0, CHANGES_BACK, &empty.to_le_bytes(), 900).unwrap();
        assert!(names(&mut s).is_empty());
        assert!(s.look(b"/mine").is_ok());
        let report = s.fs.as_mut().unwrap().tree().scrub().unwrap();
        assert_eq!((report.bad_copies, report.unreadable), (0, 0));
    }

    #[test]
    fn the_oldest_snapshots_go() {
        let mut s = service(2048);
        let ids: Vec<_> = (0..MAX_CHANGES_KEPT as u64 + 5)
            .map(|now| save(&mut s, now))
            .collect();
        let kept: Vec<_> = list(&mut s).chunks(2).map(|s| s[0]).collect();
        assert_eq!(kept, ids[5..]);
        assert_eq!(
            ask(&mut s, 0, CHANGES_BACK, &ids[0].to_le_bytes(), 1),
            Err(ERR_NOT_FOUND)
        );
    }

    #[test]
    fn nothing_is_made_before_it_is_asked_for() {
        let mut s = service(2048);
        list(&mut s);
        for op in [CHANGES_BACK, CHANGES_FORGET] {
            assert_eq!(
                ask(&mut s, 0, op, &1u64.to_le_bytes(), 1),
                Err(ERR_NOT_FOUND)
            );
            assert_eq!(ask(&mut s, 0, op, b"1", 1), Err(ERR_MALFORMED));
        }
        assert_eq!(ask(&mut s, 0, CHANGES_SAVE, b"x", 1), Err(ERR_MALFORMED));
        s.set_random(|| None);
        assert_eq!(ask(&mut s, 0, CHANGES_SAVE, b"", 1), Err(ERR_INTERNAL));
        assert_eq!(s.fs().unwrap().0.volumes().unwrap().len(), 1);
    }

    /// Otherwise a user whose disk is full could not undo what they changed.
    #[test]
    fn a_full_pool_still_saves_and_goes_back() {
        let mut s = service(1024);
        let first = save(&mut s, 1);
        add(&mut s, b"a");
        let mut request = 0u64.to_le_bytes().to_vec();
        request.extend_from_slice(&5u16.to_le_bytes());
        request.extend_from_slice(b"/full");
        request.resize(3015, 1);
        let mut out = [0; 64];
        let mut size = 0u64;
        loop {
            request[..8].copy_from_slice(&size.to_le_bytes());
            let (op, _) = s.handle(Access::General, WRITE, &request, &mut out, 1);
            if op == FAILURE {
                break;
            }
            size += 3000;
        }
        assert_eq!(out[..4], ERR_NO_SPACE.to_le_bytes());
        for now in 2..100 {
            save(&mut s, now);
        }
        assert_eq!(names(&mut s), [b"a"]);
        let kept = list(&mut s);
        assert_eq!(kept.len(), 2 * MAX_CHANGES_KEPT);
        assert!(!kept.contains(&first));
        ask(&mut s, 0, CHANGES_BACK, &kept[0].to_le_bytes(), 100).unwrap();
        assert_eq!(list(&mut s), kept[..2]);
        assert_eq!(names(&mut s), [b"a"]);
    }

    #[test]
    fn apps_and_ordinary_clients_cannot_ask() {
        let mut s = service(2048);
        let mut grant = alloc::vec![RIGHT_READ];
        grant.extend_from_slice(&1u64.to_le_bytes());
        grant.extend_from_slice(b"/user");
        let mut out = [0; crate::service::MAX_REPLY];
        s.handle_powerbox(0, MKDIR, b"/user", &mut out, 1);
        let answer = s.handle_powerbox(0, GRANT, &grant, &mut out, 1);
        let badge = answer.mint.unwrap();
        for op in [CHANGES_SAVE, CHANGES_LIST, CHANGES_BACK, CHANGES_FORGET] {
            assert!(ask(&mut s, badge, op, b"", 1).is_err());
            for access in [Access::General, Access::Settings, Access::Secrets] {
                assert_eq!(s.handle(access, op, b"", &mut out, 1).0, FAILURE);
            }
        }
        assert_eq!(s.fs().unwrap().0.volumes().unwrap().len(), 1);
        // The volume does not show among the files either.
        save(&mut s, 1);
        let (op, len) = s.handle(Access::General, LIST, b"\0\0\0\0/", &mut out, 1);
        assert_eq!(op, LIST);
        assert!(!out[..len].windows(VOLUME.len()).any(|w| w == VOLUME));
    }

    const LIMITS: UnlockLimits = UnlockLimits {
        max_memory_kib: Argon2Params::MIN.m_kib,
        max_passes: Argon2Params::DEFAULT.t,
    };
    const LOGO: &[u8] = b"the logo";
    const ASSET: &[u8] = b"/system/assets/logo.png";

    fn assets(logo: &'static [u8]) -> Vec<Asset> {
        alloc::vec![
            Asset {
                name: b"logo.png",
                data: logo,
            },
            Asset {
                name: b"wallpaper.png",
                data: b"the wallpaper",
            },
        ]
    }

    fn call(s: &mut Service, badge: u64, op: u32, payload: &[u8]) -> Result<Vec<u8>, Code> {
        let mut out = [0; crate::service::MAX_REPLY];
        let answer = s.handle_powerbox(badge, op, payload, &mut out, 5);
        match answer.op {
            FAILURE => Err(u32::from_le_bytes(out[..4].try_into().unwrap())),
            _ => Ok(out[..answer.len].to_vec()),
        }
    }

    fn grant(s: &mut Service, rights: u8, path: &[u8]) -> u64 {
        let payload = [&[rights][..], &1u64.to_le_bytes(), path].concat();
        let reply = call(s, 0, GRANT, &payload).unwrap();
        u64::from_le_bytes(reply[..8].try_into().unwrap())
    }

    /// Unlocked for Files' grant on the home, in a pool with the logo and the wallpaper.
    fn unlocked() -> (Service, u64) {
        let mut s = service(4096);
        s.set_clock(|| 1);
        call(&mut s, 0, MKDIR, b"/user").unwrap();
        write(&mut s, b"/user/mine.png", b"mine");
        s.show_assets(assets(LOGO));
        let badge = grant(&mut s, RIGHT_READ | RIGHT_WRITE, b"/user");
        call(&mut s, badge, SYSTEM_ASK, &[1]).unwrap();
        let attempt = s.unlock_begin().unwrap();
        s.unlock_end(&attempt, Ok(())).unwrap();
        (s, badge)
    }

    fn replace(s: &mut Service, badge: u64, name: &[u8]) {
        let payload = [&[name.len() as u8][..], name, b"mine.png"].concat();
        call(s, badge, SYSTEM_CHANGE, &payload).unwrap();
    }

    /// As the desktop asks at its start, for the wallpaper and the logo: whether the user's logo is used.
    fn starts_with(s: &mut Service) -> bool {
        let mut out = [0; 64];
        s.handle(Access::General, SYSTEM_OWN, FIRST, &mut out, 1);
        let (op, len) = s.handle(Access::General, SYSTEM_OWN, ASSET, &mut out, 1);
        assert_eq!((op, len), (SYSTEM_OWN, 8));
        out[..8] == 4u64.to_le_bytes()
    }

    #[test]
    fn everything_is_undone_and_saves_without_a_change_are_not_made() {
        let (mut s, badge) = unlocked();
        assert_eq!(call(&mut s, badge, SYSTEM_SAVED, b""), Ok(alloc::vec![0]));
        s.save_new_changes().unwrap();
        s.save_new_changes().unwrap();
        assert_eq!(list(&mut s).len(), 2);
        replace(&mut s, badge, b"logo.png");
        s.save_new_changes().unwrap();
        s.save_new_changes().unwrap();
        let kept = list(&mut s);
        assert_eq!(kept.len(), 4);
        replace(&mut s, badge, b"wallpaper.png");
        assert_eq!(call(&mut s, badge, SYSTEM_SAVED, b"").unwrap().len(), 33);

        // Back to the logo alone, to nothing at all, and to the logo again.
        let changes = |s: &mut Service| call(s, badge, SYSTEM_CHANGES, b"").unwrap();
        let logo = b"\x01\x08logo.png".to_vec();
        call(&mut s, badge, SYSTEM_UNDO, &kept[2].to_le_bytes()).unwrap();
        assert_eq!(changes(&mut s), logo);
        call(&mut s, badge, SYSTEM_UNDO, &[0; 8]).unwrap();
        assert!(changes(&mut s).is_empty() && !starts_with(&mut s));
        assert_eq!(list(&mut s), kept);
        call(&mut s, badge, SYSTEM_UNDO, &kept[2].to_le_bytes()).unwrap();
        assert_eq!(changes(&mut s), logo);
        call(&mut s, badge, SYSTEM_UNDO, &kept[0].to_le_bytes()).unwrap();
        assert!(changes(&mut s).is_empty());

        let gone = kept[2].to_le_bytes();
        assert_eq!(call(&mut s, badge, SYSTEM_UNDO, &gone), Err(ERR_NOT_FOUND));
        assert_eq!(call(&mut s, badge, SYSTEM_UNDO, b"1"), Err(ERR_MALFORMED));
        call(&mut s, badge, SYSTEM_LOCK, b"").unwrap();
        for (op, payload) in [(SYSTEM_UNDO, &[0; 8][..]), (SYSTEM_USE, b"")] {
            assert_eq!(call(&mut s, badge, op, payload), Err(ERR_SYSTEM_LOCKED));
        }
    }

    #[test]
    fn two_failed_starts_leave_the_changes_out_until_the_user_acts() {
        let (mut s, badge) = unlocked();
        // Without changes nothing is counted.
        for _ in 0..5 {
            assert!(!starts_with(&mut s) && !s.changes_skipped());
        }
        replace(&mut s, badge, b"logo.png");
        // A start that worked in between begins the count anew, and so does one that the user ended.
        assert!(starts_with(&mut s));
        s.desktop_ran();
        assert!(starts_with(&mut s));
        s.handle(Access::General, SYSTEM_RAN, b"", &mut [0; 8], 1);
        assert!(starts_with(&mut s) && starts_with(&mut s));
        assert!(!starts_with(&mut s) && s.changes_skipped());
        // To have run without them says nothing about them, and turning off does not either.
        s.desktop_ran();
        let mut out = [0; 8];
        let ran = s.handle(Access::General, SYSTEM_RAN, b"", &mut out, 1);
        assert_eq!(ran, (SYSTEM_RAN, 0));
        assert!(!starts_with(&mut s));
        let state = call(&mut s, badge, SYSTEM_CHANGES, b"").unwrap();
        assert_eq!(state[0], CHANGE_SET_ASIDE);
        assert_eq!(call(&mut s, badge, SYSTEM_SAVED, b"").unwrap()[0], 1);

        call(&mut s, badge, SYSTEM_USE, b"").unwrap();
        assert!(starts_with(&mut s) && starts_with(&mut s) && !starts_with(&mut s));
        // Any change counts as trying again.
        replace(&mut s, badge, b"wallpaper.png");
        assert!(starts_with(&mut s) && starts_with(&mut s));

        // The count is on the disk, and the next start of the service knows it.
        let mut s = Service::mount(s.fs.take().unwrap().into_device(), 900).unwrap();
        s.show_assets(assets(LOGO));
        assert!(s.changes_skipped() && !starts_with(&mut s));
    }

    #[test]
    fn a_start_without_the_changes_counts_nothing() {
        let (mut s, badge) = unlocked();
        replace(&mut s, badge, b"logo.png");
        assert!(starts_with(&mut s));
        s.use_changes(false);
        for _ in 0..3 {
            assert!(!starts_with(&mut s));
        }
        s.desktop_ran();
        s.use_changes(true);
        assert!(starts_with(&mut s) && !starts_with(&mut s));
    }

    fn write(s: &mut Service, path: &[u8], data: &[u8]) {
        for (i, part) in data.chunks(2048).enumerate() {
            let at = (i as u64 * 2048).to_le_bytes();
            let len = (path.len() as u16).to_le_bytes();
            call(s, 0, WRITE, &[&at[..], &len, path, part].concat()).unwrap();
        }
    }

    fn read(s: &mut Service, path: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        loop {
            let at = (data.len() as u64).to_le_bytes();
            let part = call(s, 0, READ, &[&at[..], path].concat()).unwrap();
            data.extend_from_slice(&part[8..]);
            if data.len() as u64 >= u64::from_le_bytes(part[..8].try_into().unwrap()) {
                return data;
            }
        }
    }

    /// `SYSTEM_CHANGE` of the logo to a file in the home.
    fn change(s: &mut Service, badge: u64, from: &[u8]) -> Result<Vec<u8>, Code> {
        call(s, badge, SYSTEM_CHANGE, &[b"\x08logo.png", from].concat())
    }

    /// Unlock the system for `badge`, as the user does in a pool without a password.
    fn unlock(s: &mut Service, badge: u64) {
        s.set_clock(|| 1);
        s.gate.ask(badge, 1);
        let attempt = s.unlock_begin().unwrap();
        s.unlock_end(&attempt, attempt.try_password(b"", LIMITS))
            .unwrap();
    }

    /// A service with a home, and the grant of the file manager on it.
    fn with_home() -> (Service, u64) {
        let mut s = service(2048);
        s.show_assets(assets(LOGO));
        call(&mut s, 0, MKDIR, b"/user").unwrap();
        let home = grant(&mut s, RIGHT_READ | RIGHT_WRITE, b"/user");
        (s, home)
    }

    #[test]
    fn a_changed_file_is_shown_until_the_original_is_restored() {
        let (mut s, home) = with_home();
        unlock(&mut s, home);
        let mine: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
        write(&mut s, b"/user/mine.png", &mine);
        change(&mut s, home, b"mine.png").unwrap();
        assert_eq!(read(&mut s, ASSET), mine);
        assert_eq!(
            read(&mut s, b"/system/assets/wallpaper.png"),
            b"the wallpaper"
        );
        let used = [&[CHANGE_USED, 8][..], b"logo.png"].concat();
        assert_eq!(call(&mut s, home, SYSTEM_CHANGES, b""), Ok(used.clone()));
        let own = |s: &mut Service<MemDevice>, path: &[u8]| {
            let size = call(s, 0, SYSTEM_OWN, path)?;
            Ok(u64::from_le_bytes(size.try_into().unwrap()))
        };
        assert_eq!(own(&mut s, ASSET), Ok(mine.len() as u64));
        assert_eq!(own(&mut s, b"/system/assets/wallpaper.png"), Ok(0));
        assert_eq!(own(&mut s, b"/user/mine.png"), Ok(0));
        assert_eq!(own(&mut s, b"/system/assets/none"), Err(ERR_NOT_FOUND));
        let list = call(&mut s, 0, LIST, b"\0\0\0\0/system/assets").unwrap();
        assert_eq!(list[6..14], (mine.len() as u64).to_le_bytes());

        // It is a copy: what happens to the user's own file changes nothing.
        call(&mut s, 0, REMOVE, b"/user/mine.png").unwrap();
        assert_eq!(read(&mut s, ASSET), mine);

        // A second change replaces the first, also with a shorter file.
        write(&mut s, b"/user/b", b"short");
        change(&mut s, home, b"b").unwrap();
        assert_eq!(read(&mut s, ASSET), b"short");

        let mut s = Service::mount(s.fs.take().unwrap().into_device(), 9).unwrap();
        s.show_assets(assets(LOGO));
        assert_eq!(read(&mut s, ASSET), b"short");

        let home = grant(&mut s, RIGHT_READ | RIGHT_WRITE, b"/user");
        unlock(&mut s, home);
        // A start without the changes shows the original and keeps the list, to restore from.
        s.use_changes(false);
        assert_eq!(read(&mut s, ASSET), LOGO);
        assert_eq!(own(&mut s, ASSET), Ok(0));
        let unused = [&[CHANGE_SET_ASIDE], &used[1..]].concat();
        assert_eq!(call(&mut s, home, SYSTEM_CHANGES, b""), Ok(unused));
        s.use_changes(true);
        call(&mut s, home, SYSTEM_RESTORE, b"logo.png").unwrap();
        assert_eq!(read(&mut s, ASSET), LOGO);
        assert_eq!(call(&mut s, home, SYSTEM_CHANGES, b""), Ok(Vec::new()));
        let again = call(&mut s, home, SYSTEM_RESTORE, b"logo.png");
        assert_eq!(again, Err(ERR_NOT_FOUND));
    }

    #[test]
    fn going_back_brings_the_changed_files_of_then() {
        let (mut s, home) = with_home();
        unlock(&mut s, home);
        write(&mut s, b"/user/a", b"first");
        write(&mut s, b"/user/b", b"second");
        let none = save(&mut s, 1);
        change(&mut s, home, b"a").unwrap();
        let first = save(&mut s, 2);
        change(&mut s, home, b"b").unwrap();
        ask(&mut s, 0, CHANGES_BACK, &first.to_le_bytes(), 3).unwrap();
        assert_eq!(read(&mut s, ASSET), b"first");
        ask(&mut s, 0, CHANGES_BACK, &none.to_le_bytes(), 4).unwrap();
        assert_eq!(read(&mut s, ASSET), LOGO);
    }

    /// Otherwise an old copy could keep a hole open that the update closed.
    #[test]
    fn an_update_of_the_original_sets_the_change_aside() {
        let (mut s, home) = with_home();
        unlock(&mut s, home);
        write(&mut s, b"/user/a", b"mine");
        change(&mut s, home, b"a").unwrap();
        s.show_assets(assets(b"a newer logo"));
        assert_eq!(read(&mut s, ASSET), b"a newer logo");
        let aside = [&[CHANGE_SET_ASIDE, 8][..], b"logo.png"].concat();
        assert_eq!(call(&mut s, home, SYSTEM_CHANGES, b""), Ok(aside));
        // The user may choose either.
        change(&mut s, home, b"a").unwrap();
        assert_eq!(read(&mut s, ASSET), b"mine");
        s.show_assets(assets(LOGO));
        call(&mut s, home, SYSTEM_RESTORE, b"logo.png").unwrap();
        assert_eq!(read(&mut s, ASSET), LOGO);
    }

    #[test]
    fn only_the_unlocked_home_can_change_a_file() {
        let (mut s, home) = with_home();
        write(&mut s, b"/user/a", b"mine");
        assert_eq!(change(&mut s, home, b"a"), Err(ERR_SYSTEM_LOCKED));
        let restore = call(&mut s, home, SYSTEM_RESTORE, b"logo.png");
        assert_eq!(restore, Err(ERR_SYSTEM_LOCKED));

        // Another grant than the one the user unlocked for, also on the same folder.
        let other = grant(&mut s, RIGHT_READ | RIGHT_WRITE, b"/user");
        unlock(&mut s, home);
        assert_eq!(change(&mut s, other, b"a"), Err(ERR_SYSTEM_LOCKED));
        // One that is not on the home, or may not write there.
        call(&mut s, 0, MKDIR, b"/user/docs").unwrap();
        for (rights, path) in [
            (RIGHT_READ | RIGHT_WRITE, &b"/user/docs"[..]),
            (RIGHT_READ, b"/user"),
            (RIGHT_READ, b"/"),
        ] {
            let badge = grant(&mut s, rights, path);
            unlock(&mut s, badge);
            assert_eq!(change(&mut s, badge, b"a"), Err(ERR_DENIED));
            assert_eq!(call(&mut s, badge, SYSTEM_CHANGES, b""), Err(ERR_DENIED));
        }
        unlock(&mut s, home);
        // The settings and other apps' data cannot be copied out this way.
        call(&mut s, 0, MKDIR, b"/user/apps").unwrap();
        write(&mut s, b"/user/apps/secret", b"x");
        assert!(change(&mut s, home, b"apps/secret").is_err());
        assert_eq!(change(&mut s, home, b"docs"), Err(ERR_IS_A_DIRECTORY));
        assert_eq!(change(&mut s, home, b"gone"), Err(ERR_NOT_FOUND));
        for payload in [&b""[..], b"\x09logo.png", b"\x08logo.png"] {
            assert!(call(&mut s, home, SYSTEM_CHANGE, payload).is_err());
        }
        // Only what comes with Toren has a place there.
        let new = call(&mut s, home, SYSTEM_CHANGE, b"\x03newa");
        assert_eq!(new, Err(ERR_NOT_FOUND));
        // The ordinary ops still change nothing.
        let denied = call(&mut s, 0, REMOVE, ASSET);
        assert_eq!(denied, Err(ERR_DENIED));
        call(&mut s, 0, REVOKE, &home.to_le_bytes()).unwrap();
        assert_eq!(
            change(&mut s, home, b"a"),
            Err(crate::protocol::ERR_REVOKED)
        );
        assert_eq!(read(&mut s, ASSET), LOGO);
    }

    #[test]
    fn a_file_that_does_not_fit_leaves_the_one_before() {
        let (mut s, home) = with_home();
        unlock(&mut s, home);
        write(&mut s, b"/user/a", b"mine");
        change(&mut s, home, b"a").unwrap();
        let (fs, vol) = s.fs().unwrap();
        let dir = fs.resolve(vol, b"/user").unwrap();
        let big = fs.create_at(vol, dir, b"big", None).unwrap();
        fs.truncate(vol, big, MAX_SYSTEM_FILE + 1).unwrap();
        s.finish(Ok(())).unwrap();
        assert_eq!(change(&mut s, home, b"big"), Err(ERR_TOO_LARGE));
        // Small enough, but a pool of 8 MiB does not hold it twice.
        let noise: Vec<u8> = (0..3_500_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        write(&mut s, b"/user/large", &noise);
        assert_eq!(change(&mut s, home, b"large"), Err(ERR_NO_SPACE));
        assert_eq!(read(&mut s, ASSET), b"mine");
    }

    #[test]
    fn in_an_encrypted_pool_the_changes_are_encrypted_too() {
        struct Count(u8);
        impl tfs::crypto::Entropy for Count {
            fn fill(&mut self, out: &mut [u8]) -> Result<(), tfs::crypto::EntropyError> {
                for b in out {
                    self.0 = self.0.wrapping_mul(5).wrapping_add(1);
                    *b = self.0;
                }
                Ok(())
            }
        }
        let recovery = [5; 32];
        let mut d = MemDevice::new(2048);
        let keys = NewKeys {
            recovery: &recovery,
            password: None,
        };
        let mut s = Service::create_sealed(&mut d, [9; 32], keys, Box::new(Count(1)), 1).unwrap();
        s.set_random(|| Some([3; 32]));
        let id = save(&mut s, 5);
        add(&mut s, b"my-own-wallpaper");
        drop(s);
        let mut block = alloc::vec![0; tfs::format::BLOCK_SIZE];
        for b in 0..d.block_count() {
            d.read(b, &mut block).unwrap();
            assert!(!block.windows(16).any(|w| w == b"my-own-wallpaper"));
        }
        let limits = unlock_limits(Argon2Params::MIN.m_kib);
        let secret = Secret::Recovery(&recovery);
        let mut s = Service::unlock(&mut d, secret, limits, Box::new(Count(9)), 6)
            .unwrap_or_else(|e| panic!("{:?}", e.0));
        assert_eq!(names(&mut s), [b"my-own-wallpaper"]);
        ask(&mut s, 0, CHANGES_BACK, &id.to_le_bytes(), 7).unwrap();
        assert!(names(&mut s).is_empty());
    }
}
