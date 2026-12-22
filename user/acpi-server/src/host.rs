// SPDX-License-Identifier: MIT OR Apache-2.0
//! Host-side corpus tool: parse `acpidump` text output and run the scan on it.

use crate::handler::{DENIED, Kept, MISSED, MISSED_PCI, MISSED_PORTS, NoHardware, Policy};
use crate::scan::{self, Report};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn clock() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// Parse `acpidump` text output ("SIG @ 0x..." then "  OFFS: hex bytes  ascii" lines)
/// into concatenated DSDT and SSDT tables. Other tables are dropped unread (a full dump
/// also holds MSDM, the Windows product key).
pub fn parse_acpidump(text: &str) -> Vec<u8> {
    let mut blob = Vec::new();
    let mut keep = false;
    for line in text.lines() {
        // A table header starts in column 0 ("DSDT @ 0x..."); hex lines are indented, and
        // their ASCII column may itself contain " @ ".
        if !line.starts_with(char::is_whitespace) {
            if let Some((sig, _)) = line.split_once(" @ ") {
                keep = matches!(sig, "DSDT" | "SSDT");
            }
            continue;
        }
        if !keep {
            continue;
        }
        let Some((offset, rest)) = line.trim_start().split_once(": ") else {
            continue;
        };
        if offset.len() < 4 || !offset.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        // Hex bytes come first, separated by single spaces; the ASCII column follows two spaces.
        let hex = rest.split("  ").next().unwrap_or("");
        for byte in hex.split(' ').filter(|s| s.len() == 2) {
            if let Ok(value) = u8::from_str_radix(byte, 16) {
                blob.push(value);
            }
        }
    }
    blob
}

/// Firmware memory that a dump does not hold, from `ACPI_SET=address=byte,...` (hexadecimal):
/// tries what a machine's firmware variables would select.
fn presets() -> Vec<(u64, u8)> {
    let hex = |text: &str| u64::from_str_radix(text.trim_start_matches("0x"), 16).ok();
    std::env::var("ACPI_SET")
        .unwrap_or_default()
        .split(',')
        .filter_map(|pair| {
            let (address, value) = pair.split_once('=')?;
            Some((hex(address)?, u8::try_from(hex(value)?).ok()?))
        })
        .collect()
}

#[derive(Default)]
struct Totals {
    files: usize,
    panicked: usize,
    tables: usize,
    table_failures: usize,
    skipped_terms: usize,
    with_skipped: usize,
    bad_checksums: usize,
    clean: usize,
    with_i2c_hid: usize,
    with_address: usize,
    with_descriptor: usize,
    with_controller: usize,
    with_interrupt: usize,
}

pub fn main() -> i32 {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.is_empty() {
        eprintln!("usage: acpi-server ACPIDUMP...");
        return 2;
    }
    let verbose = std::env::var_os("ACPI_VERBOSE").is_some();
    // Interpreter panics are counted as failures; with ACPI_VERBOSE their location is shown.
    if !verbose {
        std::panic::set_hook(Box::new(|_| {}));
    }
    let mut t = Totals::default();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            eprintln!("{file}: unreadable");
            continue;
        };
        let blob: &'static [u8] = Box::leak(parse_acpidump(&text).into_boxed_slice());
        t.files += 1;
        let policy = if std::env::var_os("ACPI_DENY").is_some() {
            Policy::Deny
        } else {
            Policy::Absent
        };
        let kept: &'static Kept = Box::leak(Box::new(Kept::new()));
        for (address, value) in presets() {
            kept.set(address, value);
        }
        let handler = NoHardware {
            clock,
            policy,
            nvs: &[],
            kept,
            keep_all: true,
        };
        let report: Report = match catch_unwind(AssertUnwindSafe(|| scan::scan(handler, blob))) {
            Ok(report) => report,
            Err(_) => {
                t.panicked += 1;
                println!("PANIC {file}");
                continue;
            }
        };
        t.tables += report.tables.len();
        t.bad_checksums += report.bad_checksums;
        t.table_failures += report.load_failures();
        t.skipped_terms += report.skipped.len();
        t.with_skipped += !report.skipped.is_empty() as usize;
        if report.load_failures() == 0 {
            t.clean += 1;
        }
        let hid: Vec<_> = report.devices.iter().filter(|d| d.is_i2c_hid()).collect();
        if !hid.is_empty() {
            t.with_i2c_hid += 1;
            t.with_address += hid.iter().any(|d| !d.i2c.is_empty()) as usize;
            t.with_descriptor += hid.iter().any(|d| d.hid_descriptor.is_some()) as usize;
            t.with_controller += report
                .controllers
                .iter()
                .any(|c| c.adr.or_else(|| scan::intel_lpss_adr(&c.path)).is_some())
                as usize;
            t.with_interrupt += hid
                .iter()
                .any(|d| !d.irqs.is_empty() || !d.gpio_irqs.is_empty())
                as usize;
        }
        if verbose || files.len() == 1 {
            println!(
                "== {file}: {} tables, {} failed, {} devices",
                report.tables.len(),
                report.load_failures(),
                report.devices.len()
            );
            for (sig, error) in report.tables.iter().filter(|(_, e)| e.is_some()) {
                println!(
                    "  load {} failed: {}",
                    String::from_utf8_lossy(sig),
                    error.as_deref().unwrap_or("")
                );
            }
            for (sig, error) in &report.skipped {
                println!("  {} term skipped: {error}", String::from_utf8_lossy(sig));
            }
            for (path, error) in &report.init_errors {
                println!("  {path}._INI failed: {error}");
            }
            for device in &hid {
                println!(
                    "  {}{device}",
                    if device.present() { "" } else { "(absent) " }
                );
            }
            for device in report
                .devices
                .iter()
                .filter(|d| !d.is_i2c_hid() && scan::on_intel_i2c(&d.path))
            {
                println!("  i2c bus {device}");
            }
            for c in &report.controllers {
                println!(
                    "  controller {} adr={:x?} timings={:?}",
                    c.path, c.adr, c.timings
                );
            }
        }
    }
    let pct = |n: usize, of: usize| {
        if of == 0 {
            0.0
        } else {
            n as f64 * 100.0 / of as f64
        }
    };
    println!(
        "files {}  panicked {}  all tables loaded {} ({:.1}%)",
        t.files,
        t.panicked,
        t.clean,
        pct(t.clean, t.files)
    );
    println!(
        "tables {}  failed {} ({:.1}%)",
        t.tables,
        t.table_failures,
        pct(t.table_failures, t.tables)
    );
    println!(
        "terms skipped {} (in {} files; the rest of their tables loaded)",
        t.skipped_terms, t.with_skipped
    );
    println!(
        "with I2C HID {}  address found {} ({:.1}%)  interrupt found {} ({:.1}%)",
        t.with_i2c_hid,
        t.with_address,
        pct(t.with_address, t.with_i2c_hid),
        t.with_interrupt,
        pct(t.with_interrupt, t.with_i2c_hid)
    );
    println!(
        "HID descriptor register (_DSM) {} ({:.1}%)  controller PCI address {} ({:.1}%)",
        t.with_descriptor,
        pct(t.with_descriptor, t.with_i2c_hid),
        t.with_controller,
        pct(t.with_controller, t.with_i2c_hid)
    );
    println!(
        "hardware accesses not performed: memory {}  io {}  pci {}",
        DENIED[0].load(Ordering::Relaxed),
        DENIED[1].load(Ordering::Relaxed),
        DENIED[2].load(Ordering::Relaxed)
    );
    if files.len() == 1 {
        for (page, reads) in MISSED.entries() {
            println!("  memory page {page:#x} read {reads} times");
        }
        for (port, reads) in MISSED_PORTS.entries() {
            println!("  port {port:#x} read {reads} times");
        }
        for (at, reads) in MISSED_PCI.entries() {
            println!("  PCI register at ECAM {at:#x} read {reads} times");
        }
    }
    0
}
