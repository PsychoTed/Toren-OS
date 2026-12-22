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

static mut IDT: [Entry; 256] = [Entry::EMPTY; 256];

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
    ".section .text",
    isr!(noerr 0), isr!(noerr 1), isr!(noerr 2), isr!(noerr 3),
    isr!(noerr 4), isr!(noerr 5), isr!(noerr 6), isr!(noerr 7),
    isr!(err 8), isr!(noerr 9), isr!(err 10), isr!(err 11),
    isr!(err 12), isr!(err 13), isr!(noerr 15),
    isr!(noerr 16), isr!(err 17), isr!(noerr 18), isr!(noerr 19),
    isr!(noerr 20), isr!(err 21), isr!(noerr 22), isr!(noerr 23),
    isr!(noerr 24), isr!(noerr 25), isr!(noerr 26), isr!(noerr 27),
    isr!(noerr 28), isr!(err 29), isr!(err 30), isr!(noerr 31),
    // A page fault. From ring 3 it may be the first touch of a page
    // (`page_fault`), and then the program goes on: the same way in and out
    // as an interrupt (`irq_common`), where CS is enough to choose the GS
    // base. From ring 0 it never is.
    "isr14:",
    "test byte ptr [rsp + 16], 3",
    "jnz 6f",
    "push 14",
    "jmp isr_common",
    "6: swapgs",
    // CVE-2019-1125, as below.
    "lfence",
    "push 14",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    "mov rdi, rsp",
    "mov rbp, rsp",
    "and rsp, -16",
    "call {page_fault}",
    "mov rsp, rbp",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    // The vector and the error code.
    "add rsp, 16",
    "cmp byte ptr gs:[{clear_buffers}], 0",
    "je 7f",
    "verw word ptr [rip + {verw_selector}]",
    "7: swapgs",
    // The `iretq` that `user::bad_user_iret` knows.
    "jmp toren_irq_return_iret",
    "isr_common:",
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
    page_fault = sym page_fault,
    clear_buffers = const super::smp::PERCPU_CLEAR_USER_BUFFERS,
    verw_selector = sym super::cpu::VERW_SELECTOR,
);

/// A page fault in ring 3, with interrupts off. Returns only if the program
/// can go on, and repeat the instruction.
extern "C" fn page_fault(f: &Frame) {
    const WRITE: u64 = 1 << 1;
    const USER: u64 = 1 << 2;
    // Any other bit is a page that is there, a broken entry, or code: these
    // pages are never executable.
    if f.error & !WRITE == USER
        && let Some(p) = crate::sched::current_process()
        && p.space().touch(read_cr2(), f.error & WRITE != 0)
    {
        drop(p);
        // As after an interrupt: another thread may have ended the process.
        crate::process::check_killed();
        return;
    }
    crate::panic::exception(f)
}

unsafe extern "C" {
    static isr_table: [u64; 32];
}

/// Sätt en post i tabellen. `ist` = 0 betyder vanlig stack, 1–7 en IST-stack.
pub fn set_gate(vector: u8, addr: u64, ist: u8) {
    unsafe {
        (*core::ptr::addr_of_mut!(IDT))[vector as usize] = Entry {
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
    unsafe { (*core::ptr::addr_of!(IDT))[vector as usize].ist }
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
        let idt = &*core::ptr::addr_of!(IDT);
        let ptr = Pointer { limit: (core::mem::size_of::<[Entry; 256]>() - 1) as u16, base: idt.as_ptr() as u64 };
        core::arch::asm!("lidt [{}]", in(reg) &ptr, options(readonly, nostack, preserves_flags));
    }
}

pub fn read_cr2() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}
