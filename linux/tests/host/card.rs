// SPDX-License-Identifier: MIT OR Apache-2.0

//! A graphics card for the tests, instead of a renderer in a virtual machine. It has a few commands of its own that show what
//! matters here: that it reaches the program's memory, and that its work ends later than the call that asks for it.

use super::world::{MemoryFile, World};
use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use toren_linux::HostError;
use toren_linux::shared::{CardConnection, Graphics, ShownArea};

/// Write a value to an area: its number, where, and the value.
const WRITE: u32 = 1;
/// The same after some milliseconds, which come last.
const WRITE_LATER: u32 = 2;
/// The card is gone.
const BREAK: u32 = 3;
/// How often it has too much to do before it takes the next commands.
const REFUSE: u32 = 4;

/// The length of Venus's `capset`.
const CAPSET: usize = 160;

pub struct TestCard(pub Weak<World>);

struct TestConnection {
    world: Weak<World>,
    capset: [u8; CAPSET],
    /// The files behind each area, and how many bytes of each.
    areas: BTreeMap<u32, Vec<(Arc<File>, u64)>>,
    sent: [u64; 64],
    done: Arc<[AtomicU64; 64]>,
    lost: bool,
    refuses: u32,
}

impl Graphics<MemoryFile> for TestCard {
    fn open(&mut self) -> Result<Box<dyn CardConnection<MemoryFile>>, HostError> {
        let mut capset = [0; CAPSET];
        capset[0] = 1;
        Ok(Box::new(TestConnection {
            world: self.0.clone(),
            capset,
            areas: BTreeMap::new(),
            sent: [0; 64],
            done: Arc::new([const { AtomicU64::new(0) }; 64]),
            lost: false,
            refuses: 0,
        }))
    }
}

/// Write `value` at `at` of an area.
fn write(area: &[(Arc<File>, u64)], mut at: u64, value: u32) {
    for (file, len) in area {
        if at < *len {
            file.write_all_at(&value.to_le_bytes(), at).unwrap();
            return;
        }
        at -= len;
    }
    panic!("outside of the area");
}

impl CardConnection<MemoryFile> for TestConnection {
    fn capset(&self) -> &[u8] {
        &self.capset
    }

    fn show(
        &mut self,
        shown: ShownArea,
        memory: &mut MemoryFile,
        len: u64,
    ) -> Result<(), HostError> {
        let ShownArea { number, size, .. } = shown;
        let area = self.areas.entry(number).or_default();
        area.push((memory.file(), len));
        assert!(area.iter().map(|(_, len)| len).sum::<u64>() <= size);
        Ok(())
    }

    fn drop_area(&mut self, number: u32) {
        assert!(self.areas.remove(&number).is_some());
    }

    fn submit(&mut self, timeline: u32, commands: &[u8]) -> Result<u64, HostError> {
        if let Some(left) = self.refuses.checked_sub(1) {
            self.refuses = left;
            return Err(HostError::Busy);
        }
        let words: Vec<u32> = commands
            .chunks(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect();
        let timeline = timeline as usize;
        self.sent[timeline] += 1;
        let number = self.sent[timeline];
        match words[..] {
            [WRITE_LATER, area, at, value, time] => {
                let (area, done) = (self.areas[&area].clone(), self.done.clone());
                let world = self.world.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(time.into()));
                    write(&area, at.into(), value);
                    done[timeline].store(number, Ordering::Release);
                    if let Some(world) = world.upgrade() {
                        world.look_at_cards();
                    }
                });
                return Ok(number);
            }
            [WRITE, area, at, value] => write(&self.areas[&area], at.into(), value),
            [BREAK] => self.lost = true,
            [REFUSE, times] => self.refuses = times,
            [] => {}
            _ => panic!("unknown commands: {words:?}"),
        }
        self.done[timeline].store(number, Ordering::Release);
        Ok(number)
    }

    fn done(&self, timeline: u32) -> u64 {
        self.done[timeline as usize].load(Ordering::Acquire)
    }

    fn is_lost(&self) -> bool {
        self.lost
    }
}
