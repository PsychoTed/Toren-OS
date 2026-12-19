// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren entry: map the tables the kernel granted (`acpi-tables`, read-only, the DSDT then
//! the SSDTs back to back; the startup argument is their length), scan them, print the
//! report on the console and exit: 0 if every table loaded, 3 if some did not, 1 if the
//! tables could not be read at all, 2 if the interpreter panicked.

use crate::handler::{DENIED, NoHardware, Policy};
use crate::scan;
use alloc::format;
use core::sync::atomic::Ordering;
use libtoren::{Error, mem_map_object, startup::Startup};

const TABLES: u64 = 0x2200_0000;
/// The kernel caps the blob at this size too (`programs::ACPI_TABLES_MAX`).
const TABLES_MAX: usize = 4 << 20;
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
        Ok(blob) => report(blob),
        Err(error) => {
            let _ = libtoren::debug_write(&format!(
                "acpi-server: cannot read the ACPI tables ({error:?})\n"
            ));
            1
        }
    }
}

fn tables(start: &Startup<'_>) -> Result<&'static [u8], Error> {
    crate::heap::init()?;
    let len: usize = start
        .args()
        .trim()
        .parse()
        .map_err(|_| Error::InvalidArgument)?;
    if len == 0 || len > TABLES_MAX {
        return Err(Error::InvalidArgument);
    }
    let handle = start.capability("acpi-tables").ok_or(Error::CapDenied)?;
    // SAFETY: a private fixed arena; the mapping lives until the process exits.
    let pages = unsafe { mem_map_object(handle, TABLES, false) }?;
    if pages != len.div_ceil(PAGE) as u64 {
        return Err(Error::InvalidArgument);
    }
    // SAFETY: the kernel filled these pages before granting them read-only; `len` was
    // checked against the mapping.
    Ok(unsafe { core::slice::from_raw_parts(TABLES as *const u8, len) })
}

fn report(blob: &'static [u8]) -> u32 {
    let report = scan::scan(
        NoHardware {
            clock,
            policy: Policy::Absent,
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
    let guessed = DENIED
        .iter()
        .map(|c| c.load(Ordering::Relaxed))
        .sum::<u64>();
    if guessed > 0 {
        say(&format!(
            "acpi-server: {guessed} firmware reads/writes not performed; values above may be guesses\n"
        ));
    }
    if report.load_failures() == 0 { 0 } else { 3 }
}
