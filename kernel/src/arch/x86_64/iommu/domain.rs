// SPDX-License-Identifier: MIT OR Apache-2.0

//! What one assigned device can reach (ADR-0062 section 2): page tables that only its IOMMU reads,
//! and the addresses that the device sees. A virtual machine's own memory is described by the same kind of tables, for
//! the CPU. Pure logic: `tools/kernel-host-tests` runs the tests.
//!
//! Intel: VT-d specification 5.20, sections 3.7 and 9.8 (second-stage tables, legacy mode). AMD:
//! IOMMU specification 3.10, section 2.2.3.
//!
//! A driver's domain only grows: its buffers go back all at once, when the device is detached and the IOMMU has
//! confirmed it. From a virtual machine memory is also taken while it runs ([`Domain::unmap`]). Then whoever reads the
//! tables, a CPU or an IOMMU, may remember what was there, and a table that has become empty waits until that is forgotten.

pub const PAGE: u64 = 4096;
const ENTRIES: u64 = 512;
/// What an entry one level up maps, if it is itself a page.
const LARGE: u64 = PAGE * ENTRIES;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

/// The window for buffers: below 4 GiB for devices with 32-bit addresses, and below the addresses
/// that mean an interrupt (`0xfee0_0000`). Not from 0, so that an address of 0 is always an error.
pub const WINDOW: core::ops::Range<u64> = 0x1000_0000..0xfe00_0000;

/// Whose tables.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Intel,
    Amd,
    /// A virtual machine's memory, for Intel's CPUs and AMD's.
    #[cfg(feature = "hypervisor")]
    Ept,
    #[cfg(feature = "hypervisor")]
    Npt,
}

impl Format {
    /// What an entry has beside an address: it is there, and gives reading and writing. `level` is
    /// that of the table it leads to, 0 for a page.
    const fn entry(self, level: u32) -> u64 {
        match self {
            Format::Intel => 0b11,
            Format::Amd => 0b11 << 61 | (level as u64) << 9 | 1,
            // Reading, writing and code. A page says for itself which of them it allows.
            #[cfg(feature = "hypervisor")]
            Format::Ept | Format::Npt => 0b111,
        }
    }

    /// What a page of 2 MiB has besides. AMD's IOMMU needs no more than that no table follows.
    const fn large(self) -> u64 {
        match self {
            Format::Amd => 0,
            _ => 1 << 7,
        }
    }

    /// Does an entry in a table of `level` lead to another table?
    const fn is_table(self, entry: u64, level: u32) -> bool {
        level > 0 && match self {
            Format::Amd => entry & 0b111 << 9 != 0,
            _ => entry & 1 << 7 == 0,
        }
    }
}

/// Where the tables lie.
pub trait Memory {
    /// The physical address of a page with only zeros, which the IOMMU sees as such.
    fn page(&mut self) -> Option<u64>;
    fn free(&mut self, page: u64);
    /// The entry at a physical address.
    fn read(&self, entry: u64) -> u64;
    /// Write an entry so that the IOMMU sees it: with a cache flush if it does not see the CPU's
    /// caches (`ECAP.C` is 0).
    fn write(&mut self, entry: u64, value: u64);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// Not whole pages, nothing at all, or past the end of what the tables can hold.
    Range,
    /// Something is mapped there already.
    Taken,
    Memory,
}

/// Memory that the firmware keeps for the device, from `base` up to `end`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Span {
    pub base: u64,
    pub end: u64,
}

pub struct Domain {
    format: Format,
    root: u64,
    levels: u32,
    /// The unit knows pages of 2 MiB.
    large: bool,
    /// Where the search for the next buffer's address starts. Addresses are never used twice.
    next: u64,
    /// The first of the tables that nothing leads to any more, or 0. Each begins with the address of the next, which as
    /// an entry says that nothing is there.
    #[cfg(feature = "hypervisor")]
    unlinked: u64,
}

impl Domain {
    /// `levels` is 3 (39-bit addresses) or 4 (48-bit).
    pub fn new(memory: &mut impl Memory, format: Format, levels: u32, large: bool) -> Option<Domain> {
        debug_assert!(matches!(levels, 3 | 4));
        Some(Domain { format, root: memory.page()?, levels, large, next: WINDOW.start, #[cfg(feature = "hypervisor")] unlinked: 0 })
    }

    /// The physical address of the top table.
    pub fn root(&self) -> u64 {
        self.root
    }

    pub fn levels(&self) -> u32 {
        self.levels
    }

    /// Let the device reach a buffer, and return the address that it is to use. The buffer is
    /// aligned to its own size there too. `reserved` are the device's ranges from [`Self::map`].
    pub fn add(&mut self, memory: &mut impl Memory, phys: u64, bytes: u64, reserved: &[Span]) -> Result<u64, Error> {
        if !bytes.is_power_of_two() || bytes < PAGE {
            return Err(Error::Range);
        }
        let mut at = self.next.checked_next_multiple_of(bytes).ok_or(Error::Range)?;
        let end = loop {
            let end = at.checked_add(bytes).filter(|&end| end <= WINDOW.end).ok_or(Error::Range)?;
            match reserved.iter().find(|span| span.base < end && at < span.end) {
                Some(span) => at = span.end.checked_next_multiple_of(bytes).ok_or(Error::Range)?,
                None => break end,
            }
        };
        self.map(memory, at, phys, bytes)?;
        self.next = end;
        Ok(at)
    }

    /// Let the device reach `bytes` at `phys` by the address `at`. All of it or, on an error,
    /// nothing: every table is made before the first page can be reached. Once the domain is attached, some units
    /// have to be told.
    pub fn map(&mut self, memory: &mut impl Memory, at: u64, phys: u64, bytes: u64) -> Result<(), Error> {
        self.map_as(memory, at, phys, bytes, self.format.entry(0), self.large)
    }

    /// As [`Self::map`], with what each entry has beside the address, and whether pages of 2 MiB may be used.
    pub fn map_as(
        &mut self, memory: &mut impl Memory, at: u64, phys: u64, bytes: u64, flags: u64, large: bool,
    ) -> Result<(), Error> {
        let limit = 1u64 << (12 + 9 * self.levels);
        at.checked_add(bytes).filter(|&end| end <= limit).ok_or(Error::Range)?;
        let last = phys.checked_add(bytes).ok_or(Error::Range)?;
        if bytes == 0 || !(at | phys | bytes).is_multiple_of(PAGE) || last > ADDRESS {
            return Err(Error::Range);
        }
        for write in [false, true] {
            let mut offset = 0;
            while offset < bytes {
                let large = large && ((at + offset) | (phys + offset)).is_multiple_of(LARGE) && bytes - offset >= LARGE;
                let (entry, size) = self.leaf(memory, at + offset, large)?;
                if write {
                    memory.write(entry, (phys + offset) | flags | if size == LARGE { self.format.large() } else { 0 });
                } else if memory.read(entry) != 0 {
                    return Err(Error::Taken);
                }
                offset += size;
            }
        }
        Ok(())
    }

    /// Where the entry of a page is, with the tables above it, and the size of the page: large only if that is asked for and
    /// there is no table for smaller ones.
    fn leaf(&self, memory: &mut impl Memory, at: u64, large: bool) -> Result<(u64, u64), Error> {
        let mut table = self.root;
        for level in (1..self.levels).rev() {
            let entry = slot(table, at, level);
            let mut value = memory.read(entry);
            if value == 0 {
                if large && level == 1 {
                    return Ok((entry, LARGE));
                }
                value = memory.page().ok_or(Error::Memory)? | self.format.entry(level);
                memory.write(entry, value);
            } else if !self.format.is_table(value, level) {
                return Err(Error::Taken);
            }
            table = value & ADDRESS;
        }
        Ok((slot(table, at, 0), PAGE))
    }

    /// Take what is mapped in a range away. Nothing there is fine too, but a page of 2 MiB must be in it as a whole. Whoever
    /// reads the tables may go on using the pages, and the tables, until it has been made to forget them.
    #[cfg(feature = "hypervisor")]
    pub fn unmap(&mut self, memory: &mut impl Memory, at: u64, bytes: u64) {
        let end = at + bytes;
        let mut at = at;
        while at < end {
            // Down to the page, or to where there is nothing. The entries on the way, by the level of their table.
            let mut way = [0; 4];
            let (mut table, mut level) = (self.root, self.levels - 1);
            let value = loop {
                way[level as usize] = slot(table, at, level);
                let value = memory.read(way[level as usize]);
                if value == 0 || !self.format.is_table(value, level) {
                    break value;
                }
                table = value & ADDRESS;
                level -= 1;
            };
            if value != 0 {
                memory.write(way[level as usize], 0);
            }
            let mut size = PAGE << (9 * level);
            let next = (at | (size - 1)) + 1;
            // Tables that this was the last of. The top one stays.
            while level + 1 < self.levels && (next >= end || next.is_multiple_of(size * ENTRIES)) {
                let table = way[level as usize] & !(PAGE - 1);
                if (0..ENTRIES).any(|index| memory.read(table + index * 8) != 0) {
                    break;
                }
                level += 1;
                size *= ENTRIES;
                memory.write(way[level as usize], 0);
                memory.write(table, self.unlinked);
                self.unlinked = table;
            }
            at = next;
        }
    }

    /// The tables that [`Self::unmap`] has emptied so far, for [`free_unlinked`].
    #[cfg(feature = "hypervisor")]
    pub fn take_unlinked(&mut self) -> u64 {
        core::mem::take(&mut self.unlinked)
    }

    /// Give the tables back. Only after the IOMMU has confirmed that it does not use them.
    pub fn free(self, memory: &mut impl Memory) {
        #[cfg(feature = "hypervisor")]
        free_unlinked(memory, self.unlinked);
        fn table(memory: &mut impl Memory, format: Format, page: u64, level: u32) {
            if level > 0 {
                for index in 0..ENTRIES {
                    let entry = memory.read(page + index * 8);
                    if entry != 0 && format.is_table(entry, level) {
                        table(memory, format, entry & ADDRESS, level - 1);
                    }
                }
            }
            memory.free(page);
        }
        table(memory, self.format, self.root, self.levels - 1);
    }
}

/// Give back what [`Domain::take_unlinked`] answered, when nobody remembers it.
#[cfg(feature = "hypervisor")]
pub fn free_unlinked(memory: &mut impl Memory, mut table: u64) {
    while table != 0 {
        let next = memory.read(table);
        memory.free(table);
        table = next;
    }
}

/// The real address behind one of a virtual machine's, as its CPU finds it. While that CPU is held
/// up in the guest's exit nothing on the way is given back, so this needs no lock.
#[cfg(feature = "hypervisor")]
pub fn behind(memory: &impl Memory, format: Format, root: u64, levels: u32, at: u64) -> Option<u64> {
    if at >> (12 + 9 * levels) != 0 {
        return None;
    }
    let mut table = root;
    for level in (0..levels).rev() {
        let entry = memory.read(slot(table, at, level));
        // An emptied table begins with the address of another one, which does not have this bit.
        if entry & 1 == 0 {
            return None;
        }
        if !format.is_table(entry, level) {
            let size = PAGE << (9 * level);
            return Some((entry & ADDRESS & !(size - 1)) | at % size);
        }
        table = entry & ADDRESS;
    }
    None
}

fn slot(table: u64, at: u64, level: u32) -> u64 {
    table + (at >> (12 + 9 * level)) % ENTRIES * 8
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::rc::Rc;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    /// Physical memory for tables, with a limit on the number of pages.
    pub struct Ram {
        pub pages: BTreeMap<u64, [u64; 512]>,
        pub left: usize,
        next: u64,
    }

    impl Ram {
        pub fn new(left: usize) -> Ram {
            Ram { pages: BTreeMap::new(), left, next: 0x7_0000_0000 }
        }

        /// What an IOMMU does with an address, and its answer.
        pub fn walk(&self, format: Format, root: u64, levels: u32, at: u64) -> Option<u64> {
            if at >> (12 + 9 * levels) != 0 {
                return None;
            }
            let mut table = root;
            for level in (0..levels).rev() {
                let entry = self.pages[&table][((at >> (12 + 9 * level)) & 511) as usize];
                if entry & 1 == 0 {
                    return None;
                }
                if level == 1 && !format.is_table(entry, level) {
                    assert_eq!(entry & !(ADDRESS & !(LARGE - 1)), format.entry(0) | format.large(), "reserved bits");
                    return Some(entry & ADDRESS | at & (LARGE - PAGE) | at & 0xfff);
                }
                assert_eq!(entry & !ADDRESS, format.entry(level), "reserved bits");
                table = entry & ADDRESS;
            }
            Some(table | at & 0xfff)
        }
    }

    impl Memory for Ram {
        fn page(&mut self) -> Option<u64> {
            self.left = self.left.checked_sub(1)?;
            self.next += PAGE;
            self.pages.insert(self.next, [0; 512]);
            Some(self.next)
        }
        fn free(&mut self, page: u64) {
            self.pages.remove(&page).expect("freed twice");
            self.left += 1;
        }
        fn read(&self, entry: u64) -> u64 {
            self.pages[&(entry & !0xfff)][(entry % PAGE / 8) as usize]
        }
        fn write(&mut self, entry: u64, value: u64) {
            self.pages.get_mut(&(entry & !0xfff)).unwrap()[(entry % PAGE / 8) as usize] = value;
        }
    }

    /// Memory that a model of a unit reads too.
    #[derive(Clone)]
    pub struct Shared(pub Rc<RefCell<Ram>>);

    impl Shared {
        pub fn new(ram: Ram) -> Shared {
            Shared(Rc::new(RefCell::new(ram)))
        }
    }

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

    /// Every page that the device can reach, found by reading the tables.
    fn reachable(ram: &Ram, domain: &Domain) -> Vec<(u64, u64)> {
        fn table(ram: &Ram, format: Format, page: u64, level: u32, at: u64, found: &mut Vec<(u64, u64)>) {
            for (index, entry) in ram.pages[&page].iter().enumerate() {
                let at = at | (index as u64) << (12 + 9 * level);
                match (*entry, level) {
                    (0, _) => {}
                    (entry, 0) => found.push((at, entry & ADDRESS)),
                    (entry, _) if format.is_table(entry, level) => table(ram, format, entry & ADDRESS, level - 1, at, found),
                    (entry, _) => found.extend((0..512).map(|page| (at + page * PAGE, (entry & ADDRESS) + page * PAGE))),
                }
            }
        }
        let mut found = Vec::new();
        table(ram, domain.format, domain.root, domain.levels - 1, 0, &mut found);
        found
    }

    #[test]
    fn a_device_reaches_its_buffers_and_nothing_else() {
        for (format, levels) in [(Format::Intel, 3), (Format::Intel, 4), (Format::Amd, 3), (Format::Amd, 4)] {
            let mut ram = Ram::new(100);
            let mut domain = Domain::new(&mut ram, format, levels, true).unwrap();
            assert!(reachable(&ram, &domain).is_empty());
            let first = domain.add(&mut ram, 0x1_2345_6000, PAGE, &[]).unwrap();
            let second = domain.add(&mut ram, 0x40_0000, 16 * PAGE, &[]).unwrap();
            assert_eq!(first, WINDOW.start);
            assert_eq!(second % (16 * PAGE), 0);
            let mut expected = Vec::from([(first, 0x1_2345_6000)]);
            expected.extend((0..16).map(|page| (second + page * PAGE, 0x40_0000 + page * PAGE)));
            assert_eq!(reachable(&ram, &domain), expected);
            assert_eq!(ram.walk(format, domain.root(), levels, second + 0x5123), Some(0x40_5123));
            // One buffer of each kind costs one table a level.
            assert_eq!(ram.pages.len(), levels as usize);
            domain.free(&mut ram);
            assert!(ram.pages.is_empty());
        }
    }

    #[cfg(feature = "hypervisor")]
    #[test]
    fn a_guests_address_leads_where_its_tables_do() {
        for (format, large) in [(Format::Ept, true), (Format::Npt, true), (Format::Ept, false), (Format::Npt, false)] {
            let mut ram = Ram::new(100);
            let mut domain = Domain::new(&mut ram, format, 4, large).unwrap();
            // A page before, two large ones, and a page after.
            let (at, phys, bytes) = (0x30_003f_f000, 0x7f_f000, 2 * LARGE + 2 * PAGE);
            domain.map(&mut ram, at, phys, bytes).unwrap();
            let look = |at| behind(&ram, format, domain.root(), 4, at);
            for (at, phys) in reachable(&ram, &domain) {
                assert_eq!((look(at), look(at + 0xabc)), (Some(phys), Some(phys + 0xabc)), "{at:x}");
            }
            // Beside it, in other tables, with address bits that the tables do not have, and what has been taken away.
            for outside in [at - 1, at + bytes, 0, 1 << 47, at | 1 << 48, u64::MAX] {
                assert_eq!(look(outside), None, "{outside:x}");
            }
        }
    }

    #[test]
    fn without_memory_nothing_is_reached() {
        for left in 1..5 {
            let mut ram = Ram::new(left);
            let mut domain = Domain::new(&mut ram, Format::Intel, 3, true).unwrap();
            // Over the edge between two of the lowest tables: they and one above are needed.
            let result = domain.map(&mut ram, 0x1ff000, 0x5000_0000, 2 * PAGE);
            assert_eq!(result, if left < 4 { Err(Error::Memory) } else { Ok(()) });
            assert_eq!(reachable(&ram, &domain).len(), if left < 4 { 0 } else { 2 });
            domain.free(&mut ram);
            assert_eq!(ram.left, left);
        }
    }

    #[test]
    fn nothing_is_mapped_over_and_no_odd_range() {
        let mut ram = Ram::new(100);
        let mut domain = Domain::new(&mut ram, Format::Intel, 3, true).unwrap();
        domain.map(&mut ram, 0x3000, 0x8000, PAGE).unwrap();
        assert_eq!(domain.map(&mut ram, 0x1000, 0x10000, 4 * PAGE), Err(Error::Taken));
        assert_eq!(reachable(&ram, &domain), [(0x3000, 0x8000)]);
        for (at, phys, bytes) in [
            (0x1000, 0x1000, 0),
            (0x1001, 0x1000, PAGE),
            (0x1000, 0x1800, PAGE),
            (0x1000, 0x1000, PAGE + 1),
            ((1 << 39) - PAGE, 0x1000, 2 * PAGE),
            (u64::MAX - 0xfff, 0x1000, PAGE),
            (0x1000, u64::MAX - 0xfff, PAGE),
            (0x1000, 1 << 52, PAGE),
        ] {
            assert_eq!(domain.map(&mut ram, at, phys, bytes), Err(Error::Range), "{at:x} {phys:x} {bytes:x}");
        }
        domain.map(&mut ram, (1 << 39) - PAGE, 0x1000, PAGE).unwrap();
    }

    #[test]
    fn large_pages_where_they_fit() {
        for (format, levels, large) in [(Format::Intel, 3, true), (Format::Intel, 4, true), (Format::Amd, 3, true), (Format::Intel, 3, false)] {
            let mut ram = Ram::new(100);
            let mut domain = Domain::new(&mut ram, format, levels, large).unwrap();
            // A page before, two large ones, and a page after.
            let (at, phys, bytes) = (0x3f_f000, 0x7f_f000, 2 * LARGE + 2 * PAGE);
            domain.map(&mut ram, at, phys, bytes).unwrap();
            let expected = (0..bytes / PAGE).map(|page| (at + page * PAGE, phys + page * PAGE)).collect::<Vec<_>>();
            assert_eq!(reachable(&ram, &domain), expected);
            for (at, phys) in expected {
                assert_eq!(ram.walk(format, domain.root(), levels, at + 0x123), Some(phys + 0x123));
            }
            assert_eq!(ram.pages.len(), levels as usize + 1 + if large { 0 } else { 2 });
            // Nothing over them, neither small nor large, and a table for small ones stays one.
            for bytes in [PAGE, LARGE] {
                assert_eq!(domain.map(&mut ram, 0x40_0000, 0x1000_0000, bytes), Err(Error::Taken));
            }
            assert_eq!(domain.map(&mut ram, 0x20_0000, 0x1000_0000, LARGE), Err(Error::Taken));
            // Not aligned to each other: small ones.
            domain.map(&mut ram, 0x4000_0000, 0x1000_1000, LARGE).unwrap();
            assert_eq!(ram.walk(format, domain.root(), levels, 0x401f_f000), Some(0x1020_0000));
            domain.free(&mut ram);
            assert!(ram.pages.is_empty());
        }
    }

    #[test]
    fn what_is_taken_back_is_gone_and_the_rest_stays() {
        for (format, levels) in [(Format::Intel, 3), (Format::Amd, 3), (Format::Ept, 4), (Format::Npt, 4)] {
            let mut ram = Ram::new(100);
            let mut domain = Domain::new(&mut ram, format, levels, true).unwrap();
            domain.map(&mut ram, 0, 0x100_0000, 4 * PAGE).unwrap();
            let low = ram.pages.len();
            // In a GiB of its own: a page, two large ones, a page. Beside it, in the same lowest table, another.
            let (at, phys, bytes) = ((8 << 30) + LARGE - PAGE, 0x7f_f000, 2 * LARGE + 2 * PAGE);
            domain.map(&mut ram, at, phys, bytes).unwrap();
            domain.map(&mut ram, at + bytes, 0x5000_0000, PAGE).unwrap();
            let all = ram.pages.len();
            domain.unmap(&mut ram, at, bytes);
            // Whoever remembers the emptied table finds nothing in it, and it is not free yet.
            assert_eq!(ram.pages.len(), all);
            let gone = domain.take_unlinked();
            assert_eq!(ram.pages[&gone].iter().filter(|&&entry| entry & 0b111 != 0).count(), 0);
            free_unlinked(&mut ram, gone);
            assert_eq!(ram.pages.len(), all - 1);
            let first = (0..4).map(|page| (page * PAGE, 0x100_0000 + page * PAGE));
            assert_eq!(reachable(&ram, &domain), first.clone().chain([(at + bytes, 0x5000_0000)]).collect::<Vec<_>>());
            // A second time, with nothing there. Then the last one, and the tables above go too.
            domain.unmap(&mut ram, at, bytes);
            assert_eq!(domain.take_unlinked(), 0);
            domain.unmap(&mut ram, at + bytes, PAGE);
            let gone = domain.take_unlinked();
            free_unlinked(&mut ram, gone);
            assert_eq!((ram.pages.len(), reachable(&ram, &domain)), (low, first.collect()));
            // Where small pages were, a large one fits again.
            domain.map(&mut ram, 8 << 30, 0x4000_0000, 512 * LARGE).unwrap();
            assert_eq!(ram.pages.len(), low + 1);
            domain.unmap(&mut ram, 8 << 30, 512 * LARGE);
            domain.unmap(&mut ram, 0, 4 * PAGE);
            assert_eq!(reachable(&ram, &domain), []);
            domain.free(&mut ram);
            assert!(ram.pages.is_empty());
        }
    }

    #[test]
    fn addresses_avoid_what_the_firmware_reserved() {
        let mut ram = Ram::new(2000);
        let mut domain = Domain::new(&mut ram, Format::Intel, 3, true).unwrap();
        let reserved = [
            Span { base: WINDOW.start + 8 * PAGE, end: WINDOW.start + 9 * PAGE },
            Span { base: WINDOW.start, end: WINDOW.start + PAGE },
        ];
        for span in reserved {
            domain.map(&mut ram, span.base, span.base, span.end - span.base).unwrap();
        }
        assert_eq!(domain.add(&mut ram, 0x10_0000, 4 * PAGE, &reserved), Ok(WINDOW.start + 4 * PAGE));
        assert_eq!(domain.add(&mut ram, 0x20_0000, 8 * PAGE, &reserved), Ok(WINDOW.start + 16 * PAGE));
        // All of the window is taken: an error, and never an address outside it.
        let all = [Span { base: WINDOW.start, end: WINDOW.end }];
        assert_eq!(domain.add(&mut ram, 0x30_0000, PAGE, &all), Err(Error::Range));
        assert_eq!(domain.add(&mut ram, 0x30_0000, 3 * PAGE, &[]), Err(Error::Range));
        assert_eq!(domain.add(&mut ram, 0, 1 << 32, &[]), Err(Error::Range));
    }
}
