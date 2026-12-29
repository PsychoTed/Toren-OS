// SPDX-License-Identifier: MIT OR Apache-2.0
//! A set of blocks in memory whose size has a limit.
//!
//! The set is kept in pieces of [`CHUNK`] blocks (128 MiB of disk). A piece that is empty takes no
//! room and a full one a few bytes. Any other piece lists its ranges, 4 bytes each, and when they
//! are many it has one bit for each block instead, 4 KiB. So the set never needs more than about
//! 1/32,768 of the region that it is about (32 MiB for each TiB), however the blocks are spread. A list
//! of ranges alone has no such limit: a disk full of small files would need more memory than the
//! computer has.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::iter;

/// Blocks in one piece.
const CHUNK: u64 = 32 * 1024;
const WORDS: usize = (CHUNK / 64) as usize;
/// With more ranges than this a piece has bits. The list is then as large as the bits.
const MAX_RUNS: usize = 1024;
/// With no more ranges than this, bits become a list again. Well below [`MAX_RUNS`], so that a
/// piece near the limit does not go back and forth.
const FEW_RUNS: usize = MAX_RUNS / 2;
/// The most that one piece takes, with its place in the map.
#[cfg(test)]
const CHUNK_BYTES: usize = WORDS * 8 + 64;

/// Never empty: an empty piece is not in the map.
#[derive(Debug, Clone)]
enum Chunk {
    Full,
    /// `[start, end)` in order. They never touch.
    Runs(Vec<(u16, u16)>),
    Bits {
        words: Box<[u64; WORDS]>,
        /// How many ranges the bits make.
        runs: usize,
    },
}

/// The bits `from..to` of a word.
fn mask(from: u64, to: u64) -> u64 {
    debug_assert!(from < to && to <= 64);
    (u64::MAX >> (64 - (to - from))) << from
}

/// Runs `f` on each word that has blocks of `[from, to)`, with their bits.
fn words_of(from: u64, to: u64, mut f: impl FnMut(usize, u64)) {
    let mut at = from;
    while at < to {
        let end = (at / 64 * 64 + 64).min(to);
        f((at / 64) as usize, mask(at % 64, end - at / 64 * 64));
        at = end;
    }
}

impl Chunk {
    /// The first block from `at` on that is in the set.
    fn next_set(&self, at: u64) -> Option<u64> {
        match self {
            Self::Full => (at < CHUNK).then_some(at),
            Self::Runs(runs) => {
                let i = runs.partition_point(|r| u64::from(r.1) <= at);
                runs.get(i).map(|r| u64::from(r.0).max(at))
            }
            Self::Bits { words, .. } => find(words, at, false),
        }
    }

    /// The first block from `at` on that is not in the set.
    fn next_clear(&self, at: u64) -> Option<u64> {
        match self {
            Self::Full => None,
            Self::Runs(runs) => {
                let i = runs.partition_point(|r| u64::from(r.1) <= at);
                let end = match runs.get(i) {
                    Some(r) if u64::from(r.0) <= at => u64::from(r.1),
                    _ => at,
                };
                (end < CHUNK).then_some(end)
            }
            Self::Bits { words, .. } => find(words, at, true),
        }
    }

    fn has(&self, at: u64) -> bool {
        self.next_set(at) == Some(at)
    }

    /// Puts in `[from, to)`, of which nothing is there.
    fn insert(&mut self, from: u64, to: u64) {
        match self {
            Self::Full => debug_assert!(false, "a block twice in a set"),
            Self::Runs(runs) => {
                let i = runs.partition_point(|r| u64::from(r.1) < from);
                let before = runs.get(i).is_some_and(|r| u64::from(r.1) == from);
                let next = i + usize::from(before);
                let after = runs.get(next).copied().filter(|r| u64::from(r.0) == to);
                match (before, after) {
                    (true, Some((_, end))) => {
                        runs[i].1 = end;
                        runs.remove(next);
                    }
                    (true, None) => runs[i].1 = to as u16,
                    (false, Some(_)) => runs[i].0 = from as u16,
                    (false, None) => runs.insert(i, (from as u16, to as u16)),
                }
            }
            Self::Bits { .. } => {
                let joins = self.neighbours(from, to);
                if let Self::Bits { words, runs } = self {
                    words_of(from, to, |i, m| words[i] |= m);
                    *runs = *runs + 1 - joins;
                }
            }
        }
        self.settle();
    }

    /// Takes out `[from, to)`, all of which is there. Returns whether anything is left.
    fn remove(&mut self, from: u64, to: u64) -> bool {
        if matches!(self, Self::Full) {
            *self = Self::Runs(alloc::vec![(0, CHUNK as u16)]);
        }
        match self {
            Self::Full => {}
            Self::Runs(runs) => {
                let i = runs.partition_point(|r| u64::from(r.1) <= from);
                let (start, end) = runs[i];
                match (u64::from(start) < from, to < u64::from(end)) {
                    (true, true) => {
                        runs[i].1 = from as u16;
                        runs.insert(i + 1, (to as u16, end));
                    }
                    (true, false) => runs[i].1 = from as u16,
                    (false, true) => runs[i].0 = to as u16,
                    (false, false) => {
                        runs.remove(i);
                    }
                }
            }
            Self::Bits { .. } => {
                let joins = self.neighbours(from, to);
                if let Self::Bits { words, runs } = self {
                    words_of(from, to, |i, m| words[i] &= !m);
                    *runs = *runs + joins - 1;
                }
            }
        }
        self.settle();
        !matches!(self, Self::Runs(runs) if runs.is_empty())
    }

    /// How many of the two blocks beside `[from, to)` are in the set.
    fn neighbours(&self, from: u64, to: u64) -> usize {
        usize::from(from > 0 && self.has(from - 1)) + usize::from(to < CHUNK && self.has(to))
    }

    /// Takes the form that suits how many ranges there are.
    fn settle(&mut self) {
        match self {
            Self::Runs(runs) if runs.as_slice() == [(0, CHUNK as u16)] => *self = Self::Full,
            Self::Runs(runs) if runs.len() > MAX_RUNS => {
                let mut words = Box::new([0; WORDS]);
                for &(from, to) in runs.iter() {
                    words_of(from.into(), to.into(), |i, m| words[i] |= m);
                }
                let runs = runs.len();
                *self = Self::Bits { words, runs };
            }
            Self::Bits { runs, .. } if *runs <= FEW_RUNS => {
                let mut list = Vec::with_capacity(*runs);
                let mut at = 0;
                while let Some(from) = self.next_set(at) {
                    let to = self.next_clear(from).unwrap_or(CHUNK);
                    list.push((from as u16, to as u16));
                    at = to;
                }
                *self = Self::Runs(list);
                self.settle_full();
            }
            _ => {}
        }
    }

    fn settle_full(&mut self) {
        if matches!(self, Self::Runs(runs) if runs.as_slice() == [(0, CHUNK as u16)]) {
            *self = Self::Full;
        }
    }

    /// The memory for what does not fit in the map itself.
    fn bytes(&self) -> usize {
        match self {
            Self::Full => 0,
            Self::Runs(runs) => runs.capacity() * 4,
            Self::Bits { .. } => WORDS * 8,
        }
    }
}

/// The first bit from `at` on that is 1, or 0 with `clear`.
fn find(words: &[u64; WORDS], at: u64, clear: bool) -> Option<u64> {
    if at >= CHUNK {
        return None;
    }
    let first = (at / 64) as usize;
    words[first..].iter().enumerate().find_map(|(i, &word)| {
        let word = if clear { !word } else { word };
        let word = if i == 0 {
            word & (u64::MAX << (at % 64))
        } else {
            word
        };
        (word != 0).then(|| (first + i) as u64 * 64 + u64::from(word.trailing_zeros()))
    })
}

/// A set of blocks (see the module).
#[derive(Debug, Clone, Default)]
pub struct BlockSet {
    chunks: BTreeMap<u64, Chunk>,
    blocks: u64,
}

impl BlockSet {
    /// How many blocks there are.
    pub fn blocks(&self) -> u64 {
        self.blocks
    }

    /// Whether `block` is there.
    pub fn has(&self, block: u64) -> bool {
        self.overlaps(block, 1)
    }

    /// Whether any of the `len` blocks from `start` on is there.
    pub fn overlaps(&self, start: u64, len: u64) -> bool {
        self.next_set(start).is_some_and(|at| at - start < len)
    }

    /// Whether all the `len` blocks from `start` on are there.
    pub fn contains(&self, start: u64, len: u64) -> bool {
        self.clear_before(start, start + len).is_none()
    }

    /// The first block from `at` on that is there.
    pub fn next_set(&self, at: u64) -> Option<u64> {
        self.chunks.range(at / CHUNK..).find_map(|(&i, chunk)| {
            let base = i * CHUNK;
            chunk.next_set(at.saturating_sub(base)).map(|b| base + b)
        })
    }

    /// The first block of `[at, end)` that is not there. Looks at no piece after `end`.
    fn clear_before(&self, at: u64, end: u64) -> Option<u64> {
        let mut at = at;
        while at < end {
            let base = at / CHUNK * CHUNK;
            let next = match self.chunks.get(&(at / CHUNK)) {
                Some(chunk) => chunk.next_clear(at - base).map(|b| base + b),
                None => Some(at),
            };
            match next {
                Some(b) => return (b < end).then_some(b),
                None => at = base + CHUNK,
            }
        }
        None
    }

    /// Puts in the `len` blocks from `start` on. None of them may be there already.
    pub fn insert(&mut self, start: u64, len: u64) {
        debug_assert!(!self.overlaps(start, len), "a block twice in a set");
        pieces(start, len, |i, from, to| {
            if let Some(chunk) = self.chunks.get_mut(&i) {
                chunk.insert(from, to);
            } else {
                let mut chunk = Chunk::Runs(alloc::vec![(from as u16, to as u16)]);
                chunk.settle_full();
                self.chunks.insert(i, chunk);
            }
        });
        self.blocks += len;
    }

    /// Takes out the `len` blocks from `start` on. All of them must be there.
    pub fn remove(&mut self, start: u64, len: u64) {
        assert!(self.contains(start, len), "a block that is not in the set");
        pieces(start, len, |i, from, to| {
            if self.chunks.get_mut(&i).is_some_and(|c| !c.remove(from, to)) {
                self.chunks.remove(&i);
            }
        });
        self.blocks -= len;
    }

    /// The ranges in order, as `(start, length)`. They never touch.
    pub fn runs(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.runs_from(0)
    }

    /// The ranges that begin at `at` or later.
    pub fn runs_from(&self, at: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.runs_until(at, u64::MAX)
    }

    /// The ranges that begin at `at` or later, up to the first that has `enough` blocks. That one
    /// ends after so many, so that nobody goes through a whole empty disk to find room for a file.
    pub fn runs_until(&self, at: u64, enough: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        // A range that began before `at` is not one of them.
        let mut at = match at.checked_sub(1) {
            Some(before) => self.clear_before(before, u64::MAX).map(|b| b.max(at)),
            None => Some(at),
        };
        iter::from_fn(move || {
            let start = self.next_set(at?)?;
            let limit = start.saturating_add(enough);
            let end = self.clear_before(start, limit);
            at = end;
            Some((start, end.unwrap_or(limit) - start))
        })
    }

    /// Puts in all of `other`, of which nothing may be here.
    pub fn absorb(&mut self, other: &Self) {
        for (start, len) in other.runs() {
            self.insert(start, len);
        }
    }

    /// About how much memory the set takes.
    pub fn bytes(&self) -> usize {
        self.chunks.values().map(|c| c.bytes() + 48).sum()
    }
}

/// Runs `f` with each piece's number and which of its blocks are among the `len` from `start` on.
fn pieces(start: u64, len: u64, mut f: impl FnMut(u64, u64, u64)) {
    let end = start + len;
    let mut at = start;
    while at < end {
        let base = at / CHUNK * CHUNK;
        let to = end.min(base + CHUNK);
        f(at / CHUNK, at - base, to - base);
        at = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeSet;
    use proptest::prelude::*;

    /// Around two borders between pieces.
    const FROM: u64 = CHUNK - 40;
    const SPAN: u64 = CHUNK + 80;

    fn check(set: &BlockSet, model: &BTreeSet<u64>) {
        assert_eq!(set.blocks(), model.len() as u64);
        let mut runs: Vec<(u64, u64)> = Vec::new();
        for &b in model {
            match runs.last_mut() {
                Some((s, l)) if *s + *l == b => *l += 1,
                _ => runs.push((b, 1)),
            }
        }
        assert_eq!(set.runs().collect::<Vec<_>>(), runs);
        for at in [FROM, FROM + 39, FROM + 40, FROM + 41, FROM + SPAN / 2] {
            assert_eq!(
                set.runs_from(at).collect::<Vec<_>>(),
                runs.iter()
                    .copied()
                    .filter(|r| r.0 >= at)
                    .collect::<Vec<_>>()
            );
            let mut until = Vec::new();
            for &(start, len) in runs.iter().filter(|r| r.0 >= at) {
                until.push((start, len.min(7)));
                if len >= 7 {
                    break;
                }
            }
            assert_eq!(set.runs_until(at, 7).collect::<Vec<_>>(), until);
            assert_eq!(set.has(at), model.contains(&at));
        }
        for chunk in set.chunks.values() {
            let mut n = 0;
            let mut at = 0;
            while let Some(from) = chunk.next_set(at) {
                at = chunk.next_clear(from).unwrap_or(CHUNK);
                n += 1;
            }
            match chunk {
                Chunk::Full => assert_eq!(n, 1),
                Chunk::Runs(list) => assert!(n == list.len() && (1..=MAX_RUNS).contains(&n)),
                Chunk::Bits { runs, .. } => assert!(n == *runs && n > FEW_RUNS),
            }
        }
    }

    proptest! {
        #[test]
        fn is_a_set(ops in proptest::collection::vec((any::<bool>(), 0..SPAN, 1u64..200, 1u64..4), 1..60)) {
            let mut set = BlockSet::default();
            let mut model = BTreeSet::new();
            for (put, at, len, step) in ops {
                // Every `step`th block of a stretch that is long enough for more ranges than a list has.
                for i in 0..if step > 1 { len * 12 } else { 1 } {
                    let (start, len) = if step > 1 { (FROM + at + i * step, 1) } else { (FROM + at, len) };
                    let blocks = start..start + len;
                    let there = blocks.clone().filter(|b| model.contains(b)).count() as u64;
                    assert_eq!(set.overlaps(start, len), there > 0);
                    assert_eq!(set.contains(start, len), there == len);
                    if put && there == 0 {
                        set.insert(start, len);
                        model.extend(blocks);
                    } else if !put && there == len {
                        set.remove(start, len);
                        blocks.for_each(|b| { model.remove(&b); });
                    }
                }
            }
            check(&set, &model);
        }
    }

    #[test]
    fn becomes_bits_and_back() {
        let mut set = BlockSet::default();
        let mut model = BTreeSet::new();
        for b in (0..CHUNK).step_by(2) {
            set.insert(b, 1);
            model.insert(b);
        }
        assert!(matches!(set.chunks[&0], Chunk::Bits { .. }));
        check(&set, &model);
        for b in (1..CHUNK).step_by(2) {
            set.insert(b, 1);
        }
        assert!(matches!(set.chunks[&0], Chunk::Full));
        assert_eq!(set.runs().collect::<Vec<_>>(), [(0, CHUNK)]);
        set.remove(5, 1);
        assert_eq!(set.runs().collect::<Vec<_>>(), [(0, 5), (6, CHUNK - 6)]);
        set.remove(0, 5);
        set.remove(6, CHUNK - 6);
        assert!(set.blocks() == 0 && set.chunks.is_empty());
    }

    /// The worst that there is: every other block of 4 GiB.
    #[test]
    fn has_a_limit() {
        let mut set = BlockSet::default();
        let chunks = 32;
        for b in (0..chunks * CHUNK).step_by(2) {
            set.insert(b, 1);
        }
        assert!(
            set.bytes() <= chunks as usize * CHUNK_BYTES,
            "{}",
            set.bytes()
        );
    }
}
