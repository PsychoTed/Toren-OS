// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren entry: map the tables the kernel granted (`acpi-tables`, read-only, the DSDT then
//! the SSDTs back to back) and the ACPI NVS copy (`acpi-nvs`, read-only, optional; layout in
//! the kernel's `acpi::snapshot_nvs`). The arguments are their lengths (NVS 0 = none). Scan,
//! print the
//! report on the console and exit: 0 if every table loaded, 3 if some did not, 1 if the
//! tables could not be read at all, 2 if the interpreter panicked.

use crate::handler::{DENIED, NoHardware, NvsRange, Policy, SERVED};
use crate::scan;
use alloc::format;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use libtoren::{Error, mem_map_object, startup::Startup};

const TABLES: u64 = 0x2200_0000;
/// The kernel caps the blob at this size too (`acpi::AML_SNAPSHOT_MAX`).
const TABLES_MAX: usize = 4 << 20;
const NVS: u64 = 0x2300_0000;
/// `acpi::NVS_SNAPSHOT_MAX` plus the header page.
const NVS_MAX: usize = (4 << 20) + PAGE;
const PAGE: usize = 4096;
const STACK_BASE: u64 = 0x2500_1000;
const STACK_BYTES: u64 = 256 << 10;

// Table loading nests one interpreter context per method call on the heap, but the
// namespace walk and resource parsing recurse: leave the four-page startup stack.
core::arch::global_asm!(
    ".global _start",
    ".type _start,@function",
    "_start:",
    "mov r12, rdi",
    "call {stack}",
    "mov rsp, rax",
    "mov rdi, r12",
    "call {enter}",
    "ud2",
    stack = sym map_stack,
    enter = sym enter,
);

extern "C" fn map_stack() -> u64 {
    // SAFETY: This private arena has an unmapped guard page below it.
    if unsafe { libtoren::mem_map(STACK_BASE, STACK_BYTES, 1) }.is_err() {
        libtoren::exit(1);
    }
    STACK_BASE + STACK_BYTES
}

extern "C" fn enter(block: *const u8) -> ! {
    // SAFETY: The assembly entry preserved the kernel's startup pointer.
    unsafe { libtoren::enter(block, run) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    let _ = libtoren::debug_write("acpi-server: interpreter panic, scan abandoned\n");
    libtoren::exit(2)
}

fn clock() -> u64 {
    libtoren::clock_get().unwrap_or(0)
}

fn say(text: &str) {
    let _ = libtoren::debug_write(text);
}

fn run(start: Startup<'_>) -> u32 {
    match tables(&start) {
        Ok((blob, nvs)) => report(blob, nvs),
        Err(error) => {
            let _ = libtoren::debug_write(&format!(
                "acpi-server: cannot read the ACPI tables ({error:?})\n"
            ));
            1
        }
    }
}

fn tables(start: &Startup<'_>) -> Result<(&'static [u8], &'static [NvsRange]), Error> {
    crate::heap::init()?;
    let mut args = start.args().split_whitespace().map(str::parse::<usize>);
    let (Some(Ok(len)), Some(Ok(nvs_len)), None) = (args.next(), args.next(), args.next()) else {
        return Err(Error::InvalidArgument);
    };
    let tables = map(start, "acpi-tables", TABLES, len, TABLES_MAX)?;
    if nvs_len == 0 {
        return Ok((tables, &[]));
    }
    let blob = map(start, "acpi-nvs", NVS, nvs_len, NVS_MAX)?;
    let ranges = nvs_ranges(blob).ok_or(Error::InvalidArgument)?;
    Ok((tables, Vec::leak(ranges)))
}

/// Map a read-only object of exactly `len` bytes (rounded up to pages) at `address`.
fn map(
    start: &Startup<'_>,
    name: &str,
    address: u64,
    len: usize,
    max: usize,
) -> Result<&'static [u8], Error> {
    if len == 0 || len > max {
        return Err(Error::InvalidArgument);
    }
    let handle = start.capability(name).ok_or(Error::CapDenied)?;
    // SAFETY: a private fixed arena; the mapping lives until the process exits.
    let pages = unsafe { mem_map_object(handle, address, false) }?;
    if pages != len.div_ceil(PAGE) as u64 {
        return Err(Error::InvalidArgument);
    }
    // SAFETY: the kernel filled these pages before granting them read-only; `len` was
    // checked against the mapping.
    Ok(unsafe { core::slice::from_raw_parts(address as *const u8, len) })
}

/// Parse the NVS copy: a header page (`TNVS`, count, then base and length per range) and
/// the ranges' bytes back to back from the second page.
pub fn nvs_ranges(blob: &'static [u8]) -> Option<Vec<NvsRange>> {
    let header = blob.get(..PAGE)?;
    if &header[..4] != b"TNVS" {
        return None;
    }
    let count = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
    let mut data = &blob[PAGE..];
    let mut ranges = Vec::new();
    for entry in header.get(8..8 + 16 * count)?.as_chunks::<16>().0 {
        let base = u64::from_le_bytes(entry[..8].try_into().ok()?);
        let len = usize::try_from(u64::from_le_bytes(entry[8..].try_into().ok()?)).ok()?;
        if data.len() < len {
            return None;
        }
        let (bytes, rest) = data.split_at(len);
        ranges.push(NvsRange { base, bytes });
        data = rest;
    }
    Some(ranges)
}

fn report(blob: &'static [u8], nvs: &'static [NvsRange]) -> u32 {
    let report = scan::scan(
        NoHardware {
            clock,
            policy: Policy::Absent,
            nvs,
        },
        blob,
    );
    say(&format!(
        "acpi-server: {} AML tables, {} failed to load, {} devices\n",
        report.tables.len(),
        report.load_failures(),
        report.devices.len()
    ));
    for (signature, error) in report.tables.iter().filter(|(_, e)| e.is_some()) {
        let signature = core::str::from_utf8(signature).unwrap_or("????");
        say(&format!(
            "acpi-server: load {signature} failed: {}\n",
            error.as_deref().unwrap_or("")
        ));
    }
    if report.bad_checksums > 0 {
        say(&format!(
            "acpi-server: {} tables with a bad checksum skipped\n",
            report.bad_checksums
        ));
    }
    for device in report.devices.iter().filter(|d| d.is_i2c_hid()) {
        let state = if device.present() { "" } else { "(absent) " };
        say(&format!("acpi-server: i2c-hid {state}{device}\n"));
    }
    let [memory, io, pci] = DENIED.each_ref().map(|c| c.load(Ordering::Relaxed));
    say(&format!(
        "acpi-server: firmware memory reads from the NVS copy {} ({} ranges); not performed: memory {memory} io {io} pci {pci}{}\n",
        SERVED.load(Ordering::Relaxed),
        nvs.len(),
        if memory + io + pci > 0 {
            " (values above may be guesses)"
        } else {
            ""
        }
    ));
    if report.load_failures() == 0 { 0 } else { 3 }
}
