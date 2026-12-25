// SPDX-License-Identifier: MIT OR Apache-2.0

//! One Intel IOMMU (VT-d specification 5.20, legacy mode): turning it on, saying which domain a
//! device has, and having it confirm that it has forgotten one (ADR-0062). Pure logic: the
//! registers are behind [`Registers`], and `tools/kernel-host-tests` runs the tests on a model.

use super::domain::{Domain, Memory, PAGE};
use super::routes::Senders;

/// Registers, section 11.4.
const GCMD: u64 = 0x18;
const GSTS: u64 = 0x1c;
const RTADDR: u64 = 0x20;
const FSTS: u64 = 0x34;
const FECTL: u64 = 0x38;
const IQH: u64 = 0x80;
const IQT: u64 = 0x88;
const IQA: u64 = 0x90;
const IRTA: u64 = 0xb8;

const TRANSLATE: u32 = 1 << 31;
const SET_ROOT: u32 = 1 << 30;
const QUEUE: u32 = 1 << 26;
const INTERRUPTS: u32 = 1 << 25;
const SET_INTERRUPTS: u32 = 1 << 24;
/// Let interrupts of the old format through, unchecked.
const OLD_FORMAT: u32 = 1 << 23;
/// The bits of `GSTS` that tell what is on. The others are for commands that happen once.
const LASTING: u32 = 0x96ff_ffff;

const FAULT_OVERFLOW: u32 = 1;
const FAULT_PENDING: u32 = 1 << 1;
/// The queue has stopped: bad command, bad answer from a device, or none from it.
const QUEUE_ERRORS: u32 = 0b111 << 4;

/// Commands of 16 bytes in the queue's page.
const COMMANDS: u64 = PAGE / 16;

/// How long the unit has for any one thing. It takes microseconds.
pub const PATIENCE_NS: u64 = 100_000_000;

/// The unit's registers, and what else touches the world.
pub trait Registers {
    fn read32(&self, at: u64) -> u32;
    fn write32(&mut self, at: u64, value: u32);
    fn read64(&self, at: u64) -> u64;
    fn write64(&mut self, at: u64, value: u64);
    /// The number that the unit last wrote to [`Setup::answer`].
    fn answer(&self) -> u32;
    fn now_ns(&self) -> u64;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// The unit cannot do what is needed, so it is left off.
    Unsupported(&'static str),
    /// No answer in time. What the unit still remembers is unknown.
    Timeout,
    /// It refused a command or stopped its queue.
    Queue,
    Memory,
    /// Something that failed cannot be turned off either.
    Stuck,
}

/// What `CAP_REG` and `ECAP_REG` say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Features {
    /// Of the page tables: 3 if it can, since that saves a page for each device.
    pub levels: u32,
    /// Domain numbers go from 1 up to this one. 0 is not used: some units reserve it.
    pub last_domain: u16,
    /// The unit sees the CPU's caches when it reads its tables.
    pub coherent: bool,
    /// Whether it can check interrupts, or why not.
    pub interrupts: Result<(), &'static str>,
    /// Where the fault registers are and how many.
    faults: (u64, u32),
}

impl Features {
    /// `size` is that of the unit's registers.
    pub fn new(cap: u64, ecap: u64, size: u64) -> Result<Features, Error> {
        if ecap & 1 << 1 == 0 {
            return Err(Error::Unsupported("no command queue"));
        }
        let levels = if cap & 1 << 9 != 0 {
            3
        } else if cap & 1 << 10 != 0 {
            4
        } else {
            return Err(Error::Unsupported("no 39-bit or 48-bit tables"));
        };
        let domain_bits = 4 + 2 * (cap & 7) as u32;
        let first = (cap >> 24 & 0x3ff) * 16;
        let count = (cap >> 40 & 0xff) as u32 + 1;
        if domain_bits > 16 || first + u64::from(count) * 16 > size {
            return Err(Error::Unsupported("reserved values in its registers"));
        }
        Ok(Features {
            levels,
            last_domain: ((1u32 << domain_bits) - 1) as u16,
            coherent: ecap & 1 != 0,
            interrupts: if ecap & 1 << 3 == 0 {
                Err("the unit cannot check them")
            } else if ecap & 1 << 61 != 0 {
                // Toren's CPUs take 8-bit numbers (xAPIC).
                Err("the unit wants x2APIC")
            } else {
                Ok(())
            },
            faults: (first, count),
        })
    }
}

/// How many interrupts a unit's table has room for: a page.
const ENTRIES: u64 = PAGE / 16;

/// An interrupt that a device may send.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Interrupt {
    pub vector: u8,
    /// The CPU's local APIC.
    pub cpu: u8,
    pub level: bool,
    pub from: Senders,
}

impl Interrupt {
    /// Section 9.9: the low half with the "present" bit, and the high one with who may send it.
    fn entry(self) -> [u64; 2] {
        let from = match self.from {
            Senders::One(source) => 0b01 << 18 | u64::from(source),
            Senders::Buses(first, last) => 0b10 << 18 | u64::from(first) << 8 | u64::from(last),
        };
        [u64::from(self.cpu) << 40 | u64::from(self.vector) << 16 | u64::from(self.level) << 4 | 1, from]
    }
}

/// Pages for a unit. Physical addresses.
#[derive(Clone, Copy)]
pub struct Setup {
    /// A page with zeros: a table where no bus has a device that may do anything.
    pub root: u64,
    pub queue: u64,
    /// Four bytes in memory that the unit writes its answers to.
    pub answer: u64,
}

pub struct Unit {
    setup: Setup,
    features: Features,
    tail: u64,
    asked: u32,
    /// The table of interrupts, once they are checked.
    interrupts: Option<u64>,
}

/// A device: its bus, and device and function in one byte.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Source(pub u16);

impl Unit {
    /// Turn it on, with every device blocked. After an error it must be [stopped](stop).
    pub fn start(
        registers: &mut impl Registers, memory: &mut impl Memory, features: Features, setup: Setup,
    ) -> Result<Unit, Error> {
        // Limine leaves it off. If something else is on, its tables are not ours.
        stop(registers)?;
        clear_faults(registers, &features);
        // Faults are looked for on a timer, not by an interrupt.
        registers.write32(FECTL, 1 << 31);
        registers.write64(IQT, 0);
        registers.write64(IQA, setup.queue);
        command(registers, QUEUE, true)?;
        registers.write64(RTADDR, setup.root);
        command(registers, SET_ROOT, true)?;
        let mut unit = Unit { setup, features, tail: 0, asked: registers.answer(), interrupts: None };
        // Newer units (ESRTPS) have done this by themselves. Twice does no harm.
        unit.forget(registers, memory, &[CONTEXTS | ALL, ADDRESSES | ALL | DRAIN])?;
        command(registers, TRANSLATE, true)?;
        Ok(unit)
    }

    /// Give a device its domain. `number` is the domain's, from 1 to [`Features::last_domain`], and
    /// belongs to it alone until [`detach`](Self::detach) has succeeded. That is also the way back
    /// after an error here.
    pub fn attach(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, domain: &Domain, number: u16,
    ) -> Result<(), Error> {
        debug_assert!(number != 0 && number <= self.features.last_domain && domain.levels() == self.features.levels);
        let bus = self.setup.root + u64::from(source.0 >> 8) * 16;
        let mut table = memory.read(bus);
        if table == 0 {
            table = memory.page().ok_or(Error::Memory)? | 1;
            memory.write(bus, table);
        }
        let entry = (table & !(PAGE - 1)) + u64::from(source.0 & 0xff) * 16;
        debug_assert!(memory.read(entry) == 0);
        // The half with the "present" bit last. Requests that the device says it has translated
        // itself are refused by this kind of entry.
        memory.write(entry + 8, u64::from(number) << 8 | u64::from(domain.levels() - 2));
        memory.write(entry, domain.root() | 1);
        // Some units remember that there was nothing (CM), and older ones hold the write back (RWBF).
        self.forget_device(registers, memory, source, number)
    }

    /// Take a device's domain away. When this succeeds the unit has confirmed that the device
    /// reaches nothing, and that what was on its way has arrived: the pages can be freed. After an
    /// error they cannot, but the call can be made again.
    pub fn detach(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, number: u16,
    ) -> Result<(), Error> {
        let table = memory.read(self.setup.root + u64::from(source.0 >> 8) * 16);
        if table != 0 {
            let entry = (table & !(PAGE - 1)) + u64::from(source.0 & 0xff) * 16;
            memory.write(entry, 0);
            memory.write(entry + 8, 0);
        }
        self.forget_device(registers, memory, source, number)
    }

    fn forget_device(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, number: u16,
    ) -> Result<(), Error> {
        let domain = u64::from(number) << 16;
        self.forget(
            registers,
            memory,
            &[CONTEXTS | DEVICE | domain | u64::from(source.0) << 32, ADDRESSES | DOMAIN | DRAIN | domain],
        )
    }

    /// Check interrupts too: from here on only those that were [allowed](Self::allow) arrive. `table`
    /// is a page with zeros. After an error they arrive as before and the page is free again, unless
    /// the error is [`Error::Stuck`].
    pub fn check_interrupts(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, table: u64,
    ) -> Result<(), Error> {
        // The number of entries is 2 to the power of one more than the low bits say.
        registers.write64(IRTA, table | u64::from(ENTRIES.ilog2() - 1));
        let result = command(registers, SET_INTERRUPTS, true)
            // Newer units (ESIRTPS) have done this by themselves.
            .and_then(|()| self.forget(registers, memory, &[ENTRY_CACHE]))
            .and_then(|()| command(registers, INTERRUPTS, true));
        match result {
            Ok(()) => self.interrupts = Some(table),
            Err(_) if command(registers, INTERRUPTS, false).is_err() => return Err(Error::Stuck),
            Err(_) => {}
        }
        result
    }

    pub fn checks_interrupts(&self) -> bool {
        self.interrupts.is_some()
    }

    /// Let a device send this interrupt, by the entry with this number.
    pub fn allow(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, number: u8, interrupt: Interrupt,
    ) -> Result<(), Error> {
        self.entry(registers, memory, number, Some(interrupt))
    }

    /// Take an interrupt back. When this succeeds none is on its way either.
    pub fn disallow(&mut self, registers: &mut impl Registers, memory: &mut impl Memory, number: u8) -> Result<(), Error> {
        self.entry(registers, memory, number, None)
    }

    fn entry(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, number: u8, interrupt: Option<Interrupt>,
    ) -> Result<(), Error> {
        let Some(table) = self.interrupts else { return Ok(()) };
        let at = table + u64::from(number) * 16;
        let [low, high] = interrupt.map_or([0; 2], Interrupt::entry);
        // Never present with one half old and one new.
        memory.write(at, 0);
        memory.write(at + 8, high);
        memory.write(at, low);
        self.forget(registers, memory, &[ENTRY_CACHE | ONE_ENTRY | u64::from(number) << 32])
    }

    /// Send commands and wait until the unit says that all are done.
    fn forget(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, commands: &[u64],
    ) -> Result<(), Error> {
        // Commands that got no answer can still be in the queue.
        let head = registers.read64(IQH) / 16 % COMMANDS;
        let waiting = (self.tail + COMMANDS - head) % COMMANDS;
        if waiting + commands.len() as u64 + 1 >= COMMANDS {
            return Err(Error::Queue);
        }
        self.asked = self.asked.wrapping_add(1);
        let wait = [WAIT | WRITE_ANSWER | u64::from(self.asked) << 32, self.setup.answer];
        for command in commands.iter().map(|&command| [command, 0]).chain([wait]) {
            let at = self.setup.queue + self.tail * 16;
            memory.write(at, command[0]);
            memory.write(at + 8, command[1]);
            self.tail = (self.tail + 1) % COMMANDS;
        }
        registers.write64(IQT, self.tail * 16);
        // The number is new each time, so a late answer to an older question is not taken for this one.
        until(registers, |registers| {
            if registers.answer() == self.asked {
                Some(Ok(()))
            } else if registers.read32(FSTS) & QUEUE_ERRORS != 0 {
                Some(Err(Error::Queue))
            } else {
                None
            }
        })?
    }

    /// Accesses that the unit has stopped, at most as many as it has registers for. `true` if there
    /// were more than it could keep.
    pub fn faults(&self, registers: &mut impl Registers, mut report: impl FnMut(Fault)) -> bool {
        let status = registers.read32(FSTS);
        if status & (FAULT_PENDING | FAULT_OVERFLOW) == 0 {
            return false;
        }
        let (first, count) = self.features.faults;
        let start = status >> 8 & 0xff;
        for step in 0..count {
            let at = first + u64::from((start + step) % count) * 16;
            let high = registers.read64(at + 8);
            if high >> 63 == 0 {
                break;
            }
            report(Fault {
                source: Source(high as u16),
                address: registers.read64(at) & !(PAGE - 1),
                // T1 alone is a read; T2 marks page requests and atomic operations.
                write: high & 1 << 62 == 0,
                reason: (high >> 32) as u8,
            });
            registers.write32(at + 12, 1 << 31);
        }
        registers.write32(FSTS, FAULT_OVERFLOW);
        status & FAULT_OVERFLOW != 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fault {
    pub source: Source,
    /// The page that the device asked for.
    pub address: u64,
    pub write: bool,
    /// Section 7.1.3, table 30.
    pub reason: u8,
}

impl Fault {
    /// It was an interrupt, and the address means nothing (section 5.1.4.1, table 15).
    pub fn interrupt(&self) -> bool {
        matches!(self.reason, 0x20..=0x2f)
    }
}

// Commands, section 6.5.2.
const CONTEXTS: u64 = 1;
const ADDRESSES: u64 = 2;
const ENTRY_CACHE: u64 = 4;
const WAIT: u64 = 5;
const ALL: u64 = 0b01 << 4;
const DOMAIN: u64 = 0b10 << 4;
const DEVICE: u64 = 0b11 << 4;
/// With the number in the high half, for the cache of interrupts. Otherwise all.
const ONE_ENTRY: u64 = 1 << 4;
/// Also wait for reads and writes that have passed the unit already.
const DRAIN: u64 = 0b11 << 6;
const WRITE_ANSWER: u64 = 1 << 5;

/// Turn everything off, as before [`Unit::start`].
pub fn stop(registers: &mut impl Registers) -> Result<(), Error> {
    for bit in [TRANSLATE, INTERRUPTS, OLD_FORMAT, QUEUE] {
        if registers.read32(GSTS) & bit != 0 {
            command(registers, bit, false)?;
        }
    }
    Ok(())
}

/// Section 11.4.4.1: one thing at a time, and the rest as it is.
fn command(registers: &mut impl Registers, bit: u32, on: bool) -> Result<(), Error> {
    let lasting = registers.read32(GSTS) & LASTING;
    registers.write32(GCMD, if on { lasting | bit } else { lasting & !bit });
    until(registers, |registers| ((registers.read32(GSTS) & bit != 0) == on).then_some(()))
}

fn until<R: Registers, T>(registers: &mut R, check: impl Fn(&R) -> Option<T>) -> Result<T, Error> {
    let end = registers.now_ns().saturating_add(PATIENCE_NS);
    loop {
        // The time first: a CPU that was away for long still looks once more.
        let late = registers.now_ns() > end;
        if let Some(value) = check(registers) {
            return Ok(value);
        }
        if late {
            return Err(Error::Timeout);
        }
        core::hint::spin_loop();
    }
}

fn clear_faults(registers: &mut impl Registers, features: &Features) {
    let (first, count) = features.faults;
    for index in 0..u64::from(count) {
        registers.write32(first + index * 16 + 12, 1 << 31);
    }
    registers.write32(FSTS, FAULT_OVERFLOW | QUEUE_ERRORS);
}

#[cfg(test)]
mod tests {
    use super::super::domain::tests::Ram;
    use super::super::domain::{Domain, WINDOW};
    use super::*;
    use alloc::collections::{BTreeMap};
    use alloc::rc::Rc;
    use alloc::vec::Vec;
    use core::cell::{Cell, RefCell};

    /// As QEMU 8.2 reports them.
    const CAP: u64 = 0x00d2_008c_2226_0206;
    const ECAP: u64 = 0x00f0_0f4a;
    const DISK: Source = Source(0x0010);
    const USB: Source = Source(0x03a0);

    #[derive(Clone)]
    struct Shared(Rc<RefCell<Ram>>);

    impl Memory for Shared {
        fn page(&mut self) -> Option<u64> {
            self.0.borrow_mut().page()
        }
        fn free(&mut self, page: u64) {
            self.0.borrow_mut().free(page);
        }
        fn read(&self, entry: u64) -> u64 {
            self.0.borrow().read(entry)
        }
        fn write(&mut self, entry: u64, value: u64) {
            self.0.borrow_mut().write(entry, value);
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Mood {
        Works,
        /// Takes commands and never does them.
        Silent,
        /// Stops the queue at the next command.
        Refuses,
        /// Does not turn things on or off.
        Dead,
    }

    /// A unit that remembers as much as the specification lets it: also that there was nothing.
    struct Model {
        ram: Shared,
        mood: Mood,
        time: Cell<u64>,
        status: u32,
        faults: u32,
        root: u64,
        latched: u64,
        queue: u64,
        head: u64,
        tail: u64,
        answer: u32,
        drain: bool,
        contexts: BTreeMap<u16, [u64; 2]>,
        table: u64,
        latched_table: u64,
        entries: BTreeMap<u16, [u64; 2]>,
        addresses: BTreeMap<(u16, u64), Option<u64>>,
        records: Vec<[u64; 2]>,
        /// In which order things were turned on.
        history: Vec<u32>,
    }

    impl Model {
        fn new(ram: &Shared) -> Model {
            Model {
                ram: ram.clone(),
                mood: Mood::Works,
                time: Cell::new(0),
                status: 0,
                faults: 0,
                root: 0,
                latched: 0,
                queue: 0,
                head: 0,
                tail: 0,
                answer: 0,
                drain: false,
                contexts: BTreeMap::new(),
                table: 0,
                latched_table: 0,
                entries: BTreeMap::new(),
                addresses: BTreeMap::new(),
                records: Vec::from([[0; 2]; 1]),
                history: Vec::new(),
            }
        }

        fn work(&mut self) {
            while self.head != self.tail && self.faults & QUEUE_ERRORS == 0 && self.status & QUEUE != 0 {
                match self.mood {
                    Mood::Works => {}
                    Mood::Refuses => return self.faults |= 1 << 4,
                    _ => return,
                }
                let low = self.ram.read(self.queue + self.head);
                let high = self.ram.read(self.queue + self.head + 8);
                self.head = (self.head + 16) % PAGE;
                let number = (low >> 16) as u16;
                // After a device has changed domain, what it had on its way must arrive first.
                self.drain |= low & 0xf == CONTEXTS;
                if low & 0xf == ADDRESSES {
                    assert!(low & DRAIN == DRAIN || !self.drain);
                    self.drain = false;
                }
                match (low & 0xf, low & 0x30) {
                    (CONTEXTS, ALL) => self.contexts.clear(),
                    (CONTEXTS, DEVICE) => {
                        let source = (low >> 32) as u16;
                        if self.contexts.get(&source).is_some_and(|c| c[0] & 1 == 0 || c[1] >> 8 == u64::from(number)) {
                            self.contexts.remove(&source);
                        }
                    }
                    (ADDRESSES, ALL) => self.addresses.clear(),
                    (ADDRESSES, DOMAIN) => self.addresses.retain(|(domain, _), _| *domain != number),
                    (ENTRY_CACHE, 0) => self.entries.clear(),
                    (ENTRY_CACHE, ONE_ENTRY) => {
                        self.entries.remove(&((low >> 32) as u16));
                    }
                    (WAIT, WRITE_ANSWER) => {
                        assert_eq!(high, 0x5000);
                        self.answer = (low >> 32) as u32;
                    }
                    other => panic!("{other:x?}"),
                }
            }
        }

        /// A device writes `data` to the interrupt address: the vector and CPU that it comes to.
        fn interrupt(&mut self, source: Source, address: u64, data: u32) -> Option<(u8, u8)> {
            assert_eq!(address >> 20, 0xfee);
            let old = address & 1 << 4 == 0;
            if self.status & INTERRUPTS == 0 {
                assert!(old, "nobody understands this format yet");
            }
            if self.status & INTERRUPTS == 0 || old && self.status & OLD_FORMAT != 0 {
                return Some((data as u8, (address >> 12) as u8));
            }
            let number = (address >> 5 & 0x7fff | (address & 4) << 13) as u16;
            let reason = if old {
                0x25
            } else if u64::from(number) >= 2 << (self.latched_table & 0xf) {
                0x21
            } else {
                let at = (self.latched_table & !0xfff) + u64::from(number) * 16;
                let ram = self.ram.clone();
                let [low, high] = *self.entries.entry(number).or_insert_with(|| [ram.read(at), ram.read(at + 8)]);
                let sender = match high >> 18 {
                    0b01 => high & 0x3ffff == u64::from(source.0),
                    0b10 => (high >> 8 & 0xff..=high & 0xff).contains(&u64::from(source.0 >> 8)),
                    _ => false,
                };
                if low & 1 == 0 {
                    0x22
                } else if low & 0xffff_00ff_ff00_ffee != 0 {
                    0x24
                } else if !sender {
                    0x26
                } else {
                    return Some(((low >> 16) as u8, (low >> 40) as u8));
                }
            };
            self.records[0] = [u64::from(number) << 48, 1 << 63 | reason << 32 | u64::from(source.0)];
            self.faults |= FAULT_PENDING;
            None
        }

        /// A device reads or writes: what it reaches, if anything.
        fn access(&mut self, source: Source, at: u64) -> Option<u64> {
            if self.status & TRANSLATE == 0 {
                return Some(at);
            }
            let ram = self.ram.clone();
            let context = *self.contexts.entry(source.0).or_insert_with(|| {
                let table = ram.read(self.latched + u64::from(source.0 >> 8) * 16);
                if table & 1 == 0 {
                    return [0; 2];
                }
                let entry = (table & !0xfff) + u64::from(source.0 & 0xff) * 16;
                [ram.read(entry), ram.read(entry + 8)]
            });
            let mut found = None;
            if context[0] & 1 != 0 {
                assert_eq!(context[0] & 0xffe, 0);
                let number = (context[1] >> 8) as u16;
                assert_ne!(number, 0);
                let page = *self.addresses.entry((number, at & !0xfff)).or_insert_with(|| {
                    ram.0.borrow().walk(context[0] & !0xfff, (context[1] & 7) as u32 + 2, at & !0xfff)
                });
                found = page.map(|page| page | at & 0xfff);
            }
            if found.is_none() {
                match self.records.iter_mut().find(|record| record[1] >> 63 == 0) {
                    Some(record) => {
                        *record = [at & !0xfff, 1 << 63 | 5 << 32 | u64::from(source.0)];
                        self.faults |= FAULT_PENDING;
                    }
                    None => self.faults |= FAULT_OVERFLOW,
                }
            }
            found
        }
    }

    impl Registers for Model {
        fn read32(&self, at: u64) -> u32 {
            match at {
                GSTS => self.status,
                FSTS => self.faults,
                _ => panic!("{at:x}"),
            }
        }
        fn write32(&mut self, at: u64, value: u32) {
            match at {
                GCMD if self.mood == Mood::Dead => {}
                GCMD => {
                    let changed = (self.status ^ value) & LASTING;
                    assert!((changed | value & (SET_ROOT | SET_INTERRUPTS)).count_ones() <= 1, "one thing at a time");
                    self.history.push(value);
                    if value & SET_ROOT != 0 {
                        self.latched = self.root;
                    }
                    if value & SET_INTERRUPTS != 0 {
                        self.latched_table = self.table;
                    }
                    if changed & QUEUE != 0 && value & QUEUE == 0 {
                        self.head = 0;
                    }
                    self.status = self.status & (SET_ROOT | SET_INTERRUPTS) | value;
                }
                FSTS => self.faults &= !(value & (FAULT_OVERFLOW | QUEUE_ERRORS)),
                FECTL => {}
                _ => {
                    let record = &mut self.records[((at - 0x220) / 16) as usize];
                    assert_eq!((at % 16, value), (12, 1 << 31));
                    record[1] &= !(1 << 63);
                    if self.records.iter().all(|record| record[1] >> 63 == 0) {
                        self.faults &= !FAULT_PENDING;
                    }
                }
            }
        }
        fn read64(&self, at: u64) -> u64 {
            match at {
                IQH => self.head,
                _ => self.records[((at - 0x220) / 16) as usize][(at / 8 % 2) as usize],
            }
        }
        fn write64(&mut self, at: u64, value: u64) {
            match at {
                RTADDR => self.root = value,
                IQA => self.queue = value,
                IRTA => self.table = value,
                IQT => {
                    self.tail = value;
                    self.work();
                }
                _ => panic!("{at:x}"),
            }
        }
        fn answer(&self) -> u32 {
            self.answer
        }
        fn now_ns(&self) -> u64 {
            self.time.set(self.time.get() + PATIENCE_NS / 10);
            self.time.get()
        }
    }

    fn features() -> Features {
        Features::new(CAP, ECAP, 0x1000).unwrap()
    }

    fn setup(ram: &mut Shared) -> Setup {
        Setup { root: ram.page().unwrap(), queue: ram.page().unwrap(), answer: 0x5000 }
    }

    fn started(pages: usize) -> (Shared, Model, Unit) {
        let mut ram = Shared(Rc::new(RefCell::new(Ram::new(pages))));
        let mut model = Model::new(&ram);
        let setup = setup(&mut ram);
        let unit = Unit::start(&mut model, &mut ram, features(), setup).unwrap();
        (ram, model, unit)
    }

    #[test]
    fn registers_of_known_units() {
        assert_eq!(features(), Features { levels: 3, last_domain: 0xffff, coherent: false, interrupts: Ok(()), faults: (0x220, 1) });
        let error = |cap, ecap, size| Features::new(cap, ecap, size).unwrap_err();
        assert!(matches!(error(CAP, ECAP & !2, 0x1000), Error::Unsupported(_)));
        assert!(matches!(error(CAP & !0x1f00, ECAP, 0x1000), Error::Unsupported(_)));
        assert!(matches!(error(CAP | 7, ECAP, 0x1000), Error::Unsupported(_)));
        assert!(matches!(error(CAP | 0x3ff << 24, ECAP, 0x1000), Error::Unsupported(_)));
        assert_eq!(Features::new(CAP & !0x200 | 0x400, ECAP | 1, 0x1000).unwrap().levels, 4);
        for ecap in [ECAP & !8, ECAP | 1 << 61] {
            assert!(Features::new(CAP, ecap, 0x1000).unwrap().interrupts.is_err());
        }
    }

    #[test]
    fn starts_in_order_and_blocks_everything() {
        let (_, mut model, _) = started(10);
        assert_eq!(model.history, [QUEUE, QUEUE | SET_ROOT, QUEUE | TRANSLATE]);
        assert_eq!(model.access(DISK, 0x1000), None);
        assert_eq!(model.access(Source(0xffff), 0x1000), None);
    }

    #[test]
    fn what_was_on_is_turned_off_first() {
        let mut ram = Shared(Rc::new(RefCell::new(Ram::new(10))));
        let mut model = Model::new(&ram);
        model.status = TRANSLATE | QUEUE | INTERRUPTS | OLD_FORMAT;
        model.answer = 1;
        // What it remembers from then would let a device through.
        model.contexts.insert(DISK.0, [0x9001, 0x101]);
        model.addresses.insert((1, 0x1000), Some(0x1000));
        let setup = setup(&mut ram);
        Unit::start(&mut model, &mut ram, features(), setup).unwrap();
        assert_eq!(model.history[..4], [QUEUE | INTERRUPTS | OLD_FORMAT, QUEUE | OLD_FORMAT, QUEUE, 0]);
        assert_eq!(model.answer, 2);
        assert_eq!(model.access(DISK, 0x1000), None);
    }

    #[test]
    fn only_the_device_with_the_domain_and_only_until_it_is_detached() {
        let (mut ram, mut model, mut unit) = started(20);
        // Both have tried before, and the unit remembers that there was nothing.
        assert_eq!((model.access(DISK, WINDOW.start), model.access(USB, WINDOW.start)), (None, None));
        let mut first = Domain::new(&mut ram, 3).unwrap();
        let at = first.add(&mut ram, 0x1000_0000, PAGE, &[]).unwrap();
        unit.attach(&mut model, &mut ram, DISK, &first, 1).unwrap();
        assert_eq!(model.access(DISK, at + 5), Some(0x1000_0005));
        assert_eq!(model.access(USB, at), None);
        let mut second = Domain::new(&mut ram, 3).unwrap();
        second.add(&mut ram, 0x2000_0000, PAGE, &[]).unwrap();
        unit.attach(&mut model, &mut ram, USB, &second, 2).unwrap();
        assert_eq!(model.access(USB, at), Some(0x2000_0000));

        unit.detach(&mut model, &mut ram, DISK, 1).unwrap();
        assert_eq!(model.access(DISK, at), None);
        assert_eq!(model.access(USB, at), Some(0x2000_0000));
        first.free(&mut ram);
    }

    #[test]
    fn the_queue_goes_round() {
        let (mut ram, mut model, mut unit) = started(20);
        for round in 0..1000 {
            let mut domain = Domain::new(&mut ram, 3).unwrap();
            let at = domain.add(&mut ram, 0x1000_0000 + round * PAGE, PAGE, &[]).unwrap();
            unit.attach(&mut model, &mut ram, DISK, &domain, 1).unwrap();
            assert_eq!(model.access(DISK, at), Some(0x1000_0000 + round * PAGE));
            unit.detach(&mut model, &mut ram, DISK, 1).unwrap();
            domain.free(&mut ram);
        }
    }

    #[test]
    fn no_answer_is_never_taken_for_a_yes() {
        let (mut ram, mut model, mut unit) = started(20);
        let mut domain = Domain::new(&mut ram, 3).unwrap();
        let at = domain.add(&mut ram, 0x1000_0000, PAGE, &[]).unwrap();
        unit.attach(&mut model, &mut ram, DISK, &domain, 1).unwrap();
        assert!(model.access(DISK, at).is_some());
        model.mood = Mood::Silent;
        // The unit still remembers, and the queue fills up without running over.
        for call in 0..200 {
            let result = unit.detach(&mut model, &mut ram, DISK, 1);
            assert_eq!(result, Err(if call < 85 { Error::Timeout } else { Error::Queue }), "{call}");
            assert!(model.access(DISK, at).is_some());
        }
        // It wakes up and answers the old questions, and the next call is a true one.
        model.mood = Mood::Works;
        model.work();
        assert_eq!(unit.detach(&mut model, &mut ram, DISK, 1), Ok(()));
        assert_eq!(model.access(DISK, at), None);

        model.mood = Mood::Refuses;
        assert_eq!(unit.detach(&mut model, &mut ram, DISK, 1), Err(Error::Queue));
        model.mood = Mood::Dead;
        assert_eq!(stop(&mut model), Err(Error::Timeout));
    }

    #[test]
    fn a_unit_that_does_not_start_is_reported() {
        for mood in [Mood::Silent, Mood::Refuses, Mood::Dead] {
            let mut ram = Shared(Rc::new(RefCell::new(Ram::new(10))));
            let mut model = Model::new(&ram);
            model.mood = mood;
            let setup = setup(&mut ram);
            assert!(Unit::start(&mut model, &mut ram, features(), setup).is_err());
            // It never came to the point of translating with tables it did not confirm.
            assert_eq!(model.status & TRANSLATE, 0);
        }
    }

    /// As a message of the new format carries it.
    fn message(number: u8) -> u64 {
        0xfee0_0010 | u64::from(number) << 5
    }

    #[test]
    fn only_the_interrupt_that_the_device_was_given() {
        let (mut ram, mut model, mut unit) = started(20);
        // Before they are checked a device can send any, and there is nothing to allow.
        assert_eq!(model.interrupt(DISK, 0xfee0_3000, 0xf0), Some((0xf0, 3)));
        let disk = Interrupt { vector: 64, cpu: 3, level: false, from: Senders::One(DISK.0) };
        assert_eq!(unit.allow(&mut model, &mut ram, 64, disk), Ok(()));
        // What it remembers from an earlier table.
        model.entries.insert(70, [0x0046_0001, 0b01 << 18 | 0x0010]);
        let table = ram.page().unwrap();
        unit.check_interrupts(&mut model, &mut ram, table).unwrap();
        assert!(unit.checks_interrupts());
        assert_eq!(model.history[3..], [QUEUE | TRANSLATE | SET_INTERRUPTS, QUEUE | TRANSLATE | INTERRUPTS]);
        assert_eq!(model.interrupt(DISK, 0xfee0_3000, 0xf0), None);
        assert_eq!((model.interrupt(DISK, message(64), 0), model.interrupt(DISK, message(70), 0)), (None, None));

        unit.allow(&mut model, &mut ram, 64, disk).unwrap();
        assert_eq!(model.interrupt(DISK, message(64), 0), Some((64, 3)));
        assert_eq!(model.interrupt(USB, message(64), 0), None);
        assert_eq!(model.interrupt(DISK, message(65), 0), None);
        assert_eq!(model.interrupt(DISK, 0xfee0_3000, 64), None);
        // The last entry of the table and the first after it.
        let last = Interrupt { vector: 255, cpu: 0, level: true, from: Senders::Buses(3, 4) };
        unit.allow(&mut model, &mut ram, 255, last).unwrap();
        for (source, arrives) in [(0x02ff, false), (0x0300, true), (0x04ff, true), (0x0500, false)] {
            assert_eq!(model.interrupt(Source(source), message(255), 0).is_some(), arrives);
        }
        assert_eq!(model.interrupt(Source(0x0300), 0xfee0_0010 | 256 << 5, 0), None);

        unit.disallow(&mut model, &mut ram, 64).unwrap();
        assert_eq!(model.interrupt(DISK, message(64), 0), None);
        let mut seen = Vec::new();
        unit.faults(&mut model, |fault| seen.push(fault));
        assert!(matches!(seen[..], [Fault { source: DISK, reason: 0x22, .. }]) && seen[0].interrupt());
    }

    #[test]
    fn interrupts_that_cannot_be_checked_arrive_as_before() {
        for (mood, error) in [(Mood::Silent, Error::Timeout), (Mood::Refuses, Error::Queue)] {
            let (mut ram, mut model, mut unit) = started(20);
            let table = ram.page().unwrap();
            model.mood = mood;
            assert_eq!(unit.check_interrupts(&mut model, &mut ram, table), Err(error));
            assert!(!unit.checks_interrupts());
            assert_eq!(model.interrupt(DISK, 0xfee0_0000, 64), Some((64, 0)));
            // Memory is protected all the same.
            assert_eq!(model.access(DISK, 0x1000), None);
        }
        // Not confirmed, so the entry may still be remembered.
        let (mut ram, mut model, mut unit) = started(20);
        let table = ram.page().unwrap();
        unit.check_interrupts(&mut model, &mut ram, table).unwrap();
        model.mood = Mood::Silent;
        assert_eq!(unit.disallow(&mut model, &mut ram, 64), Err(Error::Timeout));
    }

    #[test]
    fn faults_are_read_once() {
        let (_, mut model, unit) = started(10);
        let none = |model: &mut Model| unit.faults(model, |fault| panic!("{fault:?}"));
        assert!(!none(&mut model));
        model.access(USB, 0x7777_7123);
        model.access(USB, 0x1000);
        let mut seen = Vec::new();
        assert!(unit.faults(&mut model, |fault| seen.push(fault)));
        assert_eq!(seen, [Fault { source: USB, address: 0x7777_7000, write: true, reason: 5 }]);
        assert!(!none(&mut model));
    }
}
