// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's own changes to the system (ADR-0064): the volume [`VOLUME`] and its snapshots, for
//! the powerbox alone. Nothing writes files there yet.
//!
//! The volume is made with the first snapshot, so a disk where nothing was ever unlocked has none.
//! It is a volume of its own because going back returns a whole volume: the user's files are in
//! another one and stay as they are.

use super::objects::put;
use super::{Code, Service, code, uuids};
use crate::protocol::{
    CHANGES_BACK, CHANGES_LIST, CHANGES_SAVE, ERR_INTERNAL, ERR_MALFORMED, ERR_NOT_FOUND,
    MAX_CHANGES_KEPT,
};
use alloc::vec::Vec;
use tfs::dev::BlockDevice;
use tfs::fs::{SnapshotInfo, VolId, VolumeOptions};

pub const VOLUME: &[u8] = b"system-local";

/// A name that no snapshot in `kept` has: one more than the highest number among them.
fn next_name(kept: &[SnapshotInfo]) -> Vec<u8> {
    let last = kept
        .iter()
        .filter_map(|s| core::str::from_utf8(&s.name).ok()?.parse::<u64>().ok())
        .max();
    alloc::format!("{}", last.map_or(1, |n| n.saturating_add(1))).into_bytes()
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
        let (vol, kept) = self.kept_changes()?;
        let vol = vol.ok_or(ERR_NOT_FOUND)?;
        if !kept.iter().any(|s| s.id == id) {
            return Err(ERR_NOT_FOUND);
        }
        let (fs, _) = self.fs()?;
        let result = if op == CHANGES_BACK {
            // The library goes back to the latest one only.
            kept.iter()
                .filter(|s| s.id > id)
                .try_for_each(|s| fs.remove_snapshot(vol, s.id))
                .and_then(|()| fs.rollback(vol))
        } else {
            fs.remove_snapshot(vol, id)
        };
        self.finish(result)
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

    fn save_changes(&mut self) -> Result<u64, Code> {
        let (vol, kept) = self.kept_changes()?;
        let vol = match vol {
            Some(vol) => vol,
            None => self.create_changes()?,
        };
        let (fs, _) = self.fs()?;
        let mut id = 0;
        let result = fs.snapshot(vol, &next_name(&kept)).and_then(|new| {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Access;
    use crate::protocol::{
        CHANGES_FORGET, ERR_NO_SPACE, FAILURE, GRANT, LIST, MKDIR, RIGHT_READ, WRITE,
    };
    use crate::service::{NewKeys, unlock_limits};
    use alloc::boxed::Box;
    use tfs::dev::MemDevice;
    use tfs::fs::ROOT_OBJ;
    use tfs::keys::{Argon2Params, Secret};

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
