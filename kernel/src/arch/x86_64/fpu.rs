//! x87 and SSE registers of user programs (DOS-233).
//!
//! Programs may use x87, MMX and SSE. The kernel never does (it is built for a soft-float
//! target; `tests/check-kernel-simd.py` checks the finished binary), so a program's registers stay
//! untouched through system calls and interrupts, and only a thread switch has to move them.
//!
//! **Eager, never lazy.** The scheduler saves the registers of the user thread it leaves and loads
//! those of the user thread it enters, at every switch. CR0.TS stays clear: the lazy way (leave the
//! old registers in place and wait for #NM) lets a program read them speculatively
//! (LazyFP, CVE-2018-3665).
//!
//! **Nothing is inherited.** A new thread has a `State` of its own with the initial values, and it
//! is loaded in full before the thread first runs. While a kernel thread runs, the registers still
//! hold what the last program left. No program can see that: the next one gets its own first.
//!
//! **AVX stays off** (CR4.OSXSAVE clear, so AVX and `xgetbv` raise #UD). It needs XSAVE and a larger
//! area, whose size comes from CPUID. `State` already has the 64-byte alignment XSAVE requires, and
//! its first 512 bytes have the same layout there.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

#[cfg(feature = "selftest")]
use super::cpu::rdtsc;
use super::cpu::{Control, rdmsr, wrmsr};
use core::arch::asm;

const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR0_NE: u64 = 1 << 5;
const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXMMEXCPT: u64 = 1 << 10;
const CR4_OSXSAVE: u64 = 1 << 18;
const EFER: u32 = 0xC000_0080;
/// AMD "fast FXSAVE": in ring 0, FXSAVE and FXRSTOR skip the XMM registers.
const EFER_FFXSR: u64 = 1 << 14;

/// Default control word: all x87 exceptions masked, 64-bit precision, round to nearest.
const FCW_INIT: u16 = 0x037F;
/// Default MXCSR: all SSE exceptions masked, round to nearest.
const MXCSR_INIT: u32 = 0x1F80;

/// A user thread's x87 and SSE registers while it is not running, as FXSAVE64 stores them.
#[repr(C, align(64))]
pub struct State([u8; 512]);

impl State {
    /// What every new thread starts with: the control words above, everything else zero.
    pub fn initial() -> State {
        let mut state = [0; 512];
        state[..2].copy_from_slice(&FCW_INIT.to_le_bytes());
        state[24..28].copy_from_slice(&MXCSR_INIT.to_le_bytes());
        State(state)
    }

    /// Store this CPU's registers here.
    #[inline]
    pub fn save(&mut self) {
        // SAFETY: 512 writable bytes, aligned to 16 or more. FXSAVE changes no register and does
        // not raise a pending x87 exception; `init_cpu` enabled it on this CPU.
        unsafe { asm!("fxsave64 [{}]", in(reg) self.0.as_mut_ptr(), options(nostack, preserves_flags)) };
    }

    /// Load this CPU's registers from here. Everything a program can read is replaced.
    #[inline]
    pub fn load(&self) {
        // FXRSTOR does not load the x87 instruction, data and opcode pointers on every processor
        // (AMD before Zen: only while an exception is pending; QEMU's TCG: never), and then the last
        // program's stay readable (CVE-2006-1056). FNINIT clears them, without raising a pending
        // exception. Always, not by CPU model: it is a small part of a switch. And not a dummy load
        // as in Linux: that leaves kernel addresses there, which a program reads with FNSTENV.
        // SAFETY: the registers are all replaced below, and the kernel uses none of them.
        unsafe { asm!("fninit", options(nomem, nostack, preserves_flags)) };
        // SAFETY: 512 bytes, aligned to 16 or more, from `initial` or `save`, so the reserved MXCSR
        // bits are clear and FXRSTOR cannot fault. The kernel uses none of these registers.
        unsafe { asm!("fxrstor64 [{}]", in(reg) self.0.as_ptr(), options(readonly, nostack, preserves_flags)) };
    }
}

/// Allow x87 and SSE in user mode on this CPU, whatever the firmware or boot loader left. Checked
/// afterwards: with a wrong bit, registers could be missed at a switch, so the kernel stops.
pub fn init_cpu() {
    wrmsr(EFER, rdmsr(EFER) & !EFER_FFXSR);
    // SAFETY: CPU setup, before any user thread runs here. Only the floating-point bits change;
    // the pinned bits stay as they were read.
    unsafe {
        Control::Cr0.write((Control::Cr0.read() & !(CR0_EM | CR0_TS)) | CR0_MP | CR0_NE).expect("enable x87");
        Control::Cr4
            .write((Control::Cr4.read() & !CR4_OSXSAVE) | CR4_OSFXSR | CR4_OSXMMEXCPT)
            .expect("enable SSE");
    }
    if !controls_ok() {
        crate::panic::bug(crate::panic::Bug::FpuControls);
    }
}

/// Are the control bits on this CPU as `init_cpu` set them?
pub fn controls_ok() -> bool {
    let cr0 = Control::Cr0.read() & (CR0_MP | CR0_EM | CR0_TS | CR0_NE);
    let cr4 = Control::Cr4.read() & (CR4_OSFXSR | CR4_OSXMMEXCPT | CR4_OSXSAVE);
    cr0 == CR0_MP | CR0_NE && cr4 == CR4_OSFXSR | CR4_OSXMMEXCPT && rdmsr(EFER) & EFER_FFXSR == 0
}

/// TSC ticks one switch between two user threads spends here: a save and a load, mean of 1024.
/// For the hardware test; run by a kernel thread, whose registers belong to nobody.
#[cfg(feature = "selftest")]
pub fn switch_cost() -> u64 {
    let mut state = State::initial();
    crate::sync::without_interrupts(|| {
        state.load();
        let start = rdtsc();
        for _ in 0..1024 {
            state.save();
            state.load();
        }
        rdtsc().wrapping_sub(start) / 1024
    })
}
