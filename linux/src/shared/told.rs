// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a process knows of what is ready. A wait looks up everything that it waits for, several times, and a program can
//! wait for hundreds of things, so this finds one without comparing it with many others.

use crate::Source;
use alloc::vec::Vec;

const SLOTS: usize = 256;

pub(super) struct Told {
    /// Each source is in the slot that [`slot`] says. What is alike but for its side or its lock shares one.
    slots: [Vec<(Source, bool)>; SLOTS],
    len: usize,
    /// Another number when something is there, or is not any more.
    version: u64,
}

fn slot(source: &Source) -> usize {
    let (kind, number, count): (u64, u64, u64) = match *source {
        Source::ConsoleInput => (0, 0, 0),
        Source::PipeReadable(pipe) => (1, pipe, 0),
        Source::PipeWritable(pipe) => (2, pipe, 0),
        Source::PipeChanged(pipe, _, count) => (3, pipe, count),
        Source::FlagsChanged(open, flags) => (4, open, flags.into()),
        Source::CounterChanged(counter, count) => (5, counter, count),
        Source::ListenerChanged(listener, count) => (6, listener, count),
        Source::PairReadable(pair, _) => (7, pair.into(), 0),
        Source::PairWritable(pair, _) => (9, pair.into(), 0),
        Source::PairChanged(pair, _, [read, write]) => (11, pair.into(), read.wrapping_add(write)),
        Source::WatcherChanged(watcher, count) => (13, watcher, count),
        Source::Child(_, pid) => (14, pid.into(), 0),
        Source::Unlocked(node, _) => (15, node, 0),
        Source::NetChanged(_, read, write) => (16, read.into(), write.into()),
        Source::Time(time) => (17, time, 0),
        Source::Answered(id) => (18, id, 0),
    };
    // Odd numbers with bits everywhere spread them.
    let mixed = number
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(count.rotate_left(32))
        .wrapping_add(kind);
    let mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (mixed >> 56) as usize
}

impl Told {
    pub fn new() -> Told {
        Told {
            slots: [const { Vec::new() }; SLOTS],
            len: 0,
            version: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// As long as it is the same, it knows about the same sources. What it says of them can change.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn changes(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    pub fn get(&self, source: &Source) -> Option<bool> {
        let slot = self.slots.get(slot(source))?;
        let (_, ready) = slot.iter().find(|(known, _)| known == source)?;
        Some(*ready)
    }

    pub fn insert(&mut self, source: Source, ready: bool) {
        let Some(slot) = self.slots.get_mut(slot(&source)) else {
            return;
        };
        match slot.iter_mut().find(|(known, _)| *known == source) {
            Some((_, known)) => *known = ready,
            None => {
                slot.push((source, ready));
                self.len = self.len.saturating_add(1);
                self.changes();
            }
        }
    }

    pub fn extend(&mut self, all: impl IntoIterator<Item = (Source, bool)>) {
        for (source, ready) in all {
            self.insert(source, ready);
        }
    }

    pub fn remove(&mut self, source: &Source) {
        if let Some(slot) = self.slots.get_mut(slot(source))
            && let Some(at) = slot.iter().position(|(known, _)| known == source)
        {
            slot.swap_remove(at);
            self.len = self.len.saturating_sub(1);
            self.changes();
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&Source, bool) -> bool) {
        for slot in &mut self.slots {
            slot.retain(|(source, ready)| keep(source, *ready));
        }
        self.len = self.slots.iter().map(Vec::len).sum();
        self.changes();
    }

    pub fn clear(&mut self) {
        if self.len != 0 {
            self.slots.iter_mut().for_each(Vec::clear);
            self.len = 0;
            self.changes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{End, Side};
    use alloc::collections::BTreeMap;
    use proptest::prelude::*;

    fn source() -> impl Strategy<Value = Source> {
        (0u8..9, 0u64..12, 0u64..4).prop_map(|(kind, number, count)| match kind {
            0 => Source::ConsoleInput,
            1 => Source::PipeReadable(number),
            2 => Source::PipeWritable(number),
            3 => Source::PipeChanged(number, End::Read, count),
            4 => Source::PipeChanged(number, End::Write, count),
            5 => Source::CounterChanged(number, count),
            6 => Source::PairChanged(number as u32, Side::Screen, [count, 1]),
            7 => Source::Time(number),
            _ => Source::WatcherChanged(number, count),
        })
    }

    proptest! {
        #[test]
        fn is_a_map(steps in prop::collection::vec((source(), any::<bool>(), 0u8..40), 0..300)) {
            let (mut known, mut map) = (Told::new(), BTreeMap::new());
            for (source, ready, what) in steps {
                let version = known.version();
                let sources: Vec<Source> = map.keys().copied().collect();
                match what {
                    0 => {
                        known.clear();
                        map.clear();
                    }
                    1 => {
                        known.retain(|source, ready| !ready || !source.stays_ready());
                        map.retain(|source: &Source, ready: &mut bool| !*ready || !source.stays_ready());
                    }
                    2..10 => {
                        known.remove(&source);
                        map.remove(&source);
                    }
                    _ => {
                        known.insert(source, ready);
                        map.insert(source, ready);
                    }
                }
                prop_assert_eq!(known.get(&source), map.get(&source).copied());
                prop_assert_eq!(known.len(), map.len());
                let is_same = known.version() == version;
                prop_assert!(!is_same || sources.iter().eq(map.keys()));
            }
            for (source, ready) in map {
                prop_assert_eq!(known.get(&source), Some(ready));
            }
        }
    }

    /// Changes of the same pipe, and pipes with numbers in a row.
    #[test]
    fn spreads() {
        let mut known = Told::new();
        for number in 0..256 {
            known.insert(Source::PipeChanged(7, End::Read, number), false);
            known.insert(Source::PipeReadable(number), false);
        }
        assert!(known.slots.iter().all(|slot| slot.len() < 12));
    }
}
