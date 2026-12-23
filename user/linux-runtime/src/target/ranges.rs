// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addresses in the service for the memory of windows: what programs share, and what the compositor reads.

use super::RANGES;
use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering};
use libtoren::window;

/// More than a process can have at all.
const LEN: u64 = 256 << 20;
/// A bit for each that is taken.
static TAKEN: AtomicU64 = AtomicU64::new(0);

/// Addresses for one purpose. What is mapped there goes when this is dropped.
pub struct Range {
    number: u32,
    mapped: Cell<u64>,
}

impl Range {
    /// `None` if there are no more, or none that is so long.
    pub fn new(len: u64) -> Option<Range> {
        if len == 0 || len > LEN {
            return None;
        }
        let first = |taken: u64| {
            let number = taken.trailing_ones();
            (number < u64::BITS).then(|| taken | 1 << number)
        };
        let before = TAKEN.try_update(Ordering::Relaxed, Ordering::Relaxed, first);
        Some(Range {
            number: before.ok()?.trailing_ones(),
            mapped: Cell::new(0),
        })
    }

    pub fn start(&self) -> u64 {
        window(RANGES) + u64::from(self.number) * LEN
    }

    /// So many bytes from the start are mapped.
    pub fn mapped(&self, len: u64) {
        self.mapped.set(len);
    }

    pub fn has_room(&self, len: u64) -> bool {
        len <= LEN
    }
}

impl Drop for Range {
    fn drop(&mut self) {
        let len = self.mapped.get();
        if len > 0 {
            // SAFETY: the addresses are this range's, and its owner has no references to them.
            let _ = unsafe { libtoren::mem_unmap(self.start(), len) };
        }
        TAKEN.fetch_and(!(1 << self.number), Ordering::Relaxed);
    }
}
