//! Interrupt lines that firmware describes for devices behind a PCI driver's controller
//! (ABI 0.36, syscall 45 `irq_line`). The first user is the I2C touchpad: its interrupt
//! is not the LPSS controller's MSI but an I/O APIC pin that ACPI `_CRS` names (an
//! `Interrupt` descriptor, GSI 95 level on an Asus GL504). The kernel cannot read AML, so
//! the driver says which GSI and mode `acpi-server` found, and the kernel checks what it
//! can: an I/O APIC has the pin, the pin is not an ISA line the kernel routes itself, no
//! other binding uses it, and the caller owns a live assignment of a class whose devices
//! interrupt this way (Intel LPSS I2C today).
//!
//! A level-triggered line is masked when it fires and stays masked until the driver says
//! it serviced the device (`ack`): the device keeps the line asserted until its report has
//! been read, so unmasking earlier would fire again at once. An edge line is never masked
//! on delivery. Either kind that fires more than [`LIMIT_PER_TICK`] times in one timer tick
//! is masked for good (`ack` then answers `CAP_DENIED`), and the driver falls back to
//! polling. The binding ends with the assignment (retirement) or `unbind`.
//!
//! What the check cannot rule out: a driver naming a free pin that belongs to another
//! device. It then learns when that device interrupts and, for a level line, keeps it
//! masked. Nothing else in the kernel uses such pins (PCI functions use MSI), so this
//! costs no other driver its interrupt; GpioInt lines (step 2) will come from a GPIO
//! driver instead and need no such trust.

use crate::cap::{CapError, rights};
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::sync::Mutex;

pub(super) const FIRST: u8 = 72;
pub(super) const LAST: u8 = 75;
/// A touchpad sends a few hundred reports a second at most.
const LIMIT_PER_TICK: u16 = 64;

/// `mode` bits of `irq_line` op 1.
pub const MODE_LEVEL: u64 = 1 << 0;
pub const MODE_ACTIVE_LOW: u64 = 1 << 1;

struct Line {
    config: u64,
    gsi: u32,
    level: bool,
    notification: TryArc<Notification>,
    bits: u64,
    tick: u64,
    count: u16,
    /// Masked after a storm; only `unbind` (or retirement) clears the slot.
    stormed: bool,
    /// A level line fired and waits for `ack` to be unmasked.
    waiting: bool,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.notification.holder_gone(rights::SEND);
    }
}

static LINES: Mutex<[Option<Line>; (LAST - FIRST + 1) as usize]> =
    Mutex::new([const { None }; (LAST - FIRST + 1) as usize]);

/// Whether `gsi` may be bound at all: an I/O APIC pin outside the ISA range the kernel
/// routes itself (IRQ 0-15 and their MADT overrides).
pub(in crate::arch) fn usable(gsi: u32) -> bool {
    !crate::acpi::info().gsi_is_isa(gsi) && super::apic::has_gsi(gsi)
}

/// Bind `gsi` for the PCI function `config`. The caller holds the PCI function lock and
/// has checked that the caller owns it, so retirement cannot pass in between.
pub(in crate::arch) fn bind(
    config: u64, gsi: u32, mode: u64, notification: TryArc<Notification>, bits: u64,
) -> Result<(), CapError> {
    if mode & !(MODE_LEVEL | MODE_ACTIVE_LOW) != 0 || bits == 0 || !usable(gsi) {
        return Err(CapError::Denied);
    }
    // Physical destination mode holds an 8-bit APIC ID.
    let dest = super::apic::lapic_id();
    if dest > 0xff {
        return Err(CapError::Denied);
    }
    let mut lines = LINES.lock();
    if lines.iter().flatten().any(|line| line.config == config || line.gsi == gsi) {
        return Err(CapError::Busy);
    }
    let index = lines.iter().position(Option::is_none).ok_or(CapError::NoMemory)?;
    let level = mode & MODE_LEVEL != 0;
    let vector = FIRST + index as u8;
    notification.holder_added(rights::SEND);
    lines[index] = Some(Line {
        config, gsi, level, notification, bits, tick: 0, count: 0, stormed: false, waiting: false,
    });
    let mut low = u32::from(vector);
    if level {
        low |= super::apic::RTE_LEVEL;
    }
    if mode & MODE_ACTIVE_LOW != 0 {
        low |= super::apic::RTE_ACTIVE_LOW;
    }
    // The slot is filled first: a pin that fires as soon as it is unmasked finds it.
    if !super::apic::program_gsi(gsi, low, dest) {
        super::apic::mask_gsi(gsi, true);
        lines[index] = None;
        return Err(CapError::Denied);
    }
    Ok(())
}

/// The driver serviced the device: unmask a level line that fired.
pub(in crate::arch) fn ack(config: u64) -> Result<(), CapError> {
    let mut lines = LINES.lock();
    let line = lines.iter_mut().flatten().find(|line| line.config == config).ok_or(CapError::Denied)?;
    if line.stormed {
        return Err(CapError::Denied);
    }
    if line.waiting {
        line.waiting = false;
        super::apic::end_level(line.gsi);
        if !super::apic::mask_gsi(line.gsi, false) {
            line.stormed = true;
            return Err(CapError::Denied);
        }
    }
    Ok(())
}

/// Mask and forget `config`'s line. False if it had none.
pub(in crate::arch) fn unbind(config: u64) -> bool {
    let line = {
        let mut lines = LINES.lock();
        let Some(slot) = lines.iter_mut().find(|slot| slot.as_ref().is_some_and(|l| l.config == config)) else {
            return false;
        };
        super::apic::mask_gsi(slot.as_ref().map_or(0, |l| l.gsi), true);
        slot.take()
    };
    // Dropped after the lock: the notification may wake a thread.
    drop(line);
    true
}

pub(in crate::arch) fn dispatch(vector: u8) {
    dispatch_at(vector, crate::time::ticks());
}

fn dispatch_at(vector: u8, tick: u64) {
    let mut lines = LINES.lock();
    let Some(line) = lines[usize::from(vector - FIRST)].as_mut() else { return };
    if line.stormed {
        return;
    }
    if line.tick != tick {
        (line.tick, line.count) = (tick, 0);
    }
    line.count += 1;
    if line.count > LIMIT_PER_TICK {
        line.stormed = true;
        super::apic::mask_gsi(line.gsi, true);
        return;
    }
    if line.level {
        // Masked before the end of interrupt: the asserted line cannot fire again
        // until the driver has read the device and calls `ack`.
        line.waiting = true;
        super::apic::mask_gsi(line.gsi, true);
    }
    line.notification.raise(line.bits);
}

/// Binding, delivery, ack, storm and unbind on a real I/O APIC pin, without a device: the
/// highest pin of the last I/O APIC (on QEMU's q35 GSI 23, an unused PCI INTx line; GSI 119
/// on an Intel PCH). Interrupts stay off on this core, which every binding targets: on real
/// hardware an unused pin can read as asserted for the polarity the test picks (the Asus
/// GL504's GSI 119, active-low), and its real interrupt masked the pin between the test's
/// writes and readbacks. Anything it raises is delivered after `unbind`, to an empty slot.
#[cfg(feature = "selftest")]
pub(in crate::arch) fn test_lines() -> bool {
    use super::apic::{RTE_ACTIVE_LOW, RTE_LEVEL, RTE_MASKED, read_gsi};
    let _irqs_off = crate::sync::IrqGuard::new();
    let Some(gsi) = super::apic::last_gsi().filter(|&gsi| usable(gsi)) else {
        crate::test::line(format_args!("irq_line no usable I/O APIC pin"));
        return false;
    };
    let Some(notification) = Notification::create() else { return false };
    let (a, b) = (0x7e57_0001, 0x7e57_0002);
    let isa = bind(a, 4, MODE_LEVEL, notification.clone(), 1) == Err(CapError::Denied);
    let bad_mode = bind(a, gsi, 4, notification.clone(), 1) == Err(CapError::Denied);
    let no_bits = bind(a, gsi, 0, notification.clone(), 0) == Err(CapError::Denied);
    let bound = bind(a, gsi, MODE_LEVEL | MODE_ACTIVE_LOW, notification.clone(), 0b10).is_ok();
    let entry = read_gsi(gsi).unwrap_or(0);
    let vector = (entry & 0xff) as u8;
    let programmed = bound && (FIRST..=LAST).contains(&vector)
        && entry & (RTE_LEVEL | RTE_ACTIVE_LOW | RTE_MASKED) == RTE_LEVEL | RTE_ACTIVE_LOW;
    let busy = bind(b, gsi, 0, notification.clone(), 1) == Err(CapError::Busy)
        && bind(a, gsi.saturating_sub(1), 0, notification.clone(), 1) == Err(CapError::Busy);
    // A level line: delivered once, masked until ack.
    let tick = crate::time::ticks();
    dispatch_at(vector, tick);
    let raised = notification.take_bits() == 0b10;
    let masked = read_gsi(gsi).is_some_and(|e| e & RTE_MASKED != 0);
    let acked = ack(a).is_ok() && read_gsi(gsi).is_some_and(|e| e & RTE_MASKED == 0);
    let stranger = ack(b) == Err(CapError::Denied);
    // A storm masks the pin for good.
    for _ in 0..=LIMIT_PER_TICK {
        dispatch_at(vector, tick + 1);
        let _ = ack(a);
    }
    let stormed = ack(a) == Err(CapError::Denied) && read_gsi(gsi).is_some_and(|e| e & RTE_MASKED != 0);
    let _ = notification.take_bits();
    dispatch_at(vector, tick + 2);
    let silent = notification.take_bits() == 0;
    let unbound = unbind(a) && !unbind(a) && read_gsi(gsi).is_some_and(|e| e & RTE_MASKED != 0);
    // An edge line is never masked on delivery; the slot is reusable after unbind.
    let edge = bind(b, gsi, 0, notification.clone(), 1).is_ok() && {
        let vector = (read_gsi(gsi).unwrap_or(0) & 0xff) as u8;
        dispatch_at(vector, tick + 3);
        notification.take_bits() == 1 && read_gsi(gsi).is_some_and(|e| e & (RTE_MASKED | RTE_LEVEL) == 0)
    } && unbind(b);
    let ok = isa && bad_mode && no_bits && programmed && busy && raised && masked && acked && stranger && stormed && silent && unbound && edge;
    // Only on failure: a line in a passing run would break `selftest --json`.
    if !ok {
        crate::test::line(format_args!(
            "irq_line gsi={gsi} isa={isa} bad_mode={bad_mode} no_bits={no_bits} programmed={programmed} busy={busy} raised={raised} masked={masked} acked={acked} stranger={stranger} stormed={stormed} silent={silent} unbound={unbound} edge={edge}"
        ));
    }
    ok
}
