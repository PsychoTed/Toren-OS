//! Page table isolation against Meltdown (CVE-2017-5754, DOS-247).
//!
//! On Intel CPUs without `RDCL_NO`, a program can read memory that is mapped
//! for the kernel only, through a transient load: the U bit stops the
//! instruction, not the data on its way. The only defence in software is not
//! to have the memory mapped while a program runs. So on those CPUs, and only
//! there, every process has two roots side by side:
//!
//! - **the kernel's**: everything, as on other CPUs. The user half is marked
//!   NX at the top level, so a way out that forgot to switch roots faults on
//!   the program's first instruction instead of running unprotected.
//! - **the program's** (`USER_ROOT_OFFSET` above it): the same user half (the
//!   tables below the root are shared) and, of the kernel, only what the CPU
//!   and the entry code touch before the switch: the entry code
//!   (`.entry.text`), the IDT, the per-CPU table, and per CPU a page with GDT,
//!   TSS and entry stack and the top page of each IST stack. None of it holds
//!   anything of another program's but the interrupted `rip`, `rsp` and flags.
//!   It does tell where the kernel is (KASLR), as in Linux.
//!
//! **The way in.** The CPU changes to the CPU's entry stack (or an IST stack).
//! The stubs load the kernel's root and move the frame to the thread's kernel
//! stack before they save a register: `rsp` is the only scratch register they
//! need, so no register of a program is ever left where the next can read it.
//! **The way out** (`toren_isolated_iret`, and `sysret` in `user`) goes back
//! the same way. Interrupts are off throughout; NMI, #MC and #DF have their
//! own stacks, find the roots themselves, and never return.
//!
//! **No global pages.** An entry with G survives the root switch in the TLB,
//! where Meltdown would find it. CR4.PGE stays off, which disables them all.
//!
//! **PCID**, where the CPU has it: the kernel's root runs as PCID 0 and the
//! program's as PCID 1, and the switches keep both TLB contents. Whoever
//! changes the user half (`forget_user`) or the process (`prepare`) asks for
//! PCID 1 to be flushed at the CPU's next way out. A CPU without PCID flushes
//! everything at each switch by itself.
//!
//! The decision is made once, on the boot CPU, before the first process.

use super::cpu;
use super::smp::{self, this_cpu};
use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, Ordering};

/// The program's root is the page after the kernel's: one block of two pages.
pub const USER_ROOT_OFFSET: u64 = 4096;
const USER_PCID: u64 = 1;
/// In a value for CR3, with CR4.PCIDE on: keep the PCID's TLB entries.
const NO_FLUSH: u64 = 1 << 63;

static ON: AtomicBool = AtomicBool::new(false);
static PCID: AtomicBool = AtomicBool::new(false);

/// Do programs run on page tables of their own, without the kernel?
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Are the two roots told apart in the TLB?
pub fn pcid() -> bool {
    PCID.load(Ordering::Relaxed)
}

/// Decide for the whole system. The boot CPU, before it sets CR4 and before
/// any other CPU or process exists.
pub fn decide() {
    let affected = cpu::meltdown();
    PCID.store(affected && cpu::has_pcid(), Ordering::Relaxed);
    ON.store(affected, Ordering::Relaxed);
}

/// This CPU's part, once it has its entry stack and runs on the kernel's root.
pub fn init_cpu(entry_stack: u64) {
    let local = this_cpu();
    local.entry_stack.store(entry_stack, Ordering::Relaxed);
    if on() {
        prepare(super::paging::root_phys());
    }
}

/// `root` is about to be loaded on this CPU: what the entry code changes
/// between from now on. Interrupts off.
pub fn prepare(root: u64) {
    if !on() {
        return;
    }
    let keep = if pcid() { NO_FLUSH } else { 0 };
    // The kernel's own root has no program and no root beside it.
    let user = if root == super::paging::root_phys() {
        0
    } else {
        (root + USER_ROOT_OFFSET) | if pcid() { USER_PCID } else { 0 } | keep
    };
    let local = this_cpu();
    local.user_cr3.store(user, Ordering::Relaxed);
    local.flush_user.store(true, Ordering::Relaxed);
    local.kernel_cr3.store(root | keep, Ordering::Relaxed);
}

/// A mapping in the user half is gone or changed: `invlpg` has reached the
/// kernel's PCID only, so this CPU flushes the program's on its way out.
/// Interrupts off.
pub fn forget_user() {
    this_cpu().flush_user.store(true, Ordering::Relaxed);
}

/// Self-test: what of the kernel a program's page tables should have, as
/// `paging::exposed` lists it.
#[cfg(feature = "selftest")]
pub fn expected_pages() -> alloc::vec::Vec<(u64, bool, bool)> {
    let mut pages = alloc::vec::Vec::new();
    let mut add = |start: u64, end: u64, write: bool, exec: bool| {
        pages.extend((start..end).step_by(4096).map(|page| (page, write, exec)));
    };
    let (start, end) = super::paging::entry_text();
    add(start, end, false, true);
    let idt = super::idt::page();
    add(idt, idt + 4096, true, false);
    let (start, end) = smp::percpu_range();
    add(start, end, true, false);
    for (cpu, _) in smp::cpus() {
        for top in super::gdt::ist_tops(cpu).into_iter().flatten().chain([smp::entry_stack(cpu)]) {
            add(top - 4096, top, true, false);
        }
    }
    pages
}

global_asm!(
    ".section .entry.text,\"ax\"",
    // The `iretq` to a program. rsp = its five-word frame on the thread's
    // kernel stack; every other register is already the program's, GS the
    // kernel's, interrupts off.
    ".global toren_isolated_iret",
    ".hidden toren_isolated_iret",
    "toren_isolated_iret:",
    "push rax",
    "push rcx",
    // The program's own guesses may be as fast as they can again (`cpu::KernelBranches`).
    "cmp byte ptr gs:[{at_entry}], {entry_ibrs}",
    "jne 4f",
    "push rdx",
    "mov eax, gs:[{spec_program}]",
    "xor edx, edx",
    "mov ecx, {spec_ctrl}",
    "wrmsr",
    "pop rdx",
    "4:",
    "mov rcx, gs:[{entry_stack}]",
    "mov rax, [rsp + 16]", "mov [rcx - 40], rax",
    "mov rax, [rsp + 24]", "mov [rcx - 32], rax",
    "mov rax, [rsp + 32]", "mov [rcx - 24], rax",
    "mov rax, [rsp + 40]", "mov [rcx - 16], rax",
    "mov rax, [rsp + 48]", "mov [rcx - 8], rax",
    "pop rcx",
    "pop rax",
    "cmp byte ptr gs:[{clear_buffers}], 0",
    "je 2f",
    "verw word ptr [rip + {verw_selector}]",
    "2: mov rsp, gs:[{user_cr3}]",
    "cmp byte ptr gs:[{flush_user}], 0",
    "je 3f",
    "btr rsp, 63",
    "mov byte ptr gs:[{flush_user}], 0",
    "3: mov cr3, rsp",
    "mov rsp, gs:[{entry_stack}]",
    "lea rsp, [rsp - 40]",
    "swapgs",
    // Global (and hidden) so `user::bad_user_iret` can recognize a fault here.
    ".global toren_isolated_iret_iret",
    ".hidden toren_isolated_iret_iret",
    "toren_isolated_iret_iret:",
    "iretq",
    ".section .text",
    entry_stack = const smp::PERCPU_ENTRY_STACK,
    at_entry = const smp::PERCPU_AT_ENTRY,
    entry_ibrs = const cpu::ENTRY_IBRS,
    spec_program = const smp::PERCPU_SPEC_PROGRAM,
    spec_ctrl = const cpu::IA32_SPEC_CTRL,
    user_cr3 = const smp::PERCPU_USER_CR3,
    flush_user = const smp::PERCPU_FLUSH_USER,
    clear_buffers = const smp::PERCPU_CLEAR_USER_BUFFERS,
    verw_selector = sym cpu::VERW_SELECTOR,
);
