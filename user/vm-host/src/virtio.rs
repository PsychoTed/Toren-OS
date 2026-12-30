// SPDX-License-Identifier: MIT OR Apache-2.0
//! A `virtio` device in memory-mapped form (Virtual I/O Device 1.2, sections 2.7 and 4.2): the registers
//! and the queues. What the device does is up to its owner, [`super::net`] for one.
//!
//! The guest is hostile. A queue that breaks the rules stops the device ("needs reset") and nothing else.

use super::memory::Memory;
use core::sync::atomic::{Ordering, fence};

/// Bytes of registers. Linux is told where they are on its command line.
pub const SIZE: u64 = 0x200;
/// Entries of the largest queue offered.
const QUEUE_MAX: u16 = 256;
const FEATURE_VERSION_1: u64 = 1 << 32;

const STATUS_DRIVER_OK: u32 = 4;
const STATUS_FEATURES_OK: u32 = 8;
const STATUS_NEEDS_RESET: u32 = 0x40;
const INTERRUPT_QUEUE: u32 = 1;
const INTERRUPT_CONFIG: u32 = 2;

const DESCRIPTOR_NEXT: u16 = 1;
const DESCRIPTOR_WRITE: u16 = 2;
const DESCRIPTOR_INDIRECT: u16 = 4;

/// The guest broke the rules of a queue.
#[derive(Debug, PartialEq, Eq)]
pub struct Broken;

/// Buffers the guest has handed over, by the number of the first descriptor.
#[derive(Debug, PartialEq, Eq)]
pub struct Chain(u16);

#[derive(Clone, Copy, Default)]
struct Queue {
    size: u16,
    ready: bool,
    descriptors: u64,
    available: u64,
    used: u64,
    taken: u16,
    returned: u16,
}

struct Descriptor {
    address: u64,
    length: u32,
    flags: u16,
    next: u16,
}

fn read_u16(memory: &impl Memory, address: u64) -> Result<u16, Broken> {
    let mut bytes = [0; 2];
    if memory.read(address, &mut bytes) {
        Ok(u16::from_le_bytes(bytes))
    } else {
        Err(Broken)
    }
}

impl Queue {
    /// Both sides of the ring are usable: sizes are powers of two, and no address can overflow.
    fn valid(&self) -> bool {
        const HIGH: u64 = 1 << 48;
        self.size.is_power_of_two()
            && self.size <= QUEUE_MAX
            && self.descriptors.is_multiple_of(16)
            && self.available.is_multiple_of(2)
            && self.used.is_multiple_of(4)
            && self.descriptors < HIGH
            && self.available < HIGH
            && self.used < HIGH
    }

    fn take(&mut self, memory: &impl Memory) -> Result<Option<Chain>, Broken> {
        let waiting = read_u16(memory, self.available + 2)?.wrapping_sub(self.taken);
        if waiting == 0 {
            return Ok(None);
        }
        if waiting > self.size {
            return Err(Broken);
        }
        // The entry was written before the count that shows it.
        fence(Ordering::Acquire);
        let slot = u64::from(self.taken % self.size);
        let head = read_u16(memory, self.available + 4 + 2 * slot)?;
        self.taken = self.taken.wrapping_add(1);
        Ok(Some(Chain(head)))
    }

    fn descriptor(&self, memory: &impl Memory, index: u16) -> Result<Descriptor, Broken> {
        let mut bytes = [0; 16];
        if index >= self.size || !memory.read(self.descriptors + 16 * u64::from(index), &mut bytes)
        {
            return Err(Broken);
        }
        let [
            a0,
            a1,
            a2,
            a3,
            a4,
            a5,
            a6,
            a7,
            l0,
            l1,
            l2,
            l3,
            f0,
            f1,
            n0,
            n1,
        ] = bytes;
        Ok(Descriptor {
            address: u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]),
            length: u32::from_le_bytes([l0, l1, l2, l3]),
            flags: u16::from_le_bytes([f0, f1]),
            next: u16::from_le_bytes([n0, n1]),
        })
    }

    /// Calls `each` with every buffer of the chain that the device may write (or read) until it answers
    /// `false`. A chain longer than the queue is a loop.
    fn walk<M: Memory>(
        &self,
        memory: &mut M,
        chain: &Chain,
        writable: bool,
        mut each: impl FnMut(&mut M, u64, usize) -> Result<bool, Broken>,
    ) -> Result<(), Broken> {
        let mut index = chain.0;
        for _ in 0..self.size {
            let descriptor = self.descriptor(memory, index)?;
            if descriptor.flags & DESCRIPTOR_INDIRECT != 0 {
                return Err(Broken);
            }
            if (descriptor.flags & DESCRIPTOR_WRITE != 0) == writable
                && !each(memory, descriptor.address, descriptor.length as usize)?
            {
                return Ok(());
            }
            if descriptor.flags & DESCRIPTOR_NEXT == 0 {
                return Ok(());
            }
            index = descriptor.next;
        }
        Err(Broken)
    }

    /// Hands the chain back. Answers if the guest wants an interrupt for it.
    fn give_back(
        &mut self,
        memory: &mut impl Memory,
        chain: Chain,
        written: u32,
    ) -> Result<bool, Broken> {
        let slot = u64::from(self.returned % self.size);
        let mut entry = [0; 8];
        entry[..4].copy_from_slice(&u32::from(chain.0).to_le_bytes());
        entry[4..].copy_from_slice(&written.to_le_bytes());
        if !memory.write(self.used + 4 + 8 * slot, &entry) {
            return Err(Broken);
        }
        // The buffers and the entry come before the count, the count before the look at the flags.
        fence(Ordering::Release);
        self.returned = self.returned.wrapping_add(1);
        if !memory.write(self.used + 2, &self.returned.to_le_bytes()) {
            return Err(Broken);
        }
        fence(Ordering::SeqCst);
        Ok(read_u16(memory, self.available)? & 1 == 0)
    }
}

/// The registers and queues of one device with `QUEUES` queues.
pub struct Transport<const QUEUES: usize> {
    device: u32,
    offered: u64,
    accepted: u64,
    status: u32,
    interrupt: u32,
    features_half: u32,
    accepted_half: u32,
    selected: u32,
    /// Another number after each change of the device's own part, so that the driver does not mix the old and the new.
    generation: u32,
    queues: [Queue; QUEUES],
}

impl<const QUEUES: usize> Transport<QUEUES> {
    /// `device` is the kind of device (section 5), `features` what it offers beyond the transport's own.
    pub fn new(device: u32, features: u64) -> Self {
        Self {
            device,
            offered: features | FEATURE_VERSION_1,
            accepted: 0,
            status: 0,
            interrupt: 0,
            features_half: 0,
            accepted_half: 0,
            selected: 0,
            generation: 0,
            queues: [Queue::default(); QUEUES],
        }
    }

    /// The guest's driver works, and has not broken anything.
    pub fn running(&self) -> bool {
        self.status & (STATUS_DRIVER_OK | STATUS_NEEDS_RESET) == STATUS_DRIVER_OK
    }

    pub fn accepted(&self, feature: u64) -> bool {
        self.accepted & feature == feature
    }

    fn queue(&self) -> Option<&Queue> {
        self.queues.get(self.selected as usize)
    }

    /// A read of the registers. `config` is the device's own part, from offset 0x100.
    pub fn read(&self, offset: u64, width: usize, config: &[u8]) -> u32 {
        if let Some(at) = offset.checked_sub(0x100) {
            let mut value = [0; 4];
            for (i, byte) in value.iter_mut().enumerate().take(width) {
                *byte = usize::try_from(at)
                    .ok()
                    .and_then(|at| config.get(at.checked_add(i)?))
                    .copied()
                    .unwrap_or(0);
            }
            return u32::from_le_bytes(value);
        }
        if width != 4 {
            return 0;
        }
        match offset {
            0x00 => u32::from_le_bytes(*b"virt"),
            0x04 => 2,
            0x08 => self.device,
            0x0c => u32::from_le_bytes(*b"TORN"),
            0x10 => match self.features_half {
                0 => self.offered as u32,
                1 => (self.offered >> 32) as u32,
                _ => 0,
            },
            0x34 => self.queue().map_or(0, |_| QUEUE_MAX.into()),
            0x44 => self.queue().is_some_and(|queue| queue.ready).into(),
            0x60 => self.interrupt,
            0x70 => self.status,
            // There is no shared memory: its length reads as all ones.
            0xb0..=0xbc => u32::MAX,
            0xfc => self.generation,
            _ => 0,
        }
    }

    /// A write to the registers. Answers the queue the guest wants the device to look at.
    pub fn write(&mut self, offset: u64, width: usize, value: u32) -> Option<usize> {
        if width != 4 {
            return None;
        }
        match offset {
            0x14 => self.features_half = value,
            0x20 if self.status & STATUS_FEATURES_OK == 0 => match self.accepted_half {
                0 => self.accepted = self.accepted & !0xffff_ffff | u64::from(value),
                1 => self.accepted = self.accepted & 0xffff_ffff | u64::from(value) << 32,
                _ => {}
            },
            0x24 => self.accepted_half = value,
            0x30 => self.selected = value,
            0x50 => {
                return usize::try_from(value)
                    .ok()
                    .filter(|queue| *queue < QUEUES && self.running());
            }
            0x64 => self.interrupt &= !value,
            0x70 if value == 0 => {
                *self = Self {
                    generation: self.generation,
                    ..Self::new(self.device, self.offered)
                };
            }
            0x70 => {
                let mut value = value & 0xff | self.status & STATUS_NEEDS_RESET;
                // The driver reads the bit back to see whether its choice was taken.
                if self.accepted & !self.offered != 0 || !self.accepted(FEATURE_VERSION_1) {
                    value &= !STATUS_FEATURES_OK;
                }
                self.status = value;
            }
            _ => self.write_queue(offset, value),
        }
        None
    }

    fn write_queue(&mut self, offset: u64, value: u32) {
        let Some(queue) = self.queues.get_mut(self.selected as usize) else {
            return;
        };
        if offset == 0x44 {
            queue.ready = value == 1 && queue.valid();
            (queue.taken, queue.returned) = (0, 0);
            return;
        }
        if queue.ready {
            return;
        }
        let low = |old: u64| old & !0xffff_ffff | u64::from(value);
        let high = |old: u64| old & 0xffff_ffff | u64::from(value) << 32;
        match offset {
            0x38 => queue.size = u16::try_from(value).unwrap_or(0),
            0x80 => queue.descriptors = low(queue.descriptors),
            0x84 => queue.descriptors = high(queue.descriptors),
            0x90 => queue.available = low(queue.available),
            0x94 => queue.available = high(queue.available),
            0xa0 => queue.used = low(queue.used),
            0xa4 => queue.used = high(queue.used),
            _ => {}
        }
    }

    /// Something in the device's own part has another value.
    pub fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.running() {
            self.interrupt |= INTERRUPT_CONFIG;
        }
    }

    /// Stops the device after `Broken`. The guest hears it by an interrupt.
    fn stop<T>(&mut self) -> Option<T> {
        self.status |= STATUS_NEEDS_RESET;
        self.interrupt |= INTERRUPT_CONFIG;
        None
    }

    /// The next chain the guest has put in `queue`.
    pub fn take(&mut self, memory: &impl Memory, queue: usize) -> Option<Chain> {
        if !self.running() {
            return None;
        }
        let queue = self.queues.get_mut(queue).filter(|queue| queue.ready)?;
        match queue.take(memory) {
            Ok(chain) => chain,
            Err(Broken) => self.stop(),
        }
    }

    /// Copies what the guest sends in the chain. Answers its whole length, which can be more than `out` holds.
    pub fn copy_from(
        &mut self,
        memory: &mut impl Memory,
        queue: usize,
        chain: &Chain,
        out: &mut [u8],
    ) -> Option<usize> {
        self.copy_from_offset(memory, queue, chain, 0, out)
    }

    /// The same for the part of the chain from `offset`.
    pub fn copy_from_offset(
        &mut self,
        memory: &mut impl Memory,
        queue: usize,
        chain: &Chain,
        offset: usize,
        out: &mut [u8],
    ) -> Option<usize> {
        let mut length = 0usize;
        let result = self
            .queues
            .get(queue)?
            .walk(memory, chain, false, |memory, address, size| {
                let end = length.checked_add(size).ok_or(Broken)?;
                let skipped = offset.saturating_sub(length).min(size);
                if let Some(room) = out.get_mut((length + skipped).saturating_sub(offset)..) {
                    let part = (size - skipped).min(room.len());
                    let from = address.checked_add(skipped as u64).ok_or(Broken)?;
                    if part > 0 && !memory.read(from, &mut room[..part]) {
                        return Err(Broken);
                    }
                }
                length = end;
                Ok(true)
            });
        match result {
            Ok(()) => Some(length),
            Err(Broken) => self.stop(),
        }
    }

    /// Copies `data` to the chain's buffers. `None`: it did not fit, or the device has stopped.
    pub fn copy_to(
        &mut self,
        memory: &mut impl Memory,
        queue: usize,
        chain: &Chain,
        data: &[u8],
    ) -> Option<()> {
        let mut rest = data;
        let result = self
            .queues
            .get(queue)?
            .walk(memory, chain, true, |memory, address, size| {
                let (now, later) = rest.split_at(size.min(rest.len()));
                rest = later;
                if memory.write(address, now) {
                    Ok(!rest.is_empty())
                } else {
                    Err(Broken)
                }
            });
        match result {
            Ok(()) => rest.is_empty().then_some(()),
            Err(Broken) => self.stop(),
        }
    }

    /// Hands the chain back, with `written` bytes from the device in it.
    pub fn give_back(
        &mut self,
        memory: &mut impl Memory,
        queue: usize,
        chain: Chain,
        written: u32,
    ) {
        let Some(place) = self.queues.get_mut(queue) else {
            return;
        };
        match place.give_back(memory, chain, written) {
            Ok(true) => self.interrupt |= INTERRUPT_QUEUE,
            Ok(false) => {}
            Err(Broken) => {
                self.stop::<()>();
            }
        }
    }

    /// Something the guest has not acknowledged: raise the line after a call that made this true.
    pub fn interrupt(&self) -> bool {
        self.interrupt != 0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::memory::tests::Ram;

    pub(crate) const DESCRIPTORS: u64 = 0x1000;
    pub(crate) const AVAILABLE: u64 = 0x2000;
    pub(crate) const USED: u64 = 0x3000;

    /// Does what Linux's driver does, up to "driver OK", with four-entry queues 0x4000 apart.
    pub(crate) fn start<const N: usize>(mut write: impl FnMut(u64, u32), features: u32) {
        for (offset, value) in [
            (0x70, 0),
            (0x70, 3),
            (0x24, 1),
            (0x20, 1),
            (0x24, 0),
            (0x20, features),
            (0x70, 11),
        ] {
            write(offset, value);
        }
        for queue in 0..N as u32 {
            let base = queue * 0x4000;
            for (offset, value) in [
                (0x30, queue),
                (0x38, 4),
                (0x80, base + DESCRIPTORS as u32),
                (0x90, base + AVAILABLE as u32),
                (0xa0, base + USED as u32),
                (0x44, 1),
            ] {
                write(offset, value);
            }
        }
        write(0x70, 15);
    }

    pub(crate) fn describe(
        ram: &mut Ram,
        base: u64,
        index: u64,
        address: u64,
        length: u32,
        flags: u16,
        next: u16,
    ) {
        let at = base + DESCRIPTORS + 16 * index;
        assert!(ram.write(at, &address.to_le_bytes()) && ram.write(at + 8, &length.to_le_bytes()));
        assert!(
            ram.write(at + 12, &flags.to_le_bytes()) && ram.write(at + 14, &next.to_le_bytes())
        );
    }

    pub(crate) fn offer(ram: &mut Ram, base: u64, count: u16, head: u16) {
        assert!(ram.write(
            base + AVAILABLE + 4 + 2 * u64::from((count - 1) % 4),
            &head.to_le_bytes()
        ));
        assert!(ram.write(base + AVAILABLE + 2, &count.to_le_bytes()));
    }

    /// The length that came back with buffer number `count` of a queue, or 0 if it has not come back.
    pub(crate) fn used(ram: &Ram, base: u64, count: u16) -> usize {
        let word = |at: u64| {
            let mut bytes = [0; 4];
            assert!(ram.read(base + USED + at, &mut bytes));
            u32::from_le_bytes(bytes)
        };
        let entry = 4 + 8 * u64::from(count.wrapping_sub(1) % 4);
        if word(0) >> 16 == u32::from(count) {
            word(entry + 4) as usize
        } else {
            0
        }
    }

    fn device() -> (Transport<1>, Ram) {
        let mut device = Transport::<1>::new(1, 0);
        start::<1>(
            |offset, value| assert_eq!(device.write(offset, 4, value), None),
            0,
        );
        assert!(device.running());
        (device, Ram(vec![0; 0x1_0000]))
    }

    #[test]
    fn a_chain_goes_both_ways() {
        let (mut device, mut ram) = device();
        describe(&mut ram, 0, 0, 0x8000, 3, 1, 2);
        describe(&mut ram, 0, 2, 0x9000, 2, 3, 1);
        describe(&mut ram, 0, 1, 0xa000, 8, 2, 0);
        assert!(ram.write(0x8000, b"abc"));
        assert_eq!(device.take(&ram, 0), None);
        offer(&mut ram, 0, 1, 0);
        let chain = device.take(&ram, 0).unwrap();
        let mut out = [0; 2];
        assert_eq!(device.copy_from(&mut ram, 0, &chain, &mut out), Some(3));
        assert_eq!(&out, b"ab");
        assert_eq!(device.copy_to(&mut ram, 0, &chain, b"hello"), Some(()));
        assert_eq!(
            (&ram.0[0x9000..0x9002], &ram.0[0xa000..0xa003]),
            (&b"he"[..], &b"llo"[..])
        );
        assert_eq!(device.copy_to(&mut ram, 0, &chain, &[1; 11]), None);
        assert!(device.running());
        device.give_back(&mut ram, 0, chain, 5);
        assert_eq!(
            &ram.0[0x3000..0x300c],
            &[0, 0, 1, 0, 0, 0, 0, 0, 5, 0, 0, 0]
        );
        assert_eq!(device.read(0x60, 4, &[]), 1);
        device.write(0x64, 4, 1);
        assert!(!device.interrupt());
    }

    #[test]
    fn broken_queues_stop_the_device_only() {
        // A count too far ahead, a number outside the queue, a loop, memory that is not there, and
        // the indirect kind, which is not offered.
        let cases: [fn(&mut Ram); 5] = [
            |ram| offer(ram, 0, 9, 0),
            |ram| offer(ram, 0, 1, 4),
            |ram| (describe(ram, 0, 0, 0x8000, 1, 1, 0), offer(ram, 0, 1, 0)).1,
            |ram| (describe(ram, 0, 0, u64::MAX, 4, 0, 0), offer(ram, 0, 1, 0)).1,
            |ram| (describe(ram, 0, 0, 0x8000, 16, 4, 0), offer(ram, 0, 1, 0)).1,
        ];
        for (number, case) in cases.into_iter().enumerate() {
            let (mut device, mut ram) = device();
            case(&mut ram);
            if let Some(chain) = device.take(&ram, 0) {
                assert_eq!(device.copy_from(&mut ram, 0, &chain, &mut [0; 8]), None);
            }
            assert!(!device.running() && device.interrupt(), "case {number}");
            assert_eq!(device.take(&ram, 0), None);
            device.write(0x70, 4, 0);
            assert_eq!(device.read(0x70, 4, &[]), 0);
        }
    }

    #[test]
    fn unknown_features_and_bad_queues_are_refused() {
        let mut device = Transport::<1>::new(1, 0);
        start::<1>(
            |offset, value| assert_eq!(device.write(offset, 4, value), None),
            1,
        );
        assert_eq!(device.read(0x70, 4, &[]) & STATUS_FEATURES_OK, 0);
        for (offset, value) in [
            (0x38, 3),
            (0x38, 512),
            (0x38, 0),
            (0x80, 0x1001),
            (0x84, 0xffff_ffff),
        ] {
            let mut device = Transport::<1>::new(1, 0);
            for (offset, value) in [(0x38, 4), (offset, value), (0x44, 1)] {
                device.write(offset, 4, value);
            }
            assert_eq!(device.read(0x44, 4, &[]), 0, "{offset:#x} {value:#x}");
        }
    }

    #[test]
    fn no_access_can_panic() {
        let (mut device, ram) = device();
        for offset in (0..0x400).chain([u64::MAX]) {
            for width in [0, 1, 2, 4, 8] {
                for value in [0, 1, 0x7fff_ffff, u32::MAX] {
                    device.write(offset, width, value);
                    device.read(offset, width, &[1, 2, 3]);
                    device.take(&ram, 0);
                }
            }
        }
    }
}
