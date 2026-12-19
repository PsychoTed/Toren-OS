// SPDX-License-Identifier: MIT OR Apache-2.0
//! The interpreter's view of the machine. No SystemMemory, SystemIO or PCI configuration
//! access that AML attempts reaches hardware. Reads of ACPI NVS memory are answered from the
//! kernel's boot-time copy ([`NvsRange`], ADR-0035 stage 2) and counted in [`SERVED`].
//! Every other access is counted in [`DENIED`], writes are dropped, and reads either fail
//! ([`Policy::Deny`]) or return what absent hardware would ([`Policy::Absent`]: zero for
//! memory, all-ones for I/O ports and PCI configuration).
//!
//! `Absent` exists because loading a table runs its top-level code, and on most real
//! machines that code reads PCI configuration or firmware memory: with `Deny` the
//! interpreter stops loading the table at the first such read, losing every device after
//! it. Values derived from `Absent` reads are guesses; the report says how many were made.
//! Later stages grant narrow, kernel-checked read access (ACPI NVS first).

use acpi::aml::AmlError;
use acpi::aml::op_region::RegionSpace;
use acpi::{Handle, Handler, PciAddress, RawPhysicalMapping};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// SystemMemory reads answered from the NVS copy.
pub static SERVED: AtomicU64 = AtomicU64::new(0);

/// One ACPI NVS range: its physical base and the kernel's boot-time copy of its bytes.
#[derive(Clone, Copy)]
pub struct NvsRange {
    pub base: u64,
    pub bytes: &'static [u8],
}

/// The copied bytes for `length` bytes at physical `address`, if one range holds them all.
pub fn nvs(ranges: &[NvsRange], address: u64, length: usize) -> Option<&'static [u8]> {
    ranges.iter().find_map(|r| {
        let start = usize::try_from(address.checked_sub(r.base)?).ok()?;
        r.bytes.get(start..start.checked_add(length)?)
    })
}

/// Accesses that did not reach hardware so far, by space: memory, I/O, PCI configuration.
pub static DENIED: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

static NEXT_MUTEX: AtomicU32 = AtomicU32::new(1);

/// No hardware access. `clock` returns monotonic nanoseconds: the interpreter's loop
/// timeout (10 s per loop) depends on it.
#[derive(Clone, Copy)]
pub struct NoHardware {
    pub clock: fn() -> u64,
    pub policy: Policy,
    pub nvs: &'static [NvsRange],
}

impl NoHardware {
    fn memory<const N: usize>(&self, address: usize) -> [u8; N] {
        nvs(self.nvs, address as u64, N)
            .and_then(|b| b.try_into().ok())
            .unwrap_or([0; N])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    /// Used by the host corpus tool (`ACPI_DENY=1`) to measure what fails without guesses.
    #[cfg_attr(target_os = "none", allow(dead_code))]
    Deny,
    Absent,
}

impl Handler for NoHardware {
    unsafe fn map_physical_region<T>(
        &self,
        _physical: usize,
        _size: usize,
    ) -> RawPhysicalMapping<T> {
        // Only reached through FACS or fixed registers, neither of which the server passes in.
        panic!("acpi-server: physical mapping requested")
    }

    unsafe fn unmap_physical_region<T>(&self, _region: RawPhysicalMapping<T>) {}

    // Reached only when `check_native_access` allowed the access: from the NVS copy, else
    // zero (`Policy::Absent`).
    fn read_u8(&self, a: usize) -> u8 {
        u8::from_le_bytes(self.memory(a))
    }
    fn read_u16(&self, a: usize) -> u16 {
        u16::from_le_bytes(self.memory(a))
    }
    fn read_u32(&self, a: usize) -> u32 {
        u32::from_le_bytes(self.memory(a))
    }
    fn read_u64(&self, a: usize) -> u64 {
        u64::from_le_bytes(self.memory(a))
    }
    fn write_u8(&self, _: usize, _: u8) {}
    fn write_u16(&self, _: usize, _: u16) {}
    fn write_u32(&self, _: usize, _: u32) {}
    fn write_u64(&self, _: usize, _: u64) {}
    fn read_io_u8(&self, _: u16) -> u8 {
        !0
    }
    fn read_io_u16(&self, _: u16) -> u16 {
        !0
    }
    fn read_io_u32(&self, _: u16) -> u32 {
        !0
    }
    fn write_io_u8(&self, _: u16, _: u8) {}
    fn write_io_u16(&self, _: u16, _: u16) {}
    fn write_io_u32(&self, _: u16, _: u32) {}
    fn read_pci_u8(&self, _: PciAddress, _: u16) -> u8 {
        !0
    }
    fn read_pci_u16(&self, _: PciAddress, _: u16) -> u16 {
        !0
    }
    fn read_pci_u32(&self, _: PciAddress, _: u16) -> u32 {
        !0
    }
    fn write_pci_u8(&self, _: PciAddress, _: u16, _: u8) {}
    fn write_pci_u16(&self, _: PciAddress, _: u16, _: u16) {}
    fn write_pci_u32(&self, _: PciAddress, _: u16, _: u32) {}

    fn nanos_since_boot(&self) -> u64 {
        (self.clock)()
    }

    // Stalls and sleeps only pace hardware that this stage cannot reach.
    fn stall(&self, _microseconds: u64) {}
    fn sleep(&self, _milliseconds: u64) {}

    // One thread evaluates AML at a time, so mutexes never contend.
    fn create_mutex(&self) -> Handle {
        Handle(NEXT_MUTEX.fetch_add(1, Ordering::Relaxed))
    }
    fn acquire(&self, _mutex: Handle, _timeout: u16) -> Result<(), AmlError> {
        Ok(())
    }
    fn release(&self, _mutex: Handle) {}

    fn check_native_access(
        &self,
        space: RegionSpace,
        address: u64,
        length: usize,
        write: bool,
    ) -> Result<(), AmlError> {
        if space == RegionSpace::SystemMemory && !write && nvs(self.nvs, address, length).is_some()
        {
            SERVED.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let slot = match space {
            RegionSpace::SystemMemory => 0,
            RegionSpace::SystemIO => 1,
            _ => 2,
        };
        DENIED[slot].fetch_add(1, Ordering::Relaxed);
        match self.policy {
            Policy::Deny => Err(AmlError::NoHandlerForRegionAccess(space)),
            Policy::Absent => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvs_lookup_stays_inside_one_range() {
        static A: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
        static B: [u8; 4] = [9, 10, 11, 12];
        let ranges = [
            NvsRange {
                base: 0x1000,
                bytes: &A,
            },
            NvsRange {
                base: 0x1008,
                bytes: &B,
            },
        ];
        assert_eq!(nvs(&ranges, 0x1004, 4), Some(&A[4..8]));
        assert_eq!(nvs(&ranges, 0x1009, 2), Some(&B[1..3]));
        // Straddling two ranges, before the first, past the end, address overflow.
        assert_eq!(nvs(&ranges, 0x1006, 4), None);
        assert_eq!(nvs(&ranges, 0xfff, 1), None);
        assert_eq!(nvs(&ranges, 0x100b, 2), None);
        assert_eq!(nvs(&ranges, u64::MAX, 8), None);
        let handler = NoHardware {
            clock: || 0,
            policy: Policy::Deny,
            nvs: ranges_static(),
        };
        assert_eq!(handler.read_u32(0x1000), 0x0403_0201);
        assert_eq!(handler.read_u32(0x2000), 0);
        assert!(
            handler
                .check_native_access(RegionSpace::SystemMemory, 0x1000, 4, false)
                .is_ok()
        );
        assert!(
            handler
                .check_native_access(RegionSpace::SystemMemory, 0x1000, 4, true)
                .is_err()
        );
        assert!(
            handler
                .check_native_access(RegionSpace::SystemIO, 0x1000, 1, false)
                .is_err()
        );
    }

    fn ranges_static() -> &'static [NvsRange] {
        static A: [u8; 4] = [1, 2, 3, 4];
        Box::leak(Box::new([NvsRange {
            base: 0x1000,
            bytes: &A,
        }]))
    }
}
