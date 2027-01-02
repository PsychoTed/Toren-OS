// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tree nodes that were read or written lately, checked and opened, so that the next lookup does not read them
//! again (TFS.md, "Speed").
//!
//! An entry is found by the whole pointer to the node, checksum included, and never by its address
//! alone: a block that was freed and used again has another pointer. A written block never changes, so
//! an entry cannot be out of date.
//!
//! The contents of an encrypted pool lie here in plain text. They are overwritten when an entry goes. The
//! memory is taken for many nodes at a time, when they are there, so that nodes that come and go do not split up a small heap.

use crate::format::{BLOCK_SIZE, BlockPtr};
use alloc::vec::Vec;
use zeroize::Zeroize;

/// So many nodes get their memory together: 512 KiB.
const PIECE: usize = 128;
/// No entry.
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Entry {
    ptr: BlockPtr,
    /// The next one in the same bucket.
    next: u32,
    /// The ones that were used just after and just before it.
    newer: u32,
    older: u32,
}

/// The one that was not used for the longest time makes room.
pub(crate) struct NodeCache {
    limit: usize,
    entries: Vec<Entry>,
    /// What the entries have, in the same order, [`PIECE`] in each but the last.
    nodes: Vec<Vec<[u8; BLOCK_SIZE]>>,
    /// The first entry for each hash of a block. Their number is a power of two, or 0.
    buckets: Vec<u32>,
    newest: u32,
    oldest: u32,
}

impl Default for NodeCache {
    fn default() -> Self {
        NodeCache {
            limit: 0,
            entries: Vec::new(),
            nodes: Vec::new(),
            buckets: Vec::new(),
            newest: NONE,
            oldest: NONE,
        }
    }
}

impl core::fmt::Debug for NodeCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "NodeCache({} of {})", self.entries.len(), self.limit)
    }
}

impl Drop for NodeCache {
    fn drop(&mut self) {
        self.clear();
    }
}

impl NodeCache {
    /// Room for up to `limit` nodes, or for as many as there is memory for.
    pub(crate) fn new(limit: usize) -> Self {
        let mut cache = Self::default();
        let limit = limit.min(NONE as usize);
        let buckets = limit.checked_next_power_of_two().unwrap_or(0);
        if limit > 0
            && cache.entries.try_reserve_exact(limit).is_ok()
            && cache.nodes.try_reserve_exact(limit.div_ceil(PIECE)).is_ok()
            && cache.buckets.try_reserve_exact(buckets).is_ok()
        {
            cache.buckets.resize(buckets, NONE);
            cache.limit = limit;
        }
        cache
    }

    /// The memory stays.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.buckets.fill(NONE);
        (self.newest, self.oldest) = (NONE, NONE);
        for piece in &mut self.nodes {
            piece.iter_mut().for_each(Zeroize::zeroize);
            piece.clear();
        }
    }

    fn bucket(&self, ptr: &BlockPtr) -> usize {
        // Blocks beside each other are common, and multiples of a power of two too.
        let mixed = ptr.addr0.block.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
        mixed as usize & self.buckets.len().wrapping_sub(1)
    }

    fn entry(&mut self, i: u32) -> Option<&mut Entry> {
        self.entries.get_mut(i as usize)
    }

    /// The entry for the same block, which can have had other contents then.
    fn find(&self, ptr: &BlockPtr) -> Option<u32> {
        let mut at = *self.buckets.get(self.bucket(ptr))?;
        while let Some(entry) = self.entries.get(at as usize) {
            if entry.ptr.addr0.block == ptr.addr0.block {
                return Some(at);
            }
            at = entry.next;
        }
        None
    }

    /// Take the entry out of the order of use.
    fn take_out(&mut self, i: u32) {
        let Some(&mut Entry { newer, older, .. }) = self.entry(i) else {
            return;
        };
        match self.entry(newer) {
            Some(entry) => entry.older = older,
            None => self.newest = older,
        }
        match self.entry(older) {
            Some(entry) => entry.newer = newer,
            None => self.oldest = newer,
        }
    }

    /// It was used now. It is not in the order.
    fn put_first(&mut self, i: u32) {
        let older = core::mem::replace(&mut self.newest, i);
        match self.entry(older) {
            Some(entry) => entry.newer = i,
            None => self.oldest = i,
        }
        if let Some(entry) = self.entry(i) {
            (entry.newer, entry.older) = (NONE, older);
        }
    }

    /// Take the entry out of its bucket.
    fn forget(&mut self, i: u32) {
        let Some(&mut Entry { ptr, next, .. }) = self.entry(i) else {
            return;
        };
        let bucket = self.bucket(&ptr);
        let Some(first) = self.buckets.get_mut(bucket) else {
            return;
        };
        if *first == i {
            *first = next;
            return;
        }
        let mut at = *first;
        while let Some(entry) = self.entry(at) {
            if entry.next == i {
                entry.next = next;
                return;
            }
            at = entry.next;
        }
    }

    fn node(&mut self, i: u32) -> Option<&mut [u8; BLOCK_SIZE]> {
        let i = i as usize;
        self.nodes.get_mut(i / PIECE)?.get_mut(i % PIECE)
    }

    /// Room for one more node than there are entries. `false`: there is none.
    fn grow(&mut self) -> bool {
        let len = self.entries.len();
        if len >= self.limit {
            return false;
        }
        if len / PIECE == self.nodes.len() {
            let mut piece = Vec::new();
            if piece
                .try_reserve_exact(PIECE.min(self.limit - len))
                .is_err()
            {
                // What there is has to do from now on.
                self.limit = len;
                return false;
            }
            self.nodes.push(piece);
        }
        let Some(piece) = self.nodes.get_mut(len / PIECE) else {
            return false;
        };
        piece.push([0; BLOCK_SIZE]);
        true
    }

    pub(crate) fn get(&mut self, ptr: &BlockPtr) -> Option<&[u8; BLOCK_SIZE]> {
        let i = self.find(ptr)?;
        if self.entry(i)?.ptr != *ptr {
            return None;
        }
        if self.newest != i {
            self.take_out(i);
            self.put_first(i);
        }
        self.node(i).map(|node| &*node)
    }

    pub(crate) fn put(&mut self, ptr: &BlockPtr, bytes: &[u8; BLOCK_SIZE]) {
        // The same place for a block that has been used again.
        let old = self.find(ptr);
        let i = if old.is_none() && self.grow() {
            self.entries.push(Entry {
                ptr: *ptr,
                next: NONE,
                newer: NONE,
                older: NONE,
            });
            // At most `limit`, which fits.
            (self.entries.len() - 1) as u32
        } else {
            let i = old.unwrap_or(self.oldest);
            if i == NONE {
                return;
            }
            self.forget(i);
            self.take_out(i);
            i
        };
        let bucket = self.bucket(ptr);
        if let Some(first) = self.buckets.get_mut(bucket) {
            let next = core::mem::replace(first, i);
            if let Some(entry) = self.entry(i) {
                (entry.ptr, entry.next) = (*ptr, next);
            }
        }
        self.put_first(i);
        if let Some(node) = self.node(i) {
            *node = *bytes;
        }
    }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
