//! Hårdvaruavbrott. Stubbarna sparar alla register, anropar `dispatch` och
//! återvänder med `iretq`. Timeravbrottet kan byta tråd (`sched::on_timer`):
//! då står den avbrutna trådens register kvar på dess egen stack tills den
//! väljs igen och fortsätter härifrån. Avbrottshanterare får aldrig skriva till konsolen
//! eller allokera minne: de lägger bara data i ringbuffertar och räknar tid.

use super::{apic, idt, keyboard, serial};
use core::arch::global_asm;

pub const VEC_TIMER: u8 = 32;
pub const VEC_KEYBOARD: u8 = 33;
pub const VEC_COM1: u8 = 36;
/// PS/2 mouse (IRQ 12).
pub const VEC_MOUSE: u8 = 44;
/// IPI: glöm mappningar ur TLB (se `smp::tlb_shootdown`).
pub const VEC_TLB: u8 = 0xF0;
/// IPI: a thread this core may run became ready while the core was idle
/// (see `sched::wake`). The handler only reschedules.
pub const VEC_RESCHED: u8 = 0xF1;
pub const VEC_SPURIOUS: u8 = 0xFF;

macro_rules! stub {
    ($n:literal) => {
        concat!("irq", stringify!($n), ":\n push ", stringify!($n), "\n jmp irq_common\n")
    };
}

global_asm!(
    ".section .entry.text,\"ax\"",
    stub!(32), stub!(33), stub!(34), stub!(35), stub!(36), stub!(37), stub!(38), stub!(39),
    stub!(40), stub!(41), stub!(42), stub!(43), stub!(44), stub!(45), stub!(46), stub!(47),
    stub!(64), stub!(65), stub!(66), stub!(67), stub!(68), stub!(69), stub!(70), stub!(71),
    stub!(72), stub!(73), stub!(74), stub!(75),
    stub!(240), stub!(241), stub!(255),
    "irq_common:",
    // Från användarläge (CS på stacken har RPL 3): byt till kärnans GS-bas.
    // Hårdvaruavbrott kan inte komma i systemanropets fönster runt `swapgs`
    // (avbrotten är avstängda där), så CS räcker här. `lfence` mot
    // spekulation förbi grenen med fel GS (CVE-2019-1125).
    "test byte ptr [rsp + 16], 3",
    "jz 3f",
    "swapgs",
    "lfence",
    "cmp qword ptr gs:[{kernel_cr3}], 0",
    "je 3f",
    // Isolated page tables (`isolation`): this is the program's root and the
    // CPU's entry stack. Load the kernel's root and move what is on the stack
    // to the thread's kernel stack, with no register but rsp before that.
    "mov rsp, gs:[{kernel_cr3}]",
    "mov cr3, rsp",
    "mov rsp, gs:[{kernel_rsp}]",
    "sub rsp, 48",
    "push rax",
    "push rcx",
    "mov rcx, gs:[{entry_stack}]",
    "mov rax, [rcx - 48]", "mov [rsp + 16], rax",
    "mov rax, [rcx - 40]", "mov [rsp + 24], rax",
    "mov rax, [rcx - 32]", "mov [rsp + 32], rax",
    "mov rax, [rcx - 24]", "mov [rsp + 40], rax",
    "mov rax, [rcx - 16]", "mov [rsp + 48], rax",
    "mov rax, [rcx - 8]", "mov [rsp + 56], rax",
    "pop rcx",
    "pop rax",
    "3: lfence",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, [rsp + 15*8]",
    "mov rsi, [rsp + 17*8]",
    "mov rbp, rsp",
    "and rsp, -16",
    "call {dispatch}",
    "mov rsp, rbp",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "add rsp, 8",
    // The one way back to what was interrupted, also after a page fault
    // (`isr14`): all registers restored, only the `iretq` frame left.
    ".global toren_irq_return",
    ".hidden toren_irq_return",
    "toren_irq_return:",
    // Tillbaka till användarläge: användarens GS-bas igen. Avbrotten är
    // avstängda ända till `iretq`.
    "test byte ptr [rsp + 8], 3",
    "jz 4f",
    "cmp qword ptr gs:[{kernel_cr3}], 0",
    "jne toren_isolated_iret",
    "cmp byte ptr gs:[{clear_buffers}], 0",
    "je 5f",
    "verw word ptr [rip + {verw_selector}]",
    "5: swapgs",
    "4:",
    // Global (and hidden) so `user::bad_user_iret` can recognize a fault on
    // the return to ring 3 (DOS-204).
    ".global toren_irq_return_iret",
    ".hidden toren_irq_return_iret",
    "toren_irq_return_iret:",
    "iretq",
    ".section .data.rel.ro,\"aw\"",
    ".balign 8",
    // Global (and hidden) so Rust code in any codegen unit can link to it (DOS-189).
    ".global irq_table",
    ".hidden irq_table",
    "irq_table:",
    ".quad irq32, irq33, irq34, irq35, irq36, irq37, irq38, irq39",
    ".quad irq40, irq41, irq42, irq43, irq44, irq45, irq46, irq47",
    ".quad irq240, irq241, irq255",
    ".quad irq64, irq65, irq66, irq67, irq68, irq69, irq70, irq71",
    ".quad irq72, irq73, irq74, irq75",
    ".section .text",
    clear_buffers = const super::smp::PERCPU_CLEAR_USER_BUFFERS,
    verw_selector = sym super::cpu::VERW_SELECTOR,
    dispatch = sym dispatch,
    kernel_cr3 = const super::smp::PERCPU_KERNEL_CR3,
    kernel_rsp = const super::smp::PERCPU_KERNEL_RSP,
    entry_stack = const super::smp::PERCPU_ENTRY_STACK,
);

unsafe extern "C" {
    static irq_table: [u64; 31];
}

pub fn install() {
    for i in 0..16 {
        idt::set_gate(32 + i as u8, unsafe { irq_table[i] }, 0);
    }
    idt::set_gate(VEC_TLB, unsafe { irq_table[16] }, 0);
    idt::set_gate(VEC_RESCHED, unsafe { irq_table[17] }, 0);
    idt::set_gate(VEC_SPURIOUS, unsafe { irq_table[18] }, 0);
    for vector in super::pci_irq::FIRST..=super::pci_irq::LAST {
        let index = 19 + (vector - super::pci_irq::FIRST) as usize;
        idt::set_gate(vector, unsafe { irq_table[index] }, 0);
    }
    for vector in super::irq_line::FIRST..=super::irq_line::LAST {
        let index = 27 + (vector - super::irq_line::FIRST) as usize;
        idt::set_gate(vector, unsafe { irq_table[index] }, 0);
    }
}

extern "C" fn dispatch(vector: u64, cs: u64) {
    if cs & 3 == 3 {
        super::user::count_user_irq();
    }
    dispatch_acknowledged(vector as u8);
    // Schedule after EOI so the next timer interrupt can reach the selected thread.
    #[cfg(feature = "hypervisor")]
    let deferred = GUEST_IRQ_POLL.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "hypervisor"))]
    let deferred = false;
    if !deferred {
        schedule_after(vector as u8);
    }
    // After an interrupt from userspace, exit on this kernel stack if another
    // thread has terminated the process.
    if cs & 3 == 3 {
        crate::process::check_killed();
    }
}

/// The part of an interrupt that may switch threads, after EOI.
pub(super) fn schedule_after(vector: u8) {
    match vector {
        VEC_TIMER => crate::sched::on_timer(),
        VEC_RESCHED => crate::sched::on_resched(),
        VEC_TLB | VEC_SPURIOUS => {}
        _ => crate::sched::on_device_interrupt(),
    }
}

/// Handle an acknowledged interrupt and signal end of interrupt to the APIC.
pub(super) fn dispatch_acknowledged(vector: u8) {
    use super::smp::{self, count_irq};
    match vector {
        VEC_TIMER => {
            apic::sample_timer_latency();
            // Every core schedules and wakes sleepers; time itself comes from the
            // TSC, so no core's interrupt has to run for it to pass (DOS-222).
            count_irq(smp::IRQ_TIMER);
        }
        // The mouse shares the i8042 (and its counter) with the keyboard.
        VEC_KEYBOARD | VEC_MOUSE => {
            count_irq(smp::IRQ_KEYBOARD);
            keyboard::irq();
            crate::input::wake_pump();
        }
        VEC_COM1 => {
            count_irq(smp::IRQ_COM1);
            serial::irq();
            crate::input::wake_pump();
        }
        VEC_TLB => {
            count_irq(smp::IRQ_TLB);
            smp::poll()
        }
        VEC_RESCHED => count_irq(smp::IRQ_RESCHED),
        super::pci_irq::FIRST..=super::pci_irq::LAST => super::pci_irq::dispatch(vector),
        super::irq_line::FIRST..=super::irq_line::LAST => super::irq_line::dispatch(vector),
        // Falska avbrott (från APIC eller den avstängda gamla PIC:en): ingen EOI.
        VEC_SPURIOUS | 39 | 47 => {
            count_irq(smp::IRQ_SPURIOUS);
            return;
        }
        _ => {}
    }
    apic::eoi();
}

#[cfg(feature = "hypervisor")]
static GUEST_IRQ_POLL: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "hypervisor")]
pub(super) fn poll_virtual_guest_irq() {
    use core::sync::atomic::Ordering;

    GUEST_IRQ_POLL.store(true, Ordering::Relaxed);
    // SAFETY: The internal test runs on the only active CPU. SVM has restored
    // host state. The handler acknowledges the interrupt without scheduling
    // another thread, and interrupts are disabled again before returning.
    unsafe { core::arch::asm!("sti", "nop", "cli", options(nostack, preserves_flags)) };
    GUEST_IRQ_POLL.store(false, Ordering::Relaxed);
}
