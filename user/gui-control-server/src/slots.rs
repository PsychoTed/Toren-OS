// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tables with something for each window, which get longer when a window needs a place in them (ADR-0074).
//!
//! There is no most windows: the user opens as many as the computer has memory for. A table gets its room in
//! [`make_room`](Slots::make_room) only, which can say no, before the window is there. So nothing else in the
//! compositor asks for memory, and it never ends for want of it.
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};

/// There is no memory for a longer table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoRoom;

impl From<NoRoom> for libtoren::Error {
    fn from(_: NoRoom) -> Self {
        Self::NoMemory
    }
}

/// A table by window slot. It is used as the slice that it is.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Slots<T>(Vec<T>);

impl<T> Slots<T> {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Have at least `count` places, the new ones with what `empty` gives. Without memory it stays as it is.
    pub fn make_room_with(&mut self, count: usize, empty: impl FnMut() -> T) -> Result<(), NoRoom> {
        let Some(more) = count.checked_sub(self.0.len()).filter(|more| *more != 0) else {
            return Ok(());
        };
        // Twice as many, if it can be had, so that a table seldom moves.
        let twice = self.0.len().max(more);
        if self.0.try_reserve_exact(twice).is_err() && self.0.try_reserve_exact(more).is_err() {
            return Err(NoRoom);
        }
        self.0.resize_with(count, empty);
        Ok(())
    }
}

impl<T: Default> Slots<T> {
    pub fn make_room(&mut self, count: usize) -> Result<(), NoRoom> {
        self.make_room_with(count, T::default)
    }

    /// A table that has `count` places from the start.
    #[cfg(test)]
    pub fn of(count: usize) -> Self {
        let mut slots = Self::new();
        slots.make_room(count).unwrap();
        slots
    }
}

impl<T> Deref for Slots<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T> DerefMut for Slots<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

impl<T> AsMut<[T]> for Slots<T> {
    fn as_mut(&mut self) -> &mut [T] {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_grows_and_keeps_what_it_has() {
        let mut slots: Slots<u32> = Slots::new();
        assert!(slots.is_empty());
        slots.make_room(3).unwrap();
        slots[2] = 7;
        slots.make_room_with(300, || 9).unwrap();
        assert_eq!(
            (slots.len(), slots[2], slots[3], slots[299]),
            (300, 7, 9, 9)
        );
        slots.make_room(5).unwrap();
        assert_eq!(slots.len(), 300);
    }

    #[test]
    fn a_table_without_memory_stays_as_it_is() {
        let mut slots: Slots<u64> = Slots::of(4);
        slots[3] = 5;
        assert_eq!(slots.make_room(usize::MAX), Err(NoRoom));
        assert_eq!(slots.make_room(usize::MAX / 8), Err(NoRoom));
        assert_eq!(*slots, [0, 0, 0, 5]);
    }
}
