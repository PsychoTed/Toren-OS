//! Avbrottstabell (IDT) för CPU-undantag 0–31.
//!
//! Utan den här skulle ett enda fel (t.ex. division med noll eller en felaktig
//! pekare) få processorn att trippelfela och starta om tyst. Nu får vi i
//! stället en tydlig felskärm med register och adress. Undantag i
//! användarläge avslutar processen i stället (`crate::process::user_fault`).

use core::arch::global_asm;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Entry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    attributes: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl Entry {
    const EMPTY: Entry = Entry { offset_low: 0, selector: 0, ist: 0, attributes: 0, offset_mid: 0, offset_high: 0, reserved: 0 };
}

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// On a page of its own: a program's page tables have it too (`isolation`).
#[repr(C, align(4096))]
struct Table([Entry; 256]);
const _: () = assert!(size_of::<Table>() == 4096);

static mut IDT: Table = Table([Entry::EMPTY; 256]);

/// The table's page, for `paging::expose`.
pub(super) fn page() -> u64 {
    &raw const IDT as u64
}

/// Registren som stubben i assembler sparar på stacken, i minnesordning.
#[repr(C)]
pub struct Frame {
    pub r15: u64, pub r14: u64, pub r13: u64, pub r12: u64,
    pub r11: u64, pub r10: u64, pub r9: u64, pub r8: u64,
    pub rbp: u64, pub rdi: u64, pub rsi: u64, pub rdx: u64,
    pub rcx: u64, pub rbx: u64, pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64, pub cs: u64, pub rflags: u64, pub rsp: u64, pub ss: u64,
}

// Undantag som CPU:n själv lägger en felkod på stacken för.
macro_rules! isr {
    (noerr $n:literal) => {
        concat!("isr", stringify!($n), ":\n push 0\n push ", stringify!($n), "\n jmp isr_common\n")
    };
    (err $n:literal) => {
        concat!("isr", stringify!($n), ":\n push ", stringify!($n), "\n jmp isr_common\n")
    };
}

global_asm!(
    ".section .entry.text,\"ax\"",
    isr!(noerr 0), isr!(noerr 1), isr!(noerr 2), isr!(noerr 3),
    isr!(noerr 4), isr!(noerr 5), isr!(noerr 6), isr!(noerr 7),
    isr!(err 8), isr!(noerr 9), isr!(err 10), isr!(err 11),
    isr!(err 12), isr!(err 13), isr!(err 14), isr!(noerr 15),
    isr!(noerr 16), isr!(err 17), isr!(noerr 18), isr!(noerr 19),
    isr!(noerr 20), isr!(err 21), isr!(noerr 22), isr!(noerr 23),
    isr!(noerr 24), isr!(noerr 25), isr!(noerr 26), isr!(noerr 27),
    isr!(noerr 28), isr!(err 29), isr!(err 30), isr!(noerr 31),
    // From a program, with the vector, the error code and the `iretq` frame on
    // the stack: every exception but the three with an IST stack, and every
    // interrupt (`irq_common`). CS is enough here to choose the GS base: in the
    // windows around `swapgs` CS is the kernel's and interrupts are off.
    // Global (and hidden) for `irq`, whose code can be in another unit.
    ".global toren_from_user",
    ".hidden toren_from_user",
    "toren_from_user:",
    "swapgs",
    // Against speculation with the wrong GS (CVE-2019-1125), as below.
    "lfence",
    "cmp qword ptr gs:[{kernel_cr3}], 0",
    "je 4f",
    // Isolated page tables (`isolation`): this is the program's root and the
    // CPU's entry stack. Load the kernel's root and move what is on the stack
    // to the thread's kernel stack, with no register but rsp before that.
    "mov rsp, gs:[{kernel_cr3}]",
    "mov cr3, rsp",
    "mov rsp, gs:[{kernel_rsp}]",
    "sub rsp, 56",
    "push rax",
    "push rcx",
    "mov rcx, gs:[{entry_stack}]",
    "mov rax, [rcx - 56]", "mov [rsp + 16], rax",
    "mov rax, [rcx - 48]", "mov [rsp + 24], rax",
    "mov rax, [rcx - 40]", "mov [rsp + 32], rax",
    "mov rax, [rcx - 32]", "mov [rsp + 40], rax",
    "mov rax, [rcx - 24]", "mov [rsp + 48], rax",
    "mov rax, [rcx - 16]", "mov [rsp + 56], rax",
    "mov rax, [rcx - 8]", "mov [rsp + 64], rax",
    "pop rcx",
    "pop rax",
    "4: lfence",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    // From here on no branch follows what the program has taught the CPU (`cpu::KernelBranches`).
    "movzx eax, byte ptr gs:[{at_entry}]",
    "test eax, eax",
    "je 8f",
    "cmp eax, {entry_ibrs}",
    "jne 9f",
    "mov ecx, {spec_ctrl}",
    "mov eax, 1",
    "xor edx, edx",
    "wrmsr",
    "jmp 8f",
    "9:",
    super::cpu::entry_barrier!(),
    // Also when the branches above were guessed wrong.
    "8: lfence",
    "mov rdi, rsp",
    "mov rbp, rsp",
    "and rsp, -16",
    "call {from_user}",
    "mov rsp, rbp",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    // The vector and the error code.
    "add rsp, 16",
    "jmp toren_irq_return",
    "isr_common:",
    "test byte ptr [rsp + 24], 3",
    "jz 5f",
    "cmp qword ptr [rsp], 2",
    "je 5f",
    "cmp qword ptr [rsp], 8",
    "je 5f",
    "cmp qword ptr [rsp], 18",
    "jne toren_from_user",
    // From the kernel, or on an IST stack.
    "5:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    // GS-basen: kom undantaget i användarläge, eller i systemanropets
    // ingång/utgång innan/efter `swapgs`, pekar GS på användarens bas. Titta
    // på själva basen i stället för på CS (som inte räcker i fönstret runt
    // `swapgs`): kärnans per-CPU-data ligger i övre halvan, användarens bas
    // aldrig. Undantagshanteraren återvänder aldrig hit, så ingen `swapgs`
    // tillbaka behövs.
    "mov ecx, 0xC0000101",
    "rdmsr",
    "test edx, edx",
    "js 3f",
    "swapgs",
    // Spekulativ körning förbi grenen ovan med fel GS (CVE-2019-1125):
    // `lfence` på båda vägarna.
    "3: lfence",
    // Isolated page tables: whichever root this came in on, the kernel's now.
    // On the entry stack (the way out faulted, `user::bad_user_iret`), move
    // the frame to the thread's kernel stack, which is empty then: the handler
    // may switch threads.
    "mov rax, gs:[{kernel_cr3}]",
    "test rax, rax",
    "jz 7f",
    "mov cr3, rax",
    "mov rax, gs:[{entry_stack}]",
    "dec rax",
    "xor rax, rsp",
    "test rax, -4096",
    "jnz 7f",
    "mov rsi, rsp",
    "mov rsp, gs:[{kernel_rsp}]",
    "sub rsp, {frame_size}",
    "mov rdi, rsp",
    "mov ecx, {frame_size} / 8",
    "rep movsq",
    "7:",
    "mov rdi, rsp",
    "and rsp, -16",
    "call {handler}",
    "2: hlt",
    "jmp 2b",
    // The table holds absolute addresses that Limine relocates for KASLR, so
    // it lives in .data.rel.ro, not .rodata; paging::init maps that range
    // read-only once relocation is done (DOS-188).
    ".section .data.rel.ro,\"aw\"",
    ".balign 8",
    // Global (and hidden) so Rust code in any codegen unit can link to it (DOS-189).
    ".global isr_table",
    ".hidden isr_table",
    "isr_table:",
    ".quad isr0, isr1, isr2, isr3, isr4, isr5, isr6, isr7",
    ".quad isr8, isr9, isr10, isr11, isr12, isr13, isr14, isr15",
    ".quad isr16, isr17, isr18, isr19, isr20, isr21, isr22, isr23",
    ".quad isr24, isr25, isr26, isr27, isr28, isr29, isr30, isr31",
    ".section .text",
    handler = sym crate::panic::exception,
    frame_size = const size_of::<Frame>(),
    kernel_cr3 = const super::smp::PERCPU_KERNEL_CR3,
    kernel_rsp = const super::smp::PERCPU_KERNEL_RSP,
    entry_stack = const super::smp::PERCPU_ENTRY_STACK,
    from_user = sym from_user,
    at_entry = const super::smp::PERCPU_AT_ENTRY,
    entry_ibrs = const super::cpu::ENTRY_IBRS,
    spec_ctrl = const super::cpu::IA32_SPEC_CTRL,
);

/// An exception or an interrupt that came while a program ran, with interrupts off. Returns if the
/// thread can go on, with the registers that are in the frame then.
extern "C" fn from_user(f: &mut Frame) {
    if f.vector >= 32 {
        super::irq::dispatch(f.vector, true);
        crate::upcall::on_interrupt(f);
    } else {
        let fault = crate::panic::user_fault(f);
        if !fills_page(f, &fault) && !crate::upcall::on_fault(f, fault) {
            crate::process::user_fault(fault);
            // There is no process, so it is the kernel's fault.
            crate::panic::exception(f)
        }
    }
    // Another thread may have ended the process: leave on this kernel stack.
    crate::process::check_killed();
}

/// Whether the fault was the first touch of a page, or the first write to one that was shared
/// (`AddressSpace::copy`), and the program may go on.
fn fills_page(f: &Frame, fault: &crate::process::UserFault) -> bool {
    const PRESENT: u64 = 1 << 0;
    const WRITE: u64 = 1 << 1;
    const USER: u64 = 1 << 2;
    const FETCH: u64 = 1 << 4;
    // For a page that is there, only a write can be allowed after all. Any other bit is a broken entry.
    let present = f.error & (PRESENT | WRITE) == PRESENT | WRITE;
    if f.vector != 14 || f.error & !(WRITE | FETCH) != USER | u64::from(present) {
        return false;
    }
    let (Some((address, _)), Some(p)) = (fault.address, crate::sched::current_process()) else { return false };
    p.space().touch(address, f.error & WRITE != 0, f.error & FETCH != 0)
}

unsafe extern "C" {
    static isr_table: [u64; 32];
}

/// Sätt en post i tabellen. `ist` = 0 betyder vanlig stack, 1–7 en IST-stack.
pub fn set_gate(vector: u8, addr: u64, ist: u8) {
    unsafe {
        (*core::ptr::addr_of_mut!(IDT)).0[vector as usize] = Entry {
            offset_low: addr as u16,
            selector: super::gdt::KERNEL_CS,
            ist,
            attributes: 0x8E, // närvarande, ring 0, interrupt gate (stänger av avbrott)
            offset_mid: (addr >> 16) as u16,
            offset_high: (addr >> 32) as u32,
            reserved: 0,
        };
    }
}

/// Låt dubbelfel (8), NMI (2) och maskinkontroll (18) köras på egna
/// IST-stackar (se `gdt`). Alla kärnor delar IDT:n; stackarna är per kärna.
pub fn use_ist() {
    use super::gdt::{IST_DOUBLE_FAULT, IST_MACHINE_CHECK, IST_NMI};
    // SAFETY: tabellen fylls i av assemblern och relokeras av Limine.
    unsafe {
        set_gate(8, isr_table[8], IST_DOUBLE_FAULT);
        set_gate(2, isr_table[2], IST_NMI);
        set_gate(18, isr_table[18], IST_MACHINE_CHECK);
    }
}

/// IST-platsen för en vektor (för självtestet).
#[cfg(feature = "selftest")]
pub fn gate_ist(vector: u8) -> u8 {
    // SAFETY: läsning av en post; tabellen ändras bara vid start.
    unsafe { (*core::ptr::addr_of!(IDT)).0[vector as usize].ist }
}

pub fn init() {
    for i in 0..32 {
        set_gate(i as u8, unsafe { isr_table[i] }, 0);
    }
    load();
}

/// Ladda tabellen på den här kärnan (alla kärnor delar samma tabell).
pub fn load() {
    unsafe {
        let idt = &(*core::ptr::addr_of!(IDT)).0;
        let ptr = Pointer { limit: (core::mem::size_of::<[Entry; 256]>() - 1) as u16, base: idt.as_ptr() as u64 };
        core::arch::asm!("lidt [{}]", in(reg) &ptr, options(readonly, nostack, preserves_flags));
    }
}

pub fn read_cr2() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}
