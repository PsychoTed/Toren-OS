//! The generic timer: the virtual counter is the clock, and a compare
//! register gives the scheduler its 100 interrupts a second.

use crate::time::HZ;
use core::arch::asm;

pub fn frequency() -> u64 {
    let hz: u64;
    // SAFETY: reads an identification register.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) hz, options(nomem, nostack, preserves_flags)) };
    hz
}

/// The counter. The ISB keeps it from being read early.
pub fn count() -> u64 {
    let v: u64;
    // SAFETY: reads a counter.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// Nanoseconds since reset, or 0 if the firmware left the frequency unset.
pub fn monotonic_ns() -> u64 {
    match frequency() {
        0 => 0,
        hz => u64::try_from(u128::from(count()) * 1_000_000_000 / u128::from(hz)).unwrap_or(u64::MAX),
    }
}

fn interval() -> u64 {
    (frequency() / HZ).max(1)
}

// The compare registers: the virtual timer's in EL1. In EL2 the physical timer's, whose EL1
// names lead to EL2's own (E2H); EL2's virtual timer would do too, but older device trees and
// QEMU 8.2 do not have its interrupt.

fn compare() -> u64 {
    let v: u64;
    // SAFETY: reads this CPU's own timer.
    unsafe {
        if super::in_el2() {
            asm!("mrs {}, cntp_cval_el0", out(reg) v, options(nomem, nostack, preserves_flags));
        } else {
            asm!("mrs {}, cntv_cval_el0", out(reg) v, options(nomem, nostack, preserves_flags));
        }
    }
    v
}

fn set_compare(at: u64) {
    // SAFETY: this CPU's own timer. The ISB takes the interrupt line down
    // before the interrupt is ended.
    unsafe {
        if super::in_el2() {
            asm!("msr cntp_cval_el0, {}", "isb", in(reg) at, options(nomem, nostack, preserves_flags));
        } else {
            asm!("msr cntv_cval_el0, {}", "isb", in(reg) at, options(nomem, nostack, preserves_flags));
        }
    }
}

pub fn start() {
    set_compare(count() + interval());
    // SAFETY: turns this CPU's own timer on, unmasked; the interrupt handler exists already.
    unsafe {
        if super::in_el2() {
            asm!("msr cntp_ctl_el0, {}", "isb", in(reg) 1u64, options(nomem, nostack, preserves_flags));
        } else {
            asm!("msr cntv_ctl_el0, {}", "isb", in(reg) 1u64, options(nomem, nostack, preserves_flags));
        }
    }
}

/// The interrupt came: set the next one a whole number of intervals after the
/// last, so that ticks neither drift nor pile up after a long stop.
pub fn next() {
    let last = compare();
    let step = interval();
    let missed = count().saturating_sub(last) / step;
    set_compare(last.wrapping_add((missed + 1) * step));
}
