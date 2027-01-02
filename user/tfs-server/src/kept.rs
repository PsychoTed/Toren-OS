// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pages of files that the programs of a tree get instead of copies of their own (`TREE_PAGES`, ADR-0066).
//!
//! The server keeps parts of the files that were asked for, and lends their pages to every program that asks again.
//! The kernel gives a program that writes there a page of its own, so nobody sees what another changes, and neither
//! does the server. A part goes when its file changes: programs that have its pages keep them as they were.
//!
//! What programs read ([`Service::read_for`]) comes from there too, and is kept like that. Wine, for example, reads its
//! programs and libraries instead of mapping them, once more in each process.
//!
//! What one reader asked for is not used for another, or a program could find out from the time it takes which files
//! others have read. A reader is an app, as whoever started it said, or else a single tree. What an app read stays when
//! it ends: the next time it starts it gets that from memory. What any other tree read goes with the tree.

use super::{Code, Service, code};
use crate::protocol::{
    ERR_GRANTS_FULL, ERR_INTERNAL, ERR_IS_A_DIRECTORY, ERR_MALFORMED, MAPPED_BYTES, MORE_PAGES,
};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use libtoren::{Error, OwnedHandle};
use tfs::dev::BlockDevice;
use tfs::fs::ObjKind;

const PART: u64 = MAPPED_BYTES as u64;
/// So many parts go at a time when others need the memory: 64 MiB, which takes a few milliseconds. Fewer in tests.
const STEP: usize = if cfg!(test) { 2 } else { 1024 };
/// Less than this in a part is not kept for those who read.
const SHORT: u64 = 4096;

/// The pages of one part. Dropped, the server has them no longer, and the programs that do keep them.
pub trait Lent {
    /// An object with the pages.
    fn lend(&self) -> Result<OwnedHandle, Error>;
    /// `at` and what follows must be inside the part.
    fn read(&self, at: usize, out: &mut [u8]);
}

/// `None`: there is no room.
type Made = Option<Box<dyn Lent>>;

/// Makes pages that hold what it gets.
pub type Make = fn(&[u8]) -> Made;

/// Who gets what was read before.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reader {
    Tree(usize),
    /// An app, by the number of its own folder.
    App(u64),
}

impl Default for Reader {
    fn default() -> Reader {
        Reader::Tree(usize::MAX)
    }
}

/// A file, where in it the part starts, and the reader.
type Key = (u64, u64, Reader);

/// When to look again whether others need the memory ([`Service::keeps_parts`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// Nothing is kept.
    Never,
    Later,
    /// They need more. Clients may have their turn first.
    Now,
}

/// The last parts that something happened to.
#[derive(Default)]
struct Lately(VecDeque<Key>);

impl Lately {
    /// Few in tests, so that parts are kept again sooner.
    const MOST: usize = if cfg!(test) { 2 } else { 64 };

    fn add(&mut self, key: Key) {
        if self.0.len() >= Self::MOST {
            self.0.pop_front();
        }
        self.0.push_back(key);
    }

    fn has(&self, key: &Key) -> bool {
        self.0.contains(key)
    }
}

struct Part {
    pages: Box<dyn Lent>,
    /// The bytes of the file in them. The rest is zeros.
    len: u32,
    /// The later, the higher.
    used: u64,
}

#[derive(Default)]
pub struct Kept {
    parts: BTreeMap<Key, Part>,
    /// The parts by [`Part::used`].
    by_use: BTreeMap<u64, Key>,
    uses: u64,
    /// For what is read. Without it, that is not kept.
    make: Option<Make>,
    /// Read from the disk, and not kept.
    missed: Lately,
    /// Not kept any more because somebody wrote there. If it is read between the writes, the few bytes that are wanted
    /// cost less than the whole part each time.
    written: Lately,
}

impl Kept {
    fn next_use(&mut self) -> u64 {
        self.uses += 1;
        self.uses
    }

    /// The bytes `from..to` of `file` are not what they were, or the end of the file is not where it was.
    pub(super) fn changed(&mut self, file: u64, from: u64, to: u64) {
        let of_file = (file, 0, Reader::Tree(0))..=(file, u64::MAX, Reader::App(u64::MAX));
        let old = self.parts.range(of_file).filter(|((_, start, _), part)| {
            let end = start.saturating_add(PART);
            *start < to && from < end || u64::from(part.len) < PART
        });
        let old: Vec<_> = old.map(|(key, _)| *key).collect();
        for key in old {
            self.remove(&key);
            // The others may only have a longer end now.
            if key.1 < to && from < key.1.saturating_add(PART) {
                self.written.add(key);
            }
        }
    }

    /// Nobody can ask for `file` again.
    pub(super) fn forget(&mut self, file: u64) {
        self.changed(file, 0, u64::MAX);
    }

    /// The tree `id` is gone. What an app read stays.
    pub(super) fn close(&mut self, id: usize) {
        self.parts
            .retain(|(_, _, reader), _| *reader != Reader::Tree(id));
        self.by_use
            .retain(|_, (_, _, reader)| *reader != Reader::Tree(id));
    }

    pub(super) fn clear(&mut self) {
        self.parts.clear();
        self.by_use.clear();
    }

    fn remove(&mut self, key: &Key) {
        if let Some(part) = self.parts.remove(key) {
            self.by_use.remove(&part.used);
        }
    }

    /// The one that was not asked for the longest goes. False if there is none.
    fn drop_oldest(&mut self) -> bool {
        let oldest = self.by_use.pop_first();
        oldest.is_some_and(|(_, key)| self.parts.remove(&key).is_some())
    }

    /// `make` something that needs memory for ordinary programs. If there is none, or this server has all that it may,
    /// the oldest part goes. If that does not help, others need the memory more, and the oldest go, [`STEP`] at most.
    pub(super) fn with_room<T>(&mut self, mut make: impl FnMut() -> Option<T>) -> Option<T> {
        let made = make().or_else(|| self.drop_oldest().then(&mut make).flatten());
        if made.is_some() {
            return made;
        }
        for _ in 1..STEP {
            if !self.drop_oldest() {
                break;
            }
        }
        make()
    }
}

impl<D: BlockDevice> Service<D> {
    /// `TREE_PAGES` from the client of tree `id`: `give` gets the pages of each part, and how many bytes of the file are in them.
    /// `make` makes pages that hold what it gets, or gives `None` when there is no room.
    #[allow(dead_code)] // the installer, which shares this file, serves nobody
    pub fn keep_part(
        &mut self,
        id: usize,
        payload: &[u8],
        mut make: impl FnMut(&[u8]) -> Made,
        mut give: impl FnMut(&dyn Lent, u32),
    ) -> Result<(), Code> {
        let (node, rest) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
        let (start, rest) = rest.split_first_chunk().ok_or(ERR_MALFORMED)?;
        let (node, start) = (u64::from_le_bytes(*node), u64::from_le_bytes(*start));
        let more = match rest {
            [] => 0,
            [more @ 0..=MORE_PAGES] => *more,
            _ => return Err(ERR_MALFORMED),
        };
        if !start.is_multiple_of(PART) || start > i64::MAX as u64 {
            return Err(ERR_MALFORMED);
        }
        self.trees.holds(id, node)?;
        // Programs may be changing it at this moment.
        if self.trees.mapped.is_written(node, start) {
            return Err(ERR_GRANTS_FULL);
        }
        let reader = self.reader_of(id)?;
        let part = self.kept_part((node, start, reader), &mut make)?;
        give(&*part.pages, part.len);
        for i in 1..=u64::from(more) {
            let key = (node, start + i * PART, reader);
            let is_there = self.trees.kept.parts.contains_key(&key);
            if !is_there || self.trees.mapped.is_written(node, key.1) {
                break;
            }
            let part = self.kept_part(key, &mut make)?;
            give(&*part.pages, part.len);
        }
        Ok(())
    }

    fn reader_of(&self, id: usize) -> Result<Reader, Code> {
        let tree = self.trees.list.get(&id);
        tree.map(|tree| tree.reader).ok_or(ERR_INTERNAL)
    }

    /// The part, which is read now if it is not there.
    fn kept_part(&mut self, key: Key, make: &mut dyn FnMut(&[u8]) -> Made) -> Result<&Part, Code> {
        let (node, start, _) = key;
        if !self.trees.kept.parts.contains_key(&key) {
            let (fs, vol) = self.fs()?;
            if fs.stat(vol, node).map_err(code)?.kind != ObjKind::File {
                return Err(ERR_IS_A_DIRECTORY);
            }
            let mut data = super::mapped::buffer(MAPPED_BYTES)?;
            let len = fs.read_into(vol, node, start, &mut data).map_err(code)?;
            if len == 0 {
                return Err(ERR_GRANTS_FULL);
            }
            let kept = &mut self.trees.kept;
            let pages = kept.with_room(|| make(&data)).ok_or(ERR_GRANTS_FULL)?;
            let (len, used) = (len as u32, kept.next_use());
            kept.parts.insert(key, Part { pages, len, used });
            kept.by_use.insert(used, key);
        }
        let kept = &mut self.trees.kept;
        let now = kept.next_use();
        let part = kept.parts.get_mut(&key).ok_or(ERR_INTERNAL)?;
        kept.by_use.remove(&part.used);
        kept.by_use.insert(now, key);
        part.used = now;
        Ok(part)
    }

    /// From now on [`Service::read_for`] keeps what it reads in pages that `make` makes.
    #[allow(dead_code)] // as above
    pub fn keep_reads(&mut self, make: Make) {
        self.trees.kept.make = Some(make);
    }

    /// Bytes of `file` for the client of tree `id`. Returns how many: fewer only at the end of the file.
    pub(super) fn read_for(
        &mut self,
        id: usize,
        file: u64,
        offset: u64,
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let reader = self.reader_of(id)?;
        let mut done = 0;
        while done < out.len() {
            let Some(at) = offset.checked_add(done as u64) else {
                break;
            };
            let len = (out.len() - done).min((PART - at % PART) as usize);
            let piece = &mut out[done..done + len];
            let n = match self.read_kept(reader, file, at, piece) {
                Some(n) => n,
                None => self.read_file(file, at, piece)?,
            };
            done += n;
            if n < len {
                break;
            }
        }
        Ok(done)
    }

    /// `out` ends in the part in which it starts. `None`: the file has to be read, which also says what is wrong with it.
    fn read_kept(&mut self, reader: Reader, file: u64, at: u64, out: &mut [u8]) -> Option<usize> {
        let within = at % PART;
        let key = (file, at - within, reader);
        // What programs store in memory that they share is only there.
        if self.trees.mapped.find(file, at).is_some() {
            return None;
        }
        let kept = &mut self.trees.kept;
        let mut make = kept.make?;
        if !kept.parts.contains_key(&key) {
            // Whoever begins in the middle may want a few bytes here and there. Whoever comes back wants more.
            if kept.written.has(&key) || within != 0 && !kept.missed.has(&key) {
                kept.missed.add(key);
                return None;
            }
            let (fs, vol) = self.fs().ok()?;
            // A part takes as much memory for a short file.
            if fs.stat(vol, file).ok()?.size.saturating_sub(key.1) < SHORT {
                return None;
            }
        }
        let part = self.kept_part(key, &mut make).ok()?;
        let len = u64::from(part.len).saturating_sub(within);
        let len = len.min(out.len() as u64) as usize;
        part.pages.read(within as usize, &mut out[..len]);
        Some(len)
    }

    /// From time to time: if `has_room` says that others need the memory more, some parts go. Says when to look again.
    #[allow(dead_code)] // as above
    pub fn keeps_parts(&mut self, mut has_room: impl FnMut() -> bool) -> Look {
        let kept = &mut self.trees.kept;
        let room = kept.parts.is_empty() || kept.with_room(|| has_room().then_some(())).is_some();
        match kept.parts.len() {
            0 => Look::Never,
            _ if !room => Look::Now,
            _ => Look::Later,
        }
    }
}
