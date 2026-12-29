// SPDX-License-Identifier: MIT OR Apache-2.0

//! One AMD IOMMU (specification 3.10): turning it on, saying what each device reaches and which
//! interrupts it may send, and having the unit confirm that it has forgotten something (ADR-0062).
//! Pure logic: the registers are behind [`Registers`], and `tools/kernel-host-tests` runs the tests
//! on a model.
//!
//! **An empty entry lets everything through here**, memory and interrupts, the opposite of Intel's.
//! So every entry of the device table says "blocked" before the unit is turned on, and goes back to
//! that. A device past the end of the table is refused (section 2.2.2).

use super::domain::{Domain, Memory, PAGE};
use super::tables::Amd;
use super::unit::{Error, Fault, Interrupt, Registers, Source, until};

/// Registers, section 3.4.
const DEVICES: u64 = 0x00;
const COMMANDS: u64 = 0x08;
const EVENTS: u64 = 0x10;
const CONTROL: u64 = 0x18;
const EXCLUSION: u64 = 0x20;
const COMMAND_HEAD: u64 = 0x2000;
const COMMAND_TAIL: u64 = 0x2008;
const EVENT_HEAD: u64 = 0x2010;
const EVENT_TAIL: u64 = 0x2018;
const STATUS: u64 = 0x2020;

// In `CONTROL`.
const ON: u64 = 1;
const EVENTS_ON: u64 = 1 << 2;
const COMMANDS_ON: u64 = 1 << 12;
/// The table of devices is read past the CPU's caches without it.
const COHERENT: u64 = 1 << 10;
/// What the firmware may have set up and does not turn on anything of ours: the time to wait for a
/// device, the filter for system management interrupts, and to stop messages of a kind.
const KEPT: u64 = 0b111 << 5 | 1 << 22 | 1 << 24 | 1 << 41;

// In `STATUS`.
const LOST_EVENTS: u64 = 1;
const EVENTS_RUN: u64 = 1 << 3;
const COMMANDS_RUN: u64 = 1 << 4;
/// Written as 1 to clear: lost events, a new event, a command that is done.
const CLEAR: u64 = 0b111;

/// 256 commands or events of 16 bytes: a page, the least there is.
const RING: u64 = PAGE / 16;
const RING_SIZE: u64 = 8 << 56;

/// Bytes of a device's entry, section 2.2.2.1.
const ENTRY: u64 = 32;
/// Entries in a page of the table.
pub const DEVICES_A_PAGE: u32 = (PAGE / ENTRY) as u32;
/// The first word: only the first bit is a device that reaches nothing. Without it, it reaches all.
const BLOCKED: u64 = 1;
/// With this, the tables of a domain.
const TRANSLATED: u64 = 1 << 1;
const READ_WRITE: u64 = 0b11 << 61;
/// The second word: what the firmware says of system management messages.
const MANAGEMENT: u64 = 0b11 << 40;
/// The third word: interrupts are checked. Without more bits none arrives.
const CHECKED: u64 = 1;
/// A table with 256 interrupts, and where it is.
const TABLE_LENGTH: u64 = 8 << 1;
const TABLE: u64 = 0x000f_ffff_ffff_ffc0;
const REMAPPED: u64 = 0b10 << 60;
/// 256 interrupts of four bytes.
const TABLE_BYTES: u64 = 1024;

/// What `Unit` needs to start. Physical addresses.
#[derive(Clone, Copy)]
pub struct Setup {
    /// Pages in a row for the table of devices, and how many.
    pub devices: u64,
    pub pages: u32,
    /// A page each.
    pub commands: u64,
    pub events: u64,
    /// Eight bytes in memory that the unit writes its answers to.
    pub answer: u64,
}

pub struct Unit {
    setup: Setup,
    control: u64,
    /// It can forget everything by one command.
    all: bool,
    tail: u64,
    asked: u32,
    interrupts: bool,
    /// Room for tables of interrupts, from here to the end of its page.
    room: u64,
}

impl Unit {
    /// Turn it on, with every device blocked from memory. Interrupts arrive as before. After an
    /// error it must be [stopped](stop). `features` is the extended feature register, or 0.
    pub fn start(
        registers: &mut impl Registers, memory: &mut impl Memory, features: u64, said: &Amd, setup: Setup,
    ) -> Result<Unit, Error> {
        if said.no_tables {
            return Err(Error::Unsupported("no tables of its own"));
        }
        // Limine leaves it off. If something else is on, its tables are not ours.
        stop(registers)?;
        for device in 0..setup.pages * DEVICES_A_PAGE {
            memory.write(setup.devices + u64::from(device) * ENTRY, BLOCKED);
        }
        for &(number, passes) in &said.special {
            let at = setup.devices + u64::from(number) * ENTRY;
            if u32::from(number) < setup.pages * DEVICES_A_PAGE {
                let passes = u64::from(passes);
                memory.write(at + 8, (passes >> 4 & 0b11) << 40);
                // INIT, ExtINT and NMI, then LINT0 and LINT1.
                memory.write(at + 16, (passes & 0b111) << 56 | (passes >> 6) << 62);
            }
        }
        // Nothing goes past the tables.
        registers.write64(EXCLUSION, 0);
        registers.write64(DEVICES, setup.devices | u64::from(setup.pages - 1));
        registers.write64(COMMANDS, setup.commands | RING_SIZE);
        registers.write64(EVENTS, setup.events | RING_SIZE);
        for ring in [COMMAND_HEAD, COMMAND_TAIL, EVENT_HEAD, EVENT_TAIL] {
            registers.write64(ring, 0);
        }
        registers.write64(STATUS, CLEAR);
        // Table 90: bits 0 to 3 are what the firmware wants of how the bus is used.
        let flags = u64::from(said.flags);
        let bus = (flags & 0b0001) << 1 | (flags & 0b0110) << 7 | (flags & 0b1000) << 8;
        let control = registers.read64(CONTROL) & KEPT | bus | COHERENT | EVENTS_ON | COMMANDS_ON | ON;
        registers.write64(CONTROL, control);
        let mut unit = Unit {
            setup, control, all: features & 1 << 6 != 0, tail: 0, asked: registers.answer(), interrupts: false, room: 0,
        };
        unit.forget_devices(registers, memory)?;
        if !unit.all {
            for number in 0..=u16::MAX {
                unit.send(registers, memory, &[pages(number)])?;
            }
            unit.wait(registers, memory)?;
        }
        Ok(unit)
    }

    /// Give a device its domain. `number` is the domain's, not 0, and belongs to it alone until
    /// [`detach`](Self::detach) has succeeded. That is also the way back after an error here.
    pub fn attach(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, domain: &Domain, number: u16,
    ) -> Result<(), Error> {
        debug_assert!(number != 0);
        let entry = self.entry(source)?;
        debug_assert!(memory.read(entry) == BLOCKED);
        // The unit reads the entry in one piece (section 2.2.2), and with only the first of these it
        // is still blocked.
        memory.write(entry + 8, memory.read(entry + 8) & MANAGEMENT | u64::from(number));
        // Requests that the device says it has translated itself are refused: that has a bit of its own.
        memory.write(entry, domain.root() | READ_WRITE | u64::from(domain.levels()) << 9 | TRANSLATED | BLOCKED);
        self.forget(registers, memory, &[device(source), pages(number)])
    }

    /// Take a device's domain away. When this succeeds the unit has confirmed that the device
    /// reaches nothing, and that what was on its way has arrived (section 2.4.1): the pages can be
    /// freed. After an error they cannot, but the call can be made again.
    pub fn detach(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, number: u16,
    ) -> Result<(), Error> {
        let entry = self.entry(source)?;
        memory.write(entry, BLOCKED);
        memory.write(entry + 8, memory.read(entry + 8) & MANAGEMENT);
        self.forget(registers, memory, &[device(source), pages(number)])
    }

    /// The tables of a domain have changed. When this succeeds the unit has confirmed that it reads the new ones, and
    /// that what was on its way by the old ones has arrived. After an error the call can be made again.
    #[cfg(feature = "hypervisor")]
    pub fn refresh(&mut self, registers: &mut impl Registers, memory: &mut impl Memory, number: u16) -> Result<(), Error> {
        self.forget(registers, memory, &[pages(number)])
    }

    /// Check interrupts too: from here on only those that were [allowed](Self::allow) arrive. After
    /// an error they arrive as before, unless it is [`Error::Stuck`].
    pub fn check_interrupts(&mut self, registers: &mut impl Registers, memory: &mut impl Memory) -> Result<(), Error> {
        let mut all = |unit: &mut Self, checked: u64| {
            for number in 0..unit.setup.pages * DEVICES_A_PAGE {
                let word = unit.setup.devices + u64::from(number) * ENTRY + 16;
                memory.write(word, memory.read(word) & !CHECKED | checked);
            }
            unit.forget_devices(registers, memory)
        };
        let result = all(self, CHECKED);
        if result.is_err() && all(self, 0).is_err() {
            return Err(Error::Stuck);
        }
        self.interrupts = result.is_ok();
        result
    }

    pub fn checks_interrupts(&self) -> bool {
        self.interrupts
    }

    /// Let a device send this interrupt, by the entry with the vector's number: the message is the
    /// ordinary one, and the unit reads that number from it.
    pub fn allow(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, interrupt: Interrupt,
    ) -> Result<(), Error> {
        if !self.interrupts {
            return Ok(());
        }
        let word = self.entry(source)? + 16;
        let mut entry = memory.read(word);
        if entry & TABLE == 0 {
            if self.room.is_multiple_of(PAGE) {
                self.room = memory.page().ok_or(Error::Memory)?;
            }
            entry |= self.room | TABLE_LENGTH | REMAPPED;
            self.room += TABLE_BYTES;
            memory.write(word, entry);
        }
        // Section 2.2.5.1. The bit for level asks for an end of the interrupt.
        let value = u32::from(interrupt.vector) << 16
            | u32::from(interrupt.cpu) << 8
            | u32::from(interrupt.level) << 5
            | 1;
        put(memory, entry & TABLE, interrupt.vector, value);
        self.forget(registers, memory, &[device(source), interrupts(source)])
    }

    /// Take an interrupt back. When this succeeds none is on its way either.
    pub fn disallow(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, source: Source, vector: u8,
    ) -> Result<(), Error> {
        let table = memory.read(self.entry(source)? + 16) & TABLE;
        if table == 0 {
            return Ok(());
        }
        put(memory, table, vector, 0);
        self.forget(registers, memory, &[interrupts(source)])
    }

    fn entry(&self, source: Source) -> Result<u64, Error> {
        if u32::from(source.0) >= self.setup.pages * DEVICES_A_PAGE {
            return Err(Error::Unsupported("its number is past the table"));
        }
        Ok(self.setup.devices + u64::from(source.0) * ENTRY)
    }

    /// Forget all devices, with their interrupts.
    fn forget_devices(&mut self, registers: &mut impl Registers, memory: &mut impl Memory) -> Result<(), Error> {
        if self.all {
            return self.forget(registers, memory, &[[ALL, 0]]);
        }
        for number in 0..self.setup.pages * DEVICES_A_PAGE {
            let source = Source(number as u16);
            self.send(registers, memory, &[device(source), interrupts(source)])?;
        }
        self.wait(registers, memory)
    }

    /// Send commands and wait until the unit says that all are done.
    fn forget(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, commands: &[[u64; 2]],
    ) -> Result<(), Error> {
        self.send(registers, memory, commands)?;
        self.wait(registers, memory)
    }

    /// Write commands, after a wait if there is no room.
    fn send(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, commands: &[[u64; 2]],
    ) -> Result<(), Error> {
        // One place is for the question that `wait` asks.
        if self.waiting(registers) + commands.len() as u64 + 2 >= RING {
            self.wait(registers, memory)?;
        }
        for command in commands {
            self.push(memory, *command);
        }
        Ok(())
    }

    /// Commands that the unit has not taken yet.
    fn waiting(&self, registers: &impl Registers) -> u64 {
        (self.tail + RING - registers.read64(COMMAND_HEAD) / 16 % RING) % RING
    }

    fn push(&mut self, memory: &mut impl Memory, command: [u64; 2]) {
        let at = self.setup.commands + self.tail * 16;
        memory.write(at, command[0]);
        memory.write(at + 8, command[1]);
        self.tail = (self.tail + 1) % RING;
    }

    fn wait(&mut self, registers: &mut impl Registers, memory: &mut impl Memory) -> Result<(), Error> {
        // Commands that got no answer can still be there.
        if self.waiting(registers) + 1 >= RING {
            return Err(Error::Queue);
        }
        self.asked = self.asked.wrapping_add(1);
        self.push(memory, [WAIT | self.setup.answer | WRITE_ANSWER, u64::from(self.asked)]);
        registers.write64(COMMAND_TAIL, self.tail * 16);
        // The number is new each time, so a late answer to an older question is not taken for this one.
        until(registers, |registers| {
            if registers.answer() == self.asked {
                Some(Ok(()))
            } else if registers.read64(STATUS) & COMMANDS_RUN == 0 {
                Some(Err(Error::Queue))
            } else {
                None
            }
        })?
    }

    /// Accesses that the unit has stopped, at most as many as there is room for. `true` if there
    /// were more than that.
    pub fn faults(
        &mut self, registers: &mut impl Registers, memory: &mut impl Memory, mut report: impl FnMut(Fault),
    ) -> bool {
        let tail = registers.read64(EVENT_TAIL) / 16 % RING;
        let mut head = registers.read64(EVENT_HEAD) / 16 % RING;
        while head != tail {
            let at = self.setup.events + head * 16;
            let [low, address] = [memory.read(at), memory.read(at + 8)];
            if let Some(fault) = fault(low, address) {
                report(fault);
            }
            head = (head + 1) % RING;
        }
        registers.write64(EVENT_HEAD, head * 16);
        let status = registers.read64(STATUS);
        let lost = status & LOST_EVENTS != 0;
        // Section 2.5.1. If it still writes the last ones, the next look starts it again.
        if lost && status & EVENTS_RUN == 0 {
            registers.write64(CONTROL, self.control & !EVENTS_ON);
            registers.write64(STATUS, LOST_EVENTS);
            registers.write64(CONTROL, self.control);
        }
        lost
    }
}

/// An event of a device's, sections 2.5.2 to 2.5.9. Those about commands show in the answers.
fn fault(low: u64, address: u64) -> Option<Fault> {
    let reason = (low >> 60) as u8;
    let source = Source(low as u16);
    match reason {
        // Not allowed by its tables.
        2 => {
            Some(Fault { source, address: address & !(PAGE - 1), write: low & 1 << 53 != 0, interrupt: low & 1 << 51 != 0, reason })
        }
        // Not allowed at all, of which type 5 is an interrupt from a device that has none.
        8 => {
            let kind = low >> 57 & 0b111;
            Some(Fault { source, address: address & !(PAGE - 1), write: matches!(kind, 3 | 5 | 6), interrupt: matches!(kind, 5 | 6), reason })
        }
        // A mistake in its entry, or no answer from memory for the entry or its tables.
        1 | 3 | 4 => Some(Fault { source, address: address & !(PAGE - 1), write: false, interrupt: false, reason }),
        _ => None,
    }
}

/// Write an entry of a table of interrupts: four bytes, next to another one's.
fn put(memory: &mut impl Memory, table: u64, vector: u8, value: u32) {
    let at = table + u64::from(vector / 2) * 8;
    let shift = u32::from(vector % 2) * 32;
    memory.write(at, memory.read(at) & !(0xffff_ffff << shift) | u64::from(value) << shift);
}

// Commands, section 2.4.
const WAIT: u64 = 1 << 60;
const WRITE_ANSWER: u64 = 1;
/// Everything (section 2.4.8), if the unit can.
const ALL: u64 = 8 << 60;

/// The entry of a device.
fn device(source: Source) -> [u64; 2] {
    [2 << 60 | u64::from(source.0), 0]
}

/// All pages of a domain, and the tables that lead to them.
fn pages(number: u16) -> [u64; 2] {
    [3 << 60 | u64::from(number) << 32, 0x7fff_ffff_ffff_f000 | 0b11]
}

/// The table of interrupts of a device.
fn interrupts(source: Source) -> [u64; 2] {
    [5 << 60 | u64::from(source.0), 0]
}

/// Turn everything off, as before [`Unit::start`].
pub fn stop(registers: &mut impl Registers) -> Result<(), Error> {
    let control = registers.read64(CONTROL);
    // The commands and events first, so that the unit ends what it has begun.
    registers.write64(CONTROL, control & (KEPT | ON));
    until(registers, |registers| {
        (registers.read64(STATUS) & (COMMANDS_RUN | EVENTS_RUN) == 0 || control & ON == 0).then_some(())
    })?;
    registers.write64(CONTROL, control & KEPT);
    until(registers, |registers| (registers.read64(CONTROL) & ON == 0).then_some(()))
}

#[cfg(test)]
mod tests {
    use super::super::domain::tests::{Ram, Shared};
    use super::super::domain::{Format, WINDOW};
    use super::super::routes::Senders;
    use super::super::unit::PATIENCE_NS;
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::cell::Cell;

    const DISK: Source = Source(0x0010);
    const USB: Source = Source(0x00a4);
    const CHIP: Source = Source(0x00a0);
    /// The first after the table's two pages.
    const PAST: Source = Source(0x0100);
    const ANSWER: u64 = 0x5000;

    #[derive(Clone, Copy, PartialEq)]
    enum Mood {
        Works,
        /// Takes commands and never does them.
        Silent,
        /// Stops at the next command.
        Refuses,
        /// Cannot be turned on or off.
        Dead,
    }

    /// A unit that remembers as much as the specification lets it: also that there was nothing.
    struct Model {
        ram: Shared,
        mood: Mood,
        /// It knows the command to forget everything.
        all: bool,
        time: Cell<u64>,
        control: u64,
        status: u64,
        registers: BTreeMap<u64, u64>,
        answer: u32,
        devices: BTreeMap<u16, [u64; 4]>,
        addresses: BTreeMap<(u16, u64), Option<u64>>,
        interrupts: BTreeMap<(u16, u16), u32>,
        taken: usize,
    }

    impl Model {
        fn new(ram: &Shared) -> Model {
            Model {
                ram: ram.clone(),
                mood: Mood::Works,
                all: true,
                time: Cell::new(0),
                control: COHERENT,
                status: 0,
                registers: BTreeMap::new(),
                answer: 0,
                devices: BTreeMap::new(),
                addresses: BTreeMap::new(),
                interrupts: BTreeMap::new(),
                taken: 0,
            }
        }

        fn register(&self, at: u64) -> u64 {
            self.registers.get(&at).copied().unwrap_or(0)
        }

        fn work(&mut self) {
            while self.status & COMMANDS_RUN != 0 && self.register(COMMAND_HEAD) != self.register(COMMAND_TAIL) {
                match self.mood {
                    Mood::Refuses => return self.status &= !COMMANDS_RUN,
                    Mood::Silent => return,
                    _ => {}
                }
                let base = self.register(COMMANDS);
                assert_eq!(base >> 56, 8);
                let head = self.register(COMMAND_HEAD);
                let at = (base & 0x000f_ffff_ffff_f000) + head;
                let [low, high] = [self.ram.read(at), self.ram.read(at + 8)];
                self.registers.insert(COMMAND_HEAD, (head + 16) % PAGE);
                self.taken += 1;
                let number = low as u16;
                match low >> 60 {
                    1 => {
                        assert_eq!(low & !(0xf << 60), ANSWER | 1);
                        self.answer = high as u32;
                    }
                    2 => {
                        assert_eq!((low & !(0xf << 60 | 0xffff), high), (0, 0));
                        self.devices.remove(&number);
                    }
                    3 => {
                        assert_eq!((low & 0x0fff_0000_ffff_ffff, high), (0, 0x7fff_ffff_ffff_f003));
                        let number = (low >> 32) as u16;
                        self.addresses.retain(|(domain, _), _| *domain != number);
                    }
                    5 => {
                        assert_eq!((low & !(0xf << 60 | 0xffff), high), (0, 0));
                        self.interrupts.retain(|(device, _), _| *device != number);
                    }
                    8 if self.all => {
                        self.devices.clear();
                        self.addresses.clear();
                        self.interrupts.clear();
                    }
                    _ => return self.status &= !COMMANDS_RUN,
                }
            }
        }

        fn event(&mut self, low: u64, address: u64) {
            if self.status & EVENTS_RUN == 0 {
                return;
            }
            let base = self.register(EVENTS) & 0x000f_ffff_ffff_f000;
            let tail = self.register(EVENT_TAIL);
            let next = (tail + 16) % PAGE;
            if next == self.register(EVENT_HEAD) {
                self.status = self.status & !EVENTS_RUN | LOST_EVENTS;
                return;
            }
            self.ram.write(base + tail, low);
            self.ram.write(base + tail + 8, address);
            self.registers.insert(EVENT_TAIL, next);
        }

        fn device(&mut self, source: Source) -> Option<[u64; 4]> {
            let table = self.register(DEVICES);
            if u64::from(source.0) >= ((table & 0x1ff) + 1) * 128 {
                return None;
            }
            let ram = self.ram.clone();
            let at = (table & 0x000f_ffff_ffff_f000) + u64::from(source.0) * 32;
            let entry = *self.devices.entry(source.0).or_insert_with(|| [0, 8, 16, 24].map(|word| ram.read(at + word)));
            // Reserved bits and those of features that are not used: table 7.
            assert_eq!(entry[0] & 0x99f0_0000_0000_01fc, 0);
            assert_eq!(entry[1] & !(0xffff | MANAGEMENT), 0);
            assert_eq!(entry[2] & 0x08f0_0000_0000_0020, 0);
            assert_eq!(entry[3], 0);
            Some(entry)
        }

        /// A device reads or writes: what it reaches, if anything.
        fn access(&mut self, source: Source, at: u64) -> Option<u64> {
            if self.control & ON == 0 {
                return Some(at);
            }
            let entry = self.device(source).unwrap_or([1, 0, 0, 0]);
            if entry[0] & 1 == 0 {
                return Some(at);
            }
            let mut found = None;
            if entry[0] & TRANSLATED != 0 {
                let number = entry[1] as u16;
                assert_ne!(number, 0);
                assert_eq!(entry[0] & READ_WRITE, READ_WRITE);
                let ram = self.ram.clone();
                let page = *self.addresses.entry((number, at & !0xfff)).or_insert_with(|| {
                    ram.0.borrow().walk(Format::Amd, entry[0] & 0x000f_ffff_ffff_f000, (entry[0] >> 9 & 7) as u32, at & !0xfff)
                });
                found = page.map(|page| page | at & 0xfff);
            }
            if found.is_none() {
                self.event(2 << 60 | 1 << 53 | u64::from(source.0), at);
            }
            found
        }

        /// A device writes `data` to the interrupt address: the vector and CPU that it comes to.
        fn interrupt(&mut self, source: Source, address: u64, data: u32) -> Option<(u8, u8)> {
            assert_eq!(address >> 20, 0xfee);
            let old = Some((data as u8, (address >> 12) as u8));
            if self.control & ON == 0 {
                return old;
            }
            let entry = self.device(source).map_or(1, |entry| entry[2]);
            if entry & 1 == 0 {
                return old;
            }
            // Fixed ones. The others have a bit each.
            let pass = match data >> 8 & 7 {
                0 => None,
                4 => Some(58),
                5 => Some(56),
                7 => Some(57),
                other => panic!("{other}"),
            };
            if let Some(bit) = pass {
                return old.filter(|_| entry >> bit & 1 != 0);
            }
            let number = (data & 0x7ff) as u16;
            let mut value = 0;
            match entry >> 60 & 3 {
                0 => {}
                2 if u32::from(number) < 1 << (entry >> 1 & 0xf) => {
                    let ram = self.ram.clone();
                    value = *self.interrupts.entry((source.0, number)).or_insert_with(|| {
                        let word = ram.read((entry & TABLE) + u64::from(number) / 2 * 8);
                        (word >> (u32::from(number) % 2 * 32)) as u32
                    });
                    assert_eq!(value & 0xff00_00de, 0);
                }
                other => panic!("{other}"),
            }
            if value & 1 == 0 {
                self.event(2 << 60 | 1 << 51 | u64::from(source.0), address);
                return None;
            }
            Some(((value >> 16) as u8, (value >> 8) as u8))
        }
    }

    impl Registers for Model {
        fn read32(&self, at: u64) -> u32 {
            panic!("{at:x}")
        }
        fn write32(&mut self, at: u64, _: u32) {
            panic!("{at:x}")
        }
        fn read64(&self, at: u64) -> u64 {
            match at {
                CONTROL => self.control,
                STATUS => self.status,
                COMMAND_HEAD | EVENT_HEAD | EVENT_TAIL => self.register(at),
                _ => panic!("{at:x}"),
            }
        }
        fn write64(&mut self, at: u64, value: u64) {
            match at {
                CONTROL if self.mood == Mood::Dead => {}
                CONTROL => {
                    self.control = value;
                    for (on, run) in [(COMMANDS_ON, COMMANDS_RUN), (EVENTS_ON, EVENTS_RUN)] {
                        if value & ON == 0 || value & on == 0 {
                            self.status &= !run;
                        } else if run == COMMANDS_RUN || self.status & LOST_EVENTS == 0 {
                            self.status |= run;
                        }
                    }
                }
                STATUS => self.status &= !(value & CLEAR),
                COMMAND_TAIL => {
                    self.registers.insert(at, value);
                    self.work();
                }
                DEVICES | COMMANDS | EVENTS | EXCLUSION | COMMAND_HEAD => {
                    assert_eq!(self.control & ON, 0, "changed while it is on");
                    self.registers.insert(at, value);
                }
                EVENT_HEAD | EVENT_TAIL => {
                    assert!(at == EVENT_HEAD || self.status & EVENTS_RUN == 0);
                    self.registers.insert(at, value);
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

    fn setup(ram: &mut Shared) -> Setup {
        // The pages of `Ram` lie in a row.
        let devices = ram.page().unwrap();
        assert_eq!(ram.page(), Some(devices + PAGE));
        Setup { devices, pages: 2, commands: ram.page().unwrap(), events: ram.page().unwrap(), answer: ANSWER }
    }

    /// The I/O APIC may send all kinds, as real tables say, and system management messages.
    fn said() -> Amd {
        Amd { flags: 0b0011_0101, special: vec![(CHIP.0, 0xd7), (0xffff, 0xff)], ..Amd::default() }
    }

    fn start(ram: &mut Shared, model: &mut Model) -> Result<Unit, Error> {
        let setup = setup(ram);
        let features = u64::from(model.all) << 6;
        Unit::start(model, ram, features, &said(), setup)
    }

    fn started(pages: usize) -> (Shared, Model, Unit) {
        let mut ram = Shared::new(Ram::new(pages));
        let mut model = Model::new(&ram);
        let unit = start(&mut ram, &mut model).unwrap();
        (ram, model, unit)
    }

    #[test]
    fn starts_and_blocks_everything() {
        let (_, mut model, _) = started(10);
        assert_eq!(model.control, 0b10 | 1 << 9 | COHERENT | EVENTS_ON | COMMANDS_ON | ON);
        for source in [Source(0), DISK, CHIP, Source(0xff), PAST, Source(0xffff)] {
            assert_eq!(model.access(source, 0x1000), None);
        }
        // Interrupts are left alone until they are checked.
        assert_eq!(model.interrupt(DISK, 0xfee0_3000, 0xf0), Some((0xf0, 3)));
        let mut ram = Shared::new(Ram::new(10));
        let setup = setup(&mut ram);
        let imitated = Amd { no_tables: true, ..Amd::default() };
        assert!(matches!(Unit::start(&mut model, &mut ram, 0, &imitated, setup), Err(Error::Unsupported(_))));
    }

    #[test]
    fn what_was_on_is_turned_off_and_forgotten() {
        for all in [true, false] {
            let mut ram = Shared::new(Ram::new(10));
            let mut model = Model::new(&ram);
            model.all = all;
            model.control = ON | COMMANDS_ON | EVENTS_ON | 0b101 << 5 | 1 << 17 | 1 << 22;
            model.status = COMMANDS_RUN | EVENTS_RUN | CLEAR;
            model.answer = 1;
            model.registers.insert(EXCLUSION, 0x9003);
            // What it remembers from then would let devices through.
            model.devices.insert(DISK.0, [0; 4]);
            model.devices.insert(USB.0, [0x9000 | READ_WRITE | 3 << 9 | 3, 0xffff, 0, 0]);
            model.addresses.insert((0xffff, 0x1000), Some(0x1000));
            model.interrupts.insert((DISK.0, 64), 0x0040_0001);
            start(&mut ram, &mut model).unwrap();
            assert_eq!(model.control & (KEPT | 1 << 17), 0b101 << 5 | 1 << 22);
            assert_eq!((model.register(EXCLUSION), model.status), (0, COMMANDS_RUN | EVENTS_RUN));
            assert_eq!((model.access(DISK, 0x1000), model.access(USB, 0x1000)), (None, None));
            assert!(model.addresses.is_empty() && model.interrupts.is_empty());
            assert_eq!(model.taken > 0x1_0000, !all);
        }
    }

    #[test]
    fn only_the_device_with_the_domain_and_only_until_it_is_detached() {
        let (mut ram, mut model, mut unit) = started(20);
        // Both have tried before, and the unit remembers that there was nothing.
        assert_eq!((model.access(DISK, WINDOW.start), model.access(USB, WINDOW.start)), (None, None));
        let mut first = Domain::new(&mut ram, Format::Amd, 3, true).unwrap();
        let at = first.add(&mut ram, 0x1000_0000, PAGE, &[]).unwrap();
        unit.attach(&mut model, &mut ram, DISK, &first, 1).unwrap();
        assert_eq!(model.access(DISK, at + 5), Some(0x1000_0005));
        assert_eq!((model.access(DISK, at + PAGE), model.access(USB, at)), (None, None));
        let mut second = Domain::new(&mut ram, Format::Amd, 3, true).unwrap();
        second.add(&mut ram, 0x2000_0000, PAGE, &[]).unwrap();
        // What the firmware says of system management messages is kept.
        for source in [USB, CHIP] {
            unit.attach(&mut model, &mut ram, source, &second, 2).unwrap();
            assert_eq!(model.access(source, at), Some(0x2000_0000));
        }
        assert_eq!(model.devices[&CHIP.0][1], 1 << 40 | 2);
        assert!(matches!(unit.attach(&mut model, &mut ram, PAST, &second, 2), Err(Error::Unsupported(_))));

        unit.detach(&mut model, &mut ram, DISK, 1).unwrap();
        unit.detach(&mut model, &mut ram, CHIP, 2).unwrap();
        assert_eq!((model.access(DISK, at), model.access(CHIP, at)), (None, None));
        assert_eq!(model.devices[&CHIP.0][..2], [BLOCKED, 1 << 40]);
        first.free(&mut ram);
    }

    #[test]
    fn memory_comes_and_goes_while_the_device_works() {
        let (mut ram, mut model, mut unit) = started(20);
        let mut domain = Domain::new(&mut ram, Format::Amd, 3, true).unwrap();
        domain.map(&mut ram, 0, 0x1000_0000, PAGE).unwrap();
        unit.attach(&mut model, &mut ram, DISK, &domain, 1).unwrap();
        let at = 64 << 30;
        // The unit remembers that nothing was there.
        assert_eq!(model.access(DISK, at), None);
        domain.map(&mut ram, at, 0x3000_0000, 2 * PAGE).unwrap();
        unit.refresh(&mut model, &mut ram, 1).unwrap();
        assert_eq!((model.access(DISK, at), model.access(DISK, at + PAGE)), (Some(0x3000_0000), Some(0x3000_1000)));
        // It is not gone before the unit has answered.
        domain.unmap(&mut ram, at, 2 * PAGE);
        let tables = domain.take_unlinked();
        assert_eq!(model.access(DISK, at), Some(0x3000_0000));
        model.mood = Mood::Silent;
        assert_eq!(unit.refresh(&mut model, &mut ram, 1), Err(Error::Timeout));
        assert_eq!(model.access(DISK, at), Some(0x3000_0000));
        model.mood = Mood::Works;
        unit.refresh(&mut model, &mut ram, 1).unwrap();
        super::super::domain::free_unlinked(&mut ram, tables);
        assert_eq!((model.access(DISK, at), model.access(DISK, at + PAGE), model.access(DISK, 0)), (None, None, Some(0x1000_0000)));
    }

    #[test]
    fn the_commands_go_round() {
        let (mut ram, mut model, mut unit) = started(20);
        for round in 0..1000 {
            let mut domain = Domain::new(&mut ram, Format::Amd, 3, true).unwrap();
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
        let mut domain = Domain::new(&mut ram, Format::Amd, 3, true).unwrap();
        let at = domain.add(&mut ram, 0x1000_0000, PAGE, &[]).unwrap();
        unit.attach(&mut model, &mut ram, DISK, &domain, 1).unwrap();
        assert!(model.access(DISK, at).is_some());
        model.mood = Mood::Silent;
        // The unit still remembers, and its commands fill up without running over.
        for call in 0..200 {
            let result = unit.detach(&mut model, &mut ram, DISK, 1);
            assert!(matches!(result, Err(Error::Timeout | Error::Queue)), "{call}");
            assert!(call < 100 || result == Err(Error::Queue));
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
    fn a_unit_that_does_not_start_is_reported_and_stops() {
        for mood in [Mood::Silent, Mood::Refuses, Mood::Dead] {
            let mut ram = Shared::new(Ram::new(10));
            let mut model = Model::new(&ram);
            model.mood = mood;
            assert!(start(&mut ram, &mut model).is_err());
            assert_eq!(stop(&mut model), Ok(()));
            assert_eq!(model.control & ON, 0);
        }
    }

    #[test]
    fn only_the_interrupt_that_the_device_was_given() {
        let (mut ram, mut model, mut unit) = started(20);
        let give = |vector, level| Interrupt { vector, cpu: 3, level, from: Senders::One(0) };
        // Before they are checked there is nothing to allow.
        assert_eq!(unit.allow(&mut model, &mut ram, DISK, give(64, false)), Ok(()));
        assert_eq!(model.interrupt(DISK, 0xfee0_1000, 64), Some((64, 1)));
        unit.check_interrupts(&mut model, &mut ram).unwrap();
        assert!(unit.checks_interrupts());
        for source in [DISK, USB, PAST] {
            assert_eq!(model.interrupt(source, 0xfee0_3000, 64), None);
        }
        // NMI, INIT and ExtINT: only from where the firmware says so.
        for kind in [4, 5, 7] {
            assert_eq!(model.interrupt(DISK, 0xfee0_0000, kind << 8), None);
            assert!(model.interrupt(CHIP, 0xfee0_0000, kind << 8).is_some());
        }

        // Next to each other, and in tables that share a page.
        unit.allow(&mut model, &mut ram, DISK, give(64, false)).unwrap();
        unit.allow(&mut model, &mut ram, DISK, give(65, false)).unwrap();
        unit.allow(&mut model, &mut ram, CHIP, give(255, true)).unwrap();
        assert_eq!(model.interrupt(DISK, 0xfee0_0000, 64), Some((64, 3)));
        assert_eq!(model.interrupt(DISK, 0xfee0_0000, 65), Some((65, 3)));
        assert_eq!(model.interrupt(CHIP, 0xfee0_0000, 255), Some((255, 3)));
        assert_eq!(model.interrupts[&(CHIP.0, 255)] & 1 << 5, 1 << 5);
        for (source, vector) in [(DISK, 63), (DISK, 66), (DISK, 255), (USB, 64), (CHIP, 64)] {
            assert_eq!(model.interrupt(source, 0xfee0_0000, vector), None);
        }
        // Memory is another matter.
        assert_eq!(model.access(DISK, 0x1000), None);

        unit.disallow(&mut model, &mut ram, DISK, 64).unwrap();
        assert_eq!(model.interrupt(DISK, 0xfee0_0000, 64), None);
        assert_eq!(model.interrupt(DISK, 0xfee0_0000, 65), Some((65, 3)));
        assert_eq!(unit.disallow(&mut model, &mut ram, USB, 64), Ok(()));
        // Two tables so far, in one page. Five need another.
        let left = ram.0.borrow().left;
        for device in 1..=3 {
            unit.allow(&mut model, &mut ram, Source(device), give(70, false)).unwrap();
        }
        assert_eq!(ram.0.borrow().left, left - 1);
        assert_eq!(model.interrupt(Source(3), 0xfee0_0000, 70), Some((70, 3)));
    }

    #[test]
    fn interrupts_that_cannot_be_checked_are_reported() {
        let (mut ram, mut model, mut unit) = started(20);
        model.mood = Mood::Silent;
        assert_eq!(unit.check_interrupts(&mut model, &mut ram), Err(Error::Stuck));
        assert!(!unit.checks_interrupts());
        let (mut ram, mut model, mut unit) = started(20);
        unit.check_interrupts(&mut model, &mut ram).unwrap();
        let interrupt = Interrupt { vector: 64, cpu: 0, level: false, from: Senders::One(0) };
        unit.allow(&mut model, &mut ram, DISK, interrupt).unwrap();
        model.mood = Mood::Silent;
        assert_eq!(unit.disallow(&mut model, &mut ram, DISK, 64), Err(Error::Timeout));
    }

    #[test]
    fn faults_are_read_once_and_go_on_after_too_many() {
        let (mut ram, mut model, mut unit) = started(10);
        unit.check_interrupts(&mut model, &mut ram).unwrap();
        for round in 0..3 {
            assert!(!unit.faults(&mut model, &mut ram, |fault| panic!("{fault:?}")));
            model.access(USB, 0x7777_7123);
            model.interrupt(DISK, 0xfee0_0000, 64);
            // A command that it did not understand, which is not a device's.
            model.event(5 << 60, 0x1000);
            let mut seen = Vec::new();
            assert!(!unit.faults(&mut model, &mut ram, |fault| seen.push(fault)));
            assert_eq!(seen, [
                Fault { source: USB, address: 0x7777_7000, write: true, interrupt: false, reason: 2 },
                Fault { source: DISK, address: 0xfee0_0000, write: false, interrupt: true, reason: 2 },
            ], "{round}");
            for _ in 0..300 {
                model.access(USB, 0x1000);
            }
            let mut count = 0;
            assert!(unit.faults(&mut model, &mut ram, |_| count += 1));
            assert_eq!(count, 255);
        }
        assert_eq!(fault(8 << 60 | 5 << 57 | 0x10, 0xfee0_0000).map(|f| (f.source, f.interrupt)), Some((DISK, true)));
        assert_eq!(fault(8 << 60 | 1 << 57 | 0x10, 0x1000).map(|f| (f.write, f.interrupt)), Some((false, false)));
        assert_eq!(fault(1 << 60 | 0x10, 0).map(|f| f.reason), Some(1));
        assert_eq!(fault(0, 0), None);
    }
}
