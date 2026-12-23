//! Memory that a driver shares with a device.

use core::sync::atomic::Ordering;

/// `core::sync::atomic::fence`, but also in the order that devices see. On x86-64 that is the
/// same thing. On ARM the ordinary fence only orders what the CPU's cores see of each other.
#[inline]
pub fn fence(order: Ordering) {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: a barrier. It is stronger than any `order` asks for.
    unsafe {
        core::arch::asm!("dmb osh", options(nostack, preserves_flags))
    };
    core::sync::atomic::fence(order);
}
