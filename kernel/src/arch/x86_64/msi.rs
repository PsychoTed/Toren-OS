//! Message-signalled interrupts: a device's write to the local APIC of one core is the interrupt.

use super::apic;

/// The vectors of `crate::arch::pci_irq`, one for each of its slots.
pub(super) const FIRST: u8 = 64;
pub(super) const LAST: u8 = 71;
pub const SLOTS: usize = (LAST - FIRST + 1) as usize;

fn vector(slot: usize) -> Option<u8> {
    (slot < SLOTS).then(|| FIRST + slot as u8)
}

fn address(apic: u32) -> Option<u32> {
    // xAPIC physical destination 255 is reserved for broadcast.
    (apic < 255).then(|| 0xfee0_0000 | (apic << 12))
}

/// The write (address, data) that interrupts this core for `slot`.
pub fn message(slot: usize) -> Option<(u64, u16)> {
    Some((u64::from(address(apic::lapic_id())?), u16::from(vector(slot)?)))
}

/// This core, as `test_send` wants it.
#[cfg(feature = "selftest")]
pub fn test_target() -> u32 {
    apic::lapic_id()
}

/// Interrupt for `slot` without a device, through the real entry stub.
#[cfg(feature = "selftest")]
pub fn test_send(slot: usize, target: u32) {
    if let Some(vector) = vector(slot) {
        crate::sync::without_interrupts(|| apic::send_ipi(target, vector));
    }
}

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    address(0) == Some(0xfee0_0000)
        && address(254) == Some(0xfeef_e000)
        && address(255).is_none()
        && address(256).is_none()
        && address(u32::MAX).is_none()
        && vector(0) == Some(FIRST)
        && vector(SLOTS - 1) == Some(LAST)
        && vector(SLOTS).is_none()
}
