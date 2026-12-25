// SPDX-License-Identifier: MIT OR Apache-2.0

//! The IOMMUs that are on, and what each device reaches through them (ADR-0062, step 2).
//!
//! From [`start`] on a device behind such a unit reaches nothing, until its driver has buffers and
//! turns on bus mastering. Lock order: the PCI registry, the DMA buffers, then [`ACTIVE`].

use super::domain::{Domain, Memory, PAGE, Span};
use super::intel::{self, Error, Features, Fault, Registers, Setup, Source, Unit as Hardware};
use super::routes::{self, Address, Place};
use super::tables::{Range, Unit};
use super::{FOUND, Vendor};
use crate::arch::pci::Detach;
use crate::mm::{self, MapFlags, frame};
use crate::sync::Mutex;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

const USB: u32 = 0x0c_0330;
/// How often stopped accesses are looked for.
const LOOK_MS: u64 = 500;
/// Lines about stopped accesses in the log, for all devices together.
const LINES: u64 = 20;
/// A device that has been stopped at this many looks loses its driver.
const LOOKS: u32 = 20;

/// What a unit does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off(&'static str),
    On,
}

/// The unit's registers, mapped for good.
#[derive(Clone, Copy)]
struct Mapped {
    base: usize,
    answer: usize,
}

impl Registers for Mapped {
    fn read32(&self, at: u64) -> u32 {
        // SAFETY: `Features::new` has checked that the registers in use are within the mapped size.
        unsafe { core::ptr::without_provenance::<u32>(self.base + at as usize).read_volatile() }
    }

    fn write32(&mut self, at: u64, value: u32) {
        // Tables and commands in memory go before what tells the unit to read them.
        core::sync::atomic::fence(Ordering::SeqCst);
        // SAFETY: as above, and only the kernel has these registers mapped.
        unsafe { core::ptr::without_provenance_mut::<u32>(self.base + at as usize).write_volatile(value) }
    }

    fn read64(&self, at: u64) -> u64 {
        // SAFETY: as above.
        unsafe { core::ptr::without_provenance::<u64>(self.base + at as usize).read_volatile() }
    }

    fn write64(&mut self, at: u64, value: u64) {
        core::sync::atomic::fence(Ordering::SeqCst);
        // SAFETY: as above.
        unsafe { core::ptr::without_provenance_mut::<u64>(self.base + at as usize).write_volatile(value) }
    }

    fn answer(&self) -> u32 {
        // SAFETY: four bytes in a page that belongs to the units for good.
        unsafe { core::ptr::without_provenance::<u32>(self.answer).read_volatile() }
    }

    fn now_ns(&self) -> u64 {
        // This can wait with interrupts off: other cores must not wait for us meanwhile.
        crate::arch::smp_poll();
        crate::arch::monotonic_ns()
    }
}

/// Pages that the units read, all of them together.
static PAGES: AtomicU64 = AtomicU64::new(0);

/// Tables in ordinary memory.
#[derive(Clone, Copy)]
struct Pages {
    /// The unit does not see the CPU's caches.
    flush: bool,
}

impl Pages {
    fn flush(&self, at: usize) {
        if self.flush {
            // SAFETY: writes a cache line of a mapped page back. Every CPU with an IOMMU has it.
            unsafe { core::arch::asm!("clflush [{}]", in(reg) at, options(nostack, preserves_flags)) };
        }
    }
}

impl Memory for Pages {
    fn page(&mut self) -> Option<u64> {
        let page = frame::alloc()?.into_raw();
        PAGES.fetch_add(1, Ordering::Relaxed);
        for line in (0..PAGE).step_by(64) {
            self.flush(mm::phys_to_virt(page + line) as usize);
        }
        Some(page)
    }

    fn free(&mut self, page: u64) {
        PAGES.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: from `page`, and the unit has confirmed that it does not use it.
        unsafe { frame::free_raw(page, 0) };
    }

    fn read(&self, entry: u64) -> u64 {
        // SAFETY: an entry in a page from `page`. The unit does not write there.
        unsafe { (mm::phys_to_virt(entry) as *const u64).read_volatile() }
    }

    fn write(&mut self, entry: u64, value: u64) {
        let at = mm::phys_to_virt(entry) as *mut u64;
        // SAFETY: as in `read`. In one piece, so that the unit never sees half of it.
        unsafe { at.write_volatile(value) };
        self.flush(at as usize);
    }
}

struct Running {
    registers: Mapped,
    features: Features,
    unit: Hardware,
    pages: Pages,
}

/// What one device reaches, until the unit has confirmed that it is gone.
struct Live {
    device: Address,
    unit: usize,
    number: u16,
    domain: Domain,
    /// It has been given to the unit, at least for some of the device's numbers.
    attached: bool,
    /// Only the firmware's own ranges: no driver has the device.
    firmware: bool,
}

struct Active {
    /// By the order in the firmware's table. `None` is off.
    units: Vec<Option<Running>>,
    states: Vec<State>,
    /// Every device from the PCI scan behind a unit that is on.
    devices: Vec<Seat>,
    live: Vec<Live>,
}

struct Seat {
    device: Address,
    unit: usize,
    sources: Vec<u16>,
    /// The firmware's ranges, not for USB controllers: the kernel takes those from the firmware.
    reserved: Vec<Span>,
    /// A virtual device that goes past the unit: it takes physical addresses.
    passes: bool,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
/// Accesses that were stopped. A device that goes on counts once a look.
static STOPPED: AtomicU64 = AtomicU64::new(0);

/// Turn the units on. Runs once, when the PCI devices are known and before the first driver.
pub fn start(asked_off: bool) {
    let Some((units, ranges, why)) = super::with(|found| {
        let why = if asked_off {
            Some("iommu=off")
        } else if found.vendor == Vendor::Amd {
            Some("AMD not used yet")
        } else if found.opt_out {
            Some("firmware asks for it")
        } else {
            None
        };
        (found.units.len(), found.ranges.len(), why)
    }) else {
        return;
    };
    let mut active = Active { units: Vec::new(), states: Vec::new(), devices: Vec::new(), live: Vec::new() };
    let places = crate::arch::pci::places();
    if active.units.try_reserve_exact(units).is_err() || active.states.try_reserve_exact(units).is_err() {
        return;
    }
    let answers = frame::alloc().map(|page| page.into_raw());
    // Nothing else changes what was found, and nobody waits for it at this point of the start.
    let found = FOUND.lock();
    let Some(found) = found.as_ref() else { return };
    for (index, (unit, registers)) in found.units.iter().enumerate() {
        let result = match (why, &places, registers, answers) {
            (Some(why), ..) => Err(why),
            (_, None, ..) | (.., None) => Err("no memory"),
            (_, _, None, _) => Err("registers not read"),
            (_, Some(places), Some(registers), Some(answers)) => {
                if routes::only_graphics(unit, places) {
                    Err("graphics only")
                } else {
                    turn_on(unit, registers.features, answers + index as u64 * 64)
                }
            }
        };
        active.states.push(match result {
            Ok(_) => State::On,
            Err(why) => State::Off(why),
        });
        active.units.push(result.ok());
    }
    if let Some(places) = &places
        && active.units.iter().any(Option::is_some)
    {
        let units: &[(Unit, _)] = &found.units;
        active.seat(units, places, &found.ranges);
    }
    let on = active.units.iter().flatten().count();
    for (index, state) in active.states.iter().enumerate() {
        if let State::Off(why) = state {
            crate::println!("IOMMU: unit {index} is off: {why}");
        }
    }
    crate::println!("IOMMU: {on} of {units} unit(s) on, {} device(s) behind them, {ranges} reserved range(s)", active.devices.len());
    if on == 0 {
        if let Some(page) = answers {
            // SAFETY: allocated above. A unit that did not start has been stopped.
            unsafe { frame::free_raw(page, 0) };
        }
    } else {
        PAGES.fetch_add(1, Ordering::Relaxed);
    }
    *ACTIVE.lock() = Some(active);
    if on != 0 && crate::sched::spawn("iommu", watch).is_err() {
        crate::println!("IOMMU: no thread to report stopped accesses");
    }
}

fn turn_on(unit: &Unit, [cap, ecap]: [u64; 2], answer: u64) -> Result<Running, &'static str> {
    let why = |error| match error {
        Error::Unsupported(why) => why,
        Error::Timeout => "did not answer",
        Error::Queue => "refused its commands",
        Error::Memory => "no memory",
    };
    let features = Features::new(cap, ecap, unit.size).map_err(why)?;
    let base = mm::map_phys(unit.base, unit.size, MapFlags::MMIO).map_err(|_| "registers cannot be mapped")?;
    let mut registers = Mapped { base: base as usize, answer: mm::phys_to_virt(answer) as usize };
    let mut pages = Pages { flush: !features.coherent };
    let root = pages.page().ok_or("no memory")?;
    let Some(queue) = pages.page() else {
        pages.free(root);
        return Err("no memory");
    };
    match Hardware::start(&mut registers, &mut pages, features, Setup { root, queue, answer }) {
        Ok(unit) => Ok(Running { registers, features, unit, pages }),
        Err(error) => {
            // Its devices work as without it. If it does not even stop, the pages stay its own.
            if intel::stop(&mut registers).is_ok() {
                pages.free(root);
                pages.free(queue);
            }
            Err(why(error))
        }
    }
}

/// Memory that the firmware may keep for a device: never the kernel's or a program's.
fn firmware_memory(range: &Range) -> bool {
    use crate::limine::{MEMMAP_BAD_MEMORY, MEMMAP_FRAMEBUFFER, MEMMAP_RESERVED};
    const NVS: u64 = 3;
    crate::limine::memmap().iter().all(|entry| {
        matches!(entry.kind, MEMMAP_RESERVED | NVS | MEMMAP_BAD_MEMORY | MEMMAP_FRAMEBUFFER)
            || range.end <= entry.base
            || entry.base.saturating_add(entry.length) <= range.base
    })
}

impl Active {
    /// Note which unit each device is behind, and let those with ranges of the firmware reach them.
    fn seat(&mut self, units: &[(Unit, Option<super::Registers>)], places: &[Place], ranges: &[Range]) {
        let mut plain = Vec::new();
        if plain.try_reserve_exact(units.len()).is_err() || self.devices.try_reserve_exact(places.len()).is_err() {
            // Drivers get physical addresses then, and their devices stay blocked.
            crate::println!("IOMMU: no memory for the list of devices, so none of them works");
            return;
        }
        plain.extend(units.iter().map(|(unit, _)| unit.clone()));
        let usable = ranges.iter().filter(|range| firmware_memory(range)).count();
        crate::skipped::note("IOMMU reserved ranges used", ranges.len() as u64, usable as u64, "in ordinary memory");
        let mut outside = 0;
        for place in places {
            let Some(unit) = routes::unit(&plain, places, place.address) else {
                outside += 1;
                continue;
            };
            if self.units[unit].is_none() {
                continue;
            }
            let Some(sources) = routes::sources(places, place.address) else {
                // Its driver gets physical addresses, which reach nothing.
                let (s, b, d, f) = place.address;
                crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} stays blocked: its way to memory is not clear");
                continue;
            };
            let mut reserved = Vec::new();
            let mine = ranges.iter().filter(|range| {
                firmware_memory(range)
                    && range.devices.iter().any(|scope| routes::means(places, range.segment, scope, place.address))
            });
            for range in mine {
                if reserved.try_reserve(1).is_ok() {
                    reserved.push(Span { base: range.base, end: range.end });
                }
            }
            let seat = Seat { device: place.address, unit, sources, reserved, passes: false };
            let count = seat.reserved.len();
            let opened = count != 0 && self.open(&seat, true).is_some();
            let usb = place.class == USB;
            self.devices.push(Seat { reserved: if usb { Vec::new() } else { seat.reserved }, ..seat });
            if count != 0 {
                let done = opened && self.attach(place.address);
                let (s, b, d, f) = place.address;
                crate::println!(
                    "IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} {} the {count} range(s) that the firmware reserved for it",
                    if done { "reaches" } else { "does not reach" },
                );
            }
        }
        crate::skipped::note("Devices behind an IOMMU", places.len() as u64, (places.len() - outside) as u64, "no unit for them");
    }

    /// A new domain, with the ranges of the firmware's that the device keeps.
    fn open(&mut self, seat: &Seat, firmware: bool) -> Option<usize> {
        let running = self.units[seat.unit].as_mut()?;
        let taken = |number| self.live.iter().any(|live| live.unit == seat.unit && live.number == number);
        let number = (1..=running.features.last_domain).find(|&number| !taken(number))?;
        self.live.try_reserve(1).ok()?;
        let mut domain = Domain::new(&mut running.pages, running.features.levels)?;
        for span in &seat.reserved {
            // Two ranges of the firmware's can overlap: what is there already is the same.
            for page in (span.base..span.end).step_by(PAGE as usize) {
                match domain.map(&mut running.pages, page, page, PAGE) {
                    Ok(()) | Err(super::domain::Error::Taken) => {}
                    Err(_) => {
                        domain.free(&mut running.pages);
                        return None;
                    }
                }
            }
        }
        let live = Live { device: seat.device, unit: seat.unit, number, domain, attached: false, firmware };
        self.live.push(live);
        Some(self.live.len() - 1)
    }

    fn attach(&mut self, device: Address) -> bool {
        let Some(at) = self.live.iter().position(|live| live.device == device) else {
            // Nothing was given to it, so it stays blocked.
            return true;
        };
        if self.live[at].attached {
            return true;
        }
        let Some(seat) = self.devices.iter().find(|seat| seat.device == device) else { return false };
        // Devices behind an older bridge arrive with the same number: one of them at a time.
        let taken = self.live.iter().filter(|live| live.attached && live.unit == seat.unit).any(|live| {
            let other = self.devices.iter().find(|other| other.device == live.device);
            other.is_none_or(|other| other.sources.iter().any(|source| seat.sources.contains(source)))
        });
        let Some(running) = self.units[seat.unit].as_mut().filter(|_| !taken) else { return false };
        let live = &mut self.live[at];
        // First, so that `detach` also takes back what only came half the way.
        live.attached = true;
        let done = seat.sources.iter().all(|&source| {
            running.unit.attach(&mut running.registers, &mut running.pages, Source(source), &live.domain, live.number).is_ok()
        });
        if !done {
            self.detach(device);
        }
        done
    }

    fn detach(&mut self, device: Address) -> Detach {
        let Some(at) = self.live.iter().position(|live| live.device == device) else {
            return Detach::Unprotected;
        };
        let live = &self.live[at];
        let Some(running) = self.units[live.unit].as_mut() else { return Detach::Failed };
        let seat = self.devices.iter().find(|seat| seat.device == device && live.attached);
        for &source in seat.map_or(&[][..], |seat| &seat.sources) {
            let result = running.unit.detach(&mut running.registers, &mut running.pages, Source(source), live.number);
            if let Err(error) = result {
                let (s, b, d, f) = device;
                crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} not confirmed as detached: {error:?}");
                return Detach::Failed;
            }
        }
        self.live.swap_remove(at).domain.free(&mut running.pages);
        Detach::Confirmed
    }
}

/// The address by which a device is to reach a buffer. Without a unit before it that is the
/// physical one. `None`: it cannot have the buffer.
pub fn address(device: Address, phys: u64, bytes: u64) -> Option<u64> {
    let mut active = ACTIVE.lock();
    let Some(active) = active.as_mut() else { return Some(phys) };
    let Some(at) = active.devices.iter().position(|seat| seat.device == device) else {
        // Behind a unit that is off, or behind none.
        return Some(phys);
    };
    if active.devices[at].passes {
        return Some(phys);
    }
    // The firmware's domain ends where the driver's begins.
    if active.live.iter().any(|live| live.device == device && live.firmware) && active.detach(device) != Detach::Confirmed {
        return None;
    }
    let live = match active.live.iter().position(|live| live.device == device) {
        // Buffers come before bus mastering: the unit would have to be told about more.
        Some(live) if !active.live[live].attached => live,
        Some(_) => return None,
        None => {
            let seat = active.devices.swap_remove(at);
            let live = active.open(&seat, false);
            active.devices.push(seat);
            live?
        }
    };
    let reserved = active.devices.iter().find(|seat| seat.device == device).map(|seat| &seat.reserved[..])?;
    let live = &mut active.live[live];
    let running = active.units[live.unit].as_mut()?;
    live.domain.add(&mut running.pages, phys, bytes, reserved).ok()
}

/// Does the device see other addresses than the physical ones?
#[cfg(feature = "selftest")]
pub fn translates(device: Address) -> bool {
    ACTIVE.lock().as_ref().is_some_and(|active| active.devices.iter().any(|seat| seat.device == device && !seat.passes))
}

/// Note whether a virtual device goes past the unit that it stands behind. Before it gets buffers.
pub fn passes(device: Address, past: bool) {
    let mut active = ACTIVE.lock();
    let seat = active.as_mut().and_then(|active| active.devices.iter_mut().find(|seat| seat.device == device));
    if let Some(seat) = seat
        && core::mem::replace(&mut seat.passes, past) != past
        && past
    {
        let (s, b, d, f) = device;
        crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} is a virtual device that goes past it, so it is not protected");
    }
}

/// Let a device reach its buffers, right before it may start accesses. `false`: the unit did not
/// confirm it, and the device must not be started.
pub fn attach(device: Address) -> bool {
    ACTIVE.lock().as_mut().is_none_or(|active| active.attach(device))
}

/// Take all buffers from a device, and wait until its unit says that it reaches none.
pub fn detach(device: Address) -> Detach {
    ACTIVE.lock().as_mut().map_or(Detach::Unprotected, |active| active.detach(device))
}

/// Whether the thread that reports stopped accesses runs.
pub fn watched() -> bool {
    ACTIVE.lock().as_ref().is_some_and(|active| active.units.iter().any(Option::is_some))
}

/// What the units do, how many accesses they have stopped, and how many pages they use. `f` runs
/// under the lock and must not allocate.
pub fn status(f: impl FnOnce(&[State], u64, u64)) {
    let active = ACTIVE.lock();
    let states = active.as_ref().map_or(&[][..], |active| &active.states);
    f(states, STOPPED.load(Ordering::Relaxed), PAGES.load(Ordering::Relaxed));
}

/// Report accesses that were stopped, and end the driver of a device that goes on.
fn watch() {
    let mut looks: Vec<(Address, u32)> = Vec::new();
    let mut lines = 0;
    loop {
        crate::sched::sleep_ms(LOOK_MS);
        // One for each device and look is enough: a device that goes on would fill the log.
        let mut seen: [Option<(Address, Fault)>; 8] = [None; 8];
        if let Some(active) = ACTIVE.lock().as_mut() {
            for (index, running) in active.units.iter_mut().enumerate() {
                let Some(running) = running else { continue };
                let devices = &active.devices;
                // More than the unit had room for makes no difference here.
                running.unit.faults(&mut running.registers, |fault| {
                    let owner = devices.iter().find(|seat| seat.unit == index && seat.sources.contains(&fault.source.0));
                    let number = fault.source.0;
                    let device = owner.map_or((0, (number >> 8) as u8, (number >> 3) as u8 & 31, number as u8 & 7), |seat| seat.device);
                    let free = seen.iter_mut().find(|entry| entry.is_none_or(|(other, _)| other == device));
                    if let Some(entry @ None) = free {
                        *entry = Some((device, fault));
                    }
                });
            }
        }
        for (device, fault) in seen.into_iter().flatten() {
            STOPPED.fetch_add(1, Ordering::Relaxed);
            let (s, b, d, f) = device;
            if lines < LINES {
                lines += 1;
                crate::println!(
                    "IOMMU: stopped {s:04x}:{b:02x}:{d:02x}.{f} from {} {:#x} (reason {})",
                    if fault.write { "writing to" } else { "reading" },
                    fault.address,
                    fault.reason
                );
                if lines == LINES {
                    crate::println!("IOMMU: more stopped accesses are only counted");
                }
            }
            let count = match looks.iter_mut().find(|(other, _)| *other == device) {
                Some((_, count)) => {
                    *count += 1;
                    *count
                }
                None => {
                    if looks.try_reserve(1).is_ok() {
                        looks.push((device, 1));
                    }
                    1
                }
            };
            if count == LOOKS {
                crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} goes on, so its driver loses it");
                looks.retain(|(other, _)| *other != device);
                crate::arch::pci::retire_trespasser(device);
            }
        }
    }
}
