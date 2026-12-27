//! Faults and interruptions for the runtime of a Linux program (ABI 0.57, ADR-0049).
//!
//! A thread of a process with the Linux personality can name a handler in its own runtime and an
//! area for its registers. When the program in that process faults, the kernel writes the registers
//! to the area and the thread goes on in the handler, in user mode. The same happens when another
//! thread has asked for it, at the next interrupt.
//!
//! What keeps this safe:
//!
//! - There is no way back through the kernel. The runtime loads the program's registers itself, in
//!   user mode, so the kernel never takes a register, a selector or flags from memory that a
//!   program can write.
//! - The kernel changes few registers of the interrupted thread: `rip` becomes the handler, which was
//!   checked to be in the user half, `rdi` the area, CS and SS those of 64-bit code, and the flags lose
//!   what no program may have. Then the thread leaves by the same way as after any interrupt.
//! - Nothing is delivered while the runtime's own code runs. So a fault in the handler ends the
//!   process, handlers never nest, and the area is never written while the handler reads it.
//! - The area is written with the program's own rights (`copy_to_user`). If that fails, the process
//!   ends with the fault that it had.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::arch::gdt::{USER_CS, USER_DS};
use crate::arch::idt::Frame;
use crate::process::{Personality, Process, UserFault};
use crate::syscall::{INVALID_ARGUMENT, NOT_SUPPORTED, OK};

/// Operations of `thread_upcall`.
const SET: u64 = 0;
const INTERRUPT: u64 = 1;
const END: u64 = 2;

/// What the area says when no exception but another thread is the cause.
const INTERRUPTED: u64 = 0x100;
/// Words in the area: 16 registers, `rip`, `rflags`, CS and SS of 32-bit code, the cause, the error code
/// and the address.
const WORDS: usize = 22;
const BYTES: usize = WORDS * 8;
const PAGE_FAULT: u64 = 14;

/// A thread's handler, and what is on its way to it.
#[derive(Clone, Copy)]
pub struct Upcall {
    /// The handler and the area. `None`: faults end the process, as in every other program.
    to: Option<(u64, u64)>,
    /// When to interrupt the program, in nanoseconds since boot; `u64::MAX` for never.
    at: u64,
    /// The fault that the handler was last told about.
    fault: Option<UserFault>,
}

impl Upcall {
    pub const NONE: Upcall = Upcall { to: None, at: u64::MAX, fault: None };

    /// Another thread of the process asks for an interruption.
    pub fn interrupt_at(&mut self, at: u64) {
        self.at = at;
    }
}

/// Whether the instruction at `rip` belongs to the program, and not to the runtime.
fn in_program(p: &Process, rip: u64) -> bool {
    p.own_code().is_some_and(|code| !code.contains(&rip))
}

/// The program has faulted, and the page is not one to fill in. Returns whether its runtime takes
/// over; otherwise the process has to end. Interrupts are off.
pub fn on_fault(f: &mut Frame, fault: UserFault) -> bool {
    let Some(p) = crate::sched::current_process() else { return false };
    if !in_program(&p, f.rip) {
        return false;
    }
    let to = crate::sched::with_upcall(|u| {
        if u.to.is_some() {
            u.fault = Some(fault);
        }
        u.to
    });
    let Some(to) = to else { return false };
    // A program that reads the kernel's half must not learn which pages are there: the processor
    // says so in the lowest bit.
    let address = fault.address.map_or(0, |(address, _)| address);
    let hides = f.vector == PAGE_FAULT && address >= crate::arch::paging::USER_END;
    let error = f.error | u64::from(hides);
    deliver(f, &p, to, [f.vector, error, address])
}

/// Back to a program after an interrupt: is it time to stop it? Interrupts are off.
pub fn on_interrupt(f: &mut Frame) {
    let now = crate::arch::monotonic_ns();
    let due = crate::sched::with_upcall(|u| u.at != u64::MAX && u.at <= now);
    if !due {
        return;
    }
    let Some(p) = crate::sched::current_process() else { return };
    // In the runtime it waits until the program runs again.
    if !in_program(&p, f.rip) {
        return;
    }
    let to = crate::sched::with_upcall(|u| {
        u.at = u64::MAX;
        u.to
    });
    if let Some(to) = to
        && !deliver(f, &p, to, [INTERRUPTED, 0, 0])
    {
        drop(p);
        // As if the program had touched the area itself.
        let fault = UserFault { vector: PAGE_FAULT, rip: f.rip, address: Some((to.1, "upcall_area")) };
        crate::process::user_fault(fault);
    }
}

/// Write the registers to the area and let the thread go on in the handler.
fn deliver(f: &mut Frame, p: &Process, (entry, area): (u64, u64), [cause, error, address]: [u64; 3]) -> bool {
    // 0 for 64-bit code. SS says nothing there, but in 32-bit code it is one of the program's registers.
    let code32 = if f.cs == u64::from(USER_CS) { 0 } else { f.cs | f.ss << 16 };
    let words: [u64; WORDS] = [
        f.rax, f.rbx, f.rcx, f.rdx, f.rsi, f.rdi, f.rbp, f.rsp, f.r8, f.r9, f.r10, f.r11, f.r12, f.r13, f.r14,
        f.r15, f.rip, f.rflags, code32, cause, error, address,
    ];
    let mut bytes = [0; BYTES];
    for (to, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(words) {
        *to = word.to_le_bytes();
    }
    if p.space().copy_to_user(area, &bytes).is_err() {
        return false;
    }
    f.rip = entry;
    f.rdi = area;
    // The runtime is 64-bit code.
    (f.cs, f.ss) = (u64::from(USER_CS), u64::from(USER_DS));
    f.rflags = crate::arch::user::entry_flags(f.rflags);
    crate::sched::enter_runtime();
    true
}

/// `thread_upcall(op, a, b, 0, 0, 0)`, see docs/ABI.md. Only for the Linux personality.
pub fn sys_call([op, a, b, rest @ ..]: [u64; 6]) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    if p.personality() != Personality::Linux {
        return (NOT_SUPPORTED, 0);
    }
    if rest != [0; 3] {
        return (INVALID_ARGUMENT, 0);
    }
    match op {
        SET => {
            let to = if (a, b) == (0, 0) {
                None
            } else {
                let handler = p.own_code().is_some_and(|code| code.contains(&a));
                let area = b % 8 == 0 && crate::mm::addrspace::user_range_end(b, BYTES as u64).is_some();
                if !handler || !area {
                    return (INVALID_ARGUMENT, 0);
                }
                Some((a, b))
            };
            crate::sched::with_upcall(|u| u.to = to);
            (OK, crate::sched::current_id())
        }
        INTERRUPT => match crate::sched::interrupt_thread(&p, a, b) {
            true => (OK, 0),
            false => (INVALID_ARGUMENT, 0),
        },
        END if (a, b) == (0, 0) => {
            let Some(fault) = crate::sched::with_upcall(|u| u.fault) else { return (INVALID_ARGUMENT, 0) };
            drop(p);
            crate::process::user_fault(fault);
            (INVALID_ARGUMENT, 0)
        }
        _ => (INVALID_ARGUMENT, 0),
    }
}
