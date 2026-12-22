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
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::str::FromStr;

/// Size of a system description table header (ACPI 6.5, 5.2.6).
pub const HEADER: usize = 36;
/// Hardware ids of HID-over-I2C devices (Microsoft "HID over I2C" 1.0, ACPI 6.5 5.6.6).
pub const I2C_HID_IDS: [&str; 2] = ["PNP0C50", "ACPI0C50"];
/// The HID-over-I2C `_DSM` (3CDFF6F7-4267-4555-AD05-B30A3D8938DE) in `ToUUID` byte order;
/// function 1 returns the HID descriptor register (Microsoft "HID over I2C" 1.0, 7.3).
pub const I2C_HID_DSM: [u8; 16] = [
    0xf7, 0xf6, 0xdf, 0x3c, 0x67, 0x42, 0x55, 0x45, 0xad, 0x05, 0xb3, 0x0a, 0x3d, 0x89, 0x38, 0xde,
];
/// The I2C controller's timing methods (SCL high count, low count, SDA hold), as Linux and
/// Windows read them: standard, fast, fast-plus and high speed.
pub const TIMING_METHODS: [&str; 4] = ["SSCN", "FMCN", "FPCN", "HSCN"];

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
    /// The first interrupt descriptor's mode: (level-triggered, active-low).
    pub irq_mode: Option<(bool, bool)>,
    /// The HID descriptor register from `_DSM` function 1 (I2C HID devices only).
    pub hid_descriptor: Option<u16>,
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

/// Intel's names for the LPSS I2C controllers on PCI device 21 (0x15), functions 0-3:
/// `I2C0`..`I2C3`, the same on every PCH from Sunrise Point (2015) on. Firmware often gives
/// these controllers no `_ADR` (or one computed from hardware the interpreter cannot read),
/// so the name is the fallback. Controllers 4 and 5 move between platforms: no fallback.
pub fn intel_lpss_adr(path: &str) -> Option<u64> {
    let last = path.rsplit('.').next()?;
    match last.as_bytes() {
        [b'I', b'2', b'C', n @ b'0'..=b'3'] => Some((0x15 << 16) | u64::from(n - b'0')),
        _ => None,
    }
}

/// Whether `path` is one of Intel's I2C controllers (`I2C0`..`I2C5`) or a device directly on
/// one. The report shows them all: a touchpad that firmware hides, or gives another id than
/// [`I2C_HID_IDS`], is then in the log with the values that hid it.
pub fn on_intel_i2c(path: &str) -> bool {
    path.rsplit('.')
        .take(2)
        .any(|seg| matches!(seg.as_bytes(), [b'I', b'2', b'C', b'0'..=b'5']))
}

/// An I2C controller that an I2C HID device names in its `_CRS`.
pub struct Controller {
    /// Absolute path, as [`normalize`] writes it.
    pub path: String,
    /// `_ADR`: PCI device in bits 16-31, function in bits 0-15.
    pub adr: Option<u64>,
    /// [`TIMING_METHODS`] in order: (HCNT, LCNT, SDA hold).
    pub timings: [Option<(u16, u16, u16)>; 4],
}

pub struct Report {
    /// Per table: signature and the load error, if any.
    pub tables: Vec<([u8; 4], Option<String>)>,
    /// Terms that failed and were skipped while the rest of their table loaded (as ACPICA
    /// does): the table's signature and the error.
    pub skipped: Vec<([u8; 4], String)>,
    pub bad_checksums: usize,
    pub devices: Vec<Device>,
    pub controllers: Vec<Controller>,
    /// Paths whose `_INI` failed, and the error.
    pub init_errors: Vec<(String, String)>,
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
        skipped: Vec::new(),
        bad_checksums,
        devices: Vec::new(),
        controllers: Vec::new(),
        init_errors: Vec::new(),
    };
    let order = aml
        .iter()
        .filter(|t| &t.signature == b"DSDT")
        .chain(aml.iter().filter(|t| &t.signature == b"SSDT"));
    for table in order {
        // A failing term is skipped and the rest of the table loads, as on Linux: firmware
        // often names objects that only some models define.
        let error = match interpreter.load_table_continue(table.body) {
            Ok(skipped) => {
                report.skipped.extend(
                    skipped
                        .into_iter()
                        .map(|e| (table.signature, format!("{e:?}"))),
                );
                None
            }
            Err(e) => Some(format!("{e:?}")),
        };
        report.tables.push((table.signature, error));
    }
    let paths = device_paths(&interpreter);
    report.init_errors = initialize(&interpreter, &paths);
    for path in paths {
        report.devices.push(describe(&interpreter, path));
    }
    for device in report.devices.iter().filter(|d| d.is_i2c_hid()) {
        for bus in &device.i2c {
            if !report.controllers.iter().any(|c| c.path == bus.controller) {
                report
                    .controllers
                    .push(controller(&interpreter, &bus.controller));
            }
        }
    }
    report
}

/// Run the `_INI` methods that the I2C devices depend on (ACPI 6.5, 6.5.1): `\_INI`, then for
/// each device on an I2C bus its ancestors' from `\_SB` down, then its own. Firmware sets the
/// operating system's version there, and often a touchpad's id, address and interrupt, which
/// are placeholders before. The rest of the machine's `_INI` methods are left alone: no driver
/// here needs them, and they are much firmware code to run on guessed hardware values.
/// Returns the paths whose method failed, with the errors.
fn initialize(interpreter: &Interpreter<NoHardware>, paths: &[AmlName]) -> Vec<(String, String)> {
    let mut errors = Vec::new();
    // Each path visited, and whether what is below it may be initialized.
    let mut visited: BTreeMap<String, bool> = BTreeMap::new();
    let mut run = |path: &str, name: Option<AmlName>| {
        if let Some(Err(error)) = name.map(|name| interpreter.evaluate_if_present(name, Vec::new()))
        {
            errors.push((String::from(path), format!("{error:?}")));
        }
    };
    run("\\", AmlName::from_str("\\_INI").ok());
    for device in paths {
        let text = device.as_string();
        if !on_intel_i2c(&text) && !has_i2c_hid_id(interpreter, device) {
            continue;
        }
        let ends = text.match_indices('.').map(|(at, _)| at);
        for end in ends.chain([text.len()]) {
            let path = &text[..end];
            let descend = match visited.get(path) {
                Some(&descend) => descend,
                None => {
                    let name = AmlName::from_str(path).ok();
                    // Bit 0: present, so initialize it. Bit 3: functioning, so its children
                    // may be there although it is not. No `_STA`: both.
                    let sta = name
                        .as_ref()
                        .and_then(|name| integer(interpreter, name, "_STA"))
                        .unwrap_or(0xf);
                    if sta & 1 != 0 {
                        run(path, name.and_then(|name| child(&name, "_INI")));
                    }
                    visited.insert(String::from(path), sta & 0b1001 != 0);
                    sta & 0b1001 != 0
                }
            };
            if !descend {
                break;
            }
        }
    }
    errors
}

/// Whether the device's `_HID` or `_CID` is one of [`I2C_HID_IDS`].
fn has_i2c_hid_id(interpreter: &Interpreter<NoHardware>, path: &AmlName) -> bool {
    let mut device = Device::default();
    identify(interpreter, &mut device, path);
    device.is_i2c_hid()
}

/// `path` as an absolute name string, so a controller named in a resource and the same
/// controller from the namespace walk compare equal. Unchanged if it does not parse.
pub fn normalize(path: &str) -> String {
    AmlName::from_str(path).map_or_else(|_| String::from(path), |name| name.as_string())
}

fn integer(interpreter: &Interpreter<NoHardware>, path: &AmlName, method: &str) -> Option<u64> {
    let value = interpreter
        .evaluate_if_present(child(path, method)?, Vec::new())
        .ok()??;
    match *value {
        Object::Integer(value) => Some(value),
        _ => None,
    }
}

fn controller(interpreter: &Interpreter<NoHardware>, path: &str) -> Controller {
    let mut controller = Controller {
        path: String::from(path),
        adr: None,
        timings: [None; 4],
    };
    let Ok(name) = AmlName::from_str(path) else {
        return controller;
    };
    controller.adr = integer(interpreter, &name, "_ADR");
    for (slot, method) in controller.timings.iter_mut().zip(TIMING_METHODS) {
        let Some(Ok(Some(value))) =
            child(&name, method).map(|m| interpreter.evaluate_if_present(m, Vec::new()))
        else {
            continue;
        };
        if let Object::Package(items) = &*value
            && let [h, l, d, ..] = items.as_slice()
            && let (Object::Integer(h), Object::Integer(l), Object::Integer(d)) = (&**h, &**l, &**d)
            && let (Ok(h), Ok(l), Ok(d)) = (u16::try_from(*h), u16::try_from(*l), u16::try_from(*d))
        {
            *slot = Some((h, l, d));
        }
    }
    controller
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

/// Fill in the device's `_HID` and `_CID`.
fn identify(interpreter: &Interpreter<NoHardware>, device: &mut Device, path: &AmlName) {
    if let Some(hid) = evaluate(interpreter, device, path, "_HID") {
        device.hid = device_id(&hid);
    }
    if let Some(cid) = evaluate(interpreter, device, path, "_CID") {
        match &*cid {
            Object::Package(ids) => device
                .cids
                .extend(ids.iter().filter_map(|id| device_id(id))),
            other => device.cids.extend(device_id(other)),
        }
    }
}

fn describe(interpreter: &Interpreter<NoHardware>, path: AmlName) -> Device {
    let mut device = Device {
        path: path.as_string(),
        ..Device::default()
    };
    identify(interpreter, &mut device, &path);
    if let Some(sta) = evaluate(interpreter, &mut device, &path, "_STA")
        && let Object::Integer(value) = *sta
    {
        device.sta = Some(value);
    }
    // Resources are only needed (and only evaluated) for devices a driver could claim
    // here, and for the report's other I2C devices: evaluating `_CRS` everywhere would run
    // much more firmware code for nothing.
    if (device.is_i2c_hid() || on_intel_i2c(&device.path))
        && let Some(crs) = evaluate(interpreter, &mut device, &path, "_CRS")
    {
        match resource_descriptor_list(crs) {
            Ok(resources) => collect(&mut device, resources),
            Err(error) => device.errors.push(("_CRS", format!("{error:?}"))),
        }
    }
    if device.is_i2c_hid() {
        let args = alloc::vec![
            WrappedObject::new(Object::Buffer(I2C_HID_DSM.to_vec())),
            WrappedObject::new(Object::Integer(1)),
            WrappedObject::new(Object::Integer(1)),
            WrappedObject::new(Object::Package(Vec::new())),
        ];
        if let Some(name) = child(&path, "_DSM") {
            match interpreter.evaluate_if_present(name, args) {
                Ok(Some(value)) => match *value {
                    Object::Integer(register) => {
                        device.hid_descriptor = u16::try_from(register).ok()
                    }
                    _ => device.errors.push(("_DSM", String::from("not an integer"))),
                },
                Ok(None) => {}
                Err(error) => device.errors.push(("_DSM", format!("{error:?}"))),
            }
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
                    controller: normalize(&bus.source),
                    address,
                    speed,
                    ten_bit: matches!(
                        addressing_mode,
                        acpi::aml::resource::AddressingMode::AddressingMode10Bit
                    ),
                });
            }
            Resource::Irq(irq) => {
                if device.irq_mode.is_none() {
                    device.irq_mode = Some((
                        matches!(irq.trigger, acpi::aml::resource::InterruptTrigger::Level),
                        matches!(
                            irq.polarity,
                            acpi::aml::resource::InterruptPolarity::ActiveLow
                        ),
                    ));
                }
                device.irqs.extend(irq.irqs.iter().copied())
            }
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
        if let Some((level, low)) = self.irq_mode {
            write!(
                f,
                " ({}, active {})",
                if level { "level" } else { "edge" },
                if low { "low" } else { "high" }
            )?;
        }
        if let Some(register) = self.hid_descriptor {
            write!(f, " hid-desc={register:#x}")?;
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
    fn i2c_controllers_and_their_children() {
        assert!(on_intel_i2c("\\_SB_.PCI0.I2C0"));
        assert!(on_intel_i2c("\\_SB_.PCI0.I2C1.ETPD"));
        assert!(!on_intel_i2c("\\_SB_.PCI0.I2C1.ETPD.SUB0"));
        assert!(!on_intel_i2c("\\_SB_.PCI0.I2CX"));
        assert!(!on_intel_i2c("\\_SB_.PCI0"));
    }

    #[test]
    fn intel_lpss_names() {
        assert_eq!(intel_lpss_adr("\\_SB_.PCI0.I2C1"), Some(0x0015_0001));
        assert_eq!(intel_lpss_adr("\\_SB_.PC00.I2C0"), Some(0x0015_0000));
        assert_eq!(intel_lpss_adr("\\_SB_.PCI0.I2C4"), None);
        assert_eq!(intel_lpss_adr("\\_SB_.I2CD"), None);
    }

    /// A failing term is skipped and the rest of the table loads (the vendored interpreter's
    /// `load_table_continue`, as ACPICA does): a `Scope` of a missing name goes whole, by its
    /// package length; a term without one ends its block; later terms are there.
    #[test]
    fn load_goes_on_past_failing_terms() {
        #[rustfmt::skip]
        let aml: &[u8] = &[
            // Scope (\XYZ_.FOO_) {}: its parent does not exist.
            0x10, 0x0b, b'\\', 0x2e, b'X', b'Y', b'Z', b'_', b'F', b'O', b'O', b'_',
            // Name (\OK__, One)
            0x08, b'\\', b'O', b'K', b'_', b'_', 0x01,
            // Device (DEV0) { Name (AAAA, UNDF)  Name (BBBB, One) }: UNDF is not defined.
            0x5b, 0x82, 0x14, b'D', b'E', b'V', b'0',
            0x08, b'A', b'A', b'A', b'A', b'U', b'N', b'D', b'F',
            0x08, b'B', b'B', b'B', b'B', 0x01,
            // Name (\OK2_, One)
            0x08, b'\\', b'O', b'K', b'2', b'_', 0x01,
        ];
        let handler = NoHardware {
            clock: || 0,
            policy: crate::handler::Policy::Absent,
            nvs: &[],
            kept: Box::leak(Box::new(crate::handler::Kept::new())),
            keep_all: false,
        };
        let interpreter: Interpreter<NoHardware> = Interpreter::new(handler, 2, None, None);
        let skipped = interpreter
            .load_table_continue(aml)
            .expect("the load goes on");
        assert_eq!(skipped.len(), 2, "{skipped:?}");
        assert!(
            interpreter.load_table(aml).is_err(),
            "the strict load still stops"
        );
        let has = |path: &str| {
            interpreter
                .evaluate(AmlName::from_str(path).unwrap(), Vec::new())
                .is_ok()
        };
        assert!(has("\\OK__"));
        assert!(has("\\OK2_"));
        assert!(has("\\DEV0"));
        assert!(!has("\\DEV0.BBBB"));
    }

    /// `_INI` runs for a touchpad and its parents, in that order, with the variables it writes
    /// kept (`OSYS` decides what `_CRS` returns); not below a device that is absent.
    #[test]
    fn init_methods_fill_in_a_touchpad() {
        static AML: &[u8] = include_bytes!("../testdata/touchpad-ini.aml");
        let scan_with = |variables: &'static [u8; 4]| {
            let handler = NoHardware {
                clock: || 0,
                policy: crate::handler::Policy::Absent,
                nvs: Box::leak(Box::new([crate::handler::NvsRange {
                    base: 0x1000,
                    bytes: variables,
                }])),
                kept: Box::leak(Box::new(crate::handler::Kept::new())),
                keep_all: false,
            };
            let report = scan(handler, AML);
            assert_eq!(report.load_failures(), 0);
            assert!(report.init_errors.is_empty(), "{:?}", report.init_errors);
            report
        };
        // OSYS 0 until `_INI`, SDS0 5 (a touchpad), TPDB 0x15.
        let report = scan_with(&[0, 0, 5, 0x15]);
        let touchpad = report.devices.iter().find(|d| d.is_i2c_hid()).unwrap();
        assert!(touchpad.present());
        assert_eq!(touchpad.hid.as_deref(), Some("ELAN1200"));
        assert_eq!(touchpad.hid_descriptor, Some(1));
        assert_eq!(touchpad.irqs, [95]);
        assert_eq!(touchpad.i2c.len(), 1);
        assert_eq!(touchpad.i2c[0].address, 0x15);
        assert_eq!(report.controllers.len(), 1);
        assert_eq!(report.controllers[0].adr, Some(0x0015_0000));
        // No touchpad: absent, and its `_INI` does not run.
        let report = scan_with(&[0, 0, 0, 0]);
        let touchpad = report.devices.iter().find(|d| d.is_i2c_hid()).unwrap();
        assert!(!touchpad.present());
        assert_eq!(touchpad.hid.as_deref(), Some("XXXX0000"));
    }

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
