//! Switching between kernel threads.
//!
//! `switch` keeps the registers that the AAPCS64 says a function preserves
//! (x19-x30) and the interrupt masks on the old thread's stack, as on x86_64.
//! The kernel is built without floating point, so it has no other state.

use core::arch::{asm, global_asm};

const FRAME: usize = 112;

global_asm!(
    ".section .text",
    ".global toren_switch",
    // x0 = &mut old sp, x1 = new sp
    "toren_switch:",
    // A `dsb` only waits for the TLB and cache maintenance of its own core: done here, so that
    // a thread can be moved between the two.
    "dsb ish",
    "sub sp, sp, #{frame}",
    "stp x19, x20, [sp]", "stp x21, x22, [sp, #16]", "stp x23, x24, [sp, #32]",
    "stp x25, x26, [sp, #48]", "stp x27, x28, [sp, #64]", "stp x29, x30, [sp, #80]",
    "mrs x9, daif",
    "str x9, [sp, #96]",
    "mov x9, sp",
    "str x9, [x0]",
    "mov sp, x1",
    "ldr x9, [sp, #96]",
    "ldp x19, x20, [sp]", "ldp x21, x22, [sp, #16]", "ldp x23, x24, [sp, #32]",
    "ldp x25, x26, [sp, #48]", "ldp x27, x28, [sp, #64]", "ldp x29, x30, [sp, #80]",
    "add sp, sp, #{frame}",
    "msr daif, x9",
    "ret",
    // The first `ret` of a new thread lands here, with its argument in x19.
    ".global toren_thread_trampoline",
    ".hidden toren_thread_trampoline",
    "toren_thread_trampoline:",
    "mov x0, x19",
    "bl {entry}",
    "brk #0",
    frame = const FRAME,
    entry = sym crate::sched::thread_entry,
);

unsafe extern "C" {
    fn toren_switch(old: *mut u64, new: u64);
    fn toren_thread_trampoline();
}

/// Switch to another thread. Returns when someone switches back.
///
/// # Safety
/// `new` is a stack pointer saved by `switch` or made by `init_stack`, and `old`
/// points to where the current thread's is saved.
pub unsafe fn switch(old: *mut u64, new: u64) {
    // SAFETY: the caller's promise.
    unsafe { toren_switch(old, new) }
}

/// Prepare a new stack so that the first `switch` to it runs
/// `sched::thread_entry(arg)` with interrupts masked.
///
/// # Safety
/// `top` is the top of a mapped, writable stack of at least 128 bytes.
pub unsafe fn init_stack(top: u64, arg: u64) -> u64 {
    /// Debug exceptions, IRQ and FIQ masked; SError on.
    const DAIF: u64 = 0x2c0;
    let mut frame = [0u64; FRAME / 8];
    frame[0] = arg; // x19
    frame[11] = toren_thread_trampoline as *const () as u64; // x30
    frame[12] = DAIF;
    let sp = (top & !0xf) - FRAME as u64;
    // SAFETY: the caller's promise.
    unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), sp as *mut u64, frame.len()) };
    sp
}

/// Interrupts on (a new thread does it when it starts).
pub fn enable_interrupts() {
    // SAFETY: only this CPU's masks; not `nomem`, so nothing moves across it.
    unsafe { asm!("msr daifclr, #3", options(nostack, preserves_flags)) };
}
