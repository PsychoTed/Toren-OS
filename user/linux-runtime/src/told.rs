// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the file service said about nodes and names, to use again for as long as nothing has changed (ADR-0079). The
//! service counts changes on a page that this program can read. An answer is worth something while the counts are as they
//! were before the question.
//!
//! Wine asks about the same names again and again, and each question takes a tenth of a millisecond at best.

use crate::protocol::{COUNTS, FIRST_OFF_DISK, count_of};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use toren_linux::{Entry, Metadata, Node};

/// The page of counts.
pub trait Counts {
    /// What is read after this must not be older. `at` is less than [`COUNTS`].
    fn read(&self, at: usize) -> u64;
}

/// The last ones, between half of this and all of it. The oldest go together.
const MOST: usize = if cfg!(test) { 32 } else { 2048 };
/// Entries of folders in all. With more than that, all are forgotten.
const MOST_LISTED: usize = if cfg!(test) { 32 } else { 8192 };
/// So many questions before the counts are asked for: many programs are done sooner.
const FEW: u8 = if cfg!(test) { 1 } else { 32 };

/// So much of a file is read at once when a program reads it a little at a time. Less than this is the end of the file.
pub const AHEAD: usize = 64 << 10;
/// Parts of files that are kept: a program can read two at the same time.
const PARTS: usize = 2;
/// Files of which it is known where the program read last.
const PLACES: usize = 8;
/// So many times nothing is read ahead where it was of no use.
const PAUSE: u8 = 8;

struct Recent<K, V> {
    new: BTreeMap<K, V>,
    old: BTreeMap<K, V>,
}

impl<K: Ord, V> Recent<K, V> {
    const fn new() -> Recent<K, V> {
        Recent {
            new: BTreeMap::new(),
            old: BTreeMap::new(),
        }
    }

    fn insert(&mut self, key: K, value: V) {
        if self.new.len() >= MOST / 2 {
            self.old = core::mem::take(&mut self.new);
        }
        self.old.remove(&key);
        self.new.insert(key, value);
    }

    fn get<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&V>
    where
        K: core::borrow::Borrow<Q>,
    {
        if let Some((key, value)) = self.old.remove_entry(key) {
            self.insert(key, value);
        }
        self.new.get(key)
    }
}

/// The counts before a question.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Since {
    all: u64,
    node: u64,
}

struct Kept<V> {
    since: Since,
    value: V,
}

/// What is in a file from `start`: [`AHEAD`] bytes, or fewer up to its end.
struct Part {
    file: Node,
    start: u64,
    /// Whether the program has read there more than the piece that it was read for.
    is_used: bool,
    kept: Kept<Vec<u8>>,
}

/// Where a program read last.
struct Read {
    file: Node,
    end: u64,
    /// So many more times nothing is read ahead.
    pause: u8,
}

/// For one tree. Nodes are the service's numbers, and those in answers the program's.
pub struct Told {
    counts: Option<Box<dyn Counts>>,
    questions: u8,
    /// All counts before the last question.
    before: Box<[u64; COUNTS]>,
    nodes: Recent<Node, Kept<Metadata>>,
    /// The folder's number and the name. `None`: nothing has it.
    names: Recent<Vec<u8>, Kept<Option<Node>>>,
    links: Recent<Node, Kept<Vec<u8>>>,
    lists: BTreeMap<Node, Kept<Vec<Entry>>>,
    /// How many entries these have.
    listed: usize,
    /// The one that was read last is at the end.
    parts: Vec<Part>,
    /// The same.
    reads: Vec<Read>,
}

fn key(folder: Node, name: &[u8]) -> Vec<u8> {
    [&folder.to_le_bytes(), name].concat()
}

impl Told {
    pub fn new() -> Told {
        Told {
            counts: None,
            questions: 0,
            before: Box::new([0; COUNTS]),
            nodes: Recent::new(),
            names: Recent::new(),
            links: Recent::new(),
            lists: BTreeMap::new(),
            listed: 0,
            parts: Vec::new(),
            reads: Vec::new(),
        }
    }

    /// Read from `at` what is known. `None`: the file has to be read.
    pub fn read(&mut self, file: Node, at: u64, buf: &mut [u8]) -> Option<usize> {
        let end = at.checked_add(buf.len() as u64)?;
        let has = |part: &Part| {
            let len = part.kept.value.len();
            let is_last = len < AHEAD;
            part.file == file && part.start <= at && (is_last || end <= part.start + len as u64)
        };
        let mut part = self.parts.remove(self.parts.iter().position(has)?);
        if !Self::is_true(&self.counts, file, part.kept.since) {
            if !part.is_used
                && let Some(read) = self.reads.iter_mut().find(|read| read.file == file)
            {
                read.pause = PAUSE;
            }
            return None;
        }
        let from = usize::try_from(at - part.start).unwrap_or(usize::MAX);
        let there = part.kept.value.get(from..).unwrap_or_default();
        let n = there.len().min(buf.len());
        buf[..n].copy_from_slice(&there[..n]);
        part.is_used = true;
        self.parts.push(part);
        Some(n)
    }

    /// The program reads `len` bytes from `at`, which [`Self::read`] did not know. Whether more should be read at once: it has
    /// read near there just before. What comes is for [`Self::keep_part`].
    pub fn reads_on(&mut self, file: Node, at: u64, len: usize) -> Option<Since> {
        let old = self.reads.iter().position(|read| read.file == file);
        let old = old.map(|old| self.reads.remove(old));
        if self.reads.len() == PLACES {
            self.reads.remove(0);
        }
        let pause = old.as_ref().map_or(0, |old| old.pause);
        self.reads.push(Read {
            file,
            end: at.saturating_add(len as u64),
            pause: pause.saturating_sub(1),
        });
        let is_near = old.is_some_and(|old| old.end.abs_diff(at) < AHEAD as u64);
        (is_near && pause == 0 && len < AHEAD)
            .then(|| self.since(file))
            .flatten()
    }

    /// `value` was read from `start`, [`AHEAD`] bytes if there are so many, after [`Self::reads_on`] had said `since`.
    pub fn keep_part(&mut self, file: Node, start: u64, since: Since, value: Vec<u8>) {
        self.parts
            .retain(|part| part.file != file || part.start != start);
        if self.parts.len() == PARTS {
            self.parts.remove(0);
        }
        self.parts.push(Part {
            file,
            start,
            is_used: false,
            kept: Kept { since, value },
        });
    }

    /// Before a question whose answer may be kept. Whether it is time to ask for the counts first ([`Self::count_with`]).
    #[must_use]
    pub fn asks(&mut self) -> bool {
        let Some(counts) = &self.counts else {
            self.questions = self.questions.saturating_add(1);
            // Whoever does not get them does not ask again.
            return self.questions == FEW;
        };
        for (at, count) in self.before.iter_mut().enumerate() {
            *count = counts.read(at);
        }
        false
    }

    pub fn count_with(&mut self, counts: Option<Box<dyn Counts>>) {
        self.counts = counts;
        let _ = self.asks();
    }

    /// What was true of `node` before the last question. `None`: nothing can be kept.
    fn since(&self, node: Node) -> Option<Since> {
        let since = Since {
            all: self.before[0],
            node: self.before[count_of(node)],
        };
        (self.counts.is_some() && since.all != 0 && node < FIRST_OFF_DISK).then_some(since)
    }

    fn is_true(counts: &Option<Box<dyn Counts>>, node: Node, since: Since) -> bool {
        counts.as_ref().is_some_and(|counts| {
            let (all, node) = (counts.read(0), counts.read(count_of(node)));
            since == Since { all, node }
        })
    }

    /// The answer to the last question said this about `node`.
    pub fn keep_node(&mut self, node: Node, value: Metadata) {
        if let Some(since) = self.since(node) {
            self.nodes.insert(node, Kept { since, value });
        }
    }

    /// `node` is in the program's numbers.
    pub fn keep_name(&mut self, folder: Node, name: &[u8], value: Option<Node>) {
        if let Some(since) = self.since(folder) {
            self.names.insert(key(folder, name), Kept { since, value });
        }
    }

    pub fn keep_link(&mut self, link: Node, value: &[u8]) {
        if let Some(since) = self.since(link) {
            let value = value.into();
            self.links.insert(link, Kept { since, value });
        }
    }

    /// All of what `folder` contains, from the answers to all questions since the last [`Self::asks`].
    pub fn keep_list(&mut self, folder: Node, value: &[Entry]) {
        let Some(since) = self.since(folder) else {
            return;
        };
        if value.len() > MOST_LISTED {
            return;
        }
        if let Some(old) = self.lists.remove(&folder) {
            self.listed -= old.value.len();
        }
        if self.listed + value.len() > MOST_LISTED || self.lists.len() >= MOST_LISTED {
            self.lists.clear();
            self.listed = 0;
        }
        self.listed += value.len();
        let value = value.into();
        self.lists.insert(folder, Kept { since, value });
    }

    pub fn list(&mut self, folder: Node) -> Option<&[Entry]> {
        let kept = self.lists.get(&folder)?;
        Self::is_true(&self.counts, folder, kept.since).then_some(&kept.value)
    }

    pub fn node(&mut self, node: Node) -> Option<Metadata> {
        let kept = self.nodes.get(&node)?;
        Self::is_true(&self.counts, node, kept.since).then_some(kept.value)
    }

    pub fn name(&mut self, folder: Node, name: &[u8]) -> Option<Option<Node>> {
        let kept = self.names.get(key(folder, name).as_slice())?;
        Self::is_true(&self.counts, folder, kept.since).then_some(kept.value)
    }

    pub fn link(&mut self, link: Node) -> Option<&[u8]> {
        let kept = self.links.get(&link)?;
        Self::is_true(&self.counts, link, kept.since).then_some(&kept.value)
    }
}
