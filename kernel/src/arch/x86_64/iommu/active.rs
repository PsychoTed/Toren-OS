// SPDX-License-Identifier: MIT OR Apache-2.0

//! The IOMMUs that are on, and what each device reaches through them (ADR-0062, steps 2 to 4).
//!
//! From [`start`] on a device behind such a unit reaches nothing, until its driver has buffers and
//! turns on bus mastering, and it can send only the interrupt that the kernel chose for it. An
//! interrupt has the number of its vector in the units' tables: no two devices share a vector.
//! AMD's units have such a table for each device, Intel's one for all.
//! Lock order: the PCI registry, the DMA buffers, then [`ACTIVE`].

use super::domain::{Domain, Format, Memory, PAGE, Span};
use super::routes::{self, Address, Place};
use super::tables::{Range, Unit};
use super::unit::{Error, Fault, Interrupt, Registers, Source};
use super::{FOUND, Vendor, amd, intel};
use crate::acpi::MAX_IOAPICS;
use crate::arch::pci::{Detach, NotLent, Trespasser};
use crate::mm::frame::{self, Account};
use crate::mm::{self, MapFlags};
use crate::sync::Mutex;
use super::super::apic;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

const USB: u32 = 0x0c_0330;
const USB_2: u32 = 0x0c_0320;
/// How often stopped accesses are looked for.
const LOOK_MS: u64 = 500;
/// Lines about stopped accesses in the log, for all devices together.
const LINES: u64 = 20;
/// And for one device, so that one that goes on does not hide the others (DOS-377).
const LINES_EACH: u32 = 10;
/// A device that has been stopped at this many looks loses its driver, or is turned off if it has none.
const LOOKS: u32 = 20;

/// What a unit does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off(&'static str),
    /// Whether it checks interrupts too, or why not.
    On(Result<(), &'static str>),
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
pub struct Pages {
    /// The unit does not see the CPU's caches.
    flush: bool,
    /// Whom they are for: the kernel, unless a virtual machine's CPU reads them.
    account: Account,
}

impl Pages {
    /// For the tables of a virtual machine's memory.
    #[cfg(feature = "hypervisor")]
    pub fn guest() -> Self {
        Self { flush: false, account: Account::Apps }
    }

    fn flush(&self, at: usize) {
        if self.flush {
            // SAFETY: writes a cache line of a mapped page back. Every CPU with an IOMMU has it.
            unsafe { core::arch::asm!("clflush [{}]", in(reg) at, options(nostack, preserves_flags)) };
        }
    }
}

impl Memory for Pages {
    fn page(&mut self) -> Option<u64> {
        let page = frame::alloc_for(self.account)?.into_raw();
        if self.account == Account::Kernel {
            PAGES.fetch_add(1, Ordering::Relaxed);
        }
        for line in (0..PAGE).step_by(64) {
            self.flush(mm::phys_to_virt(page + line) as usize);
        }
        Some(page)
    }

    fn free(&mut self, page: u64) {
        if self.account == Account::Kernel {
            PAGES.fetch_sub(1, Ordering::Relaxed);
        }
        // SAFETY: from `page`, and the unit has confirmed that it does not use it, or the CPU has forgotten it.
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

enum Hardware {
    Intel(intel::Unit),
    Amd(amd::Unit),
}

struct Running {
    registers: Mapped,
    unit: Hardware,
    pages: Pages,
    /// Of the page tables.
    levels: u32,
    /// They can have pages of 2 MiB.
    large: bool,
    last_domain: u16,
    /// Whether it can check interrupts, or why not.
    interrupts: Result<(), &'static str>,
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
    /// Devices that are not bridges. Those with the same number can reach each other.
    groups: Vec<(Address, usize)>,
    /// The I/O APICs, in the order of the MADT, whose interrupts are checked: by which unit, and
    /// the number that they arrive with.
    chips: [Option<(usize, u16)>; MAX_IOAPICS],
}

struct Seat {
    device: Address,
    unit: usize,
    sources: Vec<u16>,
    /// The firmware's ranges, not for USB controllers: the kernel takes those from the firmware.
    reserved: Vec<Span>,
    /// A virtual device that goes past the unit: it takes physical addresses.
    passes: bool,
    /// The vector that it may send.
    interrupt: Option<u8>,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
/// Accesses that were stopped. A device that goes on counts once a look.
static STOPPED: AtomicU64 = AtomicU64::new(0);

/// Turn the units on. Runs once, when the PCI devices are known and before the first driver.
pub fn start(asked_off: bool) {
    let Some((units, ranges, why)) = super::with(|found| {
        let why = if asked_off {
            Some("iommu=off")
        } else if found.opt_out {
            Some("firmware asks for it")
        } else {
            None
        };
        (found.units.len(), found.ranges.len(), why)
    }) else {
        return;
    };
    let mut active = Active { units: Vec::new(), states: Vec::new(), devices: Vec::new(), live: Vec::new(), groups: Vec::new(), chips: [None; MAX_IOAPICS] };
    if why.is_none() {
        crate::arch::pci::guard();
    }
    let places = crate::arch::pci::places();
    if active.units.try_reserve_exact(units).is_err() || active.states.try_reserve_exact(units).is_err() {
        return;
    }
    let answers = frame::alloc().map(|page| page.into_raw());
    if why.is_none() && let Some(places) = &places {
        for place in places.iter().filter(|place| matches!(place.class, USB | USB_2)) {
            // Waits for the firmware, so nothing is locked then.
            if super::with(|found| closes(&found.units, places, &found.ranges, place.address)) == Some(true) {
                crate::arch::pci::take_from_firmware(place.address);
            }
        }
    }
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
                    let answer = answers + index as u64 * 64;
                    match found.vendor {
                        Vendor::Intel => turn_on_intel(unit, registers.features, answer),
                        Vendor::Amd => turn_on_amd(unit, registers.features[0], routes::highest(unit, places), answer),
                    }
                }
            }
        };
        active.states.push(match result {
            Ok(_) => State::On(Err("not started")),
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
    if on != 0 {
        // The pins that the kernel uses already must not be silent for longer than the change takes.
        apic::reroute(|| {
            active.check_interrupts(&found.units, found.interrupts);
            *ACTIVE.lock() = Some(active);
        });
    } else {
        *ACTIVE.lock() = Some(active);
    }
    if on != 0 && crate::sched::spawn("iommu", watch).is_err() {
        crate::println!("IOMMU: no thread to report stopped accesses");
    }
}

/// Say which devices the units do not protect from each other. Bridges are not named.
fn name_groups(units: &[Unit], places: &[Place]) -> Vec<(Address, usize)> {
    let mut known = Vec::new();
    let groups = routes::groups(units, places).filter(|_| known.try_reserve_exact(places.len()).is_ok());
    let Some(groups) = groups else {
        crate::println!("IOMMU: no memory to see which devices reach each other");
        return known;
    };
    known.extend(places.iter().zip(&groups).filter(|(place, _)| place.class >> 16 != 6).map(|(place, group)| (place.address, *group)));
    let members = |group: usize| {
        let all = places.iter().zip(&groups).filter(move |(place, mine)| **mine == group && place.class >> 16 != 6);
        all.map(|(place, _)| place.address)
    };
    for group in (0..places.len()).filter(|&group| members(group).nth(1).is_some()) {
        crate::println!("IOMMU: not protected from each other: {}", Names(|| members(group)));
    }
    known
}

/// Is it known which devices this one reaches without passing an IOMMU?
pub fn knows_group(device: Address) -> bool {
    ACTIVE.lock().as_ref().is_some_and(|active| active.groups.iter().any(|known| known.0 == device))
}

/// Can two devices reach each other without passing an IOMMU, or are they the same to it? Yes if nobody knows.
pub fn together(one: Address, other: Address) -> bool {
    let active = ACTIVE.lock();
    let group = |address| active.as_ref()?.groups.iter().find(|known| known.0 == address).map(|known| known.1);
    match (group(one), group(other)) {
        (Some(one), Some(other)) => one == other,
        _ => true,
    }
}

/// Is a device checked in every way, as it should be when a virtual machine has it (ADR-0067)? If not, what is missing.
pub fn shielded(device: Address) -> Result<(), NotLent> {
    let active = ACTIVE.lock();
    let on = active.as_ref().filter(|active| active.units.iter().any(Option::is_some));
    let active = on.ok_or(NotLent::NoIommu)?;
    let seat = active.devices.iter().find(|seat| seat.device == device).ok_or(NotLent::PastIommu)?;
    if seat.passes {
        return Err(NotLent::PastIommu);
    }
    if !active.units[seat.unit].as_ref().is_some_and(Running::checks_interrupts) {
        return Err(NotLent::InterruptsUnchecked);
    }
    Ok(())
}

/// Give a card a guest's memory, each page at the guest's address, and nothing else. All or nothing.
/// It reaches the memory after [`attach`].
#[cfg(feature = "hypervisor")]
pub fn lend(device: Address, memory: &[crate::arch::pci_dma::GuestMemory]) -> Result<(), ()> {
    if shielded(device).is_err_and(NotLent::reaches_all) {
        return Err(());
    }
    let mut active = ACTIVE.lock();
    let active = active.as_mut().ok_or(())?;
    if active.live.iter().any(|live| live.device == device && live.firmware) && active.detach(device) != Detach::Confirmed {
        return Err(());
    }
    if active.live.iter().any(|live| live.device == device) {
        return Err(());
    }
    let at = active.devices.iter().position(|seat| seat.device == device).ok_or(())?;
    let seat = active.devices.swap_remove(at);
    let live = active.open(&seat, false);
    active.devices.push(seat);
    let at = live.ok_or(())?;
    let Live { unit, domain, .. } = &mut active.live[at];
    let running = active.units[*unit].as_mut().ok_or(())?;
    // A range that the firmware keeps for the card may be where the guest has memory: then this fails.
    let done = memory.iter().all(|(start, object)| {
        let mut page = 0;
        while page < object.pages() {
            let row = object.row(page);
            if domain.map(&mut running.pages, start + page * PAGE, object.frame(page), row * PAGE).is_err() {
                return false;
            }
            page += row;
        }
        true
    });
    if !done {
        // Never attached, so no unit has seen it.
        active.live.swap_remove(at).domain.free(&mut running.pages);
        return Err(());
    }
    Ok(())
}

/// The domain that a lent card has, and its unit. `None`: it has been taken from the card, which reaches nothing.
#[cfg(feature = "hypervisor")]
fn with_loan<T>(device: Address, f: impl FnOnce(&mut Running, &mut Live) -> T) -> Option<T> {
    let mut active = ACTIVE.lock();
    let active = active.as_mut()?;
    let live = active.live.iter_mut().find(|live| live.device == device && !live.firmware)?;
    Some(f(active.units[live.unit].as_mut()?, live))
}

/// Let a card with a guest's memory reach more, at the guest's address, and [`settle`] afterwards. After an error it
/// may reach none of it.
#[cfg(feature = "hypervisor")]
pub fn share(device: Address, at: u64, phys: u64, bytes: u64) -> Result<(), ()> {
    with_loan(device, |running, live| live.domain.map(&mut running.pages, at, phys, bytes)).unwrap_or(Ok(())).map_err(|_| ())
}

/// Take a range from a card with a guest's memory. It is gone when [`settle`] says so.
#[cfg(feature = "hypervisor")]
pub fn unshare(device: Address, at: u64, bytes: u64) {
    with_loan(device, |running, live| live.domain.unmap(&mut running.pages, at, bytes));
}

/// Wait until the card's unit has confirmed all that [`share`] and [`unshare`] have changed. `false`: it has not, and the
/// card may still reach what was taken.
#[cfg(feature = "hypervisor")]
pub fn settle(device: Address) -> bool {
    with_loan(device, |running, live| {
        if live.attached {
            let (registers, pages) = (&mut running.registers, &mut running.pages);
            let done = match &mut running.unit {
                Hardware::Intel(unit) => unit.refresh(registers, pages, live.number),
                Hardware::Amd(unit) => unit.refresh(registers, pages, live.number),
            };
            if done.is_err() {
                // Not said here: this can be deep in the kernel's stack. The detachment that follows is in the log.
                return false;
            }
        }
        super::domain::free_unlinked(&mut running.pages, live.domain.take_unlinked());
        true
    }).unwrap_or(true)
}

/// Addresses in one line, the first few of them.
struct Names<F>(F);

impl<I: Iterator<Item = Address>, F: Fn() -> I> core::fmt::Display for Names<F> {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        const SHOWN: usize = 6;
        for (at, (s, b, d, f)) in self.0().take(SHOWN).enumerate() {
            write!(out, "{}{s:04x}:{b:02x}:{d:02x}.{f}", if at == 0 { "" } else { ", " })?;
        }
        match self.0().skip(SHOWN).count() {
            0 => Ok(()),
            more => write!(out, " and {more} more"),
        }
    }
}

fn why(error: Error) -> &'static str {
    match error {
        Error::Unsupported(why) => why,
        Error::Timeout => "did not answer",
        Error::Queue => "refused its commands",
        Error::Memory => "no memory",
        Error::Stuck => "cannot be turned off",
    }
}

fn map(unit: &Unit, answer: u64) -> Result<Mapped, &'static str> {
    let base = mm::map_phys(unit.base, unit.size, MapFlags::MMIO).map_err(|_| "registers cannot be mapped")?;
    Ok(Mapped { base: base as usize, answer: mm::phys_to_virt(answer) as usize })
}

fn turn_on_intel(unit: &Unit, [cap, ecap]: [u64; 2], answer: u64) -> Result<Running, &'static str> {
    let features = intel::Features::new(cap, ecap, unit.size).map_err(why)?;
    let mut registers = map(unit, answer)?;
    let mut pages = Pages { flush: !features.coherent, account: Account::Kernel };
    let root = pages.page().ok_or("no memory")?;
    let Some(queue) = pages.page() else {
        pages.free(root);
        return Err("no memory");
    };
    match intel::Unit::start(&mut registers, &mut pages, features, intel::Setup { root, queue, answer }) {
        Ok(unit) => Ok(Running {
            registers,
            unit: Hardware::Intel(unit),
            pages,
            levels: features.levels,
            large: features.large,
            last_domain: features.last_domain,
            interrupts: features.interrupts,
        }),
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

/// `highest`: the highest number that a device behind the unit arrives with.
fn turn_on_amd(unit: &Unit, features: u64, highest: u16, answer: u64) -> Result<Running, &'static str> {
    let mut registers = map(unit, answer)?;
    // Whole buses, and a size that memory comes in. At most 2 MiB.
    let order = ((u32::from(highest) | 0xff) / amd::DEVICES_A_PAGE + 1).next_power_of_two().ilog2();
    // The unit sees the CPU's caches when it reads its tables, unless it is told not to.
    let mut pages = Pages { flush: false, account: Account::Kernel };
    let devices = frame::alloc_block(order as usize).ok_or("no memory")?.into_raw();
    let rings = [pages.page(), pages.page()];
    let result = match rings {
        [Some(commands), Some(events)] => {
            let setup = amd::Setup { devices, pages: 1 << order, commands, events, answer };
            amd::Unit::start(&mut registers, &mut pages, features, &unit.amd, setup)
        }
        _ => Err(Error::Memory),
    };
    match result {
        Ok(unit) => {
            PAGES.fetch_add(1 << order, Ordering::Relaxed);
            // The least number of levels there is, and domains of 16 bits, in every unit.
            Ok(Running { registers, unit: Hardware::Amd(unit), pages, levels: 3, large: true, last_domain: u16::MAX, interrupts: Ok(()) })
        }
        Err(error) => {
            // As for Intel's.
            if amd::stop(&mut registers).is_ok() {
                rings.into_iter().flatten().for_each(|page| pages.free(page));
                // SAFETY: allocated above, and the unit has stopped.
                unsafe { frame::free_raw(devices, order as usize) };
            }
            Err(why(error))
        }
    }
}

impl Running {
    fn format(&self) -> Format {
        match self.unit {
            Hardware::Intel(_) => Format::Intel,
            Hardware::Amd(_) => Format::Amd,
        }
    }

    fn attach(&mut self, source: Source, domain: &Domain, number: u16) -> Result<(), Error> {
        let (registers, pages) = (&mut self.registers, &mut self.pages);
        match &mut self.unit {
            Hardware::Intel(unit) => unit.attach(registers, pages, source, domain, number),
            Hardware::Amd(unit) => unit.attach(registers, pages, source, domain, number),
        }
    }

    fn detach(&mut self, source: Source, number: u16) -> Result<(), Error> {
        let (registers, pages) = (&mut self.registers, &mut self.pages);
        match &mut self.unit {
            Hardware::Intel(unit) => unit.detach(registers, pages, source, number),
            Hardware::Amd(unit) => unit.detach(registers, pages, source, number),
        }
    }

    fn check_interrupts(&mut self) -> Result<(), &'static str> {
        let unit = match &mut self.unit {
            Hardware::Intel(unit) => unit,
            Hardware::Amd(unit) => return unit.check_interrupts(&mut self.registers, &mut self.pages).map_err(why),
        };
        let table = self.pages.page().ok_or("no memory")?;
        unit.check_interrupts(&mut self.registers, &mut self.pages, table).map_err(|error| {
            // Otherwise the unit may still read it.
            if error != Error::Stuck {
                self.pages.free(table);
            }
            why(error)
        })
    }

    fn checks_interrupts(&self) -> bool {
        match &self.unit {
            Hardware::Intel(unit) => unit.checks_interrupts(),
            Hardware::Amd(unit) => unit.checks_interrupts(),
        }
    }

    /// Let a device send an interrupt, with any of its numbers. The entry has the vector's.
    fn allow(&mut self, sources: &[u16], vector: u8, cpu: u8, level: bool) -> bool {
        let (registers, pages) = (&mut self.registers, &mut self.pages);
        let interrupt = Interrupt { vector, cpu, level, from: routes::senders(sources) };
        match &mut self.unit {
            Hardware::Intel(unit) => unit.allow(registers, pages, vector, interrupt).is_ok(),
            Hardware::Amd(unit) => {
                sources.iter().all(|&source| unit.allow(registers, pages, Source(source), interrupt).is_ok())
            }
        }
    }

    fn disallow(&mut self, sources: &[u16], vector: u8) -> Result<(), Error> {
        let (registers, pages) = (&mut self.registers, &mut self.pages);
        match &mut self.unit {
            Hardware::Intel(unit) => unit.disallow(registers, pages, vector),
            Hardware::Amd(unit) => {
                sources.iter().try_for_each(|&source| unit.disallow(registers, pages, Source(source), vector))
            }
        }
    }

    fn faults(&mut self, report: impl FnMut(Fault)) {
        // More than the unit had room for makes no difference here.
        match &mut self.unit {
            Hardware::Intel(unit) => unit.faults(&mut self.registers, report),
            Hardware::Amd(unit) => unit.faults(&mut self.registers, &mut self.pages, report),
        };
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

/// Is a device about to lose its memory? The firmware may still run a USB controller, for a keyboard in its
/// menus. One that keeps a range of the firmware's goes on working until a driver takes it.
fn closes(units: &[(Unit, Option<super::Registers>)], places: &[Place], ranges: &[Range], address: Address) -> bool {
    units.iter().any(|(unit, registers)| {
        registers.is_some() && !routes::only_graphics(unit, places)
            && routes::unit(core::slice::from_ref(unit), places, address).is_some()
    }) && !ranges.iter().any(|range| firmware_memory(range) && routes::keeps(range, places, address))
}

impl Active {
    /// Let the units check interrupts too, those that can. No driver has one yet, and the I/O APICs'
    /// pins are off. `offered`: the firmware's table says that the computer can do it.
    fn check_interrupts(&mut self, units: &[(Unit, Option<super::Registers>)], offered: bool) {
        let acpi = crate::acpi::info();
        let chips = &acpi.ioapic_ids[..acpi.ioapic_count];
        let find = |id: u8| {
            let mut all = units.iter().enumerate().flat_map(|(index, (unit, _))| unit.chips.iter().map(move |chip| (index, chip)));
            all.find(|(_, chip)| chip.0 == id).map(|(index, chip)| (index, chip.1))
        };
        // Its unit would stop such an I/O APIC, and nobody knows which unit that is.
        let known = chips.iter().all(|&id| find(id).is_some());
        for (index, running) in self.units.iter_mut().enumerate() {
            let Some(running) = running else { continue };
            let result = if !offered {
                Err("not offered by the firmware")
            } else if !known {
                Err("an I/O APIC has no unit")
            } else {
                running.interrupts.and_then(|()| running.check_interrupts())
            };
            if let Err(why) = result {
                crate::println!("IOMMU: unit {index} does not check interrupts: {why}");
            }
            self.states[index] = State::On(result);
        }
        let units = &self.units;
        let checks = |unit: usize| units[unit].as_ref().is_some_and(Running::checks_interrupts);
        for (chip, &id) in self.chips.iter_mut().zip(chips) {
            *chip = find(id).filter(|&(unit, _)| checks(unit));
        }
    }

    /// Note which unit each device is behind, and let those with ranges of the firmware reach them.
    fn seat(&mut self, units: &[(Unit, Option<super::Registers>)], places: &[Place], ranges: &[Range]) {
        let mut plain = Vec::new();
        if plain.try_reserve_exact(units.len()).is_err() || self.devices.try_reserve_exact(places.len()).is_err() {
            // Drivers get physical addresses then, and their devices stay blocked.
            crate::println!("IOMMU: no memory for the list of devices, so none of them works");
            return;
        }
        plain.extend(units.iter().map(|(unit, _)| unit.clone()));
        self.groups = name_groups(&plain, places);
        let usable = ranges.iter().filter(|range| firmware_memory(range)).count();
        crate::skipped::note("IOMMU reserved ranges used", ranges.len() as u64, usable as u64, "in ordinary memory");
        let mut outside = 0;
        for place in places {
            let Some(unit) = routes::unit(&plain, places, place.address) else {
                // Bridges reach no memory for themselves, and AMD's table leaves out the unit's own function.
                if place.class >> 16 != 6 && place.class >> 8 != 0x0806 {
                    let (s, b, d, f) = place.address;
                    crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} is behind no unit");
                    outside += 1;
                }
                continue;
            };
            if self.units[unit].is_none() {
                continue;
            }
            let Some(sources) = routes::sources(&plain[unit], places, place.address) else {
                // Its driver gets physical addresses, which reach nothing.
                let (s, b, d, f) = place.address;
                crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} stays blocked: its way to memory is not clear");
                continue;
            };
            let mut reserved = Vec::new();
            let mine = ranges.iter().filter(|range| firmware_memory(range) && routes::keeps(range, places, place.address));
            for range in mine {
                if reserved.try_reserve(1).is_ok() {
                    reserved.push(Span { base: range.base, end: range.end });
                }
            }
            let seat = Seat { device: place.address, unit, sources, reserved, passes: false, interrupt: None };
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
        let number = (1..=running.last_domain).find(|&number| !taken(number))?;
        self.live.try_reserve(1).ok()?;
        let format = running.format();
        let mut domain = Domain::new(&mut running.pages, format, running.levels, running.large)?;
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
            running.attach(Source(source), &live.domain, live.number).is_ok()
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
            if let Err(error) = running.detach(Source(source), live.number) {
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

/// What a device is to write, and where, to send an interrupt: `old` gives the vector and the CPU, and
/// is the answer itself if nothing checks the device's interrupts. `None`: it cannot have one.
pub fn message(device: Address, old: (u64, u16)) -> Option<(u64, u16)> {
    let mut active = ACTIVE.lock();
    let Some(Active { units, devices, .. }) = active.as_mut() else { return Some(old) };
    let Some(seat) = devices.iter_mut().find(|seat| seat.device == device) else { return Some(old) };
    let Some(running) = units[seat.unit].as_mut().filter(|running| running.checks_interrupts()) else {
        return Some(old);
    };
    let vector = old.1 as u8;
    // First, so that `silence` also takes back what only came half the way.
    seat.interrupt = Some(vector);
    let new = match running.format() {
        // Section 5.1.2.2. The data is not used.
        Format::Intel => (0xfee0_0010 | u64::from(vector) << 5, 0),
        // AMD's takes the entry's number from the vector's place (section 2.2.5).
        _ => old,
    };
    running.allow(&seat.sources, vector, (old.0 >> 12) as u8, false).then_some(new)
}

/// Take a device's interrupt from it.
pub fn silence(device: Address) {
    let mut active = ACTIVE.lock();
    let Some(Active { units, devices, .. }) = active.as_mut() else { return };
    let Some(seat) = devices.iter_mut().find(|seat| seat.device == device) else { return };
    if let Some(vector) = seat.interrupt.take()
        && let Some(running) = units[seat.unit].as_mut()
        && let Err(error) = running.disallow(&seat.sources, vector)
    {
        // The vector stays with the device until reboot, and nobody listens to it.
        let (s, b, d, f) = device;
        crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} may still send its interrupt: {error:?}");
    }
}

/// The high half of the entry of an I/O APIC's pin that sends `vector` to `cpu`. `None`: it cannot.
pub fn pin(chip: usize, vector: u8, level: bool, cpu: u32) -> Option<u32> {
    let mut active = ACTIVE.lock();
    let checked = active.as_mut().and_then(|active| {
        let (unit, source) = active.chips.get(chip).copied()??;
        Some((active.units[unit].as_mut()?, source))
    });
    let Some((running, source)) = checked else { return Some(cpu << 24) };
    let high = match running.format() {
        // Section 5.1.5.1.
        Format::Intel => u32::from(vector) << 17 | 1 << 16,
        _ => cpu << 24,
    };
    running.allow(&[source], vector, u8::try_from(cpu).ok()?, level).then_some(high)
}

/// Must the kernel tell an I/O APIC itself that an interrupt that goes by level has been handled?
/// The CPU's own message does not always reach it when AMD's units have rewritten the interrupt.
pub fn ends_by_hand(chip: usize) -> bool {
    let active = ACTIVE.lock();
    let unit = active.as_ref().and_then(|active| active.units[active.chips.get(chip).copied()??.0].as_ref());
    unit.is_some_and(|running| running.format() == Format::Amd)
}

/// Are the device's interrupts checked, and does its unit use AMD's format?
#[cfg(feature = "selftest")]
pub fn checks(device: Address) -> (bool, bool) {
    let active = ACTIVE.lock();
    let unit = active.as_ref().and_then(|active| {
        let seat = active.devices.iter().find(|seat| seat.device == device)?;
        active.units[seat.unit].as_ref()
    });
    unit.map_or((false, false), |running| (running.checks_interrupts(), running.format() == Format::Amd))
}

/// Another device behind the same unit.
#[cfg(feature = "selftest")]
pub fn neighbour(device: Address) -> Option<Address> {
    let active = ACTIVE.lock();
    let devices = &active.as_ref()?.devices;
    let unit = devices.iter().find(|seat| seat.device == device)?.unit;
    devices.iter().find(|seat| seat.unit == unit && seat.device != device).map(|seat| seat.device)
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

/// Report accesses that were stopped, and stop a device that goes on.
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
                running.faults(|fault| {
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
            let count = match looks.iter_mut().find(|(other, _)| *other == device) {
                Some((_, count)) => {
                    *count = count.wrapping_add(1);
                    *count
                }
                None => {
                    if looks.try_reserve(1).is_ok() {
                        looks.push((device, 1));
                    }
                    1
                }
            };
            if lines < LINES && count <= LINES_EACH {
                lines += 1;
                if fault.interrupt {
                    crate::println!(
                        "IOMMU: stopped {s:04x}:{b:02x}:{d:02x}.{f} from sending an interrupt (reason {})",
                        fault.reason
                    );
                } else {
                    crate::println!(
                        "IOMMU: stopped {s:04x}:{b:02x}:{d:02x}.{f} from {} {:#x} (reason {})",
                        if fault.write { "writing to" } else { "reading" },
                        fault.address,
                        fault.reason
                    );
                }
                if lines == LINES {
                    crate::println!("IOMMU: more stopped accesses are only counted");
                } else if count == LINES_EACH {
                    crate::println!("IOMMU: more stopped accesses of {s:04x}:{b:02x}:{d:02x}.{f} are only counted");
                }
            }
            if count % LOOKS == 0 {
                let done = match crate::arch::pci::stop_trespasser(device) {
                    Trespasser::Retired => "so its driver lost it",
                    Trespasser::TurnedOff => "and no driver has it, so it was turned off",
                    // It may get a driver later, so it is looked at again, but said once.
                    Trespasser::Left if count == LOOKS => "and is only stopped",
                    Trespasser::Left => continue,
                };
                crate::println!("IOMMU: {s:04x}:{b:02x}:{d:02x}.{f} went on, {done}");
            }
        }
    }
}
