// SPDX-License-Identifier: MIT OR Apache-2.0
//! What came of an app before its fetching was stopped or cut off, so that the next attempt goes on after it.
//!
//! In the folder of what is being fetched, `came` has records. Each says which files, folders and links came whole since the
//! one before it. It is written when those are on the disk, and begins with the checksum of the rest: what a record says is
//! there.

use crate::fetch::{Came, FILES, FIRST_MAX, TREE};
use crate::{Disk, Kind, NEW, Packages, Result, Server, append};
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::Checksum;

const CAME: &str = "came";
/// So much is fetched again at most when the power goes. The tests have small files, and a record after each.
pub(crate) const EVERY: u64 = if cfg!(test) { 1 } else { 32 << 20 };
/// How long it is kept for the next attempt, in seconds.
const KEPT: u64 = 3 * 24 * 60 * 60;

const FOLDER: u8 = 0;
const LINK: u8 = 1;
const FILE: u8 = 2;

/// What is fetched of one version, and how far it is.
pub(crate) struct Attempt {
    /// The folder in [`NEW`].
    pub new: String,
    /// The checksum of the first file of the delta, which says what the other files are.
    first: Checksum,
    /// How many files of the delta came whole.
    pub done: usize,
    /// How many records there are.
    records: u32,
    /// For the next one, and how much of it is from files of the delta that came whole.
    next: Vec<u8>,
    whole: usize,
    /// The bytes that were fetched since the last record.
    since: u64,
}

impl Attempt {
    fn new(new: &str, first: Checksum) -> Self {
        Attempt {
            new: new.into(),
            first,
            done: 0,
            records: 0,
            next: Vec::new(),
            whole: 0,
            since: 0,
        }
    }

    pub(crate) fn has_folder(&mut self, checksum: &Checksum, data: &[u8]) -> Result<()> {
        self.has(FOLDER, checksum, data)
    }

    pub(crate) fn has_link(&mut self, checksum: &Checksum, target: &str) -> Result<()> {
        self.has(LINK, checksum, target.as_bytes())
    }

    pub(crate) fn has_file(&mut self, checksum: &Checksum) -> Result<()> {
        self.has(FILE, checksum, &[])
    }

    fn has(&mut self, kind: u8, checksum: &Checksum, data: &[u8]) -> Result<()> {
        append(&mut self.next, &[kind])?;
        append(&mut self.next, &checksum.0)?;
        append(&mut self.next, &(data.len() as u64).to_le_bytes())?;
        append(&mut self.next, data)
    }

    /// One more file of the delta came whole. Whether it is time for a record.
    pub(crate) fn came_whole(&mut self, bytes: u64) -> bool {
        self.done = self.done.saturating_add(1);
        self.whole = self.next.len();
        self.since = self.since.saturating_add(bytes);
        self.since >= EVERY
    }
}

/// A record without what it says came.
struct Head {
    first: Checksum,
    /// When it was written.
    time: u64,
    done: u64,
}

fn number(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let (number, rest) = bytes.split_first_chunk()?;
    Some((u64::from_le_bytes(*number), rest))
}

/// `None` if it is not whole.
fn open(record: &[u8]) -> Option<(Head, &[u8])> {
    let (checksum, rest) = record.split_first_chunk()?;
    let rest = Checksum(*checksum).check(rest).ok()?;
    let (first, rest) = rest.split_first_chunk()?;
    let (time, rest) = number(rest)?;
    let (done, rest) = number(rest)?;
    let first = Checksum(*first);
    Some((Head { first, time, done }, rest))
}

/// Adds what a record says to `came` and `files`.
fn take(mut rest: &[u8], came: &mut Came, files: &mut BTreeSet<Checksum>) -> Option<()> {
    while let Some((kind, after)) = rest.split_first() {
        let (checksum, after) = after.split_first_chunk()?;
        let (length, after) = number(after)?;
        let (data, after) = after.split_at_checked(usize::try_from(length).ok()?)?;
        let checksum = Checksum(*checksum);
        match *kind {
            FOLDER => {
                let data = checksum.check(data).ok()?;
                came.folders.insert(checksum, data.to_vec());
            }
            LINK => {
                let target = core::str::from_utf8(data).ok()?;
                came.links.insert(checksum, target.into());
            }
            FILE => {
                files.insert(checksum);
            }
            _ => return None,
        }
        rest = after;
    }
    Some(())
}

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// What an earlier attempt for the same version left in the folder `new`. Without one, the folder is made.
    pub(crate) fn take_up(&mut self, new: &str, first: Checksum) -> Result<(Attempt, Came)> {
        let mut attempt = Attempt::new(new, first);
        let mut came = Came::default();
        let mut files = BTreeSet::new();
        while let Some(record) = self.record(new, attempt.records)? {
            let Some((head, rest)) = open(&record).filter(|(head, _)| head.first == first) else {
                break;
            };
            if take(rest, &mut came, &mut files).is_none() {
                break;
            }
            attempt.done = usize::try_from(head.done).unwrap_or(usize::MAX);
            attempt.records = attempt.records.saturating_add(1);
        }
        if attempt.records > 0 && self.has_kept(&attempt, &files)? {
            return Ok((attempt, came));
        }
        self.drop_new(new)?;
        self.folder(&[NEW, new, FILES])?;
        Ok((Attempt::new(new, first), Came::default()))
    }

    /// Whether all `files` are there. Takes away what no record names.
    fn has_kept(&mut self, attempt: &Attempt, files: &BTreeSet<Checksum>) -> Result<bool> {
        let new = &attempt.new;
        if self.find_folder(&[NEW, new], TREE)?.is_some() {
            self.empty(&[NEW, new, TREE])?;
            let folder = self.folder(&[NEW, new])?;
            self.disk.remove(folder, TREE)?;
        }
        let mut found = 0usize;
        let folder = self.folder(&[NEW, new, FILES])?;
        for (name, _) in self.disk.list(folder)? {
            if Checksum::from_text(&name).is_some_and(|checksum| files.contains(&checksum)) {
                found = found.saturating_add(1);
            } else {
                self.disk.remove(folder, &name)?;
            }
        }
        // One that was not written to its end.
        let name = format!("{}", attempt.records);
        let folder = self.folder(&[NEW, new, CAME])?;
        if self.disk.lookup(folder, &name)?.is_some() {
            self.disk.remove(folder, &name)?;
        }
        Ok(found == files.len())
    }

    /// `None` if it is not there or cannot be read: then the app is fetched without it.
    fn record(&mut self, new: &str, number: u32) -> Result<Option<Vec<u8>>> {
        let file = self.find_folder(&[NEW, new, CAME], &format!("{number}"))?;
        Ok(file.and_then(|file| self.disk.read(file, FIRST_MAX).ok()))
    }

    /// Everything is in its folder, and the records name nothing any more.
    pub(crate) fn drop_records(&mut self, new: &str) -> Result<()> {
        if self.find_folder(&[NEW, new], CAME)?.is_some() {
            self.empty(&[NEW, new, CAME])?;
            let folder = self.folder(&[NEW, new])?;
            self.disk.remove(folder, CAME)?;
        }
        Ok(())
    }

    /// Writes down what came whole since the last time.
    pub(crate) fn keep(&mut self, attempt: &mut Attempt) -> Result<()> {
        let Some(new) = attempt.next.get(..attempt.whole).filter(|n| !n.is_empty()) else {
            return Ok(());
        };
        let mut rest = Vec::new();
        append(&mut rest, &attempt.first.0)?;
        append(&mut rest, &self.now.to_le_bytes())?;
        append(&mut rest, &(attempt.done as u64).to_le_bytes())?;
        append(&mut rest, new)?;
        let checksum = Checksum::of(&rest);

        self.disk.save()?;
        let folder = self.folder(&[NEW, &attempt.new, CAME])?;
        let name = format!("{}", attempt.records);
        let file = self.disk.create(folder, &name, Kind::File(false))?;
        self.disk.write(file, 0, &checksum.0)?;
        self.disk.write(file, checksum.0.len() as u64, &rest)?;
        self.disk.save()?;
        attempt.records = attempt.records.saturating_add(1);
        attempt.next.drain(..attempt.whole);
        (attempt.whole, attempt.since) = (0, 0);
        Ok(())
    }

    /// Removes what no attempt can go on with, and with `all` the rest too.
    pub(crate) fn clean_new(&mut self, all: bool) -> Result<()> {
        let root = self.disk.root();
        let Some(folder) = self.disk.lookup(root, NEW)? else {
            return Ok(());
        };
        let mut is_empty = true;
        for (name, is_folder) in self.disk.list(folder)? {
            if !is_folder {
                let folder = self.folder(&[NEW])?;
                self.disk.remove(folder, &name)?;
            } else if !all && self.is_fresh(&name)? {
                is_empty = false;
            } else {
                self.drop_new(&name)?;
            }
        }
        if is_empty {
            self.disk.remove(root, NEW)?;
        }
        Ok(())
    }

    /// Whether it has records, and the last is not old.
    fn is_fresh(&mut self, new: &str) -> Result<bool> {
        let Some(folder) = self.find_folder(&[NEW, new], CAME)? else {
            return Ok(false);
        };
        let names = self.disk.list(folder)?;
        let numbers = names.iter().filter_map(|(name, _)| name.parse().ok());
        // The last may not be written to its end.
        let last: u32 = numbers.max().unwrap_or(0);
        for number in [Some(last), last.checked_sub(1)].into_iter().flatten() {
            let record = self.record(new, number)?;
            if let Some((head, _)) = record.as_deref().and_then(open) {
                // Without a network the time may not be known yet. One from the future is from a clock that was wrong.
                let age = self.now.checked_sub(head.time);
                return Ok(self.now == 0 || age.is_some_and(|age| age < KEPT));
            }
        }
        Ok(false)
    }

    /// Removes the folder `new`, if it is there.
    pub(crate) fn drop_new(&mut self, new: &str) -> Result<()> {
        if self.find_folder(&[NEW], new)?.is_some() {
            self.empty(&[NEW, new])?;
            let folder = self.folder(&[NEW])?;
            self.disk.remove(folder, new)?;
        }
        Ok(())
    }
}
