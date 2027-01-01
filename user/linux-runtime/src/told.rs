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
struct Since {
    all: u64,
    node: u64,
}

struct Kept<V> {
    since: Since,
    value: V,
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
        }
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

    /// Whether the list of `folder` says that nothing in it has this name.
    pub fn is_absent(&mut self, folder: Node, name: &[u8]) -> bool {
        // The service sorts them like this.
        let find = |list: &[Entry]| list.binary_search_by(|entry| entry.name[..].cmp(name));
        self.list(folder).is_some_and(|list| find(list).is_err())
    }

    pub fn link(&mut self, link: Node) -> Option<&[u8]> {
        let kept = self.links.get(&link)?;
        Self::is_true(&self.counts, link, kept.since).then_some(&kept.value)
    }
}
