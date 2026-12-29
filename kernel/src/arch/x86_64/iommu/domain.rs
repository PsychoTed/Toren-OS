// SPDX-License-Identifier: MIT OR Apache-2.0

//! What one assigned device can reach (ADR-0062 section 2): page tables that only its IOMMU reads,
//! and the addresses that the device sees. Pure logic: `tools/kernel-host-tests` runs the tests.
//!
//! Intel: VT-d specification 5.20, sections 3.7 and 9.8 (second-stage tables, legacy mode). AMD:
//! IOMMU specification 3.10, section 2.2.3.
//!
//! A domain only grows. Buffers go back all at once, when the device is detached and the IOMMU has
//! confirmed it, so there is no way to take out a single page, and no such invalidation to get wrong.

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
}

impl Format {
    /// What an entry has beside an address: it is there, and gives reading and writing. `level` is
    /// that of the table it leads to, 0 for a page.
    const fn entry(self, level: u32) -> u64 {
        match self {
            Format::Intel => 0b11,
            Format::Amd => 0b11 << 61 | (level as u64) << 9 | 1,
        }
    }

    /// For a page of 2 MiB. AMD needs no more than that no table follows.
    const fn large(self) -> u64 {
        self.entry(0) | match self {
            Format::Intel => 1 << 7,
            Format::Amd => 0,
        }
    }

    /// Does an entry in a table of `level` lead to another table?
    const fn is_table(self, entry: u64, level: u32) -> bool {
        level > 0 && match self {
            Format::Intel => entry & 1 << 7 == 0,
            Format::Amd => entry & 0b111 << 9 != 0,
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
}

impl Domain {
    /// `levels` is 3 (39-bit addresses) or 4 (48-bit).
    pub fn new(memory: &mut impl Memory, format: Format, levels: u32, large: bool) -> Option<Domain> {
        debug_assert!(matches!(levels, 3 | 4));
        Some(Domain { format, root: memory.page()?, levels, large, next: WINDOW.start })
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
    /// nothing: every table is made before the first page can be reached. Only before the
    /// domain is attached: some units would have to be told about more.
    pub fn map(&mut self, memory: &mut impl Memory, at: u64, phys: u64, bytes: u64) -> Result<(), Error> {
        let limit = 1u64 << (12 + 9 * self.levels);
        at.checked_add(bytes).filter(|&end| end <= limit).ok_or(Error::Range)?;
        let last = phys.checked_add(bytes).ok_or(Error::Range)?;
        if bytes == 0 || !(at | phys | bytes).is_multiple_of(PAGE) || last > ADDRESS {
            return Err(Error::Range);
        }
        for write in [false, true] {
            let mut offset = 0;
            while offset < bytes {
                let large = self.large && ((at + offset) | (phys + offset)).is_multiple_of(LARGE) && bytes - offset >= LARGE;
                let (entry, size) = self.leaf(memory, at + offset, large)?;
                if write {
                    memory.write(entry, (phys + offset) | if size == LARGE { self.format.large() } else { self.format.entry(0) });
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

    /// Give the tables back. Only after the IOMMU has confirmed that it does not use them.
    pub fn free(self, memory: &mut impl Memory) {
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
                    assert_eq!(entry & !(ADDRESS & !(LARGE - 1)), format.large(), "reserved bits");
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
