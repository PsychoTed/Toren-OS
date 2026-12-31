//! Exception vectors (VBAR_EL1): interrupts, and faults in the kernel.
//!
//! An interrupt saves every general register on the interrupted thread's stack,
//! which may then be switched away (`sched::on_timer`). A fault never returns.
//! Before it uses the stack, the fault entry asks the MMU whether the stack can
//! be written (`AT S1E1W`): after a stack overflow it cannot, and the fault is
//! handled on a stack of its own instead of faulting forever.
//!
//! From a program (EL0) the CPU switches to the thread's kernel stack by itself:
//! SP_EL1 still has the value it had at the last return to EL0. The whole `Frame`
//! is saved there, also the program's own stack pointer, which the next thread
//! would overwrite.

use super::{gic, msi, platform, serial, smp};
use crate::panic::FaultReason;
use crate::process::UserFault;
use core::arch::{asm, global_asm};

#[repr(C)]
pub struct Frame {
    pub x: [u64; 31],
    pub sp: u64,
    pub elr: u64,
    pub spsr: u64,
    pub esr: u64,
    pub far: u64,
}

const FRAME: usize = size_of::<Frame>();
const _: () = assert!(FRAME == 288);

/// The other cores get theirs when they start (`smp`).
pub const FAULT_STACK_PAGES: u64 = 4;
const FAULT_STACK: usize = 16 * 1024;
#[repr(C, align(16))]
struct FaultStack(core::cell::UnsafeCell<[u8; FAULT_STACK]>);
// SAFETY: only the fault entry uses it, as a stack, and a fault never returns.
unsafe impl Sync for FaultStack {}
static STACK: FaultStack = FaultStack(core::cell::UnsafeCell::new([0; FAULT_STACK]));

macro_rules! fault_vector {
    ($n:literal) => {
        concat!(".balign 128\n msr tpidrro_el0, x0\n mov x0, #", $n, "\n b toren_fault\n")
    };
}

/// Label `$name`: save a program's registers as a `Frame`, and pass it in x0.
macro_rules! save_user {
    ($name:literal) => {
        concat!(
            $name, ":\n sub sp, sp, #288\n",
            "stp x0, x1, [sp]\n stp x2, x3, [sp, #16]\n stp x4, x5, [sp, #32]\n stp x6, x7, [sp, #48]\n",
            "stp x8, x9, [sp, #64]\n stp x10, x11, [sp, #80]\n stp x12, x13, [sp, #96]\n stp x14, x15, [sp, #112]\n",
            "stp x16, x17, [sp, #128]\n stp x18, x19, [sp, #144]\n stp x20, x21, [sp, #160]\n stp x22, x23, [sp, #176]\n",
            "stp x24, x25, [sp, #192]\n stp x26, x27, [sp, #208]\n stp x28, x29, [sp, #224]\n",
            "mrs x0, sp_el0\n stp x30, x0, [sp, #240]\n",
            "mrs x0, elr_el1\n mrs x1, spsr_el1\n stp x0, x1, [sp, #256]\n",
            "mrs x0, esr_el1\n mrs x1, far_el1\n stp x0, x1, [sp, #272]\n",
            "mov x0, sp\n mov x29, xzr\n"
        )
    };
}

global_asm!(
    ".section .text",
    ".balign 2048",
    ".global toren_vectors",
    ".hidden toren_vectors",
    "toren_vectors:",
    // From EL1 on SP_EL0: the kernel never runs like that.
    fault_vector!(0), fault_vector!(1), fault_vector!(2), fault_vector!(3),
    // From EL1 on its own stack: synchronous, IRQ, FIQ, SError.
    fault_vector!(4),
    ".balign 128", "b toren_irq",
    fault_vector!(6), fault_vector!(7),
    // From EL0: synchronous, IRQ, FIQ, SError. Then the same from a 32-bit
    // program, which the kernel never starts.
    ".balign 128", "b toren_user_sync",
    ".balign 128", "b toren_user_irq",
    fault_vector!(10), fault_vector!(11),
    fault_vector!(12), fault_vector!(13), fault_vector!(14), fault_vector!(15),
    ".balign 128",
    "toren_irq:",
    "sub sp, sp, #{frame}",
    "stp x0, x1, [sp]", "stp x2, x3, [sp, #16]", "stp x4, x5, [sp, #32]", "stp x6, x7, [sp, #48]",
    "stp x8, x9, [sp, #64]", "stp x10, x11, [sp, #80]", "stp x12, x13, [sp, #96]", "stp x14, x15, [sp, #112]",
    "stp x16, x17, [sp, #128]", "stp x18, x19, [sp, #144]", "stp x20, x21, [sp, #160]", "stp x22, x23, [sp, #176]",
    "stp x24, x25, [sp, #192]", "stp x26, x27, [sp, #208]", "stp x28, x29, [sp, #224]", "str x30, [sp, #240]",
    "mrs x0, elr_el1", "mrs x1, spsr_el1", "stp x0, x1, [sp, #256]",
    "bl {irq}",
    "ldp x0, x1, [sp, #256]", "msr elr_el1, x0", "msr spsr_el1, x1",
    "ldp x0, x1, [sp]", "ldp x2, x3, [sp, #16]", "ldp x4, x5, [sp, #32]", "ldp x6, x7, [sp, #48]",
    "ldp x8, x9, [sp, #64]", "ldp x10, x11, [sp, #80]", "ldp x12, x13, [sp, #96]", "ldp x14, x15, [sp, #112]",
    "ldp x16, x17, [sp, #128]", "ldp x18, x19, [sp, #144]", "ldp x20, x21, [sp, #160]", "ldp x22, x23, [sp, #176]",
    "ldp x24, x25, [sp, #192]", "ldp x26, x27, [sp, #208]", "ldp x28, x29, [sp, #224]", "ldr x30, [sp, #240]",
    "add sp, sp, #{frame}",
    "eret",
    save_user!("toren_user_sync"),
    "bl {user_sync}",
    "b toren_user_return",
    save_user!("toren_user_irq"),
    "bl {user_irq}",
    // To EL0 with the frame at sp. Interrupts are masked.
    "toren_user_return:",
    "ldp x0, x1, [sp, #256]", "msr elr_el1, x0", "msr spsr_el1, x1",
    "ldp x30, x0, [sp, #240]", "msr sp_el0, x0",
    "ldp x0, x1, [sp]", "ldp x2, x3, [sp, #16]", "ldp x4, x5, [sp, #32]", "ldp x6, x7, [sp, #48]",
    "ldp x8, x9, [sp, #64]", "ldp x10, x11, [sp, #80]", "ldp x12, x13, [sp, #96]", "ldp x14, x15, [sp, #112]",
    "ldp x16, x17, [sp, #128]", "ldp x18, x19, [sp, #144]", "ldp x20, x21, [sp, #160]", "ldp x22, x23, [sp, #176]",
    "ldp x24, x25, [sp, #192]", "ldp x26, x27, [sp, #208]", "ldp x28, x29, [sp, #224]",
    "add sp, sp, #{frame}",
    "eret",
    // The CPU must not run past `eret` speculatively with the kernel's rights.
    "dsb nsh", "isb",
    // The first jump to a program: x0 = entry, x1 = its stack, x2 = its argument,
    // x3 = the top of the kernel stack. No kernel value stays in a register.
    ".global toren_enter_user",
    ".hidden toren_enter_user",
    "toren_enter_user:",
    "msr daifset, #0xf",
    "mov sp, x3",
    "msr elr_el1, x0", "msr sp_el0, x1", "msr spsr_el1, xzr",
    "mov x0, x2",
    "mov x1, xzr", "mov x2, xzr", "mov x3, xzr", "mov x4, xzr", "mov x5, xzr", "mov x6, xzr", "mov x7, xzr",
    "mov x8, xzr", "mov x9, xzr", "mov x10, xzr", "mov x11, xzr", "mov x12, xzr", "mov x13, xzr", "mov x14, xzr",
    "mov x15, xzr", "mov x16, xzr", "mov x17, xzr", "mov x18, xzr", "mov x19, xzr", "mov x20, xzr", "mov x21, xzr",
    "mov x22, xzr", "mov x23, xzr", "mov x24, xzr", "mov x25, xzr", "mov x26, xzr", "mov x27, xzr", "mov x28, xzr",
    "mov x29, xzr", "mov x30, xzr",
    "eret",
    "dsb nsh", "isb",
    // x0 = vector; the program's x0 is in TPIDRRO_EL0. TPIDR_EL0 and SP_EL0 are
    // free to use too, because nothing returns from here.
    "toren_fault:",
    "msr tpidr_el0, x1",
    "mov x1, sp",
    "msr sp_el0, x1",
    "sub x1, x1, #{frame}",
    "at s1e1w, x1",
    "isb",
    "mrs x1, par_el1",
    "tbz x1, #0, 1f",
    "mrs x1, tpidr_el1",
    "ldr x1, [x1, #{stack}]",
    "mov sp, x1",
    "1: sub sp, sp, #{frame}",
    "stp x2, x3, [sp, #16]", "stp x4, x5, [sp, #32]", "stp x6, x7, [sp, #48]",
    "stp x8, x9, [sp, #64]", "stp x10, x11, [sp, #80]", "stp x12, x13, [sp, #96]", "stp x14, x15, [sp, #112]",
    "stp x16, x17, [sp, #128]", "stp x18, x19, [sp, #144]", "stp x20, x21, [sp, #160]", "stp x22, x23, [sp, #176]",
    "stp x24, x25, [sp, #192]", "stp x26, x27, [sp, #208]", "stp x28, x29, [sp, #224]",
    "mrs x2, tpidrro_el0", "mrs x3, tpidr_el0", "stp x2, x3, [sp]",
    "mrs x2, sp_el0", "stp x30, x2, [sp, #240]",
    "mrs x2, elr_el1", "mrs x3, spsr_el1", "stp x2, x3, [sp, #256]",
    "mrs x2, esr_el1", "mrs x3, far_el1", "stp x2, x3, [sp, #272]",
    "mov x1, sp",
    "mov x29, xzr",
    "bl {fault}",
    "brk #0",
    frame = const FRAME,
    stack = const smp::PERCPU_FAULT_STACK,
    irq = sym irq,
    fault = sym fault,
    user_sync = sym user_sync,
    user_irq = sym user_irq,
);

unsafe extern "C" {
    pub(super) fn toren_enter_user(entry: u64, stack: u64, arg: u64, kernel_stack: u64) -> !;
    static toren_vectors: u8;
}

/// The top of the first core's fault stack.
pub fn fault_stack() -> u64 {
    STACK.0.get() as u64 + FAULT_STACK as u64
}

pub fn init() {
    // SAFETY: the table above is aligned and stays mapped and executable.
    unsafe { asm!("msr vbar_el1, {}", "isb", in(reg) &raw const toren_vectors, options(nomem, nostack, preserves_flags)) };
}

/// An interrupt, with interrupts masked. Threads are switched after the
/// interrupt is ended, so that the next one can reach the new thread.
extern "C" fn irq() {
    use smp::count_irq;
    let Some((raw, id)) = gic::acknowledge() else {
        count_irq(smp::IRQ_SPURIOUS);
        return;
    };
    let p = platform::get();
    let is_timer = p.timer_irq == Some(id);
    if is_timer {
        crate::alarm::interrupt();
        count_irq(smp::IRQ_TIMER);
        if super::cpu_index() == 0 {
            msi::poll();
        }
    } else if p.uart.and_then(|u| u.irq) == Some(id) {
        serial::irq();
        count_irq(smp::IRQ_SERIAL);
        crate::input::wake_pump();
    } else if let Some(slot) = msi::slot(id) {
        crate::arch::pci_irq::dispatch(slot);
    } else if id == smp::SGI_RESCHED {
        count_irq(smp::IRQ_RESCHED);
    } else if id == smp::SGI_STOP {
        smp::stop_this_cpu();
    }
    gic::end(raw);
    if is_timer {
        crate::sched::on_timer();
    } else if id == smp::SGI_RESCHED {
        crate::sched::on_resched();
    } else {
        crate::sched::on_device_interrupt();
    }
}

/// The exception classes (ESR_EL1.EC) that a kernel fault can have, with the
/// names of the Arm manual: untranslated on purpose, so they can be searched for.
pub fn class_name(class: u64) -> &'static str {
    match class {
        0x00 => "Undefined instruction",
        0x07 => "FP/SIMD access",
        0x0e => "Illegal execution state",
        0x15 => "SVC",
        0x18 => "System register access",
        0x20 | 0x21 => "Instruction abort",
        0x22 => "PC alignment",
        0x24 | 0x25 => "Data abort",
        0x26 => "SP alignment",
        0x2f => "SError",
        0x3c => "BRK",
        _ => "Exception",
    }
}

fn fault_reason(class: u64, esr: u64, far: u64) -> FaultReason {
    if crate::mm::stack::is_guard(far) {
        return FaultReason::StackGuard;
    }
    if crate::mm::heap::is_guard(far) {
        return FaultReason::HeapGuard;
    }
    let instruction = matches!(class, 0x20 | 0x21);
    match (esr & 0x3c, instruction) {
        (0x04, _) if far < 0x1000 => FaultReason::Null,
        (0x04, _) => FaultReason::NotMapped,
        // Permission faults.
        (0x0c, true) if far < super::paging::USER_END => FaultReason::UserExec,
        (0x0c, true) => FaultReason::ExecNx,
        (0x0c, false) if far < super::paging::USER_END => FaultReason::UserAccess,
        (0x0c, false) if esr & 1 << 6 != 0 => FaultReason::WriteReadonly,
        _ => FaultReason::Other,
    }
}

/// A system call or a fault in a program. Interrupts are masked, here and on return.
extern "C" fn user_sync(f: &mut Frame) {
    const SVC: u64 = 0x15;
    let class = f.esr >> 26 & 0x3f;
    if class == SVC {
        let given_up = crate::process::given_up_here();
        // SAFETY: interrupts and SError on during the call, as on x86_64: it may take
        // time and be scheduled away. The frame is on this thread's own stack.
        unsafe { asm!("msr daifclr, #7", options(nostack, preserves_flags)) };
        crate::testhook::moved();
        crate::process::check_killed();
        // The number is in x8 and the arguments in x0-x5; status and value go back in x0
        // and x1. The return address needs no check: an address outside the user half is
        // an instruction abort in EL0.
        let [a, b, c, d, e, g, ..] = f.x;
        (f.x[0], f.x[1]) = crate::syscall::dispatch(f.x[8], [a, b, c, d, e, g], given_up);
        crate::process::check_killed();
        // SAFETY: masks this CPU's interrupts until `eret`.
        unsafe { asm!("msr daifset, #0xf", options(nostack, preserves_flags)) };
        return;
    }
    let abort = matches!(class, INSTRUCTION_ABORT_USER | DATA_ABORT_USER);
    // No entry for the address. The page may be untouched so far, or another core was changing
    // the entry just now (`swap_borrowed_readonly`): then the program repeats the instruction.
    // The same after a write that the entry forbids, if the page was shared (`AddressSpace::copy`).
    let write = class == DATA_ABORT_USER && f.esr & 1 << 6 != 0;
    let may_go_on = matches!((f.esr & 0x3c, write), (0x04, _) | (0x0c, true));
    if abort && may_go_on && there_now(class == INSTRUCTION_ABORT_USER, write, f.far) {
        // As after an interrupt: another thread may have ended the process.
        crate::process::check_killed();
        return;
    }
    let address = abort.then(|| (f.far, user_fault_reason(class, f.esr, f.far).code()));
    crate::process::user_fault(UserFault { vector: class, rip: f.elr, address });
    // Only comes back without a process, which cannot be.
    fault(8, f)
}

/// Is there a page at `far` now, under the address space's lock, for the access that faulted?
fn there_now(exec: bool, write: bool, far: u64) -> bool {
    crate::sched::current_process().is_some_and(|p| p.space().touch(far, write, exec))
}

/// An interrupt while a program ran.
extern "C" fn user_irq(_f: &mut Frame) {
    irq();
    super::user::count_user_irq();
    // Has another thread ended the process, this one ends too.
    crate::process::check_killed();
}

const INSTRUCTION_ABORT_USER: u64 = 0x20;
const DATA_ABORT_USER: u64 = 0x24;

/// Why a program's access failed. An address in the kernel half says nothing about what is there.
fn user_fault_reason(class: u64, esr: u64, far: u64) -> FaultReason {
    match esr & 0x3c {
        _ if far >= super::paging::USER_END => FaultReason::NotMapped,
        0x04 if far < 0x1000 => FaultReason::Null,
        0x04 => FaultReason::NotMapped,
        0x0c if class == INSTRUCTION_ABORT_USER => FaultReason::ExecNx,
        0x0c if esr & 1 << 6 != 0 => FaultReason::WriteReadonly,
        _ => FaultReason::Other,
    }
}

extern "C" fn fault(vector: u64, f: &Frame) -> ! {
    let class = f.esr >> 26 & 0x3f;
    // SError has no class of its own that says so in every case; the vector does.
    let name = if vector % 4 == 3 { "SError" } else { class_name(class) };
    let abort = vector.is_multiple_of(4) && matches!(class, 0x20 | 0x21 | 0x24 | 0x25);
    let reason = abort.then(|| (f.far, fault_reason(class, f.esr, f.far)));
    crate::panic::kernel_fault(class, name, f.elr, reason, |say| {
        say(format_args!("PC={:#018x}  SP={:#018x}  SPSR={:#x}  ESR={:#x}  vector={}", f.elr, f.sp, f.spsr, f.esr, vector));
        for (row, regs) in f.x.chunks(4).enumerate() {
            match *regs {
                [a, b, c, d] => say(format_args!("x{:<2} {a:016x} {b:016x} {c:016x} {d:016x}", row * 4)),
                [a, b, c] => say(format_args!("x{:<2} {a:016x} {b:016x} {c:016x}", row * 4)),
                _ => {}
            }
        }
    })
}
