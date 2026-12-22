//! Power-off and restart through the firmware (PSCI, ARM DEN 0022).

use super::platform::Conduit;
use core::arch::asm;

const SYSTEM_OFF: u64 = 0x8400_0008;
const SYSTEM_RESET: u64 = 0x8400_0009;

fn call(function: u64) {
    // SAFETY: the device tree said which instruction reaches the firmware. Both
    // functions take no arguments; one that returns may change x0-x17 (SMCCC).
    unsafe {
        match super::platform::get().psci {
            Some(Conduit::Hvc) => asm!("hvc #0", inout("x0") function => _, clobber_abi("C")),
            Some(Conduit::Smc) => asm!("smc #0", inout("x0") function => _, clobber_abi("C")),
            None => {}
        }
    }
}

/// Comes back only if the firmware did not do it.
pub fn power_off() {
    call(SYSTEM_OFF)
}

pub fn reset() {
    call(SYSTEM_RESET)
}
