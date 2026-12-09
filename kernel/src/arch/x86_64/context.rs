//! Kontextbyte mellan kärntrådar (x86_64).
//!
//! `switch` sparar de register som System V-ABI:t kräver att en funktion
//! bevarar (rbx, rbp, r12–r15) plus RFLAGS på den gamla trådens stack,
//! sparar stackpekaren och laddar den nya trådens. Allt annat har den som
//! anropade redan sparat. Ingen FPU/SSE-status: kärnan byggs utan flyttal
//! (målet `x86_64-unknown-none` använder mjukvaruflyttal).
//!
//! RFLAGS följer med så att avbrottsflaggan återställs per tråd: en tråd som
//! avbröts av timern fortsätter med avbrott avstängda tills `iretq`, och en
//! tråd som själv lämnade CPU:n får tillbaka det läge den hade.

use core::arch::global_asm;

global_asm!(
    ".section .text",
    ".global disruption_switch",
    "disruption_switch:",
    // rdi = &mut gammal rsp, rsi = ny rsp
    "pushfq",
    "push rbp", "push rbx", "push r12", "push r13", "push r14", "push r15",
    "mov [rdi], rsp",
    "mov rsp, rsi",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop rbx", "pop rbp",
    "popfq",
    "ret",
    // Första gången en ny tråd körs hamnar `ret` här. r12 = argument.
    "disruption_thread_trampoline:",
    "mov rdi, r12",
    "xor ebp, ebp",
    "call {entry}",
    "ud2",
    ".section .data.rel.ro,\"aw\"",
    ".balign 8",
    "disruption_trampoline_addr:",
    ".quad disruption_thread_trampoline",
    ".section .text",
    entry = sym crate::sched::thread_entry,
);

unsafe extern "C" {
    fn disruption_switch(old: *mut u64, new: u64);
    static disruption_trampoline_addr: u64;
}

/// Byt till en annan tråd. Kommer tillbaka när någon byter tillbaka hit.
///
/// # Safety
/// `new` måste vara en stackpekare som sparats av `switch` eller skapats av
/// `init_stack`, och `old` måste peka på där den nuvarande trådens ska sparas.
pub unsafe fn switch(old: *mut u64, new: u64) {
    unsafe { disruption_switch(old, new) }
}

/// Förbered en ny stack så att första `switch` till den startar
/// `sched::thread_entry(arg)` med avbrott avstängda (tråden slår på dem).
/// Returnerar stackpekaren att spara.
///
/// # Safety
/// `top` måste vara toppen av en mappad, skrivbar stack om minst 64 byte.
pub unsafe fn init_stack(top: u64, arg: u64) -> u64 {
    // Nedifrån och upp i den ordning `switch` poppar: r15 r14 r13 r12 rbx rbp rflags ret.
    // Efter `ret` till trampolinen är rsp 16-justerad, så `call` ger den
    // justering ABI:t kräver vid funktionsstart (rsp + 8 delbart med 16).
    let frame: [u64; 8] = [0, 0, 0, arg, 0, 0, 0x2, unsafe { disruption_trampoline_addr }];
    let sp = (top & !0xF) - (frame.len() as u64) * 8;
    unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), sp as *mut u64, frame.len()) };
    sp
}

/// Kör `f` med avbrott avstängda och återställ läget efteråt.
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let was_on = super::interrupts_disable();
    let r = f();
    super::interrupts_restore(was_on);
    r
}

/// Slå på avbrott (en ny tråd gör det när den startar).
pub fn enable_interrupts() {
    unsafe { core::arch::asm!("sti", options(nomem, nostack)) };
}
