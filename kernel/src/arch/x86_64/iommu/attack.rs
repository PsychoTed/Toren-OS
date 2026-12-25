// SPDX-License-Identifier: MIT OR Apache-2.0

//! A device that writes where it should not (ADR-0062). QEMU's `edu` copies between memory and a
//! buffer of its own, at any address it is told, as a device does that is broken or taken over.

use super::active;
use crate::arch::pci::{self, Detach};
use crate::mm::{self, MapFlags, PAGE_SIZE, frame};

const EDU: (u16, u16) = (0x1234, 0x11e8);
const SOURCE: usize = 0x80;
const TARGET: usize = 0x88;
const COUNT: usize = 0x90;
const COMMAND: usize = 0x98;
const START: u64 = 1;
const TO_MEMORY: u64 = 2;
/// Where the device has its own buffer, in its own addresses.
const BUFFER: u64 = 0x4_0000;
const WAIT_NS: u64 = 5_000_000_000;

struct Edu(usize);

impl Edu {
    fn write(&self, at: usize, value: u64) {
        // SAFETY: a register of the device in the page that `run` mapped, which only it uses.
        unsafe { core::ptr::without_provenance_mut::<u64>(self.0 + at).write_volatile(value) }
    }

    /// Copy a page, and wait until the device says that it is done.
    fn copy(&self, from: u64, to: u64, direction: u64) -> bool {
        self.write(SOURCE, from);
        self.write(TARGET, to);
        self.write(COUNT, PAGE_SIZE);
        self.write(COMMAND, START | direction);
        let end = crate::arch::monotonic_ns() + WAIT_NS;
        loop {
            // SAFETY: as in `write`.
            let command = unsafe { core::ptr::without_provenance::<u64>(self.0 + COMMAND).read_volatile() };
            if command & START == 0 {
                return true;
            }
            if crate::arch::monotonic_ns() > end {
                return false;
            }
            crate::sched::sleep_ms(10);
        }
    }

    fn read(&self, from: u64) -> bool {
        self.copy(from, BUFFER, 0)
    }

    fn store(&self, to: u64) -> bool {
        self.copy(BUFFER, to, TO_MEMORY)
    }
}

fn fill(page: u64, byte: u8) {
    // SAFETY: a whole page that `run` owns. The device is idle.
    unsafe { core::ptr::write_bytes(mm::phys_to_virt(page) as *mut u8, byte, PAGE_SIZE as usize) }
}

fn holds(page: u64, byte: u8) -> bool {
    let start = mm::phys_to_virt(page) as *const u8;
    // SAFETY: as in `fill`.
    (0..PAGE_SIZE as usize).all(|at| unsafe { start.add(at).read_volatile() } == byte)
}

fn stopped() -> u64 {
    let mut count = 0;
    active::status(|_, stopped, _| count = stopped);
    count
}

/// `None`: the test could not be done. Otherwise whether the kernel's memory was protected.
pub fn run() -> Option<bool> {
    let device = pci::test_find(EDU)?;
    let pages = [frame::alloc()?, frame::alloc()?, frame::alloc()?].map(|page| page.into_raw());
    let [source, target, victim] = pages;
    fill(source, 0x5a);
    fill(target, 0);
    fill(victim, 0xc3);
    let from = active::address(device, source, PAGE_SIZE)?;
    let to = active::address(device, target, PAGE_SIZE)?;
    let behind = from != source;
    if !active::attach(device) {
        return None;
    }
    let registers = pci::test_bus_master(device, true)?;
    let edu = Edu(mm::map_phys(registers, PAGE_SIZE, MapFlags::MMIO).ok()? as usize);
    let step = |what: &str, ok: bool| {
        crate::println!("TEST: iommu_attack {what}: {}", if ok { "yes" } else { "NO" });
        ok
    };

    let mut ok = step("copies within its own memory", edu.read(from) && edu.store(to) && holds(target, 0x5a));
    // Its own memory by the physical address, and memory that it was never given.
    let done = edu.store(victim);
    let protected = holds(victim, 0xc3);
    crate::println!("TEST: iommu_attack the kernel's page is {}", if protected { "unchanged" } else { "OVERWRITTEN" });
    ok &= step("the device was done", done) && (protected || holds(victim, 0x5a));
    if behind {
        crate::sched::sleep_ms(1500);
        let before = stopped();
        ok &= step("the attempt was reported", before != 0);
        // A page of the kernel is not to be read either: the device keeps what it had.
        ok &= step("cannot read the kernel's page", edu.read(victim) && edu.store(to) && !holds(target, 0xc3));
        // More buffers would come too late: the device is running.
        ok &= step("no buffers once it runs", active::address(device, victim, PAGE_SIZE).is_none());
        ok &= step("detached", active::detach(device) == Detach::Confirmed);
        fill(target, 0x11);
        ok &= step("reaches nothing afterwards", edu.store(to) && edu.store(target) && holds(target, 0x11));
        crate::sched::sleep_ms(1500);
        ok &= step("that was reported too", stopped() > before);
    }
    ok &= pci::test_bus_master(device, false).is_some();
    // The pages stay with the test: without an IOMMU nothing proves that the device is done.
    ok.then_some(protected)
}
