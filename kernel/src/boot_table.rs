//! `toren/boot.conf` from the program that starts an installed disk with Secure Boot on
//! (`boot/selector`, docs/BOOT.md "Secure Boot"). Limine loads no unsigned file then, so that program
//! hands the bytes over in a UEFI configuration table.
//!
//! The addresses come from outside the kernel. Each is read only if all of it lies in one region
//! that the memory map keeps for the firmware: never in memory the kernel hands out, and never
//! past the end of a region. What the bytes say is checked in `apply_boot_conf` (main.rs).

use crate::limine::{MEMMAP_ACPI_RECLAIMABLE, MEMMAP_RESERVED, MemmapEntry};
use crate::mm::{self, MapFlags};

/// Bytes of the file: always one sector (user/boot-slots.rs).
pub const SIZE: usize = 512;
/// 64520cbc-0a5c-4945-b2f4-5e965e715489 as it lies in memory: the same as in `boot/selector`.
const GUID: [u8; 16] = [0xbc, 0x0c, 0x52, 0x64, 0x5c, 0x0a, 0x45, 0x49, 0xb2, 0xf4, 0x5e, 0x96, 0x5e, 0x71, 0x54, 0x89];

// UEFI 2.10, 4.3 and 4.6, on a 64-bit machine.
const SYSTEM_TABLE: usize = 120;
const SIGNATURE: &[u8] = b"IBI SYST";
const COUNT_AT: usize = 104;
const TABLES_AT: usize = 112;
/// A GUID and an address.
const ENTRY: usize = 24;
/// Far more tables than any firmware has.
const MAX_TABLES: u64 = 256;

/// The file, if the firmware's system table at `system` (physical) leads to it.
pub fn read(system: u64, map: &[MemmapEntry]) -> Option<[u8; SIZE]> {
    find(system, |phys, len| {
        if !kept_for_firmware(map, phys, len as u64) {
            return None;
        }
        let p = mm::map_phys(phys, len as u64, MapFlags::READ).ok()?;
        // SAFETY: `map_phys` mapped `len` bytes for reading, and the memory map keeps them from
        // the kernel's allocators. The firmware does not run while they are read.
        Some(unsafe { core::slice::from_raw_parts(p as *const u8, len) })
    })
}

/// Whether `[phys, phys + len)` lies in one region that holds only what the firmware left there.
/// (The ACPI one is handed out too, but later.)
fn kept_for_firmware(map: &[MemmapEntry], phys: u64, len: u64) -> bool {
    let Some(end) = phys.checked_add(len) else { return false };
    phys != 0
        && map.iter().any(|e| {
            matches!(e.kind, MEMMAP_RESERVED | MEMMAP_ACPI_RECLAIMABLE)
                && e.base <= phys
                && e.base.checked_add(e.length).is_some_and(|region| end <= region)
        })
}

fn find<'a>(system: u64, bytes: impl Fn(u64, usize) -> Option<&'a [u8]>) -> Option<[u8; SIZE]> {
    let header = bytes(system, SYSTEM_TABLE)?;
    let (count, tables) = (u64_at(header, COUNT_AT)?, u64_at(header, TABLES_AT)?);
    if !header.starts_with(SIGNATURE) || count > MAX_TABLES {
        return None;
    }
    let tables = bytes(tables, count as usize * ENTRY)?;
    let entry = tables.chunks_exact(ENTRY).find(|entry| entry.starts_with(&GUID))?;
    bytes(u64_at(entry, GUID.len())?, SIZE)?.try_into().ok()
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

/// Tables that do not hold together give nothing, and no byte outside the firmware's regions is asked for.
#[cfg(feature = "selftest")]
pub fn test_boot_table() -> bool {
    const BASE: u64 = 0x1000;
    const TABLES: usize = 128;
    const FILE: usize = 256;
    let region = |base, length, kind| MemmapEntry { base, length, kind };
    let map = [region(0, BASE, 0), region(BASE, 768, MEMMAP_RESERVED), region(BASE + 768, 4096, 0)];
    let mut memory = [0u8; 768];
    memory[..8].copy_from_slice(SIGNATURE);
    memory[COUNT_AT] = 2;
    memory[TABLES_AT..][..8].copy_from_slice(&(BASE + TABLES as u64).to_le_bytes());
    memory[TABLES + ENTRY..][..16].copy_from_slice(&GUID);
    memory[TABLES + ENTRY + 16..][..8].copy_from_slice(&(BASE + FILE as u64).to_le_bytes());
    memory[FILE..].fill(b'x');
    let look = |memory: &[u8; 768], system| {
        find(system, |phys, len| {
            let at = kept_for_firmware(&map, phys, len as u64).then(|| (phys - BASE) as usize)?;
            memory.get(at..at + len)
        })
    };
    let with = |at: usize, value: u64| {
        let mut changed = memory;
        changed[at..at + 8].copy_from_slice(&value.to_le_bytes());
        look(&changed, BASE)
    };
    let file_at = TABLES + ENTRY + 16;
    look(&memory, BASE) == Some([b'x'; SIZE])
        && [0, BASE - 1, BASE + 1, BASE + 700, u64::MAX].iter().all(|&system| look(&memory, system).is_none())
        && with(0, 0).is_none()
        && [0, 1, 100, MAX_TABLES + 1, u64::MAX].iter().all(|&count| with(COUNT_AT, count).is_none())
        && [0, BASE - 8, BASE + 760, u64::MAX].iter().all(|&tables| with(TABLES_AT, tables).is_none())
        && [0, 8, BASE + FILE as u64 + 1, BASE + 768, u64::MAX].iter().all(|&file| with(file_at, file).is_none())
        && with(TABLES + ENTRY, 0).is_none()
}
