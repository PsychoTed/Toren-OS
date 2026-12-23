//! The FP and SIMD registers of programs (V0-V31, FPCR, FPSR), and their thread pointer
//! (TPIDR_EL0), which a program can write without the kernel. Switched with every thread of a
//! process, never on demand. The kernel itself is built for a target without them.

use core::arch::asm;

#[repr(C, align(16))]
pub struct State {
    v: [u128; 32],
    fpcr: u64,
    fpsr: u64,
    thread_pointer: u64,
}

impl State {
    /// All zero: round to nearest, no traps, no thread pointer.
    pub fn initial() -> State {
        State { v: [0; 32], fpcr: 0, fpsr: 0, thread_pointer: 0 }
    }

    #[inline]
    pub fn save(&mut self) {
        // SAFETY: `v` holds the 32 registers, 16 bytes each. The kernel uses none of them.
        unsafe {
            asm!(
                ".arch_extension fp", ".arch_extension simd",
                "stp q0, q1, [{at}, #0]", "stp q2, q3, [{at}, #32]", "stp q4, q5, [{at}, #64]", "stp q6, q7, [{at}, #96]", "stp q8, q9, [{at}, #128]", "stp q10, q11, [{at}, #160]", "stp q12, q13, [{at}, #192]", "stp q14, q15, [{at}, #224]", "stp q16, q17, [{at}, #256]", "stp q18, q19, [{at}, #288]", "stp q20, q21, [{at}, #320]", "stp q22, q23, [{at}, #352]", "stp q24, q25, [{at}, #384]", "stp q26, q27, [{at}, #416]", "stp q28, q29, [{at}, #448]", "stp q30, q31, [{at}, #480]",
                "mrs {fpcr}, fpcr", "mrs {fpsr}, fpsr", "mrs {tp}, tpidr_el0",
                ".arch_extension nosimd", ".arch_extension nofp",
                at = in(reg) self.v.as_mut_ptr(),
                fpcr = out(reg) self.fpcr, fpsr = out(reg) self.fpsr, tp = out(reg) self.thread_pointer,
                options(nostack, preserves_flags),
            )
        };
    }

    #[inline]
    pub fn load(&self) {
        // SAFETY: as `save`, the other way.
        unsafe {
            asm!(
                ".arch_extension fp", ".arch_extension simd",
                "ldp q0, q1, [{at}, #0]", "ldp q2, q3, [{at}, #32]", "ldp q4, q5, [{at}, #64]", "ldp q6, q7, [{at}, #96]", "ldp q8, q9, [{at}, #128]", "ldp q10, q11, [{at}, #160]", "ldp q12, q13, [{at}, #192]", "ldp q14, q15, [{at}, #224]", "ldp q16, q17, [{at}, #256]", "ldp q18, q19, [{at}, #288]", "ldp q20, q21, [{at}, #320]", "ldp q22, q23, [{at}, #352]", "ldp q24, q25, [{at}, #384]", "ldp q26, q27, [{at}, #416]", "ldp q28, q29, [{at}, #448]", "ldp q30, q31, [{at}, #480]",
                "msr fpcr, {fpcr}", "msr fpsr, {fpsr}", "msr tpidr_el0, {tp}",
                ".arch_extension nosimd", ".arch_extension nofp",
                at = in(reg) self.v.as_ptr(),
                fpcr = in(reg) self.fpcr, fpsr = in(reg) self.fpsr, tp = in(reg) self.thread_pointer,
                options(readonly, nostack, preserves_flags),
            )
        };
    }
}

/// Programs may use the registers on this CPU (self-test).
#[cfg(feature = "selftest")]
pub fn controls_ok() -> bool {
    let cpacr: u64;
    // SAFETY: reads a control register.
    unsafe { asm!("mrs {}, cpacr_el1", out(reg) cpacr, options(nomem, nostack, preserves_flags)) };
    cpacr >> 20 & 0b11 == 0b11
}
