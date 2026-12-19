// SPDX-License-Identifier: MIT OR Apache-2.0
//! Load the DSDT and SSDTs into the AML interpreter, walk the namespace for devices and
//! evaluate their identification (`_HID`, `_CID`, `_STA`) and current resources (`_CRS`).
//! The result names I2C HID devices (touchpads, touchscreens: `PNP0C50`/`ACPI0C50`) with
//! their bus address and interrupt, which an I2C-HID driver needs (issue #334).
//!
//! Firmware tables are untrusted input. Nothing here assumes they are well formed: every
//! evaluation error is recorded and the scan goes on with the next device.

use crate::handler::NoHardware;
use acpi::aml::Interpreter;
use acpi::aml::namespace::{AmlName, NamespaceLevelKind};
use acpi::aml::object::{Object, WrappedObject};
use acpi::aml::resource::{GPIOConnection, Resource, SerialBus, resource_descriptor_list};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::str::FromStr;

/// Size of a system description table header (ACPI 6.5, 5.2.6).
pub const HEADER: usize = 36;
/// Hardware ids of HID-over-I2C devices (Microsoft "HID over I2C" 1.0, ACPI 6.5 5.6.6).
pub const I2C_HID_IDS: [&str; 2] = ["PNP0C50", "ACPI0C50"];

/// One table from the blob: its signature, header revision and AML body.
#[derive(Clone, Copy)]
pub struct Table<'a> {
    pub signature: [u8; 4],
    pub revision: u8,
    pub body: &'a [u8],
}

/// Split concatenated tables (each starts with its own header and length). Stops at the
/// first truncated or zero-length header; skips tables whose checksum fails.
pub fn split_tables(mut blob: &[u8]) -> (Vec<Table<'_>>, usize) {
    let mut tables = Vec::new();
    let mut bad_checksums = 0;
    while blob.len() >= HEADER {
        let length = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]) as usize;
        if length < HEADER || length > blob.len() {
            break;
        }
        let (table, rest) = blob.split_at(length);
        blob = rest;
        if table.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) != 0 {
            bad_checksums += 1;
            continue;
        }
        tables.push(Table {
            signature: [table[0], table[1], table[2], table[3]],
            revision: table[8],
            body: &table[HEADER..],
        });
    }
    (tables, bad_checksums)
}

/// A `_HID`/`_CID` value: a compressed EISA id (decoded) or a string.
pub fn device_id(object: &Object) -> Option<String> {
    match object {
        Object::Integer(value) => Some(eisa_id(*value as u32)),
        Object::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Decode a compressed EISA id (ACPI 6.5, 6.1.5): three 5-bit letters and four hex digits,
/// stored big-endian in the low 32 bits.
pub fn eisa_id(raw: u32) -> String {
    let v = raw.swap_bytes();
    let letter = |shift: u32| (b'@' + ((v >> shift) & 0x1f) as u8) as char;
    format!(
        "{}{}{}{:04X}",
        letter(26),
        letter(21),
        letter(16),
        v & 0xffff
    )
}

#[derive(Default)]
pub struct I2c {
    pub controller: String,
    pub address: u16,
    pub speed: u32,
    pub ten_bit: bool,
}

#[derive(Default)]
pub struct Device {
    pub path: String,
    pub hid: Option<String>,
    pub cids: Vec<String>,
    /// `_STA`: `None` if absent (present by default) or if evaluation failed (see `errors`).
    pub sta: Option<u64>,
    pub i2c: Vec<I2c>,
    /// Interrupt lines (GSIs) from Interrupt/IRQ descriptors.
    pub irqs: Vec<u32>,
    /// GPIO interrupts: controller path and pins.
    pub gpio_irqs: Vec<(String, Vec<u16>)>,
    /// Methods that failed: name and error.
    pub errors: Vec<(&'static str, String)>,
}

impl Device {
    pub fn is_i2c_hid(&self) -> bool {
        self.hid
            .iter()
            .chain(&self.cids)
            .any(|id| I2C_HID_IDS.contains(&id.as_str()))
    }

    /// Present and enabled according to `_STA` (bits 0 and 1), or no `_STA` at all.
    pub fn present(&self) -> bool {
        self.sta.is_none_or(|sta| sta & 0b11 == 0b11)
    }
}

pub struct Report {
    /// Per table: signature and the load error, if any.
    pub tables: Vec<([u8; 4], Option<String>)>,
    pub bad_checksums: usize,
    pub devices: Vec<Device>,
}

impl Report {
    pub fn load_failures(&self) -> usize {
        self.tables.iter().filter(|(_, e)| e.is_some()).count()
    }
}

/// Run the whole scan. `tables` must live for the program's lifetime: methods keep
/// pointers into the AML they were defined in.
pub fn scan(handler: NoHardware, blob: &'static [u8]) -> Report {
    let (tables, bad_checksums) = split_tables(blob);
    let aml: Vec<Table<'static>> = tables
        .into_iter()
        .filter(|t| matches!(&t.signature, b"DSDT" | b"SSDT"))
        .collect();
    // The DSDT first, then SSDTs in firmware order (ACPI 6.5, 5.2.11.2).
    let dsdt_revision = aml
        .iter()
        .find(|t| &t.signature == b"DSDT")
        .map_or(2, |t| t.revision);
    let interpreter: Interpreter<NoHardware> = Interpreter::new(handler, dsdt_revision, None, None);
    let mut report = Report {
        tables: Vec::new(),
        bad_checksums,
        devices: Vec::new(),
    };
    let order = aml
        .iter()
        .filter(|t| &t.signature == b"DSDT")
        .chain(aml.iter().filter(|t| &t.signature == b"SSDT"));
    for table in order {
        let error = interpreter
            .load_table(table.body)
            .err()
            .map(|e| format!("{e:?}"));
        report.tables.push((table.signature, error));
    }
    for path in device_paths(&interpreter) {
        report.devices.push(describe(&interpreter, path));
    }
    report
}

fn device_paths(interpreter: &Interpreter<NoHardware>) -> Vec<AmlName> {
    let mut paths = Vec::new();
    let _ = interpreter.namespace.lock().traverse(|name, level| {
        if level.kind == NamespaceLevelKind::Device {
            paths.push(name.clone());
        }
        Ok(true)
    });
    paths
}

fn child(path: &AmlName, seg: &str) -> Option<AmlName> {
    AmlName::from_str(&format!("{}.{}", path.as_string(), seg)).ok()
}

fn evaluate(
    interpreter: &Interpreter<NoHardware>,
    device: &mut Device,
    path: &AmlName,
    method: &'static str,
) -> Option<WrappedObject> {
    let name = child(path, method)?;
    match interpreter.evaluate_if_present(name, Vec::new()) {
        Ok(value) => value,
        Err(error) => {
            device.errors.push((method, format!("{error:?}")));
            None
        }
    }
}

fn describe(interpreter: &Interpreter<NoHardware>, path: AmlName) -> Device {
    let mut device = Device {
        path: path.as_string(),
        ..Device::default()
    };
    if let Some(hid) = evaluate(interpreter, &mut device, &path, "_HID") {
        device.hid = device_id(&hid);
    }
    if let Some(cid) = evaluate(interpreter, &mut device, &path, "_CID") {
        match &*cid {
            Object::Package(ids) => device
                .cids
                .extend(ids.iter().filter_map(|id| device_id(id))),
            other => device.cids.extend(device_id(other)),
        }
    }
    if let Some(sta) = evaluate(interpreter, &mut device, &path, "_STA")
        && let Object::Integer(value) = *sta
    {
        device.sta = Some(value);
    }
    // Resources are only needed (and only evaluated) for devices a driver could claim
    // here: evaluating `_CRS` everywhere would run much more firmware code for nothing.
    if device.is_i2c_hid()
        && let Some(crs) = evaluate(interpreter, &mut device, &path, "_CRS")
    {
        match resource_descriptor_list(crs) {
            Ok(resources) => collect(&mut device, resources),
            Err(error) => device.errors.push(("_CRS", format!("{error:?}"))),
        }
    }
    device
}

fn collect(device: &mut Device, resources: Vec<Resource>) {
    for resource in resources {
        match resource {
            Resource::SerialBus(bus) => {
                let SerialBus::I2C {
                    addressing_mode,
                    speed,
                    address,
                } = bus.bus;
                device.i2c.push(I2c {
                    controller: bus.source,
                    address,
                    speed,
                    ten_bit: matches!(
                        addressing_mode,
                        acpi::aml::resource::AddressingMode::AddressingMode10Bit
                    ),
                });
            }
            Resource::Irq(irq) => device.irqs.extend(irq.irqs.iter().copied()),
            Resource::GPIO(gpio) if matches!(gpio.connection, GPIOConnection::Interrupt { .. }) => {
                device.gpio_irqs.push((gpio.source, gpio.pins));
            }
            _ => {}
        }
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.path, self.hid.as_deref().unwrap_or("-"))?;
        for cid in &self.cids {
            write!(f, " cid={cid}")?;
        }
        if let Some(sta) = self.sta {
            write!(f, " sta={sta:#x}")?;
        }
        for bus in &self.i2c {
            write!(
                f,
                " i2c={}@{:#x} {}kHz{}",
                bus.controller,
                bus.address,
                bus.speed / 1000,
                if bus.ten_bit { " 10-bit" } else { "" }
            )?;
        }
        for irq in &self.irqs {
            write!(f, " irq={irq}")?;
        }
        for (controller, pins) in &self.gpio_irqs {
            write!(f, " gpio-int={controller}:{pins:?}")?;
        }
        for (method, error) in &self.errors {
            write!(f, " {method}-error={error}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eisa_ids() {
        // EisaId("PNP0C50") as the AML compiler encodes it.
        assert_eq!(eisa_id(0x500cd041), "PNP0C50");
        assert_eq!(eisa_id(0x030ad041), "PNP0A03");
    }

    #[test]
    fn split_stops_on_truncation_and_skips_bad_checksums() {
        let mut good = [0u8; HEADER];
        good[..4].copy_from_slice(b"SSDT");
        good[4] = HEADER as u8;
        let sum = good.iter().fold(0u8, |s, &b| s.wrapping_add(b));
        good[9] = 0u8.wrapping_sub(sum);
        let mut bad = good;
        bad[10] = 1;
        let mut blob = Vec::new();
        blob.extend_from_slice(&good);
        blob.extend_from_slice(&bad);
        blob.extend_from_slice(&good[..20]);
        let (tables, bad_checksums) = split_tables(&blob);
        assert_eq!(tables.len(), 1);
        assert_eq!(bad_checksums, 1);
    }
}
