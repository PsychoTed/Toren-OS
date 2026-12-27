//! 32-bit code in a Linux program (ADR-0017 requirement 6): a 32-bit Windows program that runs in a
//! 64-bit Wine process switches between the two by itself, with a far jump.
//!
//! It is off for every thread that has not asked for it (`thread_set_base` with 3), and only a thread of
//! an unconfined process with the Linux personality can ask. Two descriptors make the difference: the
//! 32-bit code segment (`gdt::USER_CS32`) and one data segment (`gdt::USER_TLS32`), whose base the thread
//! chooses, for FS. They are in the CPU's GDT only while such a thread runs on it. For all other threads
//! both slots are empty, and a selector there raises #GP.
//!
//! What keeps this safe:
//!
//! - The kernel builds both descriptors. The program chooses 32 bits of one base, and nothing else:
//!   always a data segment for ring 3. The processor checks every access against the page tables, as for
//!   a 64-bit pointer.
//! - 32-bit code has no way into the kernel but exceptions and interrupts, which save CS and SS and go
//!   back with `iretq`. The gates have DPL 0 (`int 0x80` is a #GP), the SYSENTER registers are 0, and
//!   `syscall`, which only AMD's processors allow there, meets `toren_syscall_compat`.
//! - DS, ES and FS matter to 32-bit code, so they follow such a thread. Only selectors that this file
//!   knows are ever loaded, so the loads cannot fault.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use super::gdt::{self, USER_CS, USER_CS32, USER_DS, USER_TLS32};
use core::arch::{asm, global_asm};

/// A thread's 32-bit state while it does not run. The base is that of `USER_TLS32`.
#[derive(Clone, Copy)]
pub struct Segments {
    base: u32,
    ds: u16,
    es: u16,
    fs: u16,
}

impl Segments {
    /// `before`: what the thread has in DS, ES and FS stays, with the new base where it matters, as
    /// `set_thread_area` does it on Linux.
    pub fn new(base: u32, before: Option<Segments>) -> Segments {
        Segments { base, ..before.unwrap_or(Segments { base, ds: 0, es: 0, fs: 0 }) }
    }
}

/// `selector` if a program can have loaded it as a data segment, otherwise 0.
fn known(selector: u16) -> u16 {
    if [USER_CS32, USER_DS, USER_CS, USER_TLS32].contains(&(selector | 3)) { selector } else { 0 }
}

/// The thread with `segments` stops running on this CPU: keep what it has in DS, ES and FS, and leave
/// nothing of it for the next one. Interrupts are off.
pub fn leave(segments: &mut Segments) {
    let (ds, es, fs): (u16, u16, u16);
    // SAFETY: only reads three selectors.
    unsafe {
        asm!("mov {0:x}, ds", "mov {1:x}, es", "mov {2:x}, fs", out(reg) ds, out(reg) es, out(reg) fs,
            options(nomem, nostack, preserves_flags));
    }
    (segments.ds, segments.es, segments.fs) = (known(ds), known(es), known(fs));
    load(0, 0, 0);
    gdt::set_compat(None);
}

/// The thread with `segments` is about to run on this CPU. `fs` is its FS base when no selector gives one.
/// Interrupts are off.
pub fn enter(segments: &Segments, fs: u64) {
    gdt::set_compat(Some(segments.base));
    load(segments.ds, segments.es, segments.fs);
    if segments.fs <= 3 {
        super::user::set_user_fs(fs);
    }
    // An interrupt from ring 3 empties SS. AMD's `sysret` then sets the selector but leaves the hidden
    // part as it is, so 32-bit code after it would have a stack segment that is not there. The kernel's
    // data segment has all that such code needs of it.
    // SAFETY: a valid data segment for ring 0.
    unsafe { asm!("mov ss, {:x}", in(reg) gdt::KERNEL_DS, options(nostack, preserves_flags)) };
}

/// The current thread gets an FS base by number: no selector gives it any longer. Interrupts are off.
pub fn forget_fs() {
    // SAFETY: the kernel does not use FS.
    unsafe { asm!("mov fs, {:x}", in(reg) 0u16, options(nostack, preserves_flags)) };
}

/// Each is 0 or from `known`, and the descriptors that they name are in the GDT.
fn load(ds: u16, es: u16, fs: u16) {
    // SAFETY: the kernel uses none of the three, and the selectors are valid for ring 0 too, since the
    // descriptors have DPL 3.
    unsafe {
        asm!("mov ds, {0:x}", "mov es, {1:x}", "mov fs, {2:x}", in(reg) ds, in(reg) es, in(reg) fs,
            options(nostack, preserves_flags));
    }
}

// `syscall` in 32-bit code (AMD only: Intel's processors raise #UD). It is not a way to call the kernel, and
// gets Linux's answer to a call that does not exist (-ENOSYS). Nothing here touches memory, the stack, GS or
// the page tables: every one of them is still the program's. `sysret` with a 32-bit operand goes back
// to 32-bit code, at an address below 4 GiB.
global_asm!(
    ".section .entry.text,\"ax\"",
    ".global toren_syscall_compat",
    ".hidden toren_syscall_compat",
    "toren_syscall_compat:",
    "mov eax, -38",
    "sysret",
    ".section .text",
);

unsafe extern "C" {
    pub fn toren_syscall_compat();
}
