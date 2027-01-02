// SPDX-License-Identifier: MIT OR Apache-2.0

//! A device that writes where it should not (ADR-0062). QEMU's `edu` copies between memory and a
//! buffer of its own, at any address it is told, as a device does that is broken or taken over.

use super::super::msi;
use super::active;
use super::routes::Address;
use crate::arch::pci::{self, Detach};
use crate::arch::pci_irq;
use crate::mm::{self, MapFlags, PAGE_SIZE, frame};
use core::sync::atomic::Ordering;

const EDU: (u16, u16) = (0x1234, 0x11e8);
const RAISE: usize = 0x60;
const SOURCE: usize = 0x80;
const TARGET: usize = 0x88;
const COUNT: usize = 0x90;
const COMMAND: usize = 0x98;
const START: u64 = 1;
const TO_MEMORY: u64 = 2;
/// Where the device has its own buffer, in its own addresses.
const BUFFER: u64 = 0x4_0000;
const WAIT_NS: u64 = 5_000_000_000;
/// Twenty looks of half a second, and time for the ones that find no report.
const GOES_ON_NS: u64 = 40_000_000_000;

struct Edu(usize);

impl Edu {
    fn write(&self, at: usize, value: u64) {
        // SAFETY: a register of the device in the page that `run` mapped, which only it uses.
        unsafe { core::ptr::without_provenance_mut::<u64>(self.0 + at).write_volatile(value) }
    }

    /// Copy a page, and wait until the device says that it is done.
    fn copy(&self, from: u64, to: u64, direction: u64) -> bool {
        self.copy_bytes(from, to, direction, PAGE_SIZE)
    }

    fn copy_bytes(&self, from: u64, to: u64, direction: u64, bytes: u64) -> bool {
        self.write(SOURCE, from);
        self.write(TARGET, to);
        self.write(COUNT, bytes);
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

    /// Send the interrupt that its registers say.
    fn interrupt(&self) {
        // SAFETY: as in `write`.
        unsafe { core::ptr::without_provenance_mut::<u32>(self.0 + RAISE).write_volatile(1) }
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

/// How many have been reported, once those of earlier steps are. A unit can have room for only one
/// report, and drops the next until that one has been read.
fn settled() -> u64 {
    crate::sched::sleep_ms(1500);
    stopped()
}

/// Did an interrupt come for nobody while `send` ran?
fn arrives(send: impl FnOnce() -> Option<bool>) -> Option<bool> {
    let before = pci_irq::UNCLAIMED.load(Ordering::Relaxed);
    if !send()? {
        return None;
    }
    crate::sched::sleep_ms(50);
    Some(pci_irq::UNCLAIMED.load(Ordering::Relaxed) != before)
}

/// Interrupts that the device was not given, and one that it was. `None`: something went wrong.
/// Otherwise whether they are checked. `page` is reached at `from`.
fn interrupts(device: Address, edu: &Edu, page: u64, from: u64) -> Option<bool> {
    // The last of the vectors for devices, which none has in this test.
    let slot = msi::SLOTS - 1;
    let old = msi::message(slot)?;
    let step = |what: &str, ok: bool| {
        crate::println!("TEST: iommu_attack interrupt {what}: {}", if ok { "yes" } else { "NO" });
        ok
    };
    // Any device that writes to memory can make one up. QEMU does not say who wrote it, so an
    // emulated IOMMU cannot tell that the sender is wrong.
    let forge = |(address, data): (u64, u16)| {
        // SAFETY: as in `fill`.
        unsafe { (mm::phys_to_virt(page) as *mut u32).write_volatile(u32::from(data)) };
        arrives(|| Some(edu.read(from) && edu.copy_bytes(BUFFER, address, TO_MEMORY, 4)))
    };
    // The interrupt that the device has of its own comes with its number.
    let send = |message| {
        arrives(|| {
            pci::test_msi(device, message)?;
            edu.interrupt();
            Some(true)
        })
    };
    let forged = forge(old)?;
    let mine = active::message(device, old)?;
    let (checked, amd) = active::checks(device);
    if !checked {
        return step("arrives without a check", forged && send(old)?).then_some(false);
    }
    let mut ok = true;
    // AMD's messages have only one format.
    let next = if amd {
        ok &= step("made up does not arrive", !forged);
        (mine.0, mine.1 - 1)
    } else {
        // A real unit refuses the old format, and the model in `intel` too. QEMU lets it through (seen
        // in 8.2, and in its source up to 10.2).
        crate::println!("TEST: iommu_attack the old format {}", if forged { "arrived, as in QEMU" } else { "did not arrive" });
        (mine.0 - (1 << 5), 0)
    };
    ok &= step("of its own arrives", send(mine)?);
    // The next entry of the table.
    ok &= step("that nobody has does not", !forge(next)? && !send(next)?);
    let other = active::neighbour(device)?;
    // AMD's units have a table for each device, so that of this one goes first.
    active::silence(device);
    ok &= step("of another device does not", active::message(other, old) == Some(mine) && !send(mine)?);
    active::silence(other);
    ok &= step("arrives when it is given back", active::message(device, old) == Some(mine) && send(mine)?);
    active::silence(device);
    ok &= step("does not arrive once it is taken", !send(mine)? && !forge(mine)?);
    ok.then_some(true)
}

/// More memory for a device that works, as a virtual machine's card gets it, and then not any more. It reaches `target` at
/// `known` all the time, and its buffer holds 0x5a.
#[cfg(feature = "hypervisor")]
fn comes_and_goes(device: Address, edu: &Edu, known: u64, target: u64) -> bool {
    /// Where such memory begins (`virtual_guest::vm`).
    const AT: u64 = 64 << 30;
    let step = |what: &str, ok: bool| {
        crate::println!("TEST: iommu_attack memory that comes and goes, {what}: {}", if ok { "yes" } else { "NO" });
        ok
    };
    let writes = |at| {
        fill(target, 0x11);
        edu.store(at) && holds(target, 0x5a)
    };
    let mut ok = step("not there at first", !writes(AT));
    // Twice: a unit that remembers the first time is found out in the second.
    for _ in 0..2 {
        ok &= step("there", active::share(device, AT, target, PAGE_SIZE).is_ok() && active::settle(device) && writes(AT));
        active::unshare(device, AT, PAGE_SIZE);
        ok &= step("gone", active::settle(device) && !writes(AT));
    }
    ok & step("the rest stays", writes(known))
}

/// Write where it may not until the kernel turns the device off.
fn goes_on(device: Address, edu: &Edu, target: u64) -> bool {
    let end = crate::arch::monotonic_ns() + GOES_ON_NS;
    while crate::arch::monotonic_ns() < end {
        match pci::test_is_bus_master(device) {
            Some(true) if edu.store(target) => crate::sched::sleep_ms(100),
            Some(false) => return true,
            _ => return false,
        }
    }
    false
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

    let checked = interrupts(device, &edu, source, from)?;
    crate::println!("TEST: iommu_attack interrupts are {}", if checked { "checked" } else { "open" });
    fill(source, 0x5a);
    let mut ok = step("copies within its own memory", edu.read(from) && edu.store(to) && holds(target, 0x5a));
    let mut before = if behind { settled() } else { 0 };
    // Its own memory by the physical address, and memory that it was never given.
    let done = edu.store(victim);
    let protected = holds(victim, 0xc3);
    crate::println!("TEST: iommu_attack the kernel's page is {}", if protected { "unchanged" } else { "OVERWRITTEN" });
    ok &= step("the device was done", done) && (protected || holds(victim, 0x5a));
    if behind {
        let reported = settled() > before;
        // QEMU 8.2's AMD unit never writes an event: it asks whether the log has run over with an "or"
        // where an "and" belongs (`amdvi_test_mask`; right in 10.2). The model in `amd` does.
        let amd = active::checks(device).1;
        let silent = amd && stopped() == 0;
        if silent {
            crate::println!("TEST: iommu_attack the attempt was not reported, as in QEMU 8.2");
        }
        ok &= silent || step("the attempt was reported", reported);
        // A page of the kernel is not to be read either: the device keeps what it had.
        ok &= step("cannot read the kernel's page", edu.read(victim) && edu.store(to) && !holds(target, 0xc3));
        // More buffers would come too late: the device is running.
        ok &= step("no buffers once it runs", active::address(device, victim, PAGE_SIZE).is_none());
        #[cfg(feature = "hypervisor")]
        {
            ok &= edu.read(from) && comes_and_goes(device, &edu, to, target);
        }
        ok &= step("detached", active::detach(device) == Detach::Confirmed);
        fill(target, 0x11);
        before = settled();
        ok &= step("reaches nothing afterwards", edu.store(to) && edu.store(target) && holds(target, 0x11));
        // QEMU's AMD unit stops a device without a domain in silence, in 10.2 too.
        let reported = settled() > before;
        ok &= amd || step("that was reported too", reported);
        // No driver has this device, as one that the firmware left running. It goes on until it is turned off.
        ok &= amd || step("turned off when it goes on", goes_on(device, &edu, target) && holds(target, 0x11));
    }
    ok &= pci::test_bus_master(device, false).is_some();
    // The pages stay with the test: without an IOMMU nothing proves that the device is done.
    ok.then_some(protected)
}
