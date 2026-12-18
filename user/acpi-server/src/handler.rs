// SPDX-License-Identifier: MIT OR Apache-2.0
//! The interpreter's view of the machine. In this first stage it has none: no
//! SystemMemory, SystemIO or PCI configuration access that AML attempts reaches hardware.
//! Every one is counted, writes are dropped, and reads either fail ([`Policy::Deny`]) or
//! return what absent hardware would ([`Policy::Absent`]: zero for memory, all-ones for
//! I/O ports and PCI configuration).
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

/// Accesses that did not reach hardware so far, by space: memory, I/O, PCI configuration.
pub static DENIED: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

static NEXT_MUTEX: AtomicU32 = AtomicU32::new(1);

/// No hardware access. `clock` returns monotonic nanoseconds: the interpreter's loop
/// timeout (10 s per loop) depends on it.
#[derive(Clone, Copy)]
pub struct NoHardware {
    pub clock: fn() -> u64,
    pub policy: Policy,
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

    // Reached only when `check_native_access` allowed the access (`Policy::Absent`).
    fn read_u8(&self, _: usize) -> u8 {
        0
    }
    fn read_u16(&self, _: usize) -> u16 {
        0
    }
    fn read_u32(&self, _: usize) -> u32 {
        0
    }
    fn read_u64(&self, _: usize) -> u64 {
        0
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
        _address: u64,
        _length: usize,
        _write: bool,
    ) -> Result<(), AmlError> {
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
