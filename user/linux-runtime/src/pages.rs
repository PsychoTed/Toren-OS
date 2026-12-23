// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the kernel has mapped for the program.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// The program has the addresses, and there is no memory yet (`PROT_NONE`).
    Reserved,
    /// There is memory, which keeps what it holds, but the program may not use it (`PROT_NONE`).
    Closed,
    Writable,
    ReadOnly,
    /// The kernel mapped it when it created the process, and it stays.
    Code,
    /// Code that was loaded or made later.
    NewCode,
}

/// Ranges of whole pages that do not overlap, by their start.
#[derive(Default)]
pub struct Pages(BTreeMap<u64, (u64, State)>);

impl Pages {
    pub fn insert(&mut self, range: Range<u64>, state: State) {
        self.0.insert(range.start, (range.end, state));
    }

    /// Make a range begin at `at` if one contains it.
    fn split(&mut self, at: u64) {
        if let Some((_, (end, state))) = self.0.range_mut(..at).next_back()
            && *end > at
        {
            let rest = (*end, *state);
            *end = at;
            self.0.insert(at, rest);
        }
    }

    /// The parts of `range` that belong to the program, in order.
    pub fn parts(&mut self, range: Range<u64>) -> Vec<(Range<u64>, State)> {
        self.split(range.start);
        self.split(range.end);
        self.0
            .range(range)
            .map(|(&start, &(end, state))| (start..end, state))
            .collect()
    }

    /// Everything, in order.
    pub fn all(self) -> impl Iterator<Item = (Range<u64>, State)> {
        let ranges = self.0.into_iter();
        ranges.map(|(start, (end, state))| (start..end, state))
    }

    pub fn remove(&mut self, start: u64) {
        self.0.remove(&start);
    }

    /// Bytes of memory in use.
    pub fn used(&self) -> u64 {
        self.0
            .iter()
            .filter(|(_, (_, state))| *state != State::Reserved)
            .map(|(start, (end, _))| end - start)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::State::{Reserved, Writable};
    use super::*;

    #[test]
    fn parts_are_split_at_the_edges() {
        let mut pages = Pages::default();
        pages.insert(0x1000..0x5000, Reserved);
        pages.insert(0x6000..0x8000, Writable);
        assert_eq!(pages.used(), 0x2000);
        assert_eq!(pages.parts(0x5000..0x6000), []);
        let middle = pages.parts(0x2000..0x7000);
        assert_eq!(
            middle,
            [(0x2000..0x5000, Reserved), (0x6000..0x7000, Writable)]
        );
        pages.insert(0x2000..0x5000, Writable);
        pages.remove(0x6000);
        assert_eq!(pages.used(), 0x4000);
        let all = pages.parts(0..u64::MAX);
        assert_eq!(
            all,
            [
                (0x1000..0x2000, Reserved),
                (0x2000..0x5000, Writable),
                (0x7000..0x8000, Writable)
            ]
        );
    }
}
