//! Självtester för användarläge (0.4 steg 2): små program i assembler som
//! kopieras in i egna adressrymder och körs i ring 3.
//!
//! Programmen ligger i `.rodata` (de körs aldrig där, bara kopieras) och är
//! positionsoberoende. De anropar kärnan enligt docs/ABI.md.

use crate::process::{self, ExitStatus, Segment};
use crate::mm::{MapFlags, PAGE_SIZE};

#[cfg(target_arch = "x86_64")]
pub mod compat;
pub mod fpu;

/// Antal fel i användarläge som självtesten framkallat med flit (testläget
/// kräver exakt så många `USER_FAULT` i händelseloggen).
static EXPECTED_FAULTS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn expected_user_faults() -> u64 {
    EXPECTED_FAULTS.load(core::sync::atomic::Ordering::Relaxed)
}

/// User-mode faults seen so far (`quiet_fault`).
static SEEN_FAULTS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Called for every user-mode fault: true while it is one the self-test
/// announced, so the kernel keeps its console line out of the test output
/// (`selftest --json`). Each announcement covers one fault.
pub fn quiet_fault() -> bool {
    use core::sync::atomic::Ordering;
    let seen = SEEN_FAULTS.fetch_add(1, Ordering::Relaxed);
    if LOUD_FAULTS.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_ok() {
        return false;
    }
    seen < EXPECTED_FAULTS.load(Ordering::Relaxed)
}

/// Announced faults whose console line is part of the test (DOS-202).
static LOUD_FAULTS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Like `expect_user_fault`, but the fault keeps its console line: the
/// crash report test checks that line in the log.
pub fn expect_loud_user_fault() {
    use core::sync::atomic::Ordering;
    EXPECTED_FAULTS.fetch_add(1, Ordering::Relaxed);
    LOUD_FAULTS.fetch_add(1, Ordering::Relaxed);
}

/// Panics in programs that the self-test provoked, as `EXPECTED_FAULTS`.
static EXPECTED_PANICS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn expected_user_panics() -> u64 {
    EXPECTED_PANICS.load(core::sync::atomic::Ordering::Relaxed)
}

/// A self-test is about to make one program panic.
pub fn expect_user_panic() {
    EXPECTED_PANICS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

/// A self-test elsewhere is about to provoke one fault in user mode.
pub fn expect_user_fault() {
    EXPECTED_FAULTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

/// The last page fault that ended a program: the address and why (`process::user_fault`).
pub static LAST_FAULT: crate::sync::Mutex<Option<(u64, &'static str)>> = crate::sync::Mutex::new(None);

/// Där testprogrammen läggs i sin adressrymd.
const CODE: u64 = 0x40_0000;

// The same programs for aarch64, and that of `fpu`.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    include_str!("usertest/aarch64.s"),
    expected_abi = const ((crate::syscall::ABI_MAJOR << 32) | crate::syscall::ABI_MINOR),
    budget = const crate::cap::BUDGET,
);

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    // exit42: yield five times, check the preserved registers and ABI
    // version, then exit with 42 (1 on failure).
    ".global toren_ut_exit42_start",
    "toren_ut_exit42_start:",
    "movabs rbx, 0x1111222233334444",
    "movabs r12, 0x5555666677778888",
    "movabs r15, 0x9999aaaabbbbcccc",
    "mov rbp, rsp",
    "mov r13d, 5",
    "2:",
    "push r13",
    "mov eax, 2",
    "syscall",
    "pop r13",
    "test rax, rax",
    "jnz 3f",
    "dec r13d",
    "jnz 2b",
    "xor eax, eax",
    "syscall",
    "test rax, rax",
    "jnz 3f",
    "movabs rax, {expected_abi}",
    "cmp rdx, rax",
    "jne 3f",
    "movabs rax, 0x1111222233334444",
    "cmp rbx, rax",
    "jne 3f",
    "movabs rax, 0x5555666677778888",
    "cmp r12, rax",
    "jne 3f",
    "movabs rax, 0x9999aaaabbbbcccc",
    "cmp r15, rax",
    "jne 3f",
    "cmp rbp, rsp",
    "jne 3f",
    // Okänt anrop: NOT_SUPPORTED (9).
    "mov eax, 0xFFFF",
    "syscall",
    "cmp rax, 9",
    "jne 3f",
    "mov edi, 42",
    "mov eax, 1",
    "syscall",
    "ud2",
    "3:",
    "mov edi, 1",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global toren_ut_exit42_end",
    "toren_ut_exit42_end:",
    // spin: räknar ner länge utan systemanrop (timern måste avbryta i ring 3).
    ".global toren_ut_spin_start",
    "toren_ut_spin_start:",
    "mov ecx, 40000000",
    "2: dec ecx",
    "jnz 2b",
    "mov edi, 7",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global toren_ut_spin_end",
    "toren_ut_spin_end:",
    // Fel som ska avsluta programmet, inte kärnan.
    ".global toren_ut_hlt", "toren_ut_hlt: hlt",
    ".global toren_ut_cli", "toren_ut_cli: cli",
    ".global toren_ut_in", "toren_ut_in: in al, 0x60",
    ".global toren_ut_int", "toren_ut_int: int 0x20",
    ".global toren_ut_ud", "toren_ut_ud: ud2",
    ".global toren_ut_kread",
    "toren_ut_kread: movabs rax, 0xffffffff80000000",
    "mov rax, [rax]",
    ".global toren_ut_wcode",
    "toren_ut_wcode: lea rax, [rip]",
    "mov byte ptr [rax], 0",
    // Skriv `ud2` på stacken och hoppa dit: stacken är inte körbar (NX).
    ".global toren_ut_xstack",
    "toren_ut_xstack: sub rsp, 16",
    "mov word ptr [rsp], 0x0b0f",
    "jmp rsp",
    // DOS-233: AVX (`vxorps ymm0, ymm0, ymm0`) and `xgetbv`, which can be off, AVX-512 (`vpxord zmm0, zmm0, zmm0`), which is,
    // and `xsetbv`, which is the kernel's. An unmasked x87 exception (1/0, raised by the `fwait`).
    ".global toren_ut_avx", "toren_ut_avx: .byte 0xC5, 0xFC, 0x57, 0xC0",
    ".global toren_ut_xgetbv", "toren_ut_xgetbv: xor ecx, ecx", "xgetbv",
    ".global toren_ut_avx512", "toren_ut_avx512: .byte 0x62, 0xF1, 0x7D, 0x48, 0xEF, 0xC0",
    ".global toren_ut_xsetbv", "toren_ut_xsetbv: xor ecx, ecx", "xor edx, edx", "mov eax, 7", "xsetbv",
    ".global toren_ut_mf",
    "toren_ut_mf: push 0x037B",
    "fldcw word ptr [rsp]", "fld1", "fldz", "fdivp st(1), st", "fwait",
    // The slot for 32-bit user code (0x20) is reserved but empty
    // (ADR-0017 requirement 6): the selector raises #GP.
    ".global toren_ut_cs32", "toren_ut_cs32: mov ax, 0x23",
    "mov ds, ax",
    ".global toren_ut_end",
    "toren_ut_end:",
    // threxit: tre trådar och huvudtråden väntar på samma flagga och gör
    // sedan `thread_exit` samtidigt (DOS-030). Stackar på 0x2000_0000
    // (16 sidor), flaggan på 0x3000_0000. Processen ska alltid sluta med
    // `Exited(0)`. Misslyckas en förberedelse: exit(1).
    ".global toren_ut_threxit_start",
    "toren_ut_threxit_start:",
    "mov eax, 4", "mov edi, 0x20000000", "mov esi, 65536", "mov edx, 1", "syscall", "test rax, rax", "jnz 3f",
    "mov eax, 4", "mov edi, 0x30000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 3f",
    "mov r12d, 0x20004000",
    "mov r13d, 3",
    "2:",
    "mov eax, 6", "lea rdi, [rip + 4f]", "mov rsi, r12", "xor edx, edx", "syscall", "test rax, rax", "jnz 3f",
    "add r12d, 0x4000",
    "dec r13d", "jnz 2b",
    // Ge trådarna en chans att hamna på andra kärnor och börja snurra.
    "mov r13d, 3",
    "5: mov eax, 2", "syscall", "dec r13d", "jnz 5b",
    "mov dword ptr [0x30000000], 1",
    "mov eax, 8", "syscall",
    "ud2",
    "3:",
    "mov edi, 1", "mov eax, 1", "syscall", "ud2",
    "4:",
    "pause",
    "cmp dword ptr [0x30000000], 1",
    "jne 4b",
    "mov eax, 8", "syscall",
    "ud2",
    ".global toren_ut_threxit_end",
    "toren_ut_threxit_end:",
    // rdgsbase: ska ge #UD (CR4.FSGSBASE av, DOS-029). Lyckas den avslutas
    // programmet med 0 och testet underkänns.
    ".global toren_ut_rdgsbase_start",
    "toren_ut_rdgsbase_start:",
    "rdgsbase rax",
    "xor edi, edi",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global toren_ut_rdgsbase_end",
    "toren_ut_rdgsbase_end:",
    // io: debug_write med giltig och ogiltiga pekare, clock_get. Exit 42
    // om alla svar är rätt, annars numret på första felet (10 + n).
    ".global toren_ut_io_start",
    "toren_ut_io_start:",
    "mov r15d, 11",
    "mov eax, 3", "lea rdi, [rip + 8f]", "mov esi, 6", "syscall",
    "test rax, rax", "jnz 7f", "cmp rdx, 6", "jne 7f",
    "inc r15d",
    "mov eax, 3", "movabs rdi, 0xffffffff80000000", "mov esi, 4", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "mov edi, 0x10000000", "mov esi, 4", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "xor edi, edi", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "mov rdi, -16", "mov esi, 32", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "lea rdi, [rip + 8f]", "mov esi, 0x100000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Från texten och 4000 byte framåt: nästa sida är inte mappad.
    "mov eax, 3", "lea rdi, [rip + 8f]", "mov esi, 4000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "lea rdi, [rip + 9f]", "mov esi, 2", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 7", "syscall", "test rax, rax", "jnz 7f", "test rdx, rdx", "jz 7f", "mov r12, rdx",
    "mov eax, 7", "syscall", "cmp rdx, r12", "jb 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d",
    "mov eax, 1",
    "syscall",
    "ud2",
    "8: .ascii \"hello\\n\"",
    "9: .byte 0xC3, 0x28",
    ".global toren_ut_io_end",
    "toren_ut_io_end:",
    // mem: mem_map/mem_unmap, trådar och att `exit` avslutar alla trådar.
    // Exit 42 om allt stämmer, annars 20 + steg.
    ".global toren_ut_mem_start",
    "toren_ut_mem_start:",
    "mov r15d, 21",
    // 1: två skrivbara sidor på 0x1000_0000.
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 8192", "mov edx, 1", "syscall",
    "test rax, rax", "jnz 7f", "cmp rdx, 2", "jne 7f",
    "inc r15d",
    "mov rax, 0x12345678", "mov [0x10001ff8], rax", "cmp [0x10001ff8], rax", "jne 7f",
    "inc r15d",
    // W+X, bara X, okänd flagga, ojusterad adress, för stort.
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 4096", "mov edx, 3", "syscall", "cmp rax, 10", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 4096", "mov edx, 2", "syscall", "cmp rax, 9", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 4096", "mov edx, 8", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000010", "mov esi, 4096", "mov edx, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000000", "mov rsi, 0x10000000000", "mov edx, 1", "syscall", "cmp rax, 4", "jne 7f",
    "inc r15d",
    // DOS-070: unrepresentable ranges and oversized counts return an
    // error without affecting the valid pages mapped above.
    "mov eax, 4", "mov rdi, -4096", "mov esi, 4096", "mov edx, 1", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 5", "mov edi, 0x10000000", "mov rsi, -4096", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 21", "mov rdi, -1", "syscall", "cmp rax, 4", "jne 7f",
    "mov eax, 24", "xor edi, edi", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 5", "jne 7f",
    // DOS-229: the same for the other calls that take a count or a length:
    // display_info, input_push, console_read, random_fill and sys_info.
    "mov eax, 23", "xor edi, edi", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 32", "xor edi, edi", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 39", "xor edi, edi", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 36", "mov edi, 0x10000000", "mov rsi, -1", "xor edx, edx", "xor r10d, r10d", "xor r8d, r8d", "xor r9d, r9d",
    "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 42", "xor edi, edi", "mov esi, 1", "mov edx, 0x10000000", "mov r10, -1", "xor r8d, r8d", "xor r9d, r9d",
    "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Delvis överlapp: 0x0FFF_F000 + 2 sidor krockar på andra sidan. Allt
    // eller inget: första sidan får inte finnas kvar.
    "mov eax, 4", "mov edi, 0x0FFFF000", "mov esi, 8192", "mov edx, 1", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 3", "mov edi, 0x0FFFF000", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Ta bort, och sedan är minnet borta.
    "mov eax, 5", "mov edi, 0x10000000", "mov esi, 8192", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 2", "jne 7f",
    "mov eax, 3", "mov edi, 0x10001000", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Tråd: stack på 0x2000_0000 (4 sidor), flagga på 0x2000_0000.
    "mov eax, 4", "mov edi, 0x20000000", "mov esi, 16384", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 6", "lea rdi, [rip + 5f]", "mov esi, 0x20003ff1", "mov edx, 0x20000000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 6", "lea rdi, [rip + 5f]", "mov esi, 0x20004000", "mov edx, 0x20000000", "syscall", "test rax, rax", "jnz 7f",
    // Wait for the thread at most 10 s (the clock, not a number of `yield`s:
    // a `yield` can return at once, and how many fit depends on the host's
    // load).
    "mov eax, 7", "syscall", "mov r14, rdx", "movabs rax, 10000000000", "add r14, rax",
    "2:", "cmp qword ptr [0x20000000], 0x55", "je 3f",
    "mov eax, 2", "syscall",
    "mov eax, 7", "syscall", "cmp rdx, r14", "jb 2b", "jmp 7f",
    "3:",
    "inc r15d",
    // En tråd som snurrar för evigt; `exit` måste avsluta den också.
    "mov eax, 6", "lea rdi, [rip + 6f]", "mov esi, 0x20002000", "xor edx, edx", "syscall", "test rax, rax", "jnz 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    // Trådens kod: skriv 0x55 till [rdi] och avsluta tråden.
    "5:", "mov qword ptr [rdi], 0x55", "mov eax, 8", "syscall", "ud2",
    "6:", "jmp 6b",
    ".global toren_ut_mem_end",
    "toren_ut_mem_end:",
    // dwoom: `debug_write` av 3001 byte (nollor från en ny sida) när kärnan
    // inte kan allokera bufferten ska ge NO_MEMORY (4), inte stoppa kärnan,
    // och samma anrop ska lyckas när minnet räcker igen (DOS-033).
    ".global toren_ut_dwoom_start",
    "toren_ut_dwoom_start:",
    "mov r15d, 1",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "inc r15d",
    "mov eax, 3", "mov edi, 0x10000000", "mov esi, 3001", "syscall", "cmp rax, 4", "jne 7f", "test rdx, rdx", "jnz 7f",
    "inc r15d",
    "mov eax, 3", "mov edi, 0x10000000", "mov esi, 3001", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 3001", "jne 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_dwoom_end",
    "toren_ut_dwoom_end:",
    // tblom: `mem_map` när en mellanliggande sidtabell inte kan skapas ska ge
    // NO_MEMORY (4), inte INVALID_ARGUMENT (DOS-034). Programmet sätter
    // [0x1000_0000] = 1 och väntar på 2 (felet är då injicerat), mappar på
    // 0x40_0000_0000 (256 GiB: nya mellantabeller), och sedan igen när
    // felet är borta.
    ".global toren_ut_tblom_start",
    "toren_ut_tblom_start:",
    "mov r15d, 1",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov qword ptr [0x10000000], 1",
    "inc r15d",
    "mov r13d, 200000",
    "2:", "cmp qword ptr [0x10000000], 2", "je 3f",
    "mov eax, 2", "syscall", "dec r13d", "jnz 2b", "jmp 7f",
    "3:",
    "inc r15d",
    "mov eax, 4", "movabs rdi, 0x4000000000", "mov esi, 4096", "mov edx, 1", "syscall", "cmp rax, 4", "jne 7f", "test rdx, rdx", "jnz 7f",
    "inc r15d",
    // Inget ligger kvar på adressen.
    "mov eax, 3", "movabs rdi, 0x4000000000", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 4", "movabs rdi, 0x4000000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 1", "jne 7f",
    "movabs rax, 0x4000000000", "mov qword ptr [rax], 7",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_tblom_end",
    "toren_ut_tblom_end:",
    // tls: FS and GS base per thread via `thread_set_base` (ADR-0017
    // requirement 6). Pages at 0x1000_0000 (A = 0x1111), 0x1000_1000
    // (B = 0x2222) and 0x1000_2000 (flag), thread stack at 0x2000_0000. Main
    // thread: FS = A, GS = B, invalid values are refused and change nothing,
    // a new thread starts with both bases 0 and sets its own FS = B, and both
    // threads' bases survive switches and interrupts. All correct: exit(42),
    // otherwise exit(step).
    ".global toren_ut_tls_start",
    "toren_ut_tls_start:",
    "mov r15d, 1",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 12288", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 4", "mov edi, 0x20000000", "mov esi, 16384", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov qword ptr [0x10000000], 0x1111",
    "mov qword ptr [0x10001000], 0x2222",
    "inc r15d",
    "mov eax, 9", "xor edi, edi", "mov esi, 0x10000000", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 9", "mov edi, 1", "mov esi, 0x10001000", "syscall", "test rax, rax", "jnz 7f",
    "cmp qword ptr fs:[0], 0x1111", "jne 7f",
    "cmp qword ptr gs:[0], 0x2222", "jne 7f",
    "inc r15d",
    "mov eax, 9", "mov edi, 2", "xor esi, esi", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 9", "mov edi, 1", "movabs rsi, 0x800000000000", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 9", "mov edi, 1", "movabs rsi, 0xffffffff80000000", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 9", "xor edi, edi", "mov rsi, -1", "syscall", "cmp rax, 5", "jne 7f",
    "cmp qword ptr fs:[0], 0x1111", "jne 7f",
    "cmp qword ptr gs:[0], 0x2222", "jne 7f",
    "inc r15d",
    "mov eax, 6", "lea rdi, [rip + 5f]", "mov esi, 0x20004000", "xor edx, edx", "syscall", "test rax, rax", "jnz 7f",
    "inc r15d",
    // At most 10 s (the clock, not a number of rounds).
    "mov eax, 7", "syscall", "mov r14, rdx", "movabs rax, 10000000000", "add r14, rax",
    "2:",
    "cmp qword ptr fs:[0], 0x1111", "jne 7f",
    "cmp qword ptr gs:[0], 0x2222", "jne 7f",
    "mov rax, [0x10002000]", "cmp rax, 0x55", "je 3f", "test rax, rax", "jnz 7f",
    "mov ecx, 2000", "4: dec ecx", "jnz 4b",
    "mov eax, 2", "syscall",
    "mov eax, 7", "syscall", "cmp rdx, r14", "jb 2b",
    "jmp 7f",
    "3:", "mov r15d, 42",
    "7:", "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    // The thread: bases are 0 (absolute addresses work), sets FS = B.
    "5:",
    "cmp qword ptr fs:[0x10000000], 0x1111", "jne 6f",
    "cmp qword ptr gs:[0x10001000], 0x2222", "jne 6f",
    "mov eax, 9", "xor edi, edi", "mov esi, 0x10001000", "syscall", "test rax, rax", "jnz 6f",
    "mov r13d, 200",
    "8:", "cmp qword ptr fs:[0], 0x2222", "jne 6f",
    "mov ecx, 2000", "4: dec ecx", "jnz 4b",
    "mov eax, 2", "syscall", "dec r13d", "jnz 8b",
    "mov qword ptr [0x10002000], 0x55",
    "mov eax, 8", "syscall", "ud2",
    "6:", "mov qword ptr [0x10002000], 0xBAD", "mov eax, 8", "syscall", "ud2",
    ".global toren_ut_tls_end",
    "toren_ut_tls_end:",
    // gsfault: an exception in ring 3 with a user GS base set. The stub must
    // choose `swapgs` (the base is in the user half, DOS-029) and terminate
    // the program with Faulted(6); a wrong base in the kernel would be a
    // kernel fault.
    ".global toren_ut_gsfault_start",
    "toren_ut_gsfault_start:",
    "mov eax, 9", "mov edi, 1", "mov esi, 0x10000000", "syscall", "test rax, rax", "jnz 7f",
    "ud2",
    "7:", "mov edi, 1", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_gsfault_end",
    "toren_ut_gsfault_end:",
    // linux: a process with the Linux personality (ABI 0.46). Its calls are
    // native until it redirects them, bad arguments and a second thread are
    // refused, and after that a syscall outside `start..outside` arrives at
    // `entry` with every register as it was. Exits 42, or 20 + the step.
    ".global toren_ut_linux_start",
    "toren_ut_linux_start:",
    "mov r15, rsp",
    "mov ebx, 20",
    "xor eax, eax", "syscall", "test rax, rax", "jnz 9f",
    "xor r10d, r10d", "xor r8d, r8d", "xor r9d, r9d",
    "mov r13d, {code}",
    "lea r14, [rip + toren_ut_linux_outside]", "sub r14, r13",
    // 21: the entry is 0.
    "inc ebx", "xor edi, edi", "mov rsi, r13", "mov rdx, r14", "call 8f",
    // 22: the first address after the code.
    "inc ebx", "lea rdi, [r13 + r14]", "mov rsi, r13", "mov rdx, r14", "call 8f",
    // 23: the kernel half.
    "inc ebx", "movabs rdi, 0xffff800000000000", "mov rsi, rdi", "mov edx, 4096", "call 8f",
    // 24: below the lowest user address.
    "inc ebx", "mov edi, 0x1000", "mov esi, 0x1000", "mov edx, 0x1000", "call 8f",
    // 25: no code.
    "inc ebx", "mov rdi, r13", "mov rsi, r13", "xor edx, edx", "call 8f",
    // 26: the end overflows.
    "inc ebx", "mov rdi, r13", "mov rsi, r13", "mov rdx, -1", "call 8f",
    // 27: the end is one byte into the hole after the user half.
    "inc ebx", "mov rdi, r13", "mov rsi, r13", "movabs rdx, {user_end} + 1", "sub rdx, r13", "call 8f",
    // 28: an unused argument.
    "inc ebx", "mov rdi, r13", "mov rsi, r13", "mov rdx, r14", "mov r10d, 1", "call 8f",
    "xor r10d, r10d",
    // 29: while there is another thread, which waits for the word on the stack.
    "inc ebx", "push 0", "push 0",
    "lea rdi, [rip + 4f]", "mov rsi, rsp", "mov rdx, rsp",
    "mov eax, 6", "syscall", "test rax, rax", "jnz 9f",
    "lea rdi, [rip + toren_ut_linux_entry]", "mov rsi, r13", "mov rdx, r14", "call 8f",
    "mov qword ptr [rsp], 1",
    // 30: allowed when that one is gone. The test's time limit ends the loop.
    "inc ebx",
    "2:", "mov eax, 2", "syscall",
    "lea rdi, [rip + toren_ut_linux_entry]", "mov rsi, r13", "mov rdx, r14", "mov eax, 49", "syscall",
    "test rax, rax", "jnz 2b",
    // 31: a second time.
    "inc ebx", "lea rdi, [rip + toren_ut_linux_entry]", "mov rsi, r13", "mov rdx, r14", "call 8f",
    // 32: the last instruction of the code is still native.
    "inc ebx",
    "jmp 5f",
    // The refused calls.
    "8:", "mov eax, 49", "syscall", "cmp rax, 5", "jne 9f", "ret",
    // The other thread.
    "4:", "mov eax, 2", "syscall", "cmp qword ptr [rdi], 0", "je 4b", "mov eax, 8", "syscall", "ud2",
    ".global toren_ut_linux_entry",
    "toren_ut_linux_entry:",
    // 33: the registers.
    "cmp rax, 1", "jne 9f", "cmp rdi, 43", "jne 9f", "cmp rsp, 8", "jne 9f",
    "cmp rsi, 0x51", "jne 9f", "cmp rdx, 0x52", "jne 9f", "cmp r8, 0x53", "jne 9f",
    "cmp r9, 0x54", "jne 9f", "cmp r10, 0x55", "jne 9f", "cmp r12, 0x56", "jne 9f",
    "cmp rbp, 0x57", "jne 9f", "cmp ebx, 33", "jne 9f",
    "lea rax, [rip + toren_ut_linux_after]", "cmp rcx, rax", "jne 9f",
    // The program had the direction and carry flags set. Here the first is not.
    "mov rsp, r15",
    "inc ebx", "mov eax, r11d", "and eax, 0x601", "cmp eax, 0x601", "jne 9f",
    "inc ebx", "pushfq", "pop rax", "and eax, 0x600", "cmp eax, 0x200", "jne 9f",
    "mov ebx, 42",
    "9:", "mov edi, ebx", "mov eax, 1", "syscall", "ud2",
    "5:", "mov eax, 2", "syscall",
    ".global toren_ut_linux_outside",
    "toren_ut_linux_outside:",
    "test rax, rax", "jnz 9b",
    "inc ebx",
    "mov esi, 0x51", "mov edx, 0x52", "mov r8d, 0x53", "mov r9d, 0x54", "mov r10d, 0x55", "mov r12d, 0x56", "mov ebp, 0x57",
    "mov esp, 8", "std", "stc",
    // A native `exit(43)`, if the kernel answered it.
    "mov edi, 43", "mov eax, 1", "syscall",
    ".global toren_ut_linux_after",
    "toren_ut_linux_after:",
    "ud2",
    ".global toren_ut_linux_end",
    "toren_ut_linux_end:",
    ".section .text",
    // native: the same call from a native process changes nothing. Exits 42.
    ".global toren_ut_native_redirect_start",
    "toren_ut_native_redirect_start:",
    "mov edi, {code}", "mov esi, {code}", "mov edx, 8", "xor r10d, r10d", "xor r8d, r8d", "xor r9d, r9d",
    "mov eax, 49", "syscall",
    "mov edi, 42", "cmp rax, 9", "je 2f", "mov edi, 20",
    "2:", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_native_redirect_end",
    "toren_ut_native_redirect_end:",
    ".section .text",
    expected_abi = const ((crate::syscall::ABI_MAJOR << 32) | crate::syscall::ABI_MINOR),
    code = const CODE,
    user_end = const crate::arch::paging::USER_END,
);

unsafe extern "C" {
    static toren_ut_exit42_start: u8;
    static toren_ut_exit42_end: u8;
    static toren_ut_spin_start: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_daif: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_sysreg: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_counter: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_cache: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_hvc: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_brk: u8;
    #[cfg(target_arch = "aarch64")]
    static toren_ut_faults_end: u8;
    static toren_ut_spin_end: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_hlt: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_cli: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_in: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_int: u8;
    static toren_ut_ud: u8;
    static toren_ut_kread: u8;
    static toren_ut_wcode: u8;
    static toren_ut_xstack: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_avx: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_xgetbv: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_avx512: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_xsetbv: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_mf: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_cs32: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_end: u8;
    static toren_ut_threxit_start: u8;
    static toren_ut_threxit_end: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_rdgsbase_start: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_rdgsbase_end: u8;
    static toren_ut_io_start: u8;
    static toren_ut_io_end: u8;
    static toren_ut_mem_start: u8;
    static toren_ut_mem_end: u8;
    static toren_ut_dwoom_start: u8;
    static toren_ut_dwoom_end: u8;
    static toren_ut_tblom_start: u8;
    static toren_ut_tblom_end: u8;
    static toren_ut_tls_start: u8;
    static toren_ut_tls_end: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_gsfault_start: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_gsfault_end: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_linux_start: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_linux_end: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_native_redirect_start: u8;
    #[cfg(target_arch = "x86_64")]
    static toren_ut_native_redirect_end: u8;
}

// caps: the capability syscalls (10-14) from ring 3, including misuse.
// Exits 42 if every step gives the expected answer, else 20 + the step.
// Leaves all the capabilities open that it can have, on purpose: the kernel must close them when
// the process ends.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_caps_start",
    "toren_ut_caps_start:",
    "mov r15d, 21",
    // 21: endpoint_create -> h (r12).
    "mov eax, 14", "syscall", "test rax, rax", "jnz 7f", "mov r12, rdx", "inc r15d",
    // 22: cap_info(h) = SEND|RECEIVE|GRANT|REVOKE, TRANSFERABLE, kind 1.
    "mov eax, 13", "mov rdi, r12", "syscall", "test rax, rax", "jnz 7f",
    "movabs rax, 0x101000000F0", "cmp rdx, rax", "jne 7f", "inc r15d",
    // 23: cap_derive(h, SEND, 0) -> c (r13).
    "mov eax, 10", "mov rdi, r12", "mov esi, 0x40", "xor edx, edx", "syscall", "test rax, rax", "jnz 7f",
    "mov r13, rdx", "inc r15d",
    // 24: a right c does not have: CAP_DENIED.
    "mov eax, 10", "mov rdi, r13", "mov esi, 0x80", "xor edx, edx", "syscall", "cmp rax, 2", "jne 7f", "inc r15d",
    // 25: adding TRANSFERABLE: CAP_DENIED.
    "mov eax, 10", "mov rdi, r13", "mov esi, 0x40", "mov edx, 1", "syscall", "cmp rax, 2", "jne 7f", "inc r15d",
    // 26: an unknown right (bit 8): INVALID_ARGUMENT.
    "mov eax, 10", "mov rdi, r12", "mov esi, 0x100", "xor edx, edx", "syscall", "cmp rax, 5", "jne 7f", "inc r15d",
    // 27: rights with bit 32 set: INVALID_ARGUMENT.
    "mov eax, 10", "mov rdi, r12", "movabs rsi, 0x100000040", "xor edx, edx", "syscall", "cmp rax, 5", "jne 7f", "inc r15d",
    // 28: an unknown flag (bit 2): INVALID_ARGUMENT.
    "mov eax, 10", "mov rdi, r12", "mov esi, 0x40", "mov edx, 4", "syscall", "cmp rax, 5", "jne 7f", "inc r15d",
    // 29: handle 0: INVALID_HANDLE.
    "mov eax, 13", "xor edi, edi", "syscall", "cmp rax, 1", "jne 7f", "inc r15d",
    // 30: h with bit 32 set: INVALID_HANDLE.
    "mov eax, 13", "mov rdi, r12", "bts rdi, 32", "syscall", "cmp rax, 1", "jne 7f", "inc r15d",
    // 31: h with another slot generation: INVALID_HANDLE.
    "mov eax, 13", "mov rdi, r12", "xor edi, 0x10000", "syscall", "cmp rax, 1", "jne 7f", "inc r15d",
    // 32: cap_revoke(c) without REVOKE: CAP_DENIED.
    "mov eax, 11", "mov rdi, r13", "syscall", "cmp rax, 2", "jne 7f", "inc r15d",
    // 33: cap_revoke(h) frees one capability (c).
    "mov eax, 11", "mov rdi, r12", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 1", "jne 7f", "inc r15d",
    // 34: c is revoked: CAP_REVOKED, also for derive.
    "mov eax, 13", "mov rdi, r13", "syscall", "cmp rax, 3", "jne 7f",
    "mov eax, 10", "mov rdi, r13", "mov esi, 0x40", "xor edx, edx", "syscall", "cmp rax, 3", "jne 7f", "inc r15d",
    // 35: cap_close(c), then c is gone: INVALID_HANDLE.
    "mov eax, 12", "mov rdi, r13", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 13", "mov rdi, r13", "syscall", "cmp rax, 1", "jne 7f", "inc r15d",
    // 36: notifications: create, two signals merge, wait takes them,
    // then empty (WOULD_BLOCK), also after a signal of 0 bits; wait on an endpoint is
    // CAP_DENIED; mapping an endpoint as memory is CAP_DENIED; asking an
    // endpoint for display info or input is CAP_DENIED; syscall 27 does
    // not exist (NOT_SUPPORTED).
    "mov eax, 18", "syscall", "test rax, rax", "jnz 7f", "mov r13, rdx",
    "mov eax, 19", "mov rdi, r13", "mov esi, 2", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 19", "mov rdi, r13", "mov esi, 4", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 20", "mov rdi, r13", "xor esi, esi", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 6", "jne 7f",
    "mov eax, 20", "mov rdi, r13", "xor esi, esi", "syscall", "cmp rax, 6", "jne 7f",
    "mov eax, 19", "mov rdi, r13", "xor esi, esi", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 20", "mov rdi, r13", "xor esi, esi", "syscall", "cmp rax, 6", "jne 7f",
    "mov eax, 20", "mov rdi, r12", "xor esi, esi", "syscall", "cmp rax, 2", "jne 7f",
    "mov eax, 12", "mov rdi, r13", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 22", "mov rdi, r12", "mov esi, 0x10000000", "xor edx, edx", "xor r10d, r10d", "xor r8d, r8d", "syscall", "cmp rax, 2", "jne 7f",
    "mov eax, 23", "mov rdi, r12", "mov esi, 0x10000000", "mov edx, 24", "syscall", "cmp rax, 2", "jne 7f",
    "mov eax, 24", "mov rdi, r12", "mov esi, 0x10000000", "mov edx, 1", "syscall", "cmp rax, 2", "jne 7f",
    // PCI config reads require a PCI device. Keep checking an unknown
    // syscall separately now that ABI 0.13 uses slot 27.
    "mov eax, 27", "mov rdi, r12", "xor esi, esi", "syscall", "cmp rax, 2", "jne 7f",
    "mov eax, 0xFFFFFFFF", "syscall", "cmp rax, 9", "jne 7f", "inc r15d",
    // 37: endpoints until NO_MEMORY: all of the budget but the one it has.
    "xor r14d, r14d",
    "2:", "mov eax, 14", "syscall", "test rax, rax", "jnz 3f", "inc r14d", "cmp r14d, {budget}", "jb 2b", "jmp 7f",
    "3:", "cmp rax, 4", "jne 7f", "cmp r14d, {budget} - 1", "jne 7f", "inc r15d",
    // 38: closing h gives its budget back: one more works.
    "mov eax, 12", "mov rdi, r12", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 14", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 14", "syscall", "cmp rax, 4", "jne 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_caps_end",
    "toren_ut_caps_end:",
    ".text",
    budget = const crate::cap::BUDGET,
);

unsafe extern "C" {
    static toren_ut_caps_start: u8;
    static toren_ut_caps_end: u8;
}

/// Capabilities from ring 3 (0.5 step 1): every syscall answers as
/// docs/ABI.md says, misuse gives the right error and nothing else, and the
/// capabilities the program leaves open, all that it can have, are freed when it ends (no
/// node, endpoint or budget left behind).
pub fn test_user_caps() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let (nodes, endpoints) = (crate::cap::live_nodes(), crate::cap::live_endpoints());
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_caps_start, &toren_ut_caps_end) };
    // The process is still held here: its capabilities must go when its
    // last thread ends, not when the last reference to it does.
    let Some(p) = run("user-caps", code, None) else { return false };
    let got = p.wait(10_000);
    let after = (crate::cap::live_nodes(), crate::cap::live_endpoints());
    let ok = got == Some(ExitStatus::Exited(42)) && after == (nodes, endpoints);
    if !ok {
        crate::test::line(format_args!("user_caps got={:?} nodes={}->{} endpoints={}->{}", got, nodes, after.0, endpoints, after.1));
    }
    drop(p);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

// ipcsrv / ipccli: a server and a client over one endpoint (handle in rdi).
// The server answers each message with its first 8 bytes + 1 and ends
// (exit 42) on "q" without answering. The client makes 100 calls, checks
// misuse, sends "q" (PEER_DEAD: the server ended with the call open) and
// calls once more (PEER_DEAD: no receiver left). Exit 42, else 20 + step.
// Descriptor at 0x1000_0000, data at 0x1000_0100 (docs/ABI.md).
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_ipcsrv_start",
    "toren_ut_ipcsrv_start:",
    "mov r12, rdi", "mov r15d, 21",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "inc r15d",
    "mov rax, 0x10000100", "mov [0x10000000], rax",
    "2:",
    "mov dword ptr [0x10000008], 0", "mov dword ptr [0x1000000c], 64",
    "mov dword ptr [0x10000020], 0", "mov dword ptr [0x10000024], 0",
    "mov eax, 16", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "test rax, rax", "jnz 7f",
    "mov r14, rdx",
    "cmp dword ptr [0x10000008], 1", "jne 3f", "cmp byte ptr [0x10000100], 0x71", "je 8f",
    "3:",
    "cmp dword ptr [0x10000024], 64", "jne 7f",
    "mov dword ptr [0x10000024], 0",
    "inc qword ptr [0x10000100]",
    "mov eax, 17", "mov rdi, r14", "mov esi, 0x10000000", "syscall", "test rax, rax", "jnz 7f",
    "jmp 2b",
    "8:", "mov r15d, 42",
    "7:", "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_ipcsrv_end",
    "toren_ut_ipcsrv_end:",
    ".global toren_ut_ipccli_start",
    "toren_ut_ipccli_start:",
    "mov r12, rdi", "mov r15d, 21",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "inc r15d",
    "mov rax, 0x10000100", "mov [0x10000000], rax", "mov dword ptr [0x1000000c], 64",
    // 22: 100 calls.
    "xor r13d, r13d",
    "2:",
    "mov dword ptr [0x10000008], 8", "mov [0x10000100], r13",
    "mov eax, 15", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "test rax, rax", "jnz 7f",
    "cmp dword ptr [0x10000008], 8", "jne 7f",
    "lea rax, [r13 + 1]", "cmp [0x10000100], rax", "jne 7f",
    "inc r13d", "cmp r13d, 100", "jb 2b",
    "inc r15d",
    // 23: a nonzero reserved field: INVALID_ARGUMENT.
    "mov dword ptr [0x10000024], 1",
    "mov eax, 15", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 5", "jne 7f",
    "mov dword ptr [0x10000024], 0", "inc r15d",
    // 24: a descriptor in kernel memory: INVALID_ARGUMENT.
    "mov eax, 15", "mov rdi, r12", "movabs rsi, 0xffff800000000000", "mov rdx, -1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // 25: receiving with a send-only handle: CAP_DENIED.
    "mov dword ptr [0x10000008], 0",
    "mov eax, 16", "mov rdi, r12", "mov esi, 0x10000000", "xor edx, edx", "syscall", "cmp rax, 2", "jne 7f",
    "inc r15d",
    // 26: a reply with an unknown token: INVALID_ARGUMENT.
    "mov eax, 17", "mov edi, 12345", "mov esi, 0x10000000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // 27: a capability without GRANT on the endpoint: CAP_DENIED.
    "mov [0x10000010], r12d", "mov dword ptr [0x10000020], 1",
    "mov eax, 15", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 2", "jne 7f",
    "mov dword ptr [0x10000020], 0", "inc r15d",
    // 28: "q": the server ends with the call open: PEER_DEAD.
    "mov dword ptr [0x10000008], 1", "mov byte ptr [0x10000100], 0x71",
    "mov eax, 15", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 8", "jne 7f",
    "inc r15d",
    // 29: no receiver left: PEER_DEAD at once.
    "mov eax, 15", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 8", "jne 7f",
    "mov r15d, 42",
    "7:", "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_ipccli_end",
    "toren_ut_ipccli_end:",
    // ipcblk: one thread blocks in ipc_recv forever, another ends the
    // process (exit 42) a little later: the blocked thread must be woken
    // and leave, or the process never finishes. 30 = recv came back.
    ".global toren_ut_ipcblk_start",
    "toren_ut_ipcblk_start:",
    "mov r12, rdi",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 8192", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov rax, 0x10000100", "mov [0x10000000], rax", "mov dword ptr [0x1000000c], 64",
    "lea rdi, [rip + 5f]", "mov esi, 0x10002000", "xor edx, edx", "mov eax, 6", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 16", "mov rdi, r12", "mov esi, 0x10000000", "mov rdx, -1", "syscall",
    "mov edi, 30", "mov eax, 1", "syscall", "ud2",
    "5:", "mov r13d, 2000",
    "6:", "mov eax, 2", "syscall", "dec r13d", "jnz 6b",
    "mov edi, 42", "mov eax, 1", "syscall", "ud2",
    "7:", "mov edi, 21", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_ipcblk_end",
    "toren_ut_ipcblk_end:",
    ".text",
);

unsafe extern "C" {
    static toren_ut_ipcsrv_start: u8;
    static toren_ut_ipcsrv_end: u8;
    static toren_ut_ipccli_start: u8;
    static toren_ut_ipccli_end: u8;
    static toren_ut_ipcblk_start: u8;
    static toren_ut_ipcblk_end: u8;
}

/// A server and a client process over one endpoint the kernel gives them
/// (receive to the server, send to the client): 100 round trips, misuse
/// refused, `PEER_DEAD` when the server ends, and nothing left behind.
pub fn test_user_ipc() -> bool {
    use crate::cap::{Endpoint, Object, rights};
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let base = (crate::cap::live_nodes(), crate::cap::live_endpoints());
    let mut got = (None, None);
    let blocked;
    {
        let Some(ep) = Endpoint::create() else { return false };
        let seg = |code: &'static [u8]| Segment { vaddr: CODE, bytes: code, pages: code.len().div_ceil(PAGE_SIZE as usize).max(1) as u64, flags: MapFlags::RX };
        let give = |r: u32| {
            let ep = ep.clone();
            move |p: &process::Process| p.caps().insert_root(Object::Endpoint(ep.clone()), r, 0).map(u64::from).map_err(|_| process::SpawnError::NoMemory)
        };
        // SAFETY: symbols from the global_asm above.
        let (srv, cli) = unsafe { (bytes(&toren_ut_ipcsrv_start, &toren_ut_ipcsrv_end), bytes(&toren_ut_ipccli_start, &toren_ut_ipccli_end)) };
        // The kernel holds a send capability until the client exists: else
        // the server can reach `ipc_recv` first and get PEER_DEAD (no sender
        // yet). Since wake-ups use an IPI the server starts on another core
        // at once, and the race showed up (server and client exit 22).
        let starting = crate::cap::Table::new().ok().filter(|t| t.insert_root(Object::Endpoint(ep.clone()), rights::SEND, 0).is_ok());
        let s = process::spawn_with(process::Identity::native("user-ipcsrv"), &[seg(srv)], CODE, None, &give(rights::RECEIVE));
        let c = process::spawn_with(process::Identity::native("user-ipccli"), &[seg(cli)], CODE, None, &give(rights::SEND));
        let held = starting.is_some();
        drop(starting);
        if let (true, Ok(s), Ok(c)) = (held, s, c) {
            got = (c.wait(10_000), s.wait(10_000));
        }
        // A thread blocked in `ipc_recv` while another ends the process.
        // The kernel keeps a send capability, so the receiver has a peer.
        // SAFETY: symbols from the global_asm above.
        let blk = unsafe { bytes(&toren_ut_ipcblk_start, &toren_ut_ipcblk_end) };
        let mut kernel_side = None;
        if let Ok(t) = crate::cap::Table::new() {
            if t.insert_root(Object::Endpoint(ep.clone()), rights::SEND, 0).is_ok() {
                kernel_side = Some(t);
            }
        }
        let b = process::spawn_with(process::Identity::native("user-ipcblk"), &[seg(blk)], CODE, None, &give(rights::RECEIVE));
        blocked = b.ok().and_then(|b| b.wait(10_000).map(|st| (st, b.threads())));
        drop(kernel_side);
    }
    let after = (crate::cap::live_nodes(), crate::cap::live_endpoints());
    let ok = got == (Some(ExitStatus::Exited(42)), Some(ExitStatus::Exited(42))) && blocked == Some((ExitStatus::Exited(42), 0)) && after == base;
    if !ok {
        crate::test::line(format_args!("user_ipc client={:?} server={:?} blocked={:?} nodes={}->{} endpoints={}->{}", got.0, got.1, blocked, base.0, after.0, base.1, after.1));
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

// ipcbench (0.5 step 5): the client half of a round-trip measurement against
// `ipcsrv` above. 1000 calls of 8 bytes in 5 batches of 200, each timed with
// `clock_get`; then "q" ends the server. A round trip is call + receive +
// reply + return to the caller (two address-space switches). Exits with the
// mean and fastest-batch mean in µs, or the mean in TSC ticks when the
// startup argument has bit 32 set. 0xFFFFFFFF denotes failure.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_ipcbench_start",
    "toren_ut_ipcbench_start:",
    "mov r12, rdi",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov rax, 0x10000100", "mov [0x10000000], rax", "mov dword ptr [0x1000000c], 64",
    // r13 = calls made, r14 = fastest batch (ns), r15 = all batches (ns),
    // ebp = batch. Only rbx, rbp and r12-r15 survive a syscall.
    "xor r13d, r13d", "mov r14, -1", "xor r15d, r15d", "xor ebp, ebp",
    "3:",
    "lea rax, [r13 + 200]", "mov [0x10000200], rax",
    "bt r12, 32", "jc 8f",
    "mov eax, 7", "syscall", "test rax, rax", "jnz 7f", "jmp 9f",
    "8:", "lfence", "rdtsc", "lfence", "shl rdx, 32", "or rdx, rax",
    "9:", "mov rbx, rdx",
    "2:",
    "mov dword ptr [0x10000008], 8", "mov [0x10000100], r13",
    "mov eax, 15", "mov edi, r12d", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "test rax, rax", "jnz 7f",
    "lea rax, [r13 + 1]", "cmp [0x10000100], rax", "jne 7f",
    "inc r13", "cmp r13, [0x10000200]", "jb 2b",
    "bt r12, 32", "jc 8f",
    "mov eax, 7", "syscall", "test rax, rax", "jnz 7f", "jmp 9f",
    "8:", "lfence", "rdtsc", "lfence", "shl rdx, 32", "or rdx, rax",
    "9:", "sub rdx, rbx", "jc 7f",
    "add r15, rdx", "cmp rdx, r14", "cmovb r14, rdx",
    "inc ebp", "cmp ebp, 5", "jb 3b",
    // "q": the server ends with the call open, so this call gets PEER_DEAD.
    "mov dword ptr [0x10000008], 1", "mov byte ptr [0x10000100], 0x71",
    "mov eax, 15", "mov edi, r12d", "mov esi, 0x10000000", "mov rdx, -1", "syscall", "cmp rax, 8", "jne 7f",
    "bt r12, 32", "jnc 6f",
    "mov rax, r15", "xor edx, edx", "mov ecx, 1000", "div rcx",
    "mov ecx, 0xFFFFFFFE", "cmp rax, rcx", "ja 7f", "jmp 5f",
    "6:",
    // Exit code: mean µs per call (all 1000) << 16 | fastest batch's mean
    // µs per call, each at most 0xFFFE.
    "mov rax, r15", "xor edx, edx", "mov ecx, 1000000", "div rcx", "mov ecx, 0xFFFE", "cmp rax, rcx", "cmova rax, rcx", "mov rbx, rax",
    "mov rax, r14", "xor edx, edx", "mov ecx, 200000", "div rcx", "mov ecx, 0xFFFE", "cmp rax, rcx", "cmova rax, rcx",
    "shl rbx, 16", "or rax, rbx",
    "5:", "mov edi, eax", "mov eax, 1", "syscall", "ud2",
    "7:", "mov edi, 0xFFFFFFFF", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_ipcbench_end",
    "toren_ut_ipcbench_end:",
    ".text",
);

unsafe extern "C" {
    static toren_ut_ipcbench_start: u8;
    static toren_ut_ipcbench_end: u8;
}

/// IPC round trip between two user processes, in µs per call: (mean over
/// 1000 calls, mean of the fastest batch of 200). The fastest batch filters
/// out time the host takes the virtual CPUs away (parallel QEMU instances
/// under TCG); the mean includes it. Server on `server_cpu`, client on
/// `client_cpu` (0.5 step 5, measurement only). `None` if a call failed, a
/// process did not end as expected, or it took longer than 10 s.
pub fn ipc_roundtrip_us(server_cpu: usize, client_cpu: usize) -> Option<(u32, u32)> {
    ipc_roundtrip(server_cpu, client_cpu, false).map(|v| (v >> 16, v & 0xFFFF))
}

#[cfg(target_arch = "x86_64")]
pub fn ipc_roundtrip_tsc(server_cpu: usize, client_cpu: usize) -> Option<u32> {
    ipc_roundtrip(server_cpu, client_cpu, true)
}

fn ipc_roundtrip(server_cpu: usize, client_cpu: usize, tsc: bool) -> Option<u32> {
    use crate::cap::{Endpoint, Object, rights};
    let ep = Endpoint::create()?;
    let seg = |code: &'static [u8]| Segment { vaddr: CODE, bytes: code, pages: code.len().div_ceil(PAGE_SIZE as usize).max(1) as u64, flags: MapFlags::RX };
    let give = |r: u32, mode: u64| {
        let ep = ep.clone();
        move |p: &process::Process| p.caps().insert_root(Object::Endpoint(ep.clone()), r, 0).map(|handle| u64::from(handle) | mode).map_err(|_| process::SpawnError::NoMemory)
    };
    // The kernel holds a send capability until both processes exist: else
    // the server could reach `ipc_recv` before the client's capability does
    // and get PEER_DEAD (no sender). Dropping it lets the server end with
    // PEER_DEAD if the client never starts.
    let kernel_side = crate::cap::Table::new().ok()?;
    kernel_side.insert_root(Object::Endpoint(ep.clone()), rights::SEND, 0).ok()?;
    // SAFETY: symbols from the global_asm blocks above.
    let (srv, cli) = unsafe { (bytes(&toren_ut_ipcsrv_start, &toren_ut_ipcsrv_end), bytes(&toren_ut_ipcbench_start, &toren_ut_ipcbench_end)) };
    let s = process::spawn_with(process::Identity::native("ipc-bench-srv"), &[seg(srv)], CODE, Some(server_cpu), &give(rights::RECEIVE, 0)).ok()?;
    let c = process::spawn_with(process::Identity::native("ipc-bench-cli"), &[seg(cli)], CODE, Some(client_cpu), &give(rights::SEND, u64::from(tsc) << 32));
    drop(kernel_side);
    drop(ep);
    let Ok(c) = c else {
        let _ = s.wait(10_000);
        return None;
    };
    match (c.wait(10_000), s.wait(10_000)) {
        (Some(ExitStatus::Exited(v)), Some(ExitStatus::Exited(42))) if v != u32::MAX => Some(v),
        _ => None,
    }
}

// syscallbench: what the way into the kernel and back costs. 20 batches of 1000 calls that do
// nothing (`abi_version`), timed with the TSC. Exits with the fastest batch's ticks per call.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_syscallbench_start",
    "toren_ut_syscallbench_start:",
    "mov r14, -1", "mov ebp, 20",
    "2:",
    "lfence", "rdtsc", "lfence", "shl rdx, 32", "or rdx, rax", "mov rbx, rdx",
    "mov r13d, 1000",
    "3:", "xor eax, eax", "syscall", "dec r13d", "jnz 3b",
    "lfence", "rdtsc", "lfence", "shl rdx, 32", "or rdx, rax", "sub rdx, rbx",
    "cmp rdx, r14", "cmovb r14, rdx",
    "dec ebp", "jnz 2b",
    "mov rax, r14", "xor edx, edx", "mov ecx, 1000", "div rcx",
    "mov edi, eax", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_syscallbench_end",
    "toren_ut_syscallbench_end:",
    ".text",
);

/// TSC ticks for one system call that does nothing, from a program and back (the fastest of
/// 20 batches of 1000). Measurement only.
#[cfg(target_arch = "x86_64")]
pub fn syscall_tsc() -> Option<u32> {
    unsafe extern "C" {
        static toren_ut_syscallbench_start: u8;
        static toren_ut_syscallbench_end: u8;
    }
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_syscallbench_start, &toren_ut_syscallbench_end) };
    match run_wait("syscall-bench", code, Some(0)) {
        Some(ExitStatus::Exited(ticks)) => Some(ticks),
        _ => None,
    }
}

/// Bytes från `start` till `end` (symboler i `.rodata` ovan).
fn bytes(start: &'static u8, end: &'static u8) -> &'static [u8] {
    let (s, e) = (start as *const u8, end as *const u8);
    // SAFETY: båda symbolerna ligger i samma sektion, `start` före `end`.
    unsafe { core::slice::from_raw_parts(s, e as usize - s as usize) }
}

fn run(name: &'static str, code: &[u8], cpu: Option<usize>) -> Option<alloc::sync::Arc<process::Process>> {
    let seg = Segment { vaddr: CODE, bytes: code, pages: code.len().div_ceil(PAGE_SIZE as usize).max(1) as u64, flags: MapFlags::RX };
    process::spawn(name, process::Personality::Native, &[seg], CODE, cpu).ok()
}

fn run_wait(name: &'static str, code: &[u8], cpu: Option<usize>) -> Option<ExitStatus> {
    run(name, code, cpu)?.wait(10_000)
}

/// Whether an ordinary program can start, run and end now.
pub fn can_start_program() -> bool {
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_exit42_start, &toren_ut_exit42_end) };
    run_wait("user-exit42", code, None) == Some(ExitStatus::Exited(42))
}

/// Ett program i ring 3: systemanrop, register som bevaras, ABI-version och
/// `exit` med kod.
pub fn test_user_mode() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_exit42_start, &toren_ut_exit42_end) };
    let ok = run_wait("user-exit42", code, None) == Some(ExitStatus::Exited(42));
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Timern avbryter ett program som aldrig gör systemanrop (vägen ring 3 ->
/// avbrott -> ring 3 med `swapgs`), och programmet kör vidare till slutet.
pub fn test_user_preempt() -> bool {
    let threads = crate::sched::list().len();
    let before = crate::arch::user::user_irqs();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_spin_start, &toren_ut_spin_end) };
    let ok = run_wait("user-spin", code, None) == Some(ExitStatus::Exited(7));
    ok & (crate::arch::user::user_irqs() > before) & crate::sched::wait_threads(threads, 3000)
}

/// Fel i användarläge avslutar programmet med rätt undantag, och kärnan
/// fortsätter: privilegierade instruktioner, I/O-portar, avbrottsvektorer
/// (grindarna har DPL 0), kärnminne, skrivning till egen kod, körning på
/// stacken och ogiltig instruktion. Sist ett systemanrop på användarhalvans
/// sista byte, vars returadress inte är kanonisk (`sysret`, CVE-2012-0217),
/// and a program whose `iretq` into ring 3 faults (DOS-204).
/// AVX-512, and AVX and `xgetbv` where they are off, raise #UD (DOS-233), and an unmasked x87
/// exception (#MF) ends only the program (SSE's #XM: `fpu::test_user_fpu`).
pub fn test_user_faults() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // On aarch64 the number is the exception class: interrupt masks and cache maintenance (0x18)
    // and registers and calls that programs do not have (0) included.
    // SAFETY: symbols from the assembly above; each case ends where the next one starts.
    #[cfg(target_arch = "aarch64")]
    let cases: [(&'static str, &'static u8, &'static u8, u8); 10] = unsafe {
        [
            ("user-daif", &toren_ut_daif, &toren_ut_sysreg, 0x18),
            ("user-sysreg", &toren_ut_sysreg, &toren_ut_counter, 0),
            ("user-counter", &toren_ut_counter, &toren_ut_cache, 0x18),
            ("user-cache", &toren_ut_cache, &toren_ut_hvc, 0x18),
            ("user-hvc", &toren_ut_hvc, &toren_ut_brk, 0),
            ("user-brk", &toren_ut_brk, &toren_ut_ud, 0x3c),
            ("user-ud", &toren_ut_ud, &toren_ut_kread, 0),
            ("user-kread", &toren_ut_kread, &toren_ut_wcode, 0x24),
            ("user-wcode", &toren_ut_wcode, &toren_ut_xstack, 0x24),
            ("user-xstack", &toren_ut_xstack, &toren_ut_faults_end, 0x20),
        ]
    };
    // SAFETY: symboler från global_asm ovan (varje fel slutar vid nästa).
    #[cfg(target_arch = "x86_64")]
    let cases: [(&'static str, &'static u8, &'static u8, u8); 14] = unsafe {
        [
            ("user-hlt", &toren_ut_hlt, &toren_ut_cli, 13),
            ("user-cli", &toren_ut_cli, &toren_ut_in, 13),
            ("user-in", &toren_ut_in, &toren_ut_int, 13),
            ("user-int", &toren_ut_int, &toren_ut_ud, 13),
            ("user-ud", &toren_ut_ud, &toren_ut_kread, 6),
            ("user-kread", &toren_ut_kread, &toren_ut_wcode, 14),
            ("user-wcode", &toren_ut_wcode, &toren_ut_xstack, 14),
            ("user-xstack", &toren_ut_xstack, &toren_ut_avx, 14),
            ("user-avx", &toren_ut_avx, &toren_ut_xgetbv, 6),
            ("user-xgetbv", &toren_ut_xgetbv, &toren_ut_avx512, 6),
            ("user-avx512", &toren_ut_avx512, &toren_ut_xsetbv, 6),
            ("user-xsetbv", &toren_ut_xsetbv, &toren_ut_mf, 13),
            ("user-mf", &toren_ut_mf, &toren_ut_cs32, 16),
            ("user-cs32", &toren_ut_cs32, &toren_ut_end, 13),
        ]
    };
    let mut ok = true;
    for (name, start, end, vector) in cases {
        #[cfg(target_arch = "x86_64")]
        if matches!(name, "user-avx" | "user-xgetbv" | "user-xsetbv") && crate::arch::fpu::has_avx() != (name == "user-xsetbv") {
            continue;
        }
        EXPECTED_FAULTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let got = run_wait(name, bytes(start, end), None);
        if got != Some(ExitStatus::Faulted(vector)) {
            crate::test::line(format_args!("user_fault {} got={:?}", name, got));
            ok = false;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        ok &= last_instruction();
    }
    #[cfg(target_arch = "x86_64")]
    {
        ok &= bad_returns();
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Returns to user mode that the CPU refuses.
#[cfg(target_arch = "x86_64")]
fn bad_returns() -> bool {
    let mut ok = true;
    // Sista sidan i användarhalvan: `mov eax, 2` (yield), `jmp` till de två
    // sista byten, där `syscall` ligger. Returadressen blir USER_END.
    let mut page = alloc::vec![0xCCu8; PAGE_SIZE as usize];
    page[..10].copy_from_slice(&[0xB8, 0x02, 0x00, 0x00, 0x00, 0xE9, 0xF4, 0x0F, 0x00, 0x00]);
    page[PAGE_SIZE as usize - 2..].copy_from_slice(&[0x0F, 0x05]);
    let last = crate::arch::paging::USER_END - PAGE_SIZE;
    let seg = Segment { vaddr: last, bytes: &page, pages: 1, flags: MapFlags::RX };
    expect_user_fault();
    let got = process::spawn("user-noncanon", process::Personality::Native, &[seg], last, None).ok().and_then(|p| p.wait(10_000));
    if got != Some(ExitStatus::BadReturnAddress) {
        crate::test::line(format_args!("user_fault noncanonical got={:?}", got));
        ok = false;
    }
    drop(page);
    // A fault on the `iretq` back to ring 3 ends only that program (DOS-204):
    // `process::start` gives this one SS with RPL 0, as DOS-203 did on AMD,
    // so its first `iretq` raises #GP(0x20) in ring 0.
    EXPECTED_FAULTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_exit42_start, &toren_ut_exit42_end) };
    let got = run_wait(BAD_IRET, code, None);
    if got != Some(ExitStatus::Faulted(13)) {
        crate::test::line(format_args!("user_fault bad_iret got={:?}", got));
        ok = false;
    }
    ok
}

/// A system call in the user half's last instruction returns to the first address above it, which
/// is an error in the program and nothing else.
#[cfg(target_arch = "aarch64")]
fn last_instruction() -> bool {
    let mut page = alloc::vec![0u8; PAGE_SIZE as usize];
    // mov x8, #2 (yield); b to the last instruction: svc #0
    page[..8].copy_from_slice(&[0x48, 0x00, 0x80, 0xD2, 0xFE, 0x03, 0x00, 0x14]);
    page[PAGE_SIZE as usize - 4..].copy_from_slice(&[0x01, 0x00, 0x00, 0xD4]);
    let last = crate::arch::paging::USER_END - PAGE_SIZE;
    let seg = Segment { vaddr: last, bytes: &page, pages: 1, flags: MapFlags::RX };
    expect_user_fault();
    let got = process::spawn("user-last", process::Personality::Native, &[seg], last, None).ok().and_then(|p| p.wait(10_000));
    if got != Some(ExitStatus::Faulted(0x20)) {
        crate::test::line(format_args!("user_fault last instruction got={:?}", got));
    }
    got == Some(ExitStatus::Faulted(0x20))
}

// kprobe: read the address in the startup argument, which must fault.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_kprobe_start",
    "toren_ut_kprobe_start:",
    "mov rax, [rdi]", "xor edi, edi", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_kprobe_end",
    "toren_ut_kprobe_end:",
    ".text",
);

/// Page table isolation (DOS-247): on exactly where the CPU needs it. There a
/// program's page tables have the entry code, tables and stacks of the kernel
/// and nothing else, and a program that reads kernel memory finds nothing
/// mapped, where the CPU otherwise finds a page it may not read. The error
/// code of the page fault tells the two apart.
#[cfg(target_arch = "x86_64")]
pub fn test_page_table_isolation() -> bool {
    use crate::arch::{self, isolation, paging};
    unsafe extern "C" {
        static toren_ut_kprobe_start: u8;
        static toren_ut_kprobe_end: u8;
    }
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let on = isolation::on();
    let mut ok = on == arch::security().meltdown;
    if on {
        let Ok(space) = crate::mm::addrspace::AddressSpace::new() else { return false };
        ok &= space.map_new(CODE, 1, MapFlags { user: true, ..MapFlags::RW }, 1 << 20).is_ok();
        let mut found = paging::exposed(space.root());
        let mut expected = isolation::expected_pages();
        found.sort_unstable();
        expected.sort_unstable();
        let nx = paging::user_half_nx(space.root());
        // Only on failure: a line here would break up `selftest --json`.
        if found != expected || !nx {
            crate::test::line(format_args!("isolation pcid={} pages={} expected={} nx={nx}", isolation::pcid(), found.len(), expected.len()));
            ok = false;
        }
    }
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_kprobe_start, &toren_ut_kprobe_end) };
    let heap = alloc::boxed::Box::new(0u64);
    let Some(frame) = crate::mm::frame::alloc() else { return false };
    let probes = [
        ("text", test_page_table_isolation as *const () as u64),
        ("heap", &raw const *heap as u64),
        ("direct_map", frame.phys() + crate::mm::hhdm_offset()),
        ("stack", &raw const threads as u64),
    ];
    for (what, address) in probes {
        expect_user_fault();
        let seg = Segment { vaddr: CODE, bytes: code, pages: 1, flags: MapFlags::RX };
        let got = process::spawn_with(process::Identity::native("user-kprobe"), &[seg], CODE, None, &|_| Ok(address))
            .ok()
            .and_then(|p| p.wait(10_000));
        let reason = LAST_FAULT.lock().take().filter(|f| f.0 == address).map(|f| f.1);
        let want = if on { "not_mapped" } else { "other" };
        if got != Some(ExitStatus::Faulted(14)) || reason != Some(want) {
            crate::test::line(format_args!("isolation probe={what} got={got:?} reason={reason:?} want={want}"));
            ok = false;
        }
    }
    crate::mm::frame::free_block(frame);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// There is no isolation on aarch64, so the CPU must be one that does not need it.
#[cfg(target_arch = "aarch64")]
pub fn test_page_table_isolation() -> bool {
    let s = crate::arch::security();
    s.isolation == s.meltdown
}

/// The process that `process::start` sends to user mode with a bad SS.
#[cfg(target_arch = "x86_64")]
pub const BAD_IRET: &str = "user-bad-iret";

/// Systemanrop med pekare: `debug_write` med en giltig text och med pekare
/// till kärnminne, omappat minne, adress 0, ett intervall som flödar över,
/// för lång text, en text som går in på en omappad sida och ogiltig UTF-8
/// (alla ska ge `INVALID_ARGUMENT` utan fel i kärnan), och `clock_get` som
/// aldrig går bakåt. Programmet avslutas med 42 bara om alla svar stämmer,
/// och texten som skrevs är exakt `hello\n` (fångad, inte till konsolen).
pub fn test_user_io() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_io_start, &toren_ut_io_end) };
    let mut got = None;
    let text = crate::syscall::capture_debug_write(|| got = run_wait("user-io", code, None));
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("user_io got={:?}", got));
    }
    let ok = got == Some(ExitStatus::Exited(42)) && text == b"hello\n";
    ok & copy_checks() & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// `copy_to_user`/`copy_from_user` direkt: skrivning till en sida som bara är
/// läsbar för programmet vägras, ett intervall som går in på en omappad sida
/// vägras utan att något kopieras, och en kopiering över en sidgräns mellan
/// två mappade sidor går fram och tillbaka.
fn copy_checks() -> bool {
    use crate::mm::addrspace::{AddressSpace, UserCopyError};
    use crate::mm::frame;
    let Ok(space) = AddressSpace::new() else { return false };
    let user_end = crate::arch::paging::USER_END;
    let (a, b, ro) = (0x50_0000u64, 0x50_1000u64, 0x60_0000u64);
    for (va, flags) in [(a, MapFlags::RW), (b, MapFlags::RW), (ro, MapFlags::READ), (user_end - PAGE_SIZE, MapFlags::RW)] {
        let Some(p) = frame::alloc() else { return false };
        if space.map(va, p, flags).is_err() {
            return false;
        }
    }
    let data: alloc::vec::Vec<u8> = (0..64u8).collect();
    let mut back = [0u8; 64];
    let cross = b - 32;
    let mut ok = space.copy_to_user(cross, &data).is_ok()
        && space.copy_from_user(cross, &mut back).is_ok()
        && back[..] == data[..];
    ok &= space.copy_to_user(ro, &data) == Err(UserCopyError::NotMapped);
    // b + 4096 är inte mappad: inget får skrivas, inte heller på b.
    let tail = b + PAGE_SIZE - 16;
    ok &= space.copy_to_user(tail, &[0xEE; 32]) == Err(UserCopyError::NotMapped);
    let mut probe = [0u8; 16];
    ok &= space.copy_from_user(tail, &mut probe).is_ok() && probe == [0u8; 16];
    ok &= space.copy_from_user(u64::MAX - 8, &mut probe) == Err(UserCopyError::BadRange);
    ok &= space.copy_from_user(0x1000, &mut probe) == Err(UserCopyError::BadRange);
    // DOS-065: a buffer ending at the exclusive boundary is valid.
    let last = user_end - 1;
    let mut last_byte = [0];
    let exact_end = space.copy_to_user(last, &[0xa5]).is_ok()
        && space.copy_from_user(last, &mut last_byte).is_ok()
        && last_byte == [0xa5];
    if !exact_end {
        crate::test::line(format_args!("user_io exact_user_end fail"));
    }
    ok &= exact_end;
    ok &= space.copy_from_user(user_end - 8, &mut probe) == Err(UserCopyError::BadRange);
    ok
}

/// Minne och trådar: `mem_map` (skrivbart, W^X-vägran, felaktiga argument,
/// allt-eller-inget vid delvis överlapp), `mem_unmap`, `thread_create` med en
/// tråd som skriver en flagga och avslutar sig själv, och `exit` medan en
/// annan tråd snurrar: processen räknas som slut först när alla trådar
/// avslutats. Inget minne läcker.
pub fn test_user_mem() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_mem_start, &toren_ut_mem_end) };
    let got = run_wait("user-mem", code, None);
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("user_mem got={:?}", got));
    }
    (got == Some(ExitStatus::Exited(42))) & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Program på alla kärnor samtidigt (TSS, kärnstack och GS-bas per kärna):
/// två per kärna, nålade, alla avslutas med rätt kod och inget minne läcker.
pub fn test_user_smp() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_exit42_start, &toren_ut_exit42_end) };
    let cpus = crate::arch::smp::online_count();
    let mut procs = alloc::vec::Vec::new();
    for i in 0..2 * cpus {
        match run("user-smp", code, Some(i % cpus)) {
            Some(p) => procs.push(p),
            None => return false,
        }
    }
    let ok = procs.iter().all(|p| p.wait(20_000) == Some(ExitStatus::Exited(42)));
    drop(procs);
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}

/// Programavbilden och ingångspunkten kontrolleras innan något allokeras
/// (DOS-027, DOS-028): extrema storlekar, adressöverflöd, segment utanför
/// användarhalvan, överlappande och angränsande segment, segment i stacken
/// eller dess skyddssida, för många segment och sidor, samt ingångspunkter i
/// omappat minne, i ett icke-körbart segment, i kärnhalvan, icke-kanoniska,
/// precis efter ett segment och på 0. Varje fall ska ge exakt det väntade
/// felet. Därefter `spawn` med felaktiga avbilder: inget minne tas och ingen
/// tråd skapas.
pub fn test_user_image() -> bool {
    use crate::arch::paging::USER_END;
    use crate::mm::addrspace::USER_MIN;
    use process::{STACK_REGION, SpawnError as E, check_image};
    const P: u64 = PAGE_SIZE;
    fn seg(vaddr: u64, pages: u64, flags: MapFlags) -> Segment<'static> {
        Segment { vaddr, bytes: &[], pages, flags }
    }
    let rx = |v, n| seg(v, n, MapFlags::RX);
    let rw = |v, n| seg(v, n, MapFlags::RW);
    let wx = MapFlags { exec: true, ..MapFlags::RW };
    let big = alloc::vec![0u8; P as usize + 1];
    let many: alloc::vec::Vec<Segment> = (0..process::MAX_SEGMENTS as u64 + 1).map(|i| rx(CODE + i * P, 1)).collect();
    let max = process::MAX_IMAGE_PAGES;
    let stack_pages = process::USER_STACK_PAGES;
    let below_stack = STACK_REGION.start - P;
    let check = |name: &str, segs: &[Segment], entry: u64, want: Result<(), E>| {
        let got = check_image(segs, entry);
        let ok = match (&got, &want) {
            (Ok(_), Ok(())) => true,
            (Err(a), Err(b)) => core::mem::discriminant(a) == core::mem::discriminant(b),
            _ => false,
        };
        if !ok {
            crate::test::line(format_args!("user_image {} got={:?}", name, got));
        }
        ok
    };
    let mut ok = true;
    // DOS-027: storlekar och adresser.
    ok &= check("ok", &[rx(CODE, 1)], CODE, Ok(()));
    ok &= check("pages_max", &[rx(CODE, u64::MAX)], CODE, Err(E::BadRange));
    ok &= check("pages_2^52", &[rx(CODE, 1 << 52)], CODE, Err(E::BadRange));
    ok &= check("pages_2^40", &[rx(CODE, 1 << 40)], CODE, Err(E::BadRange));
    ok &= check("vaddr_wrap", &[rx(0xFFFF_FFFF_FFFF_F000, 2)], CODE, Err(E::BadRange));
    ok &= check("vaddr_kernel", &[rx(0xFFFF_8000_0000_0000, 1)], 0xFFFF_8000_0000_0000, Err(E::BadRange));
    ok &= check("cross_user_end", &[rx(USER_END - P, 2)], USER_END - P, Err(E::BadRange));
    ok &= check("below_min", &[rx(USER_MIN - P, 1)], USER_MIN - P, Err(E::BadRange));
    ok &= check("zero_page", &[rx(0, 1)], 0, Err(E::BadRange));
    ok &= check("unaligned", &[rx(CODE + 1, 1)], CODE + 1, Err(E::BadSegment));
    ok &= check("no_pages", &[rx(CODE, 0)], CODE, Err(E::BadSegment));
    ok &= check("bytes_too_long", &[Segment { vaddr: CODE, bytes: &big, pages: 1, flags: MapFlags::RX }], CODE, Err(E::BadSegment));
    ok &= check("w_and_x", &[seg(CODE, 1, wx)], CODE, Err(E::BadSegment));
    ok &= check("too_many_pages", &[rx(CODE, max - stack_pages + 1)], CODE, Err(E::TooLarge));
    ok &= check("max_pages", &[rx(CODE, max - stack_pages)], CODE, Ok(()));
    ok &= check("sum_too_large", &[rx(CODE, max / 2), rw(CODE + (max / 2) * P, max / 2)], CODE, Err(E::TooLarge));
    ok &= check("too_many_segments", &many, CODE, Err(E::TooLarge));
    // Överlapp: delvis, helt, inneslutet, angränsande (tillåtet).
    ok &= check("overlap_partial", &[rx(CODE, 2), rw(CODE + P, 2)], CODE, Err(E::Overlap));
    ok &= check("overlap_full", &[rx(CODE, 2), rw(CODE, 2)], CODE, Err(E::Overlap));
    ok &= check("overlap_inside", &[rx(CODE, 4), rw(CODE + P, 1)], CODE, Err(E::Overlap));
    ok &= check("overlap_reverse", &[rw(CODE + P, 1), rx(CODE, 4)], CODE, Err(E::Overlap));
    ok &= check("adjacent", &[rx(CODE, 2), rw(CODE + 2 * P, 2)], CODE, Ok(()));
    // Stacken och skyddssidan under den.
    ok &= check("stack_overlap", &[rx(STACK_REGION.start + P, 1)], STACK_REGION.start + P, Err(E::Overlap));
    ok &= check("stack_guard", &[rx(STACK_REGION.start, 1)], STACK_REGION.start, Err(E::Overlap));
    ok &= check("into_stack", &[rx(below_stack, 2)], below_stack, Err(E::Overlap));
    ok &= check("over_stack", &[rx(STACK_REGION.start - P, 8)], STACK_REGION.start - P, Err(E::Overlap));
    ok &= check("below_guard", &[rx(below_stack, 1)], below_stack, Ok(()));
    // DOS-028: ingångspunkten.
    ok &= check("entry_unmapped", &[rx(CODE, 1)], CODE + 16 * P, Err(E::BadEntry));
    ok &= check("entry_nx", &[rx(CODE, 1), rw(CODE + P, 1)], CODE + P, Err(E::BadEntry));
    ok &= check("entry_kernel", &[rx(CODE, 1)], 0xFFFF_FFFF_8000_0000, Err(E::BadEntry));
    ok &= check("entry_noncanonical", &[rx(CODE, 1)], USER_END, Err(E::BadEntry));
    ok &= check("entry_noncanonical_high", &[rx(CODE, 1)], 0x8000_0000_0000_0000, Err(E::BadEntry));
    ok &= check("entry_after_end", &[rx(CODE, 1)], CODE + P, Err(E::BadEntry));
    ok &= check("entry_last_byte", &[rx(CODE, 1)], CODE + P - 1, Ok(()));
    ok &= check("entry_zero", &[rx(CODE, 1)], 0, Err(E::BadEntry));
    ok &= check("no_segments", &[], CODE, Err(E::BadEntry));
    // `spawn` med felaktiga avbilder: inga sidor, inga trådar, ingen process.
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let bad: [(&[Segment], u64); 4] = [
        (&[rx(CODE, 1), rw(CODE + P, 1)], CODE + P),
        (&[rx(CODE, 2), rw(CODE + P, 2)], CODE),
        (&[rx(CODE, 1 << 40)], CODE),
        (&[rx(CODE, 1)], 0xFFFF_FFFF_8000_0000),
    ];
    for (segs, entry) in bad {
        if process::spawn("user-bad-image", process::Personality::Native, segs, entry, None).is_ok() {
            crate::test::line(format_args!("user_image spawn accepted entry={:#x}", entry));
            ok = false;
        }
    }
    drop(big);
    drop(many);
    ok & (crate::sched::list().len() == threads) & (crate::selftest::kept_frames() == kept)
}

/// FSGSBASE är av på varje kärna som är igång (DOS-029): CR4-biten läses
/// på varje kärna av en tråd som körs just där, och ett program som provar
/// `rdgsbase` får #UD på varje kärna. Med FSGSBASE på kunde ett program sätta
/// sin GS-bas till en adress i kärnhalvan, och undantagsstubben (som avgör
/// `swapgs` efter GS-basens tecken) skulle då tro att undantaget kom från
/// kärnan.
#[cfg(target_arch = "x86_64")]
pub fn test_fsgsbase() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static ON: AtomicU64 = AtomicU64::new(0);
    static CHECKED: AtomicU64 = AtomicU64::new(0);
    ON.store(0, Ordering::Relaxed);
    CHECKED.store(0, Ordering::Relaxed);
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut want = 0u64;
    let mut ok = true;
    for (cpu, _) in crate::arch::smp::cpus() {
        want |= 1 << cpu;
        let r = crate::sched::spawn_on(cpu, "fsgsbase-check", move || {
            let me = crate::arch::cpu_index();
            if crate::arch::user::fsgsbase_enabled() || me != cpu {
                ON.fetch_or(1 << cpu, Ordering::Relaxed);
            }
            CHECKED.fetch_or(1 << cpu, Ordering::Release);
        });
        ok &= r.is_ok();
    }
    let deadline = crate::sched::deadline_after_ms(5000);
    while CHECKED.load(Ordering::Acquire) != want && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
    let checked = CHECKED.load(Ordering::Acquire);
    let on = ON.load(Ordering::Relaxed);
    if checked != want || on != 0 {
        crate::test::line(format_args!("fsgsbase cpus={:#x} checked={:#x} on={:#x}", want, checked, on));
        ok = false;
    }
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_rdgsbase_start, &toren_ut_rdgsbase_end) };
    for (cpu, _) in crate::arch::smp::cpus() {
        EXPECTED_FAULTS.fetch_add(1, Ordering::Relaxed);
        let got = run("user-rdgsbase", code, Some(cpu)).and_then(|p| p.wait(10_000));
        if got != Some(ExitStatus::Faulted(6)) {
            crate::test::line(format_args!("fsgsbase rdgsbase cpu={} got={:?}", cpu, got));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}

/// Samtidiga trådavslut (DOS-030): fyra trådar per process gör
/// `thread_exit` i samma ögonblick, på flera kärnor, i många processer
/// samtidigt. Varje process ska sluta med `Exited(0)` och 0 trådar; förut
/// kunde två trådar båda tro att de inte var sist och lämna processen utan
/// status (då ger `wait` `None`).
pub fn test_thread_exit_race() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_threxit_start, &toren_ut_threxit_end) };
    let cpus = crate::arch::smp::online_count();
    let mut ok = true;
    for round in 0..16 {
        let mut procs = alloc::vec::Vec::new();
        // Inte bundna till kärnor: trådarna sprids ändå över alla kärnor av
        // schemaläggaren. (En bunden huvudtråd kunde svältas ut av de
        // snurrande trådarna med 16 kärnor; se CHANGELOG, eget fel.)
        // At most 8 processes (32 threads).
        for _ in 0..cpus.clamp(2, 8) {
            match run("user-threxit", code, None) {
                Some(p) => procs.push(p),
                None => return false,
            }
        }
        for p in &procs {
            let got = p.wait(20_000);
            if got != Some(ExitStatus::Exited(0)) || p.threads() != 0 {
                crate::test::line(format_args!("thread_exit_race round={} got={:?} threads={}", round, got, p.threads()));
                ok = false;
            }
        }
        // Städa bort trådarna innan nästa omgång (tråd- och stackplatserna
        // är begränsade).
        drop(procs);
        ok &= crate::sched::wait_threads(threads, 5000);
    }
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}

/// `debug_write` vid minnesbrist (DOS-033): bufferten allokeras fallibelt,
/// så programmet får NO_MEMORY och kärnan kör vidare. Felet injiceras för
/// exakt den storleken (3001 byte, ingen annan kod allokerar just den) och
/// bara en gång; nästa anrop lyckas.
pub fn test_debug_write_oom() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_dwoom_start, &toren_ut_dwoom_end) };
    let mut got = None;
    let text = crate::syscall::capture_debug_write(|| {
        crate::mm::heap::fail_next_alloc(3001, None);
        got = run_wait("user-dwoom", code, None);
    });
    crate::mm::heap::fail_next_alloc(0, None);
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("debug_write_oom got={:?} text={}", got, text.len()));
    }
    let ok = got == Some(ExitStatus::Exited(42)) && text.len() == 3001 && text.iter().all(|&b| b == 0);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// `mem_map` när en mellanliggande sidtabell inte kan skapas (DOS-034):
/// felkoden ska vara NO_MEMORY som vid annan minnesbrist, inget ska ligga
/// kvar, och samma anrop ska lyckas när minnet räcker igen. Felet injiceras
/// först när programmet kört igång (dess egna tabeller är redan skapade).
pub fn test_mem_map_table_oom() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_tblom_start, &toren_ut_tblom_end) };
    let Some(p) = run("user-tblom", code, None) else { return false };
    let flag = 0x1000_0000u64;
    let deadline = crate::time::ticks() + 5 * crate::time::HZ;
    let mut ready = false;
    while !ready && crate::time::ticks() < deadline {
        let mut v = [0u8; 8];
        ready = p.space().copy_from_user(flag, &mut v).is_ok() && u64::from_le_bytes(v) == 1;
        if !ready {
            crate::sched::sleep_ms(1);
        }
    }
    crate::arch::paging::fail_next_user_table(true);
    let mut ok = ready && p.space().copy_to_user(flag, &2u64.to_le_bytes()).is_ok();
    let got = p.wait(10_000);
    crate::arch::paging::fail_next_user_table(false);
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("mem_map_table_oom got={:?}", got));
        ok = false;
    }
    drop(p);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// FS and GS base per thread (ADR-0017 requirement 6, syscall 9
/// `thread_set_base`): set and read via `fs:`/`gs:`, invalid values (kernel
/// half, non-canonical, unknown register) are refused without changing
/// anything, a new thread starts at 0, the bases follow the thread through
/// switches and interrupts, and an exception with the user's GS base set is
/// handled correctly (DOS-029). Once pinned to each CPU (main thread) and
/// once unpinned.
pub fn test_user_tls() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symbols from the global_asm above.
    let code = unsafe { bytes(&toren_ut_tls_start, &toren_ut_tls_end) };
    let cpus = crate::arch::smp::online_count();
    let mut ok = true;
    for cpu in (0..cpus.min(8)).map(Some).chain([None]) {
        let got = run_wait("user-tls", code, cpu);
        if got != Some(ExitStatus::Exited(42)) {
            crate::test::line(format_args!("user_tls cpu={:?} got={:?}", cpu, got));
            ok = false;
        }
        ok &= crate::sched::wait_threads(threads, 3000);
    }
    #[cfg(target_arch = "x86_64")]
    {
        // An exception with the user's GS base set (once: every `USER_FAULT`
        // is counted by test mode and lands in the 32-entry event log).
        // SAFETY: symbols from the global_asm above.
        let gsfault = unsafe { bytes(&toren_ut_gsfault_start, &toren_ut_gsfault_end) };
        EXPECTED_FAULTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let got = run_wait("user-gsfault", gsfault, None);
        if got != Some(ExitStatus::Faulted(6)) {
            crate::test::line(format_args!("user_tls gsfault got={:?}", got));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

// asks: calls `cap_info(0)` for ever and ends with 1 when the answer is not `INVALID_HANDLE`. asks_locked: gives that call up
// first, and ends with 1 when the answer is not `NOT_SUPPORTED`, or with 2 if it could not give it up.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_asks_locked_start",
    "toren_ut_asks_locked_start:",
    "mov ebx, {not_supported}",
    "mov eax, {give_up}", "mov edi, 1 << {cap_info}", "xor esi, esi", "xor edx, edx", "xor r10d, r10d", "xor r8d, r8d", "xor r9d, r9d", "syscall",
    "mov edi, 2", "test rax, rax", "jnz 3f", "jmp 2f",
    ".global toren_ut_asks_start",
    "toren_ut_asks_start:",
    "mov ebx, {invalid_handle}",
    "2:", "mov eax, {cap_info}", "xor edi, edi", "syscall", "cmp rax, rbx", "je 2b",
    "mov edi, 1",
    "3:", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_asks_end",
    "toren_ut_asks_end:",
    ".text",
    not_supported = const crate::syscall::NOT_SUPPORTED,
    invalid_handle = const crate::syscall::INVALID_HANDLE,
    give_up = const crate::syscall::SYS_GIVE_UP_SYSCALLS,
    cap_info = const crate::syscall::SYS_CAP_INFO,
);

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    static toren_ut_asks_locked_start: u8;
    static toren_ut_asks_start: u8;
    static toren_ut_asks_end: u8;
}

/// What a program has given up (`give_up_syscalls`) goes with it when it moves to another CPU in the middle of a call
/// (DOS-341). One that gave up nothing is not refused what the next program on its old CPU gave up, and one that gave up a
/// call does not get it when the next program there gave up nothing.
#[cfg(target_arch = "x86_64")]
pub fn test_given_up_moves() -> bool {
    use crate::testhook::move_threads;
    const MOVES: u64 = 200;
    if crate::arch::smp::online_count() < 2 {
        return true;
    }
    let threads = crate::sched::list().len();
    // SAFETY: symbols from the global_asm above, in this order.
    let (locked, free) = unsafe { (bytes(&toren_ut_asks_locked_start, &toren_ut_asks_end), bytes(&toren_ut_asks_start, &toren_ut_asks_end)) };
    let mut ok = true;
    for (name, personality, program, behind) in
        [("wrongly_refused", process::Personality::Native, free, u64::MAX), ("wrongly_allowed", process::Personality::Linux, locked, 0)]
    {
        let segment = Segment { vaddr: CODE, bytes: program, pages: 1, flags: MapFlags::RX };
        let Ok(p) = process::spawn("user-asks", personality, &[segment], CODE, None) else { return false };
        // Not before it has given up its call.
        while p.status().is_none() && personality == process::Personality::Linux && !p.locked_in() {
            crate::sched::sleep_ms(1);
        }
        move_threads(p.id, behind);
        let mut moves = 0;
        for _ in 0..5000 {
            if p.status().is_some() || moves >= MOVES {
                break;
            }
            crate::sched::sleep_ms(2);
            moves += move_threads(p.id, behind);
        }
        move_threads(0, 0);
        let status = p.status();
        p.kill();
        if status.is_some() || moves < MOVES {
            crate::test::line(format_args!("given_up_moves {name}: status={status:?} moves={moves}"));
            ok = false;
        }
        p.wait(5000);
    }
    // The next test counts threads and pages.
    ok & crate::sched::wait_threads(threads, 5000)
}

/// Personality per process (ADR-0017 requirement 1) and `syscall_redirect`
/// (ABI 0.46): a process with the Linux personality redirects its calls while
/// native programs on the same CPUs work at the same time, and those cannot
/// redirect theirs. An unknown personality creates no process.
#[cfg(target_arch = "x86_64")]
pub fn test_personality() -> bool {
    use process::Personality;
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut ok = matches!(Personality::from_raw(0), Ok(Personality::Native)) && matches!(Personality::from_raw(1), Ok(Personality::Linux));
    ok &= matches!(Personality::from_raw(2), Err(process::SpawnError::NotSupported));
    ok &= matches!(Personality::from_raw(u32::MAX), Err(process::SpawnError::NotSupported));
    // SAFETY: symbols from the global_asm above.
    let linux = unsafe { bytes(&toren_ut_linux_start, &toren_ut_linux_end) };
    let native = unsafe { bytes(&toren_ut_exit42_start, &toren_ut_exit42_end) };
    // SAFETY: as above.
    let refused = unsafe { bytes(&toren_ut_native_redirect_start, &toren_ut_native_redirect_end) };
    let cpus = crate::arch::smp::online_count().min(8);
    for _ in 0..2 {
        let mut procs = alloc::vec::Vec::new();
        for cpu in 0..cpus {
            let seg = Segment { vaddr: CODE, bytes: linux, pages: 1, flags: MapFlags::RX };
            let programs = [
                process::spawn("user-linux", Personality::Linux, &[seg], CODE, Some(cpu)).ok(),
                run("user-exit42", native, Some(cpu)),
                run("user-native", refused, Some(cpu)),
            ];
            for p in programs {
                match p {
                    Some(p) => procs.push((p, ExitStatus::Exited(42))),
                    None => return false,
                }
            }
        }
        for (p, want) in &procs {
            let got = p.wait(10_000);
            if got != Some(*want) {
                crate::test::line(format_args!("personality {:?} got={:?} want={:?}", p.personality(), got, want));
                ok = false;
            }
        }
        drop(procs);
        ok &= crate::sched::wait_threads(threads, 5000);
    }
    ok & (crate::selftest::kept_frames() == kept)
}

/// Varje kärna har tre egna IST-stackar (dubbelfel, NMI, maskinkontroll),
/// och IDT:n skickar just de tre undantagen dit (DOS-025).
#[cfg(target_arch = "x86_64")]
pub fn test_ist() -> bool {
    use crate::arch::gdt;
    let gates = crate::arch::idt::gate_ist(8) == gdt::IST_DOUBLE_FAULT
        && crate::arch::idt::gate_ist(2) == gdt::IST_NMI
        && crate::arch::idt::gate_ist(18) == gdt::IST_MACHINE_CHECK
        && (0u8..=31).filter(|v| ![2, 8, 18].contains(v)).all(|v| crate::arch::idt::gate_ist(v) == 0);
    let mut seen = alloc::vec::Vec::new();
    let mut stacks = true;
    for (cpu, _) in crate::arch::smp::cpus() {
        match gdt::ist_tops(cpu) {
            Some(tops) => {
                stacks &= tops.iter().all(|&t| t != 0 && !seen.contains(&t));
                seen.extend_from_slice(&tops);
            }
            None => stacks = false,
        }
    }
    gates && stacks
}

// Waits for Linux programs on aarch64 (tests/aarch64-selftests.txt): a test that did not run must
// not pass.
#[cfg(not(target_arch = "x86_64"))]
pub fn test_personality() -> bool {
    false
}
