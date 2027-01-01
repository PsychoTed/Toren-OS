//! x87, SSE and AVX registers of user programs (DOS-233).
//!
//! Programs may use x87, MMX, SSE and, where the processor has it, AVX. The kernel never does (it is built for a soft-float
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
//! **AVX only where its registers stay private.** Two families of processors leak them between programs unless their microcode is new
//! enough: Intel's from Skylake to Rocket Lake (GDS, CVE-2022-40982) and AMD's Zen 2 (Zenbleed, CVE-2023-20593). There
//! `cpu::vector_state` turns the protection on, or AVX stays off: CR4.OSXSAVE is then clear, AVX and `xgetbv` raise #UD, and programs
//! that ask `cpuid` the way they should take another way. The first CPU decides, and one that differs from it is not used.
//!
//! AVX-512 (and AMX, which is over 8 KiB for each thread) stays off: XCR0 has neither, so its instructions raise #UD.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

#[cfg(feature = "selftest")]
use super::cpu::rdtsc;
use super::cpu::{Control, VectorState, rdmsr, vector_state, wrmsr};
use core::arch::asm;
use core::sync::atomic::{AtomicU8, Ordering};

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

/// What XCR0 lets programs use: x87, SSE and AVX.
const PARTS: u32 = 0b111;
/// x87 and SSE as FXSAVE64 stores them, the header of XSAVE, and the upper halves of YMM0 to YMM15. `vector_state` checks that the
/// processor puts them there (the standard form).
const SIZE: usize = 512 + 64 + 256;

/// How this computer saves the registers. Set by the first CPU, before any program runs.
static WAY: AtomicU8 = AtomicU8::new(FXSAVE);
const FXSAVE: u8 = 0;
const XSAVE: u8 = 1;
/// XSAVE that leaves out what is unused, or unchanged since the same CPU loaded it from the same place.
const XSAVEOPT: u8 = 2;

/// A user thread's x87, SSE and AVX registers while it is not running, in the standard form of XSAVE. Without AVX only the first 512
/// bytes are used.
#[repr(C, align(64))]
pub struct State([u8; SIZE]);

impl State {
    /// What every new thread starts with: the control words above, everything else zero. The header of XSAVE is zero too, which means
    /// that every part has its initial value.
    pub fn initial() -> State {
        let mut state = [0; SIZE];
        state[..2].copy_from_slice(&FCW_INIT.to_le_bytes());
        state[24..28].copy_from_slice(&MXCSR_INIT.to_le_bytes());
        State(state)
    }

    /// Store this CPU's registers in the `State` that they were last loaded from on this CPU (`load`), with nothing else loaded since.
    #[inline]
    pub fn save(&mut self) {
        // The CPU may skip a part that is as it was loaded. So the memory must still hold what was loaded, which is why `save` may only
        // follow `load`.
        if WAY.load(Ordering::Relaxed) == XSAVEOPT {
            // SAFETY: `SIZE` writable bytes, aligned to 64, as the parts in EDX:EAX need. Changes no register; `init_cpu` enabled it
            // on this CPU.
            unsafe {
                asm!("xsaveopt64 [{}]", in(reg) self.0.as_mut_ptr(), in("eax") PARTS, in("edx") 0, options(nostack, preserves_flags));
            }
        } else {
            self.save_any();
        }
    }

    /// Store this CPU's registers here, wherever they come from.
    #[inline]
    pub fn save_any(&mut self) {
        if WAY.load(Ordering::Relaxed) == FXSAVE {
            // SAFETY: 512 writable bytes, aligned to 16 or more. FXSAVE changes no register and does
            // not raise a pending x87 exception; `init_cpu` enabled it on this CPU.
            unsafe { asm!("fxsave64 [{}]", in(reg) self.0.as_mut_ptr(), options(nostack, preserves_flags)) };
        } else {
            // SAFETY: as in `save`.
            unsafe {
                asm!("xsave64 [{}]", in(reg) self.0.as_mut_ptr(), in("eax") PARTS, in("edx") 0, options(nostack, preserves_flags));
            }
        }
    }

    /// Load this CPU's registers from here. Everything a program can read is replaced.
    #[inline]
    pub fn load(&self) {
        // FXRSTOR and XRSTOR do not load the x87 instruction, data and opcode pointers on every processor
        // (AMD before Zen: only while an exception is pending; QEMU's TCG: never), and then the last
        // program's stay readable (CVE-2006-1056). FNINIT clears them, without raising a pending
        // exception. Always, not by CPU model: it is a small part of a switch. And not a dummy load
        // as in Linux: that leaves kernel addresses there, which a program reads with FNSTENV.
        // SAFETY: the registers are all replaced below, and the kernel uses none of them.
        unsafe { asm!("fninit", options(nomem, nostack, preserves_flags)) };
        if WAY.load(Ordering::Relaxed) == FXSAVE {
            // SAFETY: 512 bytes, aligned to 16 or more, from `initial` or `save`, so the reserved MXCSR
            // bits are clear and FXRSTOR cannot fault. The kernel uses none of these registers.
            unsafe { asm!("fxrstor64 [{}]", in(reg) self.0.as_ptr(), options(readonly, nostack, preserves_flags)) };
        } else {
            // A part that the header does not name gets its initial value, so nothing of the last program's is left.
            // SAFETY: `SIZE` bytes, aligned to 64, from `initial` or `save`, so the header names only parts that XCR0 has, its reserved
            // bytes are zero and the reserved MXCSR bits are clear: XRSTOR cannot fault. The kernel uses none of these registers.
            unsafe {
                asm!("xrstor64 [{}]", in(reg) self.0.as_ptr(), in("eax") PARTS, in("edx") 0, options(readonly, nostack, preserves_flags));
            }
        }
    }
}

/// Allow x87, SSE and AVX in user mode on this CPU, whatever the firmware or boot loader left. Checked
/// afterwards: with a wrong bit, registers could be missed at a switch, so the kernel stops. `false`: this CPU cannot do
/// what the first one does, and must not run programs.
#[must_use]
pub fn init_cpu(first: bool) -> bool {
    let way = match vector_state() {
        VectorState::On { skips: true } => XSAVEOPT,
        VectorState::On { skips: false } => XSAVE,
        _ => FXSAVE,
    };
    if first {
        WAY.store(way, Ordering::Relaxed);
    } else if WAY.load(Ordering::Relaxed) != way {
        return false;
    }
    wrmsr(EFER, rdmsr(EFER) & !EFER_FFXSR);
    let xsave = if way == FXSAVE { 0 } else { CR4_OSXSAVE };
    // SAFETY: CPU setup, before any user thread runs here. Only the floating-point bits change;
    // the pinned bits stay as they were read.
    unsafe {
        Control::Cr0.write((Control::Cr0.read() & !(CR0_EM | CR0_TS)) | CR0_MP | CR0_NE).expect("enable x87");
        Control::Cr4
            .write((Control::Cr4.read() & !CR4_OSXSAVE) | CR4_OSFXSR | CR4_OSXMMEXCPT | xsave)
            .expect("enable SSE");
    }
    if way != FXSAVE {
        // SAFETY: CR4.OSXSAVE was just set, and `vector_state` has seen that the processor has all of `PARTS`. The kernel uses none of
        // these registers.
        unsafe { asm!("xsetbv", in("ecx") 0, in("eax") PARTS, in("edx") 0, options(nomem, nostack, preserves_flags)) };
    }
    if !controls_ok() {
        crate::panic::bug(crate::panic::Bug::FpuControls);
    }
    true
}

/// Whether programs can use AVX.
#[cfg(feature = "selftest")]
pub fn has_avx() -> bool {
    WAY.load(Ordering::Relaxed) != FXSAVE
}

/// Are the control bits on this CPU as `init_cpu` set them?
pub fn controls_ok() -> bool {
    let avx = WAY.load(Ordering::Relaxed) != FXSAVE;
    let cr0 = Control::Cr0.read() & (CR0_MP | CR0_EM | CR0_TS | CR0_NE);
    let cr4 = Control::Cr4.read() & (CR4_OSFXSR | CR4_OSXMMEXCPT | CR4_OSXSAVE);
    cr0 == CR0_MP | CR0_NE
        && cr4 == CR4_OSFXSR | CR4_OSXMMEXCPT | if avx { CR4_OSXSAVE } else { 0 }
        && rdmsr(EFER) & EFER_FFXSR == 0
        && (!avx || parts_on() == u64::from(PARTS))
}

/// XCR0. Only with CR4.OSXSAVE set.
fn parts_on() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: the caller has seen CR4.OSXSAVE, without which this is #UD. Register 0 always exists.
    unsafe { asm!("xgetbv", in("ecx") 0, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags)) };
    u64::from(high) << 32 | u64::from(low)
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
