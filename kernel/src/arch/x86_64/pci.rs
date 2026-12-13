//! Read-only PCI enumeration through ACPI MCFG and PCIe ECAM.

use crate::mm::{self, MapFlags};
use crate::sync::Mutex;
use alloc::vec::Vec;

const BUS_BYTES: u64 = 1 << 20;
const MAX_REGIONS: usize = 8;
const MAX_FUNCTIONS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub base: u64,
    pub segment: u16,
    pub first_bus: u8,
    pub last_bus: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mcfg {
    regions: [Region; MAX_REGIONS],
    count: usize,
}

impl Mcfg {
    pub const EMPTY: Self = Self {
        regions: [Region {
            base: 0,
            segment: 0,
            first_bus: 0,
            last_bus: 0,
        }; MAX_REGIONS],
        count: 0,
    };
}

impl Region {
    fn bus_base(self, bus: u8) -> u64 {
        // MCFG bases refer to bus zero, even when the first usable bus is higher.
        self.base + u64::from(bus) * BUS_BYTES
    }

    fn extent(self) -> (u64, u64) {
        (
            self.bus_base(self.first_bus),
            self.bus_base(self.last_bus) + BUS_BYTES,
        )
    }
}

/// Parse the payload of a checksum-verified MCFG. A malformed or ambiguous
/// allocation invalidates the table before the kernel touches any MMIO.
pub fn parse_mcfg(table: &[u8]) -> Option<Mcfg> {
    let mut entries = table.get(44..)?.chunks_exact(16);
    if !entries.remainder().is_empty() || !(1..=MAX_REGIONS).contains(&entries.len()) {
        return None;
    }
    let mut mcfg = Mcfg::EMPTY;
    for entry in &mut entries {
        let region = Region {
            base: u64::from_le_bytes(entry[..8].try_into().ok()?),
            segment: u16::from_le_bytes(entry[8..10].try_into().ok()?),
            first_bus: entry[10],
            last_bus: entry[11],
        };
        let end = region
            .base
            .checked_add((u64::from(region.last_bus) + 1) * BUS_BYTES)?;
        if region.base == 0 || region.base % BUS_BYTES != 0 || region.first_bus > region.last_bus {
            return None;
        }
        let start = region.bus_base(region.first_bus);
        for previous in &mcfg.regions[..mcfg.count] {
            let (other_start, other_end) = previous.extent();
            if (start < other_end && other_start < end)
                || (region.segment == previous.segment
                    && region.first_bus <= previous.last_bus
                    && previous.first_bus <= region.last_bus)
            {
                return None;
            }
        }
        mcfg.regions[mcfg.count] = region;
        mcfg.count += 1;
    }
    Some(mcfg)
}

#[derive(Clone, Copy)]
pub struct Function {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor: u16,
    pub product: u16,
    /// Class, subclass and programming interface, packed most significant first.
    pub class: u32,
}

static FUNCTIONS: Mutex<Vec<Function>> = Mutex::new(Vec::new());

fn scan(region: Region, found: &mut Vec<Function>) -> Option<()> {
    let (start, end) = region.extent();
    // An ECAM window may be omitted from the memory map or marked reserved.
    // Reject overlap with anything firmware describes as owned memory.
    if crate::limine::memmap().iter().any(|e| {
        e.length != 0
            && e.kind != crate::limine::MEMMAP_RESERVED
            && start < e.base.saturating_add(e.length)
            && e.base < end
    }) {
        return None;
    }
    let mut pending = [0; 256];
    let mut seen = [false; 256];
    let mut count = 1;
    pending[0] = region.first_bus;
    seen[region.first_bus as usize] = true;
    let mut index = 0;
    while index < count {
        let bus = pending[index];
        index += 1;
        let config = mm::map_phys(
            region.bus_base(bus),
            BUS_BYTES,
            MapFlags {
                write: false,
                ..MapFlags::MMIO
            },
        )
        .ok()?;
        for device in 0..32u8 {
            let mut last_function = 0;
            for function in 0..8u8 {
                if function > last_function {
                    break;
                }
                let offset = usize::from(device) * (1 << 15) + usize::from(function) * (1 << 12);
                let read = |reg| {
                    // SAFETY: the ECAM bus is mapped uncached. These aligned
                    // dword reads stay inside the selected 4 KiB function.
                    u32::from_le(unsafe { config.add(offset + reg).cast::<u32>().read_volatile() })
                };
                let id = read(0);
                if id as u16 == u16::MAX {
                    continue;
                }
                let header = (read(0x0c) >> 16) as u8;
                if function == 0 && header & 0x80 != 0 {
                    last_function = 7;
                }
                let class = read(8) >> 8;
                if found.len() == MAX_FUNCTIONS {
                    return None;
                }
                found.try_reserve(1).ok()?;
                found.push(Function {
                    segment: region.segment,
                    bus,
                    device,
                    function,
                    vendor: id as u16,
                    product: (id >> 16) as u16,
                    class,
                });
                if header & 0x7f == 1 && class >> 8 == 0x0604 {
                    let numbers = read(0x18);
                    let secondary = (numbers >> 8) as u8;
                    let subordinate = (numbers >> 16) as u8;
                    if numbers as u8 == bus
                        && secondary > bus
                        && secondary <= subordinate
                        && subordinate <= region.last_bus
                        && !seen[secondary as usize]
                    {
                        seen[secondary as usize] = true;
                        pending[count] = secondary;
                        count += 1;
                    }
                }
            }
        }
    }
    Some(())
}

pub fn init(mcfg: Mcfg) {
    if mcfg.count == 0 {
        return;
    }
    let mut found = Vec::new();
    let mut complete = true;
    for &region in &mcfg.regions[..mcfg.count] {
        let start = found.len();
        if scan(region, &mut found).is_none() {
            found.truncate(start);
            complete = false;
        }
    }
    let xhci = found.iter().filter(|f| f.class == 0x0c0330).count();
    crate::println!(
        "PCI: ECAM functions={} xhci={} complete={}",
        found.len(),
        xhci,
        complete
    );
    *FUNCTIONS.lock() = found;
}

/// Print the snapshot without touching configuration space.
pub fn list() {
    for f in FUNCTIONS.lock().iter() {
        crate::println!(
            "{:04x}:{:02x}:{:02x}.{} {:04x}:{:04x} class={:06x}",
            f.segment,
            f.bus,
            f.device,
            f.function,
            f.vendor,
            f.product,
            f.class
        );
    }
}

#[cfg(feature = "selftest")]
pub fn test_mcfg() -> bool {
    let entry = |base: u64, segment: u16, first: u8, last: u8| {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&base.to_le_bytes());
        bytes[8..10].copy_from_slice(&segment.to_le_bytes());
        bytes[10] = first;
        bytes[11] = last;
        bytes
    };

    let mut table = [0; 76];
    table[44..60].copy_from_slice(&entry(0x8000_0000, 0, 2, 4));
    let correct = parse_mcfg(&table[..60])
        .is_some_and(|m| m.count == 1 && m.regions[0].extent() == (0x8020_0000, 0x8050_0000));
    let truncated = parse_mcfg(&table[..59]).is_none();
    table[60..].copy_from_slice(&entry(0x8010_0000, 1, 1, 1));
    let physical_alias = parse_mcfg(&table).is_none();
    table[60..].copy_from_slice(&entry(0x9000_0000, 0, 4, 6));
    let duplicate_bus = parse_mcfg(&table).is_none();
    table[44..60].copy_from_slice(&entry(0x8000_0000, 0, 4, 2));
    let reversed = parse_mcfg(&table[..60]).is_none();
    table[44..60].copy_from_slice(&entry(u64::MAX & !(BUS_BYTES - 1), 0, 0, 2));
    let overflow = parse_mcfg(&table[..60]).is_none();
    correct && truncated && physical_alias && duplicate_bus && reversed && overflow
}
