// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the kernel has mapped for the program.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Range;
use toren_linux::{Node, Protection};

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
    File(FilePages),
}

/// Pages of a file that programs share.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilePages {
    pub node: Node,
    /// What to add to an address for the place in the file, so that it is the same for every part.
    base: u64,
    /// With `None` nothing is mapped.
    pub access: Protection,
}

impl FilePages {
    /// The pages of `node` from `offset` on are at `address`.
    pub fn new(node: Node, offset: u64, address: u64, access: Protection) -> FilePages {
        FilePages {
            node,
            base: offset.wrapping_sub(address),
            access,
        }
    }

    pub fn offset(&self, address: u64) -> u64 {
        address.wrapping_add(self.base)
    }
}

/// Ranges of whole pages that do not overlap, by their start.
#[derive(Default)]
pub struct Pages(BTreeMap<u64, (u64, State)>);

impl Pages {
    /// Joined with its neighbours if they are the same. What is loaded part by part changes its access in one call then.
    pub fn insert(&mut self, range: Range<u64>, state: State) {
        self.split(range.start);
        self.split(range.end);
        while let Some((&inside, _)) = self.0.range(range.clone()).next() {
            self.0.remove(&inside);
        }
        let Range { mut start, mut end } = range;
        if let Some((&before, &(until, other))) = self.0.range(..start).next_back()
            && until == start
            && other == state
        {
            start = before;
        }
        if let Some(&(until, other)) = self.0.get(&end)
            && other == state
        {
            self.0.remove(&end);
            end = until;
        }
        self.0.insert(start, (end, state));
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

    /// Pages of files, in order.
    pub fn files(&self) -> Vec<(Range<u64>, FilePages)> {
        let ranges = self.0.iter();
        ranges
            .filter_map(|(&start, &(end, state))| match state {
                State::File(file) => Some((start..end, file)),
                _ => None,
            })
            .collect()
    }

    /// The file whose page is at `address`.
    pub fn file_at(&self, address: u64) -> Option<FilePages> {
        match self.0.range(..=address).next_back()? {
            (_, &(end, State::File(file))) if address < end => Some(file),
            _ => None,
        }
    }

    pub fn remove(&mut self, start: u64) {
        self.0.remove(&start);
    }

    /// Bytes of memory in use. What is in files is not this process's.
    pub fn used(&self) -> u64 {
        self.0
            .iter()
            .filter(|(_, (_, state))| !matches!(state, State::Reserved | State::File(_)))
            .map(|(start, (end, _))| end - start)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::State::{Reserved, Writable};
    use super::*;

    #[test]
    fn parts_of_a_file_know_their_place_in_it() {
        let mut pages = Pages::default();
        let file = FilePages::new(7, 0x3000, 0x10_0000, Protection::Read);
        pages.insert(0x10_0000..0x10_4000, State::File(file));
        assert_eq!(pages.used(), 0);
        assert_eq!(pages.file_at(0x10_4000), None);
        assert_eq!(pages.file_at(0xf_ffff), None);
        let parts = pages.parts(0x10_1000..0x10_2000);
        assert_eq!(parts, [(0x10_1000..0x10_2000, State::File(file))]);
        let part = pages.file_at(0x10_1fff).unwrap();
        assert_eq!(part.offset(0x10_1000), 0x4000);
        assert_eq!(pages.files().len(), 3);
    }

    #[test]
    fn the_same_parts_are_joined() {
        let mut pages = Pages::default();
        for (start, state) in [(0x1000, Writable), (0x3000, Writable), (0x4000, Reserved)] {
            pages.insert(start..start + 0x1000, state);
        }
        pages.insert(0x2000..0x3000, Writable);
        // In the middle of what is one range now.
        pages.insert(0x2000..0x3000, Writable);
        let all: Vec<_> = pages.all().collect();
        assert_eq!(
            all,
            [(0x1000..0x4000, Writable), (0x4000..0x5000, Reserved)]
        );
    }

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
