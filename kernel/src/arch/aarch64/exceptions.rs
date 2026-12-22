//! Exception vectors (VBAR_EL1): interrupts, and faults in the kernel.
//!
//! An interrupt saves every general register on the interrupted thread's stack,
//! which may then be switched away (`sched::on_timer`). A fault never returns.
//! Before it uses the stack, the fault entry asks the MMU whether the stack can
//! be written (`AT S1E1W`): after a stack overflow it cannot, and the fault is
//! handled on a stack of its own instead of faulting forever.

use super::{gic, platform, serial, timer};
use crate::panic::FaultReason;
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
    // From EL0 (64-bit, then 32-bit): no user mode on this architecture yet.
    fault_vector!(8), fault_vector!(9), fault_vector!(10), fault_vector!(11),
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
    "adrp x1, {stack}",
    "add x1, x1, :lo12:{stack}",
    "add x1, x1, #{stack_size}",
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
    stack = sym STACK,
    stack_size = const FAULT_STACK,
    irq = sym irq,
    fault = sym fault,
);

unsafe extern "C" {
    static toren_vectors: u8;
}

pub fn init() {
    // SAFETY: the table above is aligned and stays mapped and executable.
    unsafe { asm!("msr vbar_el1, {}", "isb", in(reg) &raw const toren_vectors, options(nomem, nostack, preserves_flags)) };
}

/// An interrupt, with interrupts masked. Threads are switched after the
/// interrupt is ended, so that the next one can reach the new thread.
extern "C" fn irq() {
    use super::smp::{self, count_irq};
    let Some((raw, id)) = gic::acknowledge() else {
        count_irq(smp::IRQ_SPURIOUS);
        return;
    };
    let p = platform::get();
    let is_timer = p.timer_irq == Some(id);
    if is_timer {
        timer::next();
        count_irq(smp::IRQ_TIMER);
    } else if p.uart.and_then(|u| u.irq) == Some(id) {
        serial::irq();
        count_irq(smp::IRQ_SERIAL);
        crate::input::wake_pump();
    }
    gic::end(raw);
    if is_timer {
        crate::sched::on_timer();
    } else {
        crate::sched::on_device_interrupt();
    }
}

/// The exception classes (ESR_EL1.EC) that a kernel fault can have, with the
/// names of the Arm manual: untranslated on purpose, so they can be searched for.
fn class_name(class: u64) -> &'static str {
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
