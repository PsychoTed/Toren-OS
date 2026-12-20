// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user decided for each app across sessions (ADR-0037 sections 4
//! and 5): the grants they kept ("Always allow <app> in <folder>", "Let
//! <app> open this file again later", folders added on the Permissions
//! page) and the switches that stop an app from asking.
//!
//! Kept in the powerbox's private directory, which no app and no other
//! client reaches (tfs-server `access.rs`), as one small binary file
//! replaced atomically on every change. A grant is recorded by TFS object
//! number and the folder it is in, never by path, so it follows a rename
//! inside that folder (tfs-protocol `GRANT_OBJECT`).
//!
//! Bounds: at most [`MAX_PER_APP`] kept grants per app and [`MAX_KEPT`] in
//! all; past either, the one used longest ago goes, never the new one
//! (Android refuses new grants at its cap, which is worse for people).

use alloc::string::String;
use alloc::vec::Vec;

/// Kept grants per app (ADR-0037 section 4).
pub const MAX_PER_APP: usize = 256;
/// Kept grants for all apps together, so the file stays small.
pub const MAX_KEPT: usize = 1024;
/// Apps with a record at all.
pub const MAX_APPS: usize = 256;
/// The longest name kept with a grant (TFS's limit).
const MAX_NAME: usize = 255;

const MAGIC: &[u8; 4] = b"TPBX";
const VERSION: u16 = 1;

/// One grant the user made permanent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub object: u64,
    pub parent: u64,
    pub folder: bool,
    pub write: bool,
    /// The name it had when last granted; shown on the Permissions page.
    pub name: Vec<u8>,
    /// When it was last granted (the store's own counter): the oldest goes
    /// first at the caps, the newest come first in recent files.
    pub used: u64,
}

/// What the user decided for one app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppRecord {
    pub id: String,
    /// The user turned "may ask to open files" off.
    pub files_off: bool,
    /// The user turned "may change files and folders" off.
    pub write_off: bool,
    pub kept: Vec<Kept>,
}

impl AppRecord {
    fn empty(&self) -> bool {
        !self.files_off && !self.write_off && self.kept.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Store {
    apps: Vec<AppRecord>,
    clock: u64,
}

impl Store {
    pub fn app(&self, id: &str) -> Option<&AppRecord> {
        self.apps.iter().find(|a| a.id == id)
    }

    fn app_mut(&mut self, id: &str) -> Option<&mut AppRecord> {
        if self.app(id).is_none() {
            if self.apps.len() >= MAX_APPS {
                // The app whose newest use is oldest makes room.
                let oldest = self
                    .apps
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, a)| a.kept.iter().map(|k| k.used).max().unwrap_or(0))
                    .map(|(i, _)| i)?;
                self.apps.remove(oldest);
            }
            self.apps.push(AppRecord {
                id: String::from(id),
                ..AppRecord::default()
            });
        }
        self.apps.iter_mut().find(|a| a.id == id)
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Keep a grant for `app` (or refresh one it has for the same object).
    pub fn keep(&mut self, app: &str, mut kept: Kept) {
        kept.name.truncate(MAX_NAME);
        kept.used = self.tick();
        let Some(record) = self.app_mut(app) else {
            return;
        };
        if let Some(old) = record.kept.iter_mut().find(|k| k.object == kept.object) {
            // Read-write stays read-write once given; a folder stays a folder.
            kept.write |= old.write;
            *old = kept;
            return;
        }
        if record.kept.len() >= MAX_PER_APP
            && let Some(oldest) = oldest(&record.kept)
        {
            record.kept.remove(oldest);
        }
        record.kept.push(kept);
        let total: usize = self.apps.iter().map(|a| a.kept.len()).sum();
        if total > MAX_KEPT
            && let Some((a, k)) = self
                .apps
                .iter()
                .enumerate()
                .flat_map(|(a, r)| r.kept.iter().enumerate().map(move |(k, kept)| (a, k, kept)))
                .min_by_key(|(_, _, kept)| kept.used)
                .map(|(a, k, _)| (a, k))
        {
            self.apps[a].kept.remove(k);
        }
    }

    /// A kept grant was granted again: it moves up in recent files and
    /// keeps the name it has now.
    pub fn used(&mut self, app: &str, object: u64, name: &[u8]) {
        let now = self.tick();
        if let Some(kept) = self
            .app_mut(app)
            .and_then(|r| r.kept.iter_mut().find(|k| k.object == object))
        {
            kept.used = now;
            kept.name = name[..name.len().min(MAX_NAME)].to_vec();
        }
    }

    /// Forget one kept grant. True if there was one.
    pub fn forget(&mut self, app: &str, object: u64) -> bool {
        let Some(record) = self.apps.iter_mut().find(|a| a.id == app) else {
            return false;
        };
        let before = record.kept.len();
        record.kept.retain(|k| k.object != object);
        let gone = record.kept.len() != before;
        self.tidy();
        gone
    }

    /// Forget every kept grant of `app` ("Remove all"); its switches stay.
    pub fn forget_all(&mut self, app: &str) {
        if let Some(record) = self.apps.iter_mut().find(|a| a.id == app) {
            record.kept.clear();
        }
        self.tidy();
    }

    pub fn set_switches(&mut self, app: &str, files_off: bool, write_off: bool) {
        if let Some(record) = self.app_mut(app) {
            record.files_off = files_off;
            record.write_off = write_off;
        }
        self.tidy();
    }

    /// The app's kept grants, most recently used first.
    pub fn recent(&self, app: &str) -> Vec<Kept> {
        let mut kept = self.app(app).map(|r| r.kept.clone()).unwrap_or_default();
        kept.sort_by_key(|k| core::cmp::Reverse(k.used));
        kept
    }

    fn tidy(&mut self) {
        self.apps.retain(|a| !a.empty());
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.clock.to_le_bytes());
        out.extend_from_slice(&(self.apps.len() as u16).to_le_bytes());
        for app in &self.apps {
            out.push(app.id.len() as u8);
            out.extend_from_slice(app.id.as_bytes());
            out.push(u8::from(app.files_off) | u8::from(app.write_off) << 1);
            out.extend_from_slice(&(app.kept.len() as u16).to_le_bytes());
            for kept in &app.kept {
                out.extend_from_slice(&kept.object.to_le_bytes());
                out.extend_from_slice(&kept.parent.to_le_bytes());
                out.push(u8::from(kept.folder) | u8::from(kept.write) << 1);
                out.extend_from_slice(&kept.used.to_le_bytes());
                out.push(kept.name.len() as u8);
                out.extend_from_slice(&kept.name);
            }
        }
        out
    }

    /// Read a stored file. `None` for anything malformed: the caller starts
    /// empty (fewer grants is the safe way to fail).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        if r.take(4)? != MAGIC || r.u16()? != VERSION {
            return None;
        }
        let clock = r.u64()?;
        let count = r.u16()? as usize;
        if count > MAX_APPS {
            return None;
        }
        let mut store = Store {
            apps: Vec::new(),
            clock,
        };
        let mut total = 0;
        for _ in 0..count {
            let len = r.u8()? as usize;
            let id = core::str::from_utf8(r.take(len)?).ok()?;
            if !valid_id(id) || store.app(id).is_some() {
                return None;
            }
            let flags = r.u8()?;
            let kept_count = r.u16()? as usize;
            total += kept_count;
            if flags >> 2 != 0 || kept_count > MAX_PER_APP || total > MAX_KEPT {
                return None;
            }
            let mut kept = Vec::with_capacity(kept_count);
            for _ in 0..kept_count {
                let object = r.u64()?;
                let parent = r.u64()?;
                let kind = r.u8()?;
                let used = r.u64()?;
                let len = r.u8()? as usize;
                let name = r.take(len)?.to_vec();
                if kind >> 2 != 0 || name.is_empty() || used > clock {
                    return None;
                }
                kept.push(Kept {
                    object,
                    parent,
                    folder: kind & 1 != 0,
                    write: kind & 2 != 0,
                    name,
                    used,
                });
            }
            store.apps.push(AppRecord {
                id: String::from(id),
                files_off: flags & 1 != 0,
                write_off: flags & 2 != 0,
                kept,
            });
        }
        r.0.is_empty().then_some(store)
    }
}

/// An app ID as `app.conf` allows it (ADR-0036).
pub fn valid_id(id: &str) -> bool {
    (1..=24).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn oldest(kept: &[Kept]) -> Option<usize> {
    kept.iter()
        .enumerate()
        .min_by_key(|(_, k)| k.used)
        .map(|(i, _)| i)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn file(object: u64) -> Kept {
        Kept {
            object,
            parent: 1,
            folder: false,
            write: false,
            name: b"a.txt".to_vec(),
            used: 0,
        }
    }

    #[test]
    fn kept_grants_and_switches_round_trip() {
        let mut store = Store::default();
        store.keep("notepad", file(10));
        store.keep(
            "notepad",
            Kept {
                folder: true,
                write: true,
                name: "Dokument \u{e5}".as_bytes().to_vec(),
                ..file(11)
            },
        );
        store.set_switches("echo-grid", false, true);
        let bytes = store.encode();
        assert_eq!(Store::decode(&bytes), Some(store.clone()));
        // Most recently used first; a use moves one up and renames it.
        assert_eq!(
            store
                .recent("notepad")
                .iter()
                .map(|k| k.object)
                .collect::<Vec<_>>(),
            [11, 10]
        );
        store.used("notepad", 10, b"b.txt");
        let recent = store.recent("notepad");
        assert_eq!((recent[0].object, &recent[0].name[..]), (10, &b"b.txt"[..]));
        assert_eq!(store.app("echo-grid").map(|a| a.write_off), Some(true));
        // Keeping the same object again refreshes it, never duplicates.
        store.keep("notepad", file(11));
        assert_eq!(store.recent("notepad").len(), 2);
        assert!(store.recent("notepad")[0].write, "read-write stays");
    }

    #[test]
    fn forgetting_and_switching_back_on_leave_no_empty_records() {
        let mut store = Store::default();
        store.keep("a", file(1));
        assert!(store.forget("a", 1));
        assert!(!store.forget("a", 1));
        assert_eq!(store.app("a"), None);
        store.set_switches("b", true, false);
        store.set_switches("b", false, false);
        assert_eq!(
            store,
            Store {
                apps: vec![],
                clock: store.clock
            }
        );
        store.keep("c", file(1));
        store.keep("c", file(2));
        store.set_switches("c", true, false);
        store.forget_all("c");
        assert_eq!(
            store.app("c").map(|a| (a.files_off, a.kept.len())),
            Some((true, 0))
        );
    }

    #[test]
    fn the_caps_drop_the_grant_used_longest_ago() {
        let mut store = Store::default();
        for object in 0..MAX_PER_APP as u64 {
            store.keep("a", file(object));
        }
        store.used("a", 0, b"a.txt");
        store.keep("a", file(999));
        let kept = store.recent("a");
        assert_eq!(kept.len(), MAX_PER_APP);
        assert!(kept.iter().any(|k| k.object == 0), "recently used stays");
        assert!(!kept.iter().any(|k| k.object == 1), "oldest went");
        assert_eq!(kept[0].object, 999);
        // Over all apps together.
        for app in ["b", "c", "d", "e"] {
            for object in 0..MAX_PER_APP as u64 {
                store.keep(app, file(object));
            }
        }
        let total: usize = store.apps.iter().map(|a| a.kept.len()).sum();
        assert_eq!(total, MAX_KEPT);
        assert!(Store::decode(&store.encode()).is_some());
    }

    #[test]
    fn malformed_files_are_refused_never_panic() {
        let mut store = Store::default();
        store.keep("notepad", file(5));
        store.set_switches("x", true, true);
        let bytes = store.encode();
        for cut in 0..bytes.len() {
            assert_eq!(Store::decode(&bytes[..cut]), None, "cut {cut}");
        }
        for at in 0..bytes.len() {
            for value in [0u8, 0x7f, 0xff] {
                let mut bad = bytes.clone();
                bad[at] = value;
                let _ = Store::decode(&bad);
            }
        }
        let mut long = bytes.clone();
        long.push(0);
        assert_eq!(Store::decode(&long), None);
        assert_eq!(Store::decode(b"XXXX"), None);
    }
}
