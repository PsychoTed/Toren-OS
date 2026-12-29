// SPDX-License-Identifier: MIT OR Apache-2.0

//! IOMMUs (Intel VT-d and AMD-Vi), ADR-0062. A device behind one ([`active`]) reaches the memory
//! that its driver was given and no other, and sends no interrupt but its own.

mod active;
mod amd;
#[cfg(feature = "selftest")]
pub mod attack;
mod domain;
mod intel;
mod routes;
mod tables;
mod unit;

#[cfg(feature = "hypervisor")]
pub use active::{Pages, lend, settle, share, unshare};
#[cfg(feature = "hypervisor")]
pub use domain::{Domain, Error as MapError, Format, behind, free_unlinked};
pub use active::{State, address, attach, detach, ends_by_hand, knows_group, message, passes, pin, shielded, silence, start, status, together, watched};
#[cfg(feature = "selftest")]
pub use active::translates;
pub use routes::{Bridge, Kind, Place};
pub use tables::{Covers, Range, Unit, Vendor};

use crate::mm::PAGE_SIZE;
use crate::sync::Mutex;
use alloc::vec::Vec;
use tables::Tables;

/// What a unit says about itself in its registers.
#[derive(Clone, Copy)]
pub struct Registers {
    /// Intel only (`VER_REG`).
    pub version: u32,
    /// `CAP_REG` and `ECAP_REG`. AMD: the extended feature register, and 0.
    pub features: [u64; 2],
}

pub struct Iommu {
    pub vendor: Vendor,
    pub interrupts: bool,
    pub opt_out: bool,
    /// `None`: the registers could not be read.
    pub units: Vec<(Unit, Option<Registers>)>,
    pub ranges: Vec<Range>,
}

static FOUND: Mutex<Option<Iommu>> = Mutex::new(None);

/// Take what is needed from the firmware's table, which is not kept, and read the units'
/// registers. Runs once, before other cores and drivers start. [`start`] turns them on.
pub fn init(vendor: Vendor, table: &[u8]) {
    let nothing = |why| crate::skipped::note("IOMMU table", 1, 0, why);
    let found = match tables::parse(vendor, table) {
        Ok(found) => found,
        Err(tables::Error::Length) => return nothing("bad length"),
        Err(tables::Error::Checksum) => return nothing("bad checksum"),
        Err(tables::Error::Entry) => return nothing("damaged entry"),
        Err(tables::Error::Memory) => return nothing("no memory"),
    };
    let Tables { interrupts, opt_out, units: described, ranges, units_seen, ranges_seen, .. } = found;
    crate::skipped::note("IOMMU units", units_seen as u64, described.len() as u64, "bad address or limit 16");
    crate::skipped::note("IOMMU reserved ranges", ranges_seen as u64, ranges.len() as u64, "bad address or limit 32");
    let mut units = Vec::new();
    if units.try_reserve_exact(described.len()).is_err() {
        return nothing("no memory");
    }
    units.extend(described.into_iter().map(|unit| {
        let registers = registers(vendor, &unit);
        (unit, registers)
    }));
    let readable = units.iter().filter(|(_, registers)| registers.is_some()).count();
    crate::skipped::note("IOMMU registers", units.len() as u64, readable as u64, "in memory or no answer");
    crate::println!("IOMMU: {vendor:?}, {} unit(s), {} reserved range(s)", units.len(), ranges.len());
    *FOUND.lock() = Some(Iommu { vendor, interrupts, opt_out, units, ranges });
}

/// `None` if the firmware points at memory, or if nothing answers there.
fn registers(vendor: Vendor, unit: &Unit) -> Option<Registers> {
    let end = unit.base.checked_add(unit.size)?;
    // The boot loader's own copy: the kernel's is made later.
    let memory = crate::limine::MEMMAP.response()?.entries().any(|entry| {
        entry.kind != crate::limine::MEMMAP_RESERVED
            && entry.base < end
            && unit.base < entry.base.saturating_add(entry.length)
    });
    if memory {
        return None;
    }
    let wide = |low: u32, high: u32| u64::from(high) << 32 | u64::from(low);
    let registers = match vendor {
        // VT-d specification 5.20, section 11.4: VER_REG, CAP_REG and ECAP_REG.
        Vendor::Intel => {
            let [version, a, b, c, d] = super::super::pci::peek(unit.base, [0, 0x8, 0xc, 0x10, 0x14])?;
            Registers { version, features: [wide(a, b), wide(c, d)] }
        }
        // AMD specification 3.10, MMIO offset 0030h. An IOMMU without the register reads as 0.
        Vendor::Amd => {
            let [a, b] = super::super::pci::peek(unit.base, [0x30, 0x34])?;
            Registers { version: 0, features: [wide(a, b), 0] }
        }
    };
    (registers.features[0] != u64::MAX).then_some(registers)
}

/// Run `f` on what was found, under the lock: `f` must not allocate.
pub fn with<R>(f: impl FnOnce(&Iommu) -> R) -> Option<R> {
    FOUND.lock().as_ref().map(f)
}

/// Does the range hold registers of an IOMMU? Whoever can write them can turn it off.
pub fn owns(base: u64, end: u64) -> bool {
    with(|iommu| {
        iommu.units.iter().any(|(unit, _)| unit.base & !(PAGE_SIZE - 1) < end && base < unit.base.saturating_add(unit.size))
    })
    .unwrap_or(false)
}
