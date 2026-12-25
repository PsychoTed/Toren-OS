// SPDX-License-Identifier: MIT OR Apache-2.0

//! The firmware's description of the IOMMU: Intel's DMAR table and AMD's IVRS table
//! (ADR-0062). Untrusted input. Pure logic: nothing here touches hardware or uses the rest of the
//! kernel, and `tools/kernel-host-tests` runs the tests on the build host.
//!
//! Intel: VT-d specification 5.20, chapter 8. AMD: IOMMU specification 3.10, section 5.2.

use alloc::vec::Vec;

pub const MAX_UNITS: usize = 16;
pub const MAX_RANGES: usize = 32;
const PAGE: u64 = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vendor {
    Intel,
    Amd,
}

/// Which devices a unit stands in front of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Covers {
    /// All in its segment that no other unit lists.
    Rest,
    /// Only one device: bus, device and function.
    One(u8, u8, u8),
    /// Those that the table lists.
    Listed,
}

/// A device that the table names by the way to it: its number is only known once every bridge on
/// the way has said which bus is behind it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Scope {
    /// A bridge, with everything behind it.
    pub bridge: bool,
    pub bus: u8,
    /// Device and function of each bridge on the way, and last of the device.
    pub path: Vec<(u8, u8)>,
}

/// Devices that AMD's table names by their numbers, from the first to the last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Numbers {
    pub first: u16,
    pub last: u16,
    /// Their accesses arrive with this number instead of their own.
    pub alias: Option<u16>,
}

impl Numbers {
    pub fn have(&self, number: u16) -> bool {
        (self.first..=self.last).contains(&number)
    }
}

/// What only AMD's table says of a unit.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Amd {
    /// How the firmware wants the unit's control register (table 90).
    pub flags: u8,
    /// It cannot translate addresses: a unit that a virtual machine imitates.
    pub no_tables: bool,
    pub devices: Vec<Numbers>,
    /// I/O APICs and timers: the number that each arrives with, and the messages past the tables
    /// that it needs (table 104).
    pub special: Vec<(u16, u8)>,
}

/// One IOMMU.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unit {
    pub segment: u16,
    /// Physical address of its registers, and how many bytes they take.
    pub base: u64,
    pub size: u64,
    pub covers: Covers,
    /// Intel only.
    pub devices: Vec<Scope>,
    /// The I/O APICs whose interrupts go through it: the number that the MADT gives each, and the
    /// one that its messages arrive with.
    pub chips: Vec<(u8, u16)>,
    pub amd: Amd,
}

/// Memory that the firmware wants a device to keep reaching (Intel RMRR, AMD IVMD).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Range {
    pub base: u64,
    /// The first address after it.
    pub end: u64,
    pub segment: u16,
    /// The devices, Intel only.
    pub devices: Vec<Scope>,
    /// The devices, AMD only: the first number and the last.
    pub numbers: Option<(u16, u16)>,
}

#[derive(Debug)]
pub struct Tables {
    /// The table says that interrupts can be checked too. AMD's units always can, but not without
    /// knowing the I/O APICs' numbers.
    pub interrupts: bool,
    /// The firmware asks for the IOMMU to be left off (`DMA_REMAP_OPT_OUT`).
    pub opt_out: bool,
    pub units: Vec<Unit>,
    pub ranges: Vec<Range>,
    /// How many of each the table has, also those that are not used.
    pub units_seen: usize,
    pub ranges_seen: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// Shorter than its header, or it does not say its own length.
    Length,
    Checksum,
    /// An entry that is too short or goes past the end. What follows it cannot be found.
    Entry,
    Memory,
}

fn bytes<const N: usize>(table: &[u8], at: usize) -> Option<[u8; N]> {
    table.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u16_at(table: &[u8], at: usize) -> Option<u16> {
    bytes(table, at).map(u16::from_le_bytes)
}

fn u64_at(table: &[u8], at: usize) -> Option<u64> {
    bytes(table, at).map(u64::from_le_bytes)
}

/// `table` is the whole table with its header.
pub fn parse(vendor: Vendor, table: &[u8]) -> Result<Tables, Error> {
    let stated = bytes(table, 4).map(u32::from_le_bytes).ok_or(Error::Length)?;
    if table.len() < 48 || usize::try_from(stated) != Ok(table.len()) {
        return Err(Error::Length);
    }
    if table.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
        return Err(Error::Checksum);
    }
    let flags = table[37];
    let intel = vendor == Vendor::Intel;
    let mut found = Tables {
        interrupts: intel && flags & 1 != 0,
        opt_out: intel && flags & (1 << 3) != 0,
        units: Vec::new(),
        ranges: Vec::new(),
        units_seen: 0,
        ranges_seen: 0,
    };
    let mut rest = &table[48..];
    while !rest.is_empty() {
        // Both tables have the length at the same place in each entry.
        let length = usize::from(u16_at(rest, 2).ok_or(Error::Entry)?);
        if length < 4 {
            return Err(Error::Entry);
        }
        let entry = rest.get(..length).ok_or(Error::Entry)?;
        rest = &rest[length..];
        match vendor {
            Vendor::Intel => found.intel(entry)?,
            Vendor::Amd => found.amd(entry)?,
        }
    }
    found.interrupts |= found.units.iter().any(|unit| !intel && !unit.chips.is_empty());
    Ok(found)
}

impl Tables {
    fn unit(&mut self, unit: Unit) -> Result<(), Error> {
        self.units_seen += 1;
        let sound = unit.base != 0
            && unit.base.is_multiple_of(unit.size)
            && unit.base.checked_add(unit.size).is_some();
        if sound && self.units.len() < MAX_UNITS {
            self.units.try_reserve(1).map_err(|_| Error::Memory)?;
            self.units.push(unit);
        }
        Ok(())
    }

    /// `end` is `None` if it does not fit in 64 bits.
    fn range(&mut self, base: u64, end: Option<u64>, segment: u16, devices: Vec<Scope>, numbers: Option<(u16, u16)>) -> Result<(), Error> {
        self.ranges_seen += 1;
        if let Some(end) = end
            && base < end
            && base.is_multiple_of(PAGE)
            && end.is_multiple_of(PAGE)
            && self.ranges.len() < MAX_RANGES
        {
            self.ranges.try_reserve(1).map_err(|_| Error::Memory)?;
            self.ranges.push(Range { base, end, segment, devices, numbers });
        }
        Ok(())
    }

    fn intel(&mut self, entry: &[u8]) -> Result<(), Error> {
        match u16_at(entry, 0).ok_or(Error::Entry)? {
            // DRHD: a unit.
            0 => {
                let base = u64_at(entry, 8).ok_or(Error::Entry)?;
                let Listed { covers: only, devices, chips } = listed(&entry[16..])?;
                let covers = if entry[4] & 1 != 0 { Covers::Rest } else { only };
                let size = PAGE << (entry[5] & 0xf);
                self.unit(Unit { segment: u16_at(entry, 6).ok_or(Error::Entry)?, base, size, covers, devices, chips, amd: Amd::default() })
            }
            // RMRR: the limit is the last address in the range.
            1 => {
                let base = u64_at(entry, 8).ok_or(Error::Entry)?;
                let limit = u64_at(entry, 16).ok_or(Error::Entry)?;
                let Listed { devices, .. } = listed(entry.get(24..).ok_or(Error::Entry)?)?;
                self.range(base, limit.checked_add(1), u16_at(entry, 6).ok_or(Error::Entry)?, devices, None)
            }
            // The rest is about address translation in devices, NUMA and ACPI names. The
            // specification says to skip types that are not known.
            _ => Ok(()),
        }
    }

    fn amd(&mut self, entry: &[u8]) -> Result<(), Error> {
        match entry[0] {
            // IVHD: a unit. Newer firmware has several entries for the same one, a type for each
            // generation of the format.
            0x10 | 0x11 | 0x40 => {
                let base = u64_at(entry, 8).ok_or(Error::Entry)?;
                let segment = u16_at(entry, 16).ok_or(Error::Entry)?;
                let newer = entry[0] != 0x10;
                let (mut amd, chips) = numbered(entry.get(if newer { 40 } else { 24 }..).ok_or(Error::Entry)?)?;
                amd.flags = entry[1];
                amd.no_tables = newer && entry[20] & 1 != 0;
                // 16 KiB of registers. Those after them are performance counters.
                let unit =
                    Unit { segment, base, size: 4 * PAGE, covers: Covers::Listed, devices: Vec::new(), chips, amd };
                match self.units.iter_mut().find(|unit| unit.base == base) {
                    // In the order of their types, and the later ones can say more.
                    Some(older) => *older = unit,
                    None => return self.unit(unit),
                }
                Ok(())
            }
            // IVMD. Neither readable nor writable: nothing to keep open. In an exclusion range the
            // other flags mean nothing, and the device needs the memory. It gets it by its tables, so
            // that nothing goes past them.
            0x20..=0x22 => {
                let base = u64_at(entry, 16).ok_or(Error::Entry)?;
                let length = u64_at(entry, 24).ok_or(Error::Entry)?;
                if entry[1] & 0b1110 == 0 {
                    return Ok(());
                }
                let end = base.checked_add(length).and_then(|end| end.checked_next_multiple_of(PAGE));
                let first = u16_at(entry, 4).ok_or(Error::Entry)?;
                let (segment, numbers) = match entry[0] {
                    0x20 => (0, (0, u16::MAX)),
                    0x21 => (u16_at(entry, 8).ok_or(Error::Entry)?, (first, first)),
                    _ => (u16_at(entry, 8).ok_or(Error::Entry)?, (first, u16_at(entry, 6).ok_or(Error::Entry)?)),
                };
                self.range(base, end, segment, Vec::new(), Some(numbers))
            }
            _ => Ok(()),
        }
    }
}

/// What an entry of AMD's lists: devices, and the I/O APICs' own numbers and those that they arrive with.
fn numbered(mut entries: &[u8]) -> Result<(Amd, Vec<(u8, u16)>), Error> {
    let mut found = Amd::default();
    let mut chips = Vec::new();
    // The first device of a range, and the number that they use.
    let mut start = None;
    while let Some(&kind) = entries.first() {
        // Tables 101 and 108.
        let length = match kind {
            0..=0x3f => 4,
            0x40..=0x7f => 8,
            _ => 22 + usize::from(*entries.get(21).ok_or(Error::Entry)?),
        };
        let entry = entries.get(..length).ok_or(Error::Entry)?;
        entries = &entries[length..];
        let device = u16_at(entry, 1).ok_or(Error::Entry)?;
        let alias = if matches!(kind, 0x42 | 0x43 | 0x48) { u16_at(entry, 5) } else { None };
        let numbers = match kind {
            1 => Numbers { first: 0, last: u16::MAX, alias },
            2 | 0x42 | 0x46 => Numbers { first: device, last: device, alias },
            3 | 0x43 | 0x47 => {
                start = Some((device, alias));
                continue;
            }
            4 => {
                let (first, alias) = start.take().ok_or(Error::Entry)?;
                Numbers { first, last: device, alias }
            }
            0x48 => {
                let number = alias.ok_or(Error::Entry)?;
                found.special.try_reserve(1).map_err(|_| Error::Memory)?;
                found.special.push((number, entry[3]));
                if entry[7] == 1 {
                    chips.try_reserve(1).map_err(|_| Error::Memory)?;
                    chips.push((entry[4], number));
                }
                continue;
            }
            // Padding, and devices that are not on PCI: Toren has no driver for them.
            _ => continue,
        };
        found.devices.try_reserve(1).map_err(|_| Error::Memory)?;
        found.devices.push(numbers);
    }
    Ok((found, chips))
}

/// What an entry of Intel's lists.
struct Listed {
    /// The devices in short.
    covers: Covers,
    devices: Vec<Scope>,
    chips: Vec<(u8, u16)>,
}

fn listed(mut scopes: &[u8]) -> Result<Listed, Error> {
    let mut devices = Vec::new();
    let mut chips = Vec::new();
    let mut count = 0;
    while !scopes.is_empty() {
        let length = usize::from(*scopes.get(1).ok_or(Error::Entry)?);
        // The path has at least one pair of device and function.
        if length < 8 || !length.is_multiple_of(2) {
            return Err(Error::Entry);
        }
        let scope = scopes.get(..length).ok_or(Error::Entry)?;
        scopes = &scopes[length..];
        count += 1;
        // An I/O APIC. One behind a bridge is not known from anywhere, so its unit does not get it.
        if scope[0] == 3 && length == 8 {
            chips.try_reserve(1).map_err(|_| Error::Memory)?;
            let number = u16::from(scope[6]) << 3 | u16::from(scope[7] & 7);
            chips.push((scope[4], u16::from(scope[5]) << 8 | number & 0xff));
        }
        // The other kinds are timers and devices that are not on PCI.
        if matches!(scope[0], 1 | 2) {
            let mut path = Vec::new();
            path.try_reserve_exact((length - 6) / 2).map_err(|_| Error::Memory)?;
            path.extend(scope[6..].as_chunks().0.iter().map(|&[device, function]| (device, function)));
            devices.try_reserve(1).map_err(|_| Error::Memory)?;
            devices.push(Scope { bridge: scope[0] == 2, bus: scope[5], path });
        }
    }
    let covers = match &devices[..] {
        // An endpoint that sits directly on the bus it names.
        [Scope { bridge: false, bus, path }] if count == 1 && path.len() == 1 => Covers::One(*bus, path[0].0, path[0].1),
        _ => Covers::Listed,
    };
    Ok(Listed { covers, devices, chips })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// As QEMU 8.2 writes them for `-M q35 -device intel-iommu` and `-device amd-iommu`.
    const QEMU_DMAR: &[u8] = &[
        0x44, 0x4d, 0x41, 0x52, 0x78, 0x00, 0x00, 0x00, 0x01, 0x0d, 0x42, 0x4f, 0x43, 0x48, 0x53, 0x20,
        0x42, 0x58, 0x50, 0x43, 0x20, 0x20, 0x20, 0x20, 0x01, 0x00, 0x00, 0x00, 0x42, 0x58, 0x50, 0x43,
        0x01, 0x00, 0x00, 0x00, 0x26, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x48, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xd9, 0xfe, 0x00, 0x00, 0x00, 0x00,
        0x03, 0x08, 0x00, 0x00, 0x00, 0xff, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00,
        0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x1f, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x1f, 0x02,
        0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x1f, 0x03,
    ];
    const QEMU_IVRS: &[u8] = &[
        0x49, 0x56, 0x52, 0x53, 0x6c, 0x00, 0x00, 0x00, 0x01, 0x19, 0x42, 0x4f, 0x43, 0x48, 0x53, 0x20,
        0x42, 0x58, 0x50, 0x43, 0x20, 0x20, 0x20, 0x20, 0x01, 0x00, 0x00, 0x00, 0x42, 0x58, 0x50, 0x43,
        0x01, 0x00, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x10, 0xd1, 0x3c, 0x00, 0x18, 0x00, 0x40, 0x00, 0x00, 0x00, 0xd8, 0xfe, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x44, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x00, 0x00,
        0x02, 0x10, 0x00, 0x00, 0x02, 0x18, 0x00, 0x00, 0x02, 0xf8, 0x00, 0x00, 0x02, 0xfa, 0x00, 0x00,
        0x02, 0xfb, 0x00, 0x00, 0x48, 0x00, 0x00, 0x00, 0x00, 0xa0, 0x00, 0x01,
    ];

    /// A table with these entries and a right length and checksum.
    fn table(flags: u8, entries: &[&[u8]]) -> Vec<u8> {
        let mut table = vec![0; 48];
        table[37] = flags;
        table.extend(entries.concat());
        let length = u32::try_from(table.len()).unwrap();
        table[4..8].copy_from_slice(&length.to_le_bytes());
        seal(table)
    }

    fn seal(mut table: Vec<u8>) -> Vec<u8> {
        table[9] = 0;
        table[9] = 0u8.wrapping_sub(table.iter().copied().fold(0, u8::wrapping_add));
        table
    }

    fn drhd(flags: u8, base: u64, scopes: &[u8]) -> Vec<u8> {
        let length = u16::try_from(16 + scopes.len()).unwrap().to_le_bytes();
        [&[0, 0, length[0], length[1], flags, 0, 0, 0], &base.to_le_bytes()[..], scopes].concat()
    }

    fn rmrr(base: u64, limit: u64) -> Vec<u8> {
        [&[1, 0, 32, 0, 0, 0, 0, 0], &base.to_le_bytes()[..], &limit.to_le_bytes(), &[1, 8, 0, 0, 0, 0, 0x14, 0]].concat()
    }

    fn ivmd(flags: u8, base: u64, length: u64) -> Vec<u8> {
        [&[0x20, flags, 32, 0, 0, 0, 0, 0], &[0; 8][..], &base.to_le_bytes(), &length.to_le_bytes()].concat()
    }

    fn ivhd(kind: u8, base: u64, devices: &[u8]) -> Vec<u8> {
        let head = if kind == 0x10 { 24 } else { 40 };
        let length = u8::try_from(head + devices.len()).unwrap();
        let mut entry = [&[kind, 0, length, 0, 2, 0, 0x40, 0], &base.to_le_bytes()[..], &[0; 24][..head - 16]].concat();
        entry.extend(devices);
        entry
    }

    const GRAPHICS: [u8; 8] = [1, 8, 0, 0, 0, 0, 2, 0];

    #[test]
    fn qemu() {
        let intel = parse(Vendor::Intel, QEMU_DMAR).unwrap();
        assert!(matches!(intel.units[..], [Unit { segment: 0, base: 0xfed9_0000, size: PAGE, covers: Covers::Listed, .. }]));
        // The machine's own devices, and nothing by a way over a bridge.
        assert!(!intel.units[0].devices.is_empty() && intel.units[0].devices.iter().all(|scope| scope.path.len() == 1));
        assert!(!intel.opt_out && intel.ranges.is_empty());
        assert_eq!(intel.units[0].chips, [(0, 0xff00)]);
        let amd = parse(Vendor::Amd, QEMU_IVRS).unwrap();
        let one = |first| Numbers { first, last: first, alias: None };
        let said = Amd {
            flags: 0xd1,
            no_tables: false,
            devices: [0, 8, 0x10, 0x18, 0xf8, 0xfa, 0xfb].map(one).to_vec(),
            special: vec![(0xa0, 0)],
        };
        assert_eq!(amd.units, [Unit {
            segment: 0, base: 0xfed8_0000, size: 4 * PAGE, covers: Covers::Listed, devices: vec![], chips: vec![(0, 0xa0)], amd: said,
        }]);
        assert!(amd.interrupts);
        assert_eq!(amd.units_seen, 1);
    }

    #[test]
    fn laptop() {
        let found = parse(Vendor::Intel, &table(1, &[
            &drhd(0, 0xfed9_0000, &GRAPHICS),
            &drhd(1, 0xfed9_1000, &[3, 8, 0, 0, 2, 0xf0, 0x1f, 0]),
            &rmrr(0x7a00_0000, 0x7a01_ffff),
            // A type from the future.
            &[9, 0, 4, 0],
        ])).unwrap();
        assert!(found.interrupts);
        assert_eq!(found.units[0].covers, Covers::One(0, 2, 0));
        assert_eq!(found.units[1].covers, Covers::Rest);
        assert_eq!((&found.units[0].chips[..], &found.units[1].chips[..]), (&[][..], &[(2, 0xf0f8)][..]));
        assert_eq!(found.ranges, [Range { base: 0x7a00_0000, end: 0x7a02_0000, segment: 0, devices: vec![Scope { bridge: false, bus: 0, path: vec![(0x14, 0)] }], numbers: None }]);
    }

    #[test]
    fn one_device_only_if_alone_and_directly_on_the_bus() {
        let covers = |scopes: &[u8]| parse(Vendor::Intel, &table(0, &[&drhd(0, PAGE, scopes)])).unwrap().units[0].covers;
        assert_eq!(covers(&[GRAPHICS, GRAPHICS].concat()), Covers::Listed);
        assert_eq!(covers(&[1, 10, 0, 0, 0, 0, 1, 0, 0, 0]), Covers::Listed);
        assert_eq!(covers(&[2, 8, 0, 0, 0, 0, 1, 0]), Covers::Listed);
        assert_eq!(covers(&[2, 8, 0, 0, 0, 0, 1, 0, 1, 8, 0, 0, 0, 0, 2, 0]), Covers::Listed);
        assert_eq!(covers(&[]), Covers::Listed);
        // Behind a bridge, next to an interrupt controller that is not a device.
        let found = parse(Vendor::Intel, &table(0, &[&drhd(0, PAGE, &[3, 8, 0, 0, 2, 0xf0, 31, 0, 2, 10, 0, 0, 0, 0, 1, 0, 3, 1])])).unwrap();
        assert_eq!(found.units[0].devices, [Scope { bridge: true, bus: 0, path: vec![(1, 0), (3, 1)] }]);
        // An I/O APIC behind a bridge.
        let found = parse(Vendor::Intel, &table(0, &[&drhd(0, PAGE, &[3, 10, 0, 0, 2, 0, 1, 0, 3, 1])])).unwrap();
        assert_eq!(found.units[0].chips, []);
    }

    #[test]
    fn opt_out() {
        assert!(parse(Vendor::Intel, &table(1 << 3, &[])).unwrap().opt_out);
        // The same byte means something else in AMD's table.
        let amd = parse(Vendor::Amd, &table(0xff, &[])).unwrap();
        assert!(!amd.opt_out && !amd.interrupts);
    }

    #[test]
    fn amd_formats_of_one_unit_count_once() {
        let found = parse(Vendor::Amd, &table(0, &[
            &ivhd(0x10, 0xfeb8_0000, &[2, 8, 0, 0]), &ivhd(0x11, 0xfeb8_0000, &[]), &ivhd(0x10, 0xfec0_0000, &[]),
            &ivhd(0x40, 0xfeb8_0000, &[2, 9, 0, 0]),
        ])).unwrap();
        assert_eq!((found.units.len(), found.units_seen), (2, 2));
        assert_eq!(found.units[0].amd.devices, [Numbers { first: 9, last: 9, alias: None }]);
        assert!(!found.interrupts);
        let mut imitated = ivhd(0x11, 0xfeb8_0000, &[]);
        imitated[20] = 1;
        assert!(parse(Vendor::Amd, &table(0, &[&imitated])).unwrap().units[0].amd.no_tables);
    }

    #[test]
    fn amd_devices() {
        let serial = [&[0xf0, 0xa5, 0, 0][..], b"AMDI0020", &[0; 8], &[2, 3], b"FUR"].concat();
        let list = |devices: &[u8]| {
            let found = parse(Vendor::Amd, &table(0, &[&ivhd(0x40, 4 * PAGE, devices)]));
            found.map(|mut found| found.units.remove(0))
        };
        let unit = list(&[
            // A range, one with an extended setting, a whole bus and one device with another number,
            // and what is not on PCI: an I/O APIC, a timer and a serial port.
            &[3, 0x08, 0, 0, 4, 0xfe, 0, 0][..], &[0x46, 0, 1, 0, 0, 0, 0, 0x80], &[0x43, 0, 2, 0, 0, 0xa4, 0, 0, 4, 0xff, 2, 0],
            &[0x42, 0, 3, 0, 0, 0, 2, 0], &[0x48, 0, 0, 0xd7, 33, 0xa0, 0, 1], &[0x48, 0, 0, 0, 0, 0xa1, 0, 2], &serial, &[0; 4],
        ].concat()).unwrap();
        assert_eq!(unit.amd.devices, [
            Numbers { first: 0x08, last: 0xfe, alias: None },
            Numbers { first: 0x100, last: 0x100, alias: None },
            Numbers { first: 0x200, last: 0x2ff, alias: Some(0xa4) },
            Numbers { first: 0x300, last: 0x300, alias: Some(0x200) },
        ]);
        assert_eq!((&unit.chips[..], &unit.amd.special[..]), (&[(33, 0xa0)][..], &[(0xa0, 0xd7), (0xa1, 0)][..]));
        assert_eq!(list(&[1, 0, 0, 0]).unwrap().amd.devices, [Numbers { first: 0, last: 0xffff, alias: None }]);
        // An end without a start, half an entry, and a name that is longer than the table.
        for broken in [&[4, 8, 0, 0][..], &[2, 8, 0], &[0x42, 8, 0, 0], &serial[..24], &serial[..12]] {
            assert_eq!(list(broken).err(), Some(Error::Entry));
        }
    }

    #[test]
    fn amd_ranges() {
        let found = parse(Vendor::Amd, &table(0, &[
            &ivmd(0b111, 0x1000, 0x1801),
            // Exclusion range, no access, and past the end of memory.
            &ivmd(0b1000, 0x5000, 0x1000), &ivmd(0, 0x1000, 0x1000), &ivmd(0b111, u64::MAX - 0xfff, 0x1000),
        ])).unwrap();
        let range = |base, end, numbers| Range { base, end, segment: 0, devices: vec![], numbers: Some(numbers) };
        assert_eq!(found.ranges, [range(0x1000, 0x3000, (0, 0xffff)), range(0x5000, 0x6000, (0, 0xffff))]);
        assert_eq!(found.ranges_seen, 3);
        let mut of = [ivmd(0b111, 0x1000, 0x1000), ivmd(0b111, 0x1000, 0x1000)];
        for (kind, entry) in [0x21, 0x22].into_iter().zip(&mut of) {
            entry[0] = kind;
            entry[4..8].copy_from_slice(&[0xa0, 0, 0xa7, 0]);
        }
        let found = parse(Vendor::Amd, &table(0, &[&of[0], &of[1]])).unwrap();
        assert_eq!(found.ranges, [range(0x1000, 0x2000, (0xa0, 0xa0)), range(0x1000, 0x2000, (0xa0, 0xa7))]);
    }

    #[test]
    fn unsound_entries_are_counted_and_not_used() {
        let found = parse(Vendor::Intel, &table(0, &[
            &drhd(1, 0, &[]), &drhd(1, 0x1008, &[]), &drhd(1, 0x2000, &[]),
            &rmrr(0x1000, 0xfff), &rmrr(0x1008, 0x1fff), &rmrr(0x1000, 0x1ffe), &rmrr(0, u64::MAX),
        ])).unwrap();
        assert_eq!((found.units.len(), found.units_seen), (1, 3));
        assert_eq!((found.ranges.len(), found.ranges_seen), (0, 4));
    }

    #[test]
    fn limits() {
        let units: Vec<_> = (1..=20).map(|n| drhd(1, n * PAGE, &[])).collect();
        let ranges: Vec<_> = (1..=40).map(|n| rmrr(n * PAGE, n * PAGE + 0xfff)).collect();
        let all: Vec<&[u8]> = units.iter().chain(&ranges).map(Vec::as_slice).collect();
        let found = parse(Vendor::Intel, &table(0, &all)).unwrap();
        assert_eq!((found.units.len(), found.units_seen), (MAX_UNITS, 20));
        assert_eq!((found.ranges.len(), found.ranges_seen), (MAX_RANGES, 40));
    }

    #[test]
    fn broken_tables() {
        let error = |vendor, table: &[u8]| parse(vendor, table).err();
        for vendor in [Vendor::Intel, Vendor::Amd] {
            assert_eq!(error(vendor, &[]), Some(Error::Length));
            assert_eq!(error(vendor, &table(0, &[])[..47]), Some(Error::Length));
            let mut longer = table(0, &[]);
            longer.push(0);
            assert_eq!(error(vendor, &longer), Some(Error::Length));
            let mut sum = table(0, &[]);
            sum[20] ^= 1;
            assert_eq!(error(vendor, &sum), Some(Error::Checksum));
            // No length, a length of 0 (would never end), and one past the end.
            for entry in [&[0x10, 0, 4][..], &[0x10, 0, 0, 0], &[0x10, 0, 5, 0]] {
                assert_eq!(error(vendor, &table(0, &[entry])), Some(Error::Entry));
            }
        }
        for entry in [&[0, 0, 8, 0, 0, 0, 0, 0][..], &[1, 0, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]] {
            assert_eq!(error(Vendor::Intel, &table(0, &[entry])), Some(Error::Entry));
        }
        for scopes in [&[1][..], &[1, 0], &[1, 6, 0, 0, 0, 0], &[1, 9, 0, 0, 0, 0, 0, 0, 0], &[1, 10, 0, 0, 0, 0, 0, 0]] {
            assert_eq!(error(Vendor::Intel, &table(0, &[&drhd(0, PAGE, scopes)])), Some(Error::Entry));
        }
        assert_eq!(error(Vendor::Amd, &table(0, &[&[0x10, 0, 4, 0]])), Some(Error::Entry));
        assert_eq!(error(Vendor::Amd, &table(0, &[&[0x21, 0, 4, 0]])), Some(Error::Entry));
    }

    /// Every byte of real tables changed in turn, with the checksum put right: no panic, no endless loop.
    #[test]
    fn changed_bytes() {
        for (vendor, original) in [(Vendor::Intel, QEMU_DMAR), (Vendor::Amd, QEMU_IVRS)] {
            for at in 0..original.len() {
                for value in 0..=255 {
                    let mut changed = original.to_vec();
                    changed[at] = value;
                    let _ = parse(vendor, &seal(changed));
                }
            }
        }
    }
}
