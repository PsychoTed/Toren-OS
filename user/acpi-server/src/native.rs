// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren entry: map the tables the kernel granted (`acpi-tables`, read-only, the DSDT then
//! the SSDTs back to back) and the ACPI NVS copy (`acpi-nvs`, read-only, optional; layout in
//! the kernel's `acpi::snapshot_nvs`). The arguments are their lengths (NVS 0 = none) and,
//! optionally, how many drivers will ask questions on the `acpi` endpoint
//! (`../../acpi-protocol.rs`). Scan, print the report on the console, answer those questions
//! (for at most [`SERVE_NS`]) and exit: 0 if every table loaded (terms that failed are
//! skipped and reported, as ACPICA does), 3 if some table did not, 1 if the
//! tables could not be read at all, 2 if the interpreter panicked.

use crate::handler::{
    DENIED, Kept, MISSED, MISSED_PCI, MISSED_PORTS, NoHardware, NvsRange, Policy, SERVED,
};
use crate::protocol;
use crate::scan::{self, Report};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use libtoren::{Deadline, Endpoint, Error, Message, mem_map_object, startup::Startup};

/// How long the server waits for its drivers' questions after the scan.
const SERVE_NS: u64 = 30_000_000_000;

const TABLES: u64 = 0x2200_0000;
/// The kernel caps the blob at this size too (`acpi::AML_SNAPSHOT_MAX`).
const TABLES_MAX: usize = 4 << 20;
const NVS: u64 = 0x2300_0000;
/// Largest NVS copy, the header page included. At least `acpi::NVS_SNAPSHOT_MAX` plus that
/// page; the arena ends well below the stack.
const NVS_MAX: usize = (16 << 20) + PAGE;
const PAGE: usize = 4096;
const STACK_BASE: u64 = 0x2500_1000;
const STACK_BYTES: u64 = 256 << 10;
const _: () = assert!(NVS + (NVS_MAX as u64) < STACK_BASE);

// Table loading nests one interpreter context per method call on the heap, but the
// namespace walk and resource parsing recurse: leave the four-page startup stack.
core::arch::global_asm!(
    ".global _start",
    ".type _start,@function",
    "_start:",
    "call {relocate}",
    "mov r12, rdi",
    "call {stack}",
    "mov rsp, rax",
    "mov rdi, r12",
    "call {enter}",
    "ud2",
    relocate = sym libtoren::relocate,
    stack = sym map_stack,
    enter = sym enter,
);

extern "C" fn map_stack() -> u64 {
    // SAFETY: This private arena has an unmapped guard page below it.
    if unsafe { libtoren::mem_map(libtoren::window(STACK_BASE), STACK_BYTES, 1) }.is_err() {
        libtoren::exit(1);
    }
    libtoren::window(STACK_BASE) + STACK_BYTES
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
        Ok((blob, nvs)) => {
            let (status, report) = report(blob, nvs);
            let clients = start
                .args()
                .split_whitespace()
                .nth(2)
                .and_then(|n| n.parse().ok());
            if let (Some(clients), Some(endpoint)) = (clients, start.capability("acpi")) {
                serve(Endpoint(endpoint), clients, &report);
            }
            status
        }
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
    let (Some(Ok(len)), Some(Ok(nvs_len))) = (args.next(), args.next()) else {
        return Err(Error::InvalidArgument);
    };
    let tables = map(
        start,
        "acpi-tables",
        libtoren::window(TABLES),
        len,
        TABLES_MAX,
    )?;
    if nvs_len == 0 {
        return Ok((tables, &[]));
    }
    let blob = map(start, "acpi-nvs", libtoren::window(NVS), nvs_len, NVS_MAX)?;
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

/// What the firmware's methods write to the NVS copy.
static KEPT: Kept = Kept::new();

fn report(blob: &'static [u8], nvs: &'static [NvsRange]) -> (u32, Report) {
    let report = scan::scan(
        NoHardware {
            clock,
            policy: Policy::Absent,
            nvs,
            kept: &KEPT,
            keep_all: false,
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
    // At most a few: the rest only repeat the cause (a name firmware left undefined).
    for (signature, error) in report.skipped.iter().take(4) {
        let signature = core::str::from_utf8(signature).unwrap_or("????");
        say(&format!(
            "acpi-server: {signature} term skipped (the rest of the table loaded): {error}\n"
        ));
    }
    if report.skipped.len() > 4 {
        say(&format!(
            "acpi-server: {} more terms skipped\n",
            report.skipped.len() - 4
        ));
    }
    if report.bad_checksums > 0 {
        say(&format!(
            "acpi-server: {} tables with a bad checksum skipped\n",
            report.bad_checksums
        ));
    }
    // A device whose identification failed may be the touchpad one looks for (DOS-237).
    let unidentified = || {
        report
            .devices
            .iter()
            .filter(|d| !d.is_i2c_hid() && !d.errors.is_empty())
    };
    for device in unidentified().take(4) {
        for (method, error) in &device.errors {
            say(&format!(
                "acpi-server: {} not fully identified: {method} failed: {error}\n",
                device.path
            ));
        }
    }
    let more = unidentified().count().saturating_sub(4);
    if more > 0 {
        say(&format!(
            "acpi-server: {more} more devices not fully identified\n"
        ));
    }
    for device in report.devices.iter().filter(|d| d.is_i2c_hid()) {
        let state = if device.present() { "" } else { "(absent) " };
        say(&format!("acpi-server: i2c-hid {state}{device}\n"));
    }
    // The rest of the I2C buses: the controllers, and devices without an I2C HID id.
    for device in report
        .devices
        .iter()
        .filter(|d| !d.is_i2c_hid() && scan::on_intel_i2c(&d.path))
    {
        say(&format!("acpi-server: i2c bus {device}\n"));
    }
    for controller in &report.controllers {
        let mut line = format!("acpi-server: i2c controller {}", controller.path);
        match (controller.adr, scan::intel_lpss_adr(&controller.path)) {
            (Some(adr), _) => line += &format!(" pci={:02x}.{}", adr >> 16, adr & 0xffff),
            (None, Some(adr)) => {
                line += &format!(" pci={:02x}.{} (by name)", adr >> 16, adr & 0xffff)
            }
            (None, None) => line += " pci=?",
        }
        for (method, timing) in scan::TIMING_METHODS.iter().zip(controller.timings) {
            if let Some((h, l, d)) = timing {
                line += &format!(" {method}={h}/{l}/{d}");
            }
        }
        say(&(line + "\n"));
    }
    for (path, error) in &report.init_errors {
        say(&format!("acpi-server: {path}._INI failed: {error}\n"));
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
    for range in nvs {
        say(&format!(
            "acpi-server: NVS copy {:#x}, {} KiB\n",
            range.base,
            range.bytes.len() / 1024
        ));
    }
    // Firmware variables outside every copied range: the usual cause of a device that the
    // tables hide although it is there.
    let mut line = String::new();
    for (page, reads) in MISSED.entries() {
        line += &format!(" {page:#x} ({reads})");
    }
    if !line.is_empty() {
        say(&format!(
            "acpi-server: memory pages read outside the copy (reads):{line}\n"
        ));
    }
    let mut line = String::new();
    for (port, reads) in MISSED_PORTS.entries() {
        line += &format!(" port {port:#x} ({reads})");
    }
    for (at, reads) in MISSED_PCI.entries() {
        line += &format!(
            " pci {:02x}:{:02x}.{}+{:#x} ({reads})",
            at >> 20,
            at >> 15 & 31,
            at >> 12 & 7,
            at & 0xfff
        );
    }
    if !line.is_empty() {
        say(&format!("acpi-server: guessed reads (count):{line}\n"));
    }
    (if report.load_failures() == 0 { 0 } else { 3 }, report)
}

/// The answer for the controller at PCI `device.function` of the root bus.
fn answer(report: &Report, device: u8, function: u8) -> protocol::Answer {
    let adr = (u64::from(device) << 16) | u64::from(function);
    let mut answer = protocol::Answer::default();
    // `_ADR` first; Intel's controller names only where no controller has an `_ADR`.
    let by_adr = report.controllers.iter().find(|c| c.adr == Some(adr));
    let by_name = || {
        report
            .controllers
            .iter()
            .find(|c| c.adr.is_none() && scan::intel_lpss_adr(&c.path) == Some(adr))
    };
    let Some(controller) = by_adr.or_else(by_name) else {
        return answer;
    };
    answer.controller_found = true;
    for (slot, timing) in answer.timings.iter_mut().zip(controller.timings) {
        *slot = timing.map(|(hcnt, lcnt, hold)| protocol::Timing { hcnt, lcnt, hold });
    }
    let on_controller = report
        .devices
        .iter()
        .filter(|d| d.is_i2c_hid())
        .filter_map(|d| Some((d, d.i2c.iter().find(|b| b.controller == controller.path)?)));
    let skipped = on_controller
        .clone()
        .count()
        .saturating_sub(protocol::MAX_DEVICES);
    if skipped > 0 {
        say(&format!(
            "acpi-server: {} has {skipped} more i2c-hid devices than the limit of {}: skipped\n",
            controller.path,
            protocol::MAX_DEVICES
        ));
    }
    for (device, bus) in on_controller.take(protocol::MAX_DEVICES) {
        let mut flags = 0;
        if bus.ten_bit {
            flags |= protocol::TEN_BIT;
        }
        if device.present() {
            flags |= protocol::PRESENT;
        }
        if device.hid_descriptor.is_some() {
            flags |= protocol::DESCRIPTOR_KNOWN;
        }
        if !device.irqs.is_empty() {
            flags |= protocol::HAS_IRQ;
        }
        if let Some((level, low)) = device.irq_mode {
            flags |= if level { protocol::IRQ_LEVEL } else { 0 };
            flags |= if low { protocol::IRQ_ACTIVE_LOW } else { 0 };
        }
        if !device.gpio_irqs.is_empty() {
            flags |= protocol::GPIO_IRQ;
        }
        let mut hid = [0; 8];
        let name = device.hid.as_deref().unwrap_or("").as_bytes();
        let len = name.len().min(hid.len());
        hid[..len].copy_from_slice(&name[..len]);
        answer.devices[answer.count] = protocol::I2cHid {
            address: bus.address,
            flags,
            speed: bus.speed,
            hid_descriptor: device.hid_descriptor.unwrap_or(0),
            gsi: device.irqs.first().copied().unwrap_or(0),
            hid,
        };
        answer.count += 1;
    }
    answer
}

/// Answer `clients` questions, or stop at [`SERVE_NS`] after the scan.
fn serve(endpoint: Endpoint, clients: usize, report: &Report) {
    let deadline = Deadline::At(clock().saturating_add(SERVE_NS));
    for _ in 0..clients {
        let mut request = [0u8; protocol::REQUEST_BYTES];
        let Ok(mut message) = Message::new(&mut request) else {
            return;
        };
        let mut token = match endpoint.recv(&mut message, deadline) {
            Ok(token) => token,
            Err(error) => {
                say(&format!("acpi-server: stopped serving ({error:?})\n"));
                return;
            }
        };
        let mut out = [0u8; protocol::MAX_REPLY];
        let len = protocol::decode_request(message.bytes()).map_or(0, |(device, function)| {
            protocol::encode_reply(&answer(report, device, function), &mut out)
        });
        let Ok(mut reply) = Message::new(&mut out) else {
            return;
        };
        if reply.set_len(len).is_err() || token.reply(reply).is_err() {
            say("acpi-server: reply failed\n");
        }
    }
}
