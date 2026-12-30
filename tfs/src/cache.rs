// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tree nodes that were read lately, checked and opened, so that the next lookup does not read them
//! again (TFS.md, "Speed").
//!
//! An entry is found by the whole pointer to the node, checksum included, and never by its address
//! alone: a block that was freed and used again has another pointer. A written block never changes, so
//! an entry cannot be out of date.
//!
//! The contents of an encrypted pool lie here in plain text. They are overwritten when an entry goes. All
//! the memory is taken at once, so that nodes that come and go do not split up a small heap.

use crate::format::{BLOCK_SIZE, BlockPtr};
use alloc::vec::Vec;
use zeroize::Zeroize;

#[derive(Clone, Copy)]
struct Entry {
    ptr: BlockPtr,
    /// When it was used last.
    used: u64,
}

/// The one that was not used for the longest time makes room.
#[derive(Default)]
pub(crate) struct NodeCache {
    clock: u64,
    entries: Vec<Entry>,
    /// What the entries have, in the same order. Its length is the most there can be.
    nodes: Vec<[u8; BLOCK_SIZE]>,
    /// The first block of each entry, and which entry it is, in the order of the blocks.
    places: Vec<(u64, usize)>,
}

impl core::fmt::Debug for NodeCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (len, limit) = (self.entries.len(), self.nodes.len());
        write!(f, "NodeCache({len} of {limit})")
    }
}

impl Drop for NodeCache {
    fn drop(&mut self) {
        self.clear();
    }
}

impl NodeCache {
    /// Room for `limit` nodes, or for none if there is no memory for that.
    pub(crate) fn new(limit: usize) -> Self {
        let mut cache = Self::default();
        if cache.entries.try_reserve_exact(limit).is_ok()
            && cache.nodes.try_reserve_exact(limit).is_ok()
            && cache.places.try_reserve_exact(limit).is_ok()
        {
            cache.nodes.resize(limit, [0; BLOCK_SIZE]);
        }
        cache
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.places.clear();
        self.nodes.iter_mut().for_each(Zeroize::zeroize);
    }

    /// Where the block is among `places`, or belongs.
    fn find(&self, ptr: &BlockPtr) -> Result<usize, usize> {
        self.places
            .binary_search_by_key(&ptr.addr0.block, |(block, _)| *block)
    }

    pub(crate) fn get(&mut self, ptr: &BlockPtr) -> Option<&[u8; BLOCK_SIZE]> {
        self.clock = self.clock.saturating_add(1);
        let (_, i) = *self.places.get(self.find(ptr).ok()?)?;
        let entry = self.entries.get_mut(i).filter(|e| e.ptr == *ptr)?;
        entry.used = self.clock;
        self.nodes.get(i)
    }

    pub(crate) fn put(&mut self, ptr: &BlockPtr, bytes: &[u8; BLOCK_SIZE]) {
        let used = self.clock;
        let entry = Entry { ptr: *ptr, used };
        let i = if let Ok(at) = self.find(ptr) {
            // The same place for a block that has been used again.
            self.places.get(at).map(|(_, i)| *i)
        } else if self.entries.len() < self.nodes.len() {
            self.entries.push(entry);
            Some(self.entries.len() - 1)
        } else {
            let entries = self.entries.iter().enumerate();
            let oldest = entries.min_by_key(|(_, e)| e.used);
            oldest.map(|(i, _)| i)
        };
        let Some(i) = i else { return };
        let (Some(old), Some(node)) = (self.entries.get_mut(i), self.nodes.get_mut(i)) else {
            return;
        };
        let old = core::mem::replace(old, entry);
        *node = *bytes;
        if let Ok(at) = self.find(&old.ptr) {
            self.places.remove(at);
        }
        if let Err(at) = self.find(ptr) {
            self.places.insert(at, (ptr.addr0.block, i));
        }
    }
}
