// SPDX-License-Identifier: MIT OR Apache-2.0

//! Positions in a fixed-size ring (key, event and output queues), so that
//! the index arithmetic is written and checked in one place.

#![deny(clippy::arithmetic_side_effects)]

/// Which of a ring's `N` slots are in use. `N` must be a power of two.
/// Holds no data: `push` and `pop` name the slot the caller writes or reads.
pub struct RingIndex<const N: usize> {
    /// Oldest used slot, always below `N`.
    head: usize,
    /// Slots in use, at most `N`.
    len: usize,
}

impl<const N: usize> RingIndex<N> {
    pub const fn new() -> RingIndex<N> {
        const { assert!(N.is_power_of_two()) };
        RingIndex { head: 0, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Free slots.
    pub fn room(&self) -> usize {
        N.saturating_sub(self.len)
    }

    /// The slot `offset` steps after the oldest one. Wraps on purpose, which
    /// is exact because `N` divides 2^64.
    #[expect(clippy::arithmetic_side_effects, reason = "N is never 0: `new` accepts only powers of two")]
    fn slot(&self, offset: usize) -> usize {
        self.head.wrapping_add(offset) % N
    }

    /// Use one more slot, after the newest: `None` when the ring is full.
    pub fn push(&mut self) -> Option<usize> {
        let len = self.len.checked_add(1).filter(|&len| len <= N)?;
        let at = self.slot(self.len);
        self.len = len;
        Some(at)
    }

    /// Give back the oldest slot: `None` when the ring is empty.
    pub fn pop(&mut self) -> Option<usize> {
        self.len = self.len.checked_sub(1)?;
        let at = self.head;
        self.head = self.slot(1);
        Some(at)
    }

    /// The used slot `offset` steps after the oldest.
    pub fn nth(&self, offset: usize) -> Option<usize> {
        (offset < self.len).then(|| self.slot(offset))
    }

    /// The used slot `offset` steps before the newest.
    pub fn nth_back(&self, offset: usize) -> Option<usize> {
        self.nth(self.len.checked_sub(1)?.checked_sub(offset)?)
    }
}
