// SPDX-License-Identifier: MIT OR Apache-2.0
//! The graphics guest's own memory, which comes and goes while it runs: what its drivers and render processes need besides the programs'
//! memory. It is `virtio-mem` (Virtual I/O Device 1.3, section 5.15): Toren says how much the guest should have, and Linux asks for blocks
//! or gives them back. [`Need`] decides how much that is.

use super::memory::Memory;
use super::virtio::Transport;

/// The guest's addresses for it. Programs' memory is below (`graphics.rs`).
pub const START: u64 = 192 << 30;
/// Large enough for Linux to have pages of 2 MiB in it, and small enough to be free as a whole again.
pub const BLOCK: u64 = 8 << 20;
/// Toren's program can have 1024 objects mapped, and has some others.
pub const BLOCKS: usize = 896;

const FEATURE_UNPLUGGED_INACCESSIBLE: u64 = 1 << 1;
const REQUEST: usize = 24;
const PLUG: u16 = 0;
const UNPLUG: u16 = 1;
const UNPLUG_ALL: u16 = 2;
const STATE: u16 = 3;
const ACK: u16 = 0;
const NACK: u16 = 1;
const BUSY: u16 = 2;
const ERROR: u16 = 3;

/// The guest's memory with its blocks, by their number.
pub trait Blocks: Memory {
    fn has(&self, block: usize) -> bool;
    /// New memory, all zeros. `false`: there is none now.
    fn give(&mut self, block: usize) -> bool;
    fn take(&mut self, block: usize);
}

pub struct Growth {
    transport: Transport<1>,
    /// Blocks that the guest has, and should have.
    plugged: usize,
    wanted: usize,
}

impl Growth {
    pub fn new() -> Self {
        Self {
            transport: Transport::new(24, FEATURE_UNPLUGGED_INACCESSIBLE),
            plugged: 0,
            wanted: 0,
        }
    }

    fn config(&self) -> [u8; 56] {
        let mut config = [0; 56];
        let size = BLOCKS as u64 * BLOCK;
        let (plugged, wanted) = (self.plugged as u64 * BLOCK, self.wanted as u64 * BLOCK);
        let words = [BLOCK, 0, START, size, size, plugged, wanted];
        for (at, word) in config.as_chunks_mut::<8>().0.iter_mut().zip(words) {
            *at = word.to_le_bytes();
        }
        config
    }

    pub fn read(&self, offset: u64, width: usize) -> u32 {
        self.transport.read(offset, width, &self.config())
    }

    /// Answers `true` if the guest asks for something: call [`Growth::answer`].
    pub fn write(&mut self, offset: u64, width: usize, value: u32) -> bool {
        self.transport.write(offset, width, value).is_some()
    }

    /// See [`Transport::interrupt`].
    pub fn interrupt(&self) -> bool {
        self.transport.interrupt()
    }

    /// The guest has had [`GRACE_NS`] to give memory back and has not. `asked` is since when, and the caller keeps it.
    pub fn overdue(&self, asked: &mut Option<u64>, now: u64) -> bool {
        if self.plugged < self.wanted + STEP {
            *asked = None;
        }
        self.plugged >= self.wanted + STEP
            && now.saturating_sub(*asked.get_or_insert(now)) >= GRACE_NS
    }

    /// Tells the guest how many blocks it should have. It gets there by itself, or not.
    pub fn want(&mut self, blocks: usize) {
        let blocks = blocks.min(BLOCKS);
        if core::mem::replace(&mut self.wanted, blocks) != blocks {
            self.transport.changed();
        }
    }

    pub fn answer(&mut self, memory: &mut impl Blocks) {
        while let Some(chain) = self.transport.take(memory, 0) {
            let mut request = [0; REQUEST];
            let length = self.transport.copy_from(memory, 0, &chain, &mut request);
            let (answer, state) = match length {
                Some(REQUEST) => self.obey(&request, memory),
                _ => (ERROR, 0),
            };
            let mut reply = [0; 10];
            reply[..2].copy_from_slice(&answer.to_le_bytes());
            reply[8..].copy_from_slice(&state.to_le_bytes());
            let fits = self.transport.copy_to(memory, 0, &chain, &reply).is_some();
            let written = if fits { reply.len() as u32 } else { 0 };
            self.transport.give_back(memory, 0, chain, written);
        }
    }

    fn obey(&mut self, request: &[u8; REQUEST], memory: &mut impl Blocks) -> (u16, u16) {
        let [
            t0,
            t1,
            _,
            _,
            _,
            _,
            _,
            _,
            address @ ..,
            n0,
            n1,
            _,
            _,
            _,
            _,
            _,
            _,
        ] = *request;
        let kind = u16::from_le_bytes([t0, t1]);
        if kind == UNPLUG_ALL {
            (0..BLOCKS).for_each(|block| self.take(block, memory));
            return (ACK, 0);
        }
        let count = usize::from(u16::from_le_bytes([n0, n1]));
        let first = u64::from_le_bytes(address)
            .checked_sub(START)
            .filter(|offset| offset.is_multiple_of(BLOCK))
            .and_then(|offset| usize::try_from(offset / BLOCK).ok());
        let Some(blocks) = first
            .and_then(|first| Some(first..first.checked_add(count)?))
            .filter(|blocks| count > 0 && blocks.end <= BLOCKS)
        else {
            return (ERROR, 0);
        };
        let there = blocks.clone().filter(|&block| memory.has(block)).count();
        match kind {
            PLUG if there > 0 => (ERROR, 0),
            PLUG if self.plugged + count > self.wanted => (NACK, 0),
            PLUG => {
                for block in blocks.clone() {
                    if !memory.give(block) {
                        // Linux tries again later.
                        (blocks.start..block).for_each(|block| self.take(block, memory));
                        return (BUSY, 0);
                    }
                    self.plugged += 1;
                }
                (ACK, 0)
            }
            UNPLUG if there < count => (ERROR, 0),
            UNPLUG => {
                blocks.for_each(|block| self.take(block, memory));
                (ACK, 0)
            }
            STATE if there == count => (ACK, 0),
            STATE if there == 0 => (ACK, 1),
            STATE => (ACK, 2),
            _ => (ERROR, 0),
        }
    }

    fn take(&mut self, block: usize, memory: &mut impl Blocks) {
        if memory.has(block) {
            memory.take(block);
            self.plugged -= 1;
        }
    }
}

/// How much the guest should have, from what it says that it uses. It can only get what is allowed here, whatever it says.
pub struct Need {
    /// The most blocks.
    most: usize,
    /// All its memory when it had no block yet.
    base: Option<u64>,
    wanted: usize,
    /// Less has been enough since then.
    less: Option<u64>,
}

/// Kept free: enough for what a driver takes at once before the guest has said so and Toren has given more.
const SPARE: u64 = 256 << 20;
/// While no program draws.
const SPARE_IDLE: u64 = 64 << 20;
/// So long less has to be enough before it is taken back. A game that loads the next level wants it again.
const PATIENCE_NS: u64 = 10_000_000_000;
/// Smaller differences are not worth it.
const STEP: usize = 8;
/// So long a guest may take to give memory back. Linux tries again by itself, less and less often.
const GRACE_NS: u64 = 60_000_000_000;

impl Need {
    /// `most`: bytes that the guest may get, at any time.
    pub fn new(most: u64) -> Self {
        Self {
            most: usize::try_from(most / BLOCK).map_or(BLOCKS, |most| most.min(BLOCKS)),
            base: None,
            wanted: 0,
            less: None,
        }
    }

    /// `total` and `available` are what the guest says of all its memory. Blocks that it has got come into both a little later.
    pub fn blocks(&mut self, total: u64, available: u64, busy: bool, now: u64) -> usize {
        let used = total.saturating_sub(available);
        let spare = if busy {
            SPARE.max(used / 4)
        } else {
            SPARE_IDLE
        };
        let base = *self.base.get_or_insert(total);
        let need = used.saturating_add(spare).saturating_sub(base);
        let need =
            usize::try_from(need.div_ceil(BLOCK)).map_or(self.most, |need| need.min(self.most));
        if need >= self.wanted {
            self.less = None;
            if need >= self.wanted + STEP || need == self.most {
                self.wanted = need;
            }
        } else if self.wanted - need >= STEP || need == 0 {
            let since = *self.less.get_or_insert(now);
            if now.saturating_sub(since) >= PATIENCE_NS {
                (self.wanted, self.less) = (need, None);
            }
        }
        self.wanted
    }
}

/// A guest without room for more.
#[cfg(test)]
impl Blocks for crate::memory::tests::Ram {
    fn has(&self, _: usize) -> bool {
        false
    }

    fn give(&mut self, _: usize) -> bool {
        false
    }

    fn take(&mut self, _: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::tests::Ram;
    use crate::virtio::tests::{describe, offer, start};

    struct Guest {
        ram: Ram,
        blocks: Vec<bool>,
        /// How many more Toren has.
        left: usize,
    }

    impl Memory for Guest {
        fn read(&self, address: u64, data: &mut [u8]) -> bool {
            self.ram.read(address, data)
        }
        fn write(&mut self, address: u64, data: &[u8]) -> bool {
            self.ram.write(address, data)
        }
    }

    impl Blocks for Guest {
        fn has(&self, block: usize) -> bool {
            self.blocks[block]
        }
        fn give(&mut self, block: usize) -> bool {
            assert!(!self.blocks[block]);
            if self.left == 0 {
                return false;
            }
            self.left -= 1;
            self.blocks[block] = true;
            true
        }
        fn take(&mut self, block: usize) {
            assert!(self.blocks[block]);
            self.left += 1;
            self.blocks[block] = false;
        }
    }

    fn guest() -> (Growth, Guest) {
        let mut device = Growth::new();
        start::<1>(
            |offset, value| {
                device.write(offset, 4, value);
            },
            FEATURE_UNPLUGGED_INACCESSIBLE as u32,
        );
        let guest = Guest {
            ram: Ram(vec![0; 0x8000]),
            blocks: vec![false; BLOCKS],
            left: 20,
        };
        (device, guest)
    }

    fn request(kind: u16, address: u64, count: u16) -> [u8; REQUEST] {
        let mut request = [0; REQUEST];
        request[..2].copy_from_slice(&kind.to_le_bytes());
        request[8..16].copy_from_slice(&address.to_le_bytes());
        request[16..18].copy_from_slice(&count.to_le_bytes());
        request
    }

    fn word(device: &Growth, at: u64) -> u64 {
        let half = |at| u64::from(device.read(0x100 + at, 4));
        half(at) | half(at + 4) << 32
    }

    #[test]
    fn the_guest_gets_what_it_should_have_and_no_more() {
        let (mut device, mut guest) = guest();
        let mut ask = |device: &mut Growth, kind, block: u64, count| {
            device.obey(&request(kind, START + block * BLOCK, count), &mut guest)
        };
        assert_eq!(ask(&mut device, PLUG, 0, 1), (NACK, 0));
        let before = device.read(0xfc, 4);
        device.want(10);
        assert!(device.interrupt() && device.read(0xfc, 4) != before);
        assert_eq!((word(&device, 0), word(&device, 16)), (BLOCK, START));
        assert_eq!((word(&device, 40), word(&device, 48)), (0, 10 * BLOCK));
        assert_eq!(ask(&mut device, PLUG, 3, 8), (ACK, 0));
        assert_eq!(ask(&mut device, PLUG, 11, 3), (NACK, 0));
        assert_eq!(ask(&mut device, PLUG, 10, 1), (ERROR, 0));
        assert_eq!(word(&device, 40), 8 * BLOCK);
        assert_eq!(ask(&mut device, STATE, 3, 8), (ACK, 0));
        assert_eq!(ask(&mut device, STATE, 11, 8), (ACK, 1));
        assert_eq!(ask(&mut device, STATE, 10, 2), (ACK, 2));
        assert_eq!(ask(&mut device, UNPLUG, 10, 2), (ERROR, 0));
        assert_eq!(ask(&mut device, UNPLUG, 4, 2), (ACK, 0));
        assert_eq!(device.plugged, 6);
        // More than Toren has: nothing of it is given.
        device.want(200);
        assert_eq!(ask(&mut device, PLUG, 100, 15), (BUSY, 0));
        assert_eq!(device.plugged, 6);
        for (block, count) in [(0, 0), (BLOCKS as u64, 1), (BLOCKS as u64 - 1, 2)] {
            assert_eq!(ask(&mut device, PLUG, block, count), (ERROR, 0));
        }
        assert_eq!(ask(&mut device, UNPLUG_ALL, 0, 0), (ACK, 0));
        assert_eq!(ask(&mut device, 9, 0, 1), (ERROR, 0));
        for address in [0, START + 1, START - BLOCK, !(BLOCK - 1)] {
            assert_eq!(device.obey(&request(PLUG, address, 1), &mut guest).0, ERROR);
        }
        assert_eq!((device.plugged, guest.left), (0, 20));
    }

    #[test]
    fn a_guest_that_keeps_its_memory_is_found() {
        let (mut device, mut guest) = guest();
        let mut ask = |device: &mut Growth, kind, block: u64, count| {
            device.obey(&request(kind, START + block * BLOCK, count), &mut guest)
        };
        let mut asked = None;
        device.want(10);
        assert_eq!(ask(&mut device, PLUG, 0, 10), (ACK, 0));
        device.want(3);
        assert!(!device.overdue(&mut asked, 1));
        device.want(1);
        assert!(!device.overdue(&mut asked, 2));
        assert!(!device.overdue(&mut asked, 1 + GRACE_NS));
        assert!(device.overdue(&mut asked, 2 + GRACE_NS));
        assert_eq!(ask(&mut device, UNPLUG, 5, 2), (ACK, 0));
        assert!(!device.overdue(&mut asked, 3 + GRACE_NS));
        assert_eq!(asked, None);
    }

    #[test]
    fn it_asks_through_a_queue() {
        let (mut device, mut guest) = guest();
        device.want(2);
        assert!(guest.write(0x5000, &request(PLUG, START, 2)));
        describe(&mut guest.ram, 0, 0, 0x5000, REQUEST as u32, 1, 1);
        describe(&mut guest.ram, 0, 1, 0x6000, 10, 2, 0);
        offer(&mut guest.ram, 0, 1, 0);
        assert!(guest.ram.write(0x6000, &[0xff; 10]));
        assert!(device.write(0x50, 4, 0));
        device.answer(&mut guest);
        assert_eq!(guest.ram.0[0x6000..0x6002], [0, 0]);
        assert_eq!(device.plugged, 2);
        // A request that is too short.
        describe(&mut guest.ram, 0, 0, 0x5000, 8, 1, 1);
        offer(&mut guest.ram, 0, 2, 0);
        device.answer(&mut guest);
        assert_eq!(guest.ram.0[0x6000], ERROR as u8);
    }

    #[test]
    fn it_grows_at_once_and_shrinks_after_a_while() {
        const M: u64 = 1 << 20;
        const S: u64 = 1_000_000_000;
        let mut need = Need::new(4 << 30);
        assert_eq!(need.blocks(190 * M, 130 * M, false, 0), 0);
        // Somebody draws: 60 MiB used and 256 spare.
        assert_eq!(need.blocks(190 * M, 130 * M, true, 0), 16);
        assert_eq!(need.blocks(318 * M, 100 * M, true, S), 36);
        // It has not come yet, and asking again changes nothing.
        assert_eq!(need.blocks(318 * M, 100 * M, true, 2 * S), 36);
        // A little less, and for a short time much less.
        assert_eq!(need.blocks(478 * M, 270 * M, true, 3 * S), 36);
        assert_eq!(need.blocks(478 * M, 418 * M, true, 4 * S), 36);
        assert_eq!(need.blocks(478 * M, 260 * M, true, 13 * S), 36);
        assert_eq!(need.blocks(478 * M, 418 * M, false, 14 * S), 36);
        assert_eq!(need.blocks(478 * M, 418 * M, false, 24 * S), 0);
        // Never more than it may have, whatever it says.
        assert_eq!(need.blocks(1 << 60, 0, true, 25 * S), 512);
        assert_eq!(Need::new(u64::MAX).blocks(1 << 60, 0, true, 0), BLOCKS);
        assert_eq!(need.blocks(0, u64::MAX, true, 26 * S), 512);
    }
}
