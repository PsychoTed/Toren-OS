//! The random number generator of the Raspberry Pi's chip (Broadcom RNG200): a hardware noise
//! source with its own health tests, read through a small queue. Register names and places: the
//! Linux and U-Boot drivers `iproc-rng200`.

use super::{monotonic_ns, read32, write32};
use core::sync::atomic::{AtomicU64, Ordering};

pub const SIZE: u64 = 0x1000;
const CONTROL: u64 = 0x00;
const CONTROL_RUNS: u32 = 0x1fff;
const ON: u32 = 1;
/// The bits made since the start, and how many of the first to throw away.
const MADE: u64 = 0x0c;
const WARM_UP: u64 = 0x10;
const WARM_UP_BITS: u32 = 0x4_0000;
const HEALTH: u64 = 0x18;
/// Locked after repeated failures, or failed the NIST tests.
const UNHEALTHY: u32 = 1 << 31 | 1 << 5;
const DATA: u64 = 0x20;
const COUNT: u64 = 0x24;

static MAPPED: AtomicU64 = AtomicU64::new(0);

/// # Safety
/// `mapped` is the generator's registers, mapped as device memory for good.
pub unsafe fn init(mapped: u64) {
    // SAFETY: the caller's promise. The boot firmware may have started it already.
    unsafe {
        if read32(mapped + CONTROL) & CONTROL_RUNS == 0 {
            write32(mapped + WARM_UP, WARM_UP_BITS);
            write32(mapped + CONTROL, read32(mapped + CONTROL) & !CONTROL_RUNS | ON);
        }
    }
    MAPPED.store(mapped, Ordering::Release);
}

pub fn present() -> bool {
    MAPPED.load(Ordering::Acquire) != 0
}

/// Fill `out` from the generator. Returns how many words are good; it stops at a failed health
/// test, and when the generator gives nothing for `patience` nanoseconds.
pub fn fill(out: &mut [u64], patience: u64) -> usize {
    let mapped = MAPPED.load(Ordering::Acquire);
    if mapped == 0 {
        return 0;
    }
    // SAFETY: `init` stored the mapped registers.
    let read = |at| unsafe { read32(mapped + at) };
    let half = || {
        let until = monotonic_ns().saturating_add(patience);
        loop {
            if read(HEALTH) & UNHEALTHY != 0 {
                return None;
            }
            // The generator holds back the first bits after a start.
            if read(MADE) > 16 && read(COUNT) & 0xff != 0 {
                return Some(u64::from(read(DATA)));
            }
            if monotonic_ns() >= until {
                return None;
            }
            core::hint::spin_loop();
        }
    };
    for (n, word) in out.iter_mut().enumerate() {
        let (Some(low), Some(high)) = (half(), half()) else { return n };
        *word = high << 32 | low;
    }
    out.len()
}
