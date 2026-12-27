//! Self-test for 32-bit code in programs (`arch::compat`).

use super::{CODE, bytes};
use crate::mm::{MapFlags, PAGE_SIZE};
use crate::process::{self, ExitStatus, Personality, Process, Segment};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// A page that the program can write, below 4 GiB. The program finds what to do in its first words, and
/// 32-bit code has its stack in the middle.
const DATA: u64 = 0x50_0000;

/// What the program does, in the first word of `DATA`.
const ASK: u32 = 1;
const CONFINE: u32 = 2;
const HANDLER: u32 = 4;
const PROBE: u32 = 8;
/// What its 32-bit code does, in the second word.
const WORK: u32 = 0;
const INT: u32 = 1;
const SYSENTER: u32 = 2;
const SYSCALL: u32 = 3;
const UNDEFINED: u32 = 4;
const WILD: u32 = 5;
const BAD_SELECTOR: u32 = 6;
const KERNEL_DATA: u32 = 7;
const FAR_CALL: u32 = 8;

// `DATA`: the two words above, the base for the data segment, the tag that is 4 bytes into that segment.
//
// `ASK`: base 4 GiB is refused, then ask for 32-bit code with the wanted one. `CONFINE`: give up a call
// first, and then asking must be refused. `HANDLER`: have a runtime that gets the exceptions. Then go to
// the 32-bit code and back. Exits 42, or 1-7 for what went wrong.
//
// `PROBE`: never go there. Look for a long time whether the segments of another thread can be seen.
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_compat_start",
    "toren_ut_compat_start:",
    "mov r15d, {data}",
    "mov r14d, [r15]",
    "test r14d, {probe}", "jnz 60f",
    "test r14d, {confine}", "jz 2f",
    "mov ebx, 2", "movabs rdi, 1 << 43", "mov eax, 59", "syscall", "test rax, rax", "jnz 90f",
    "2:",
    "test r14d, {ask}", "jz 3f",
    "mov ebx, 3", "mov edi, 3", "movabs rsi, 1 << 32", "mov eax, 9", "syscall", "cmp rax, 5", "jne 90f",
    "mov ebx, 4", "mov edi, 3", "mov esi, [r15 + 8]", "mov eax, 9", "syscall",
    "xor ecx, ecx", "mov edx, 5", "test r14d, {confine}", "cmovnz ecx, edx", "cmp rax, rcx", "jne 90f",
    "3:",
    "test r14d, {handler}", "jz 4f",
    "mov ebx, 5",
    "lea rsi, [rip + toren_ut_compat_runtime]", "mov rdi, rsi", "lea rdx, [rip + toren_ut_compat_end]", "sub rdx, rsi",
    "xor r10d, r10d", "xor r8d, r8d", "xor r9d, r9d",
    "mov eax, 49", "syscall", "test rax, rax", "jnz 90f",
    "jmp 80f",
    // To 32-bit code, with a stack below 4 GiB. Far jumps take their address from memory here:
    // older QEMU gets `iret` and `retf` wrong in a program when the kernel has SMAP on.
    "4:",
    "mov ebx, r15d", "mov esi, [r15 + 4]", "mov edi, [r15 + 12]", "lea rbp, [rip + 50f]",
    "lea rax, [rip + 40f]",
    "lea esp, [r15 + 0x800]",
    "mov [r15 + 0x50], eax", "mov dword ptr [r15 + 0x54], 0x23", "mov [r15 + 0x58], ebp", "mov dword ptr [r15 + 0x5c], 0x33",
    "jmp fword ptr [r15 + 0x50]",
    ".code32",
    "40:",
    "mov eax, 0x2b", "mov ds, eax", "mov es, eax", "mov eax, 0x63", "mov fs, eax",
    "cmp esi, {int}", "je 41f", "cmp esi, {sysenter}", "je 42f", "cmp esi, {syscall}", "je 43f",
    "cmp esi, {undefined}", "je 44f", "cmp esi, {wild}", "je 45f", "cmp esi, {bad_selector}", "je 46f",
    "cmp esi, {kernel_data}", "je 47f", "cmp esi, {far_call}", "je 48f",
    "mov ecx, 4000000",
    "3:",
    "cmp dword ptr fs:[4], edi", "jne 49f",
    "push ecx", "pop edx", "cmp edx, ecx", "jne 49f",
    "mov dword ptr [ebx + 0x40], ecx", "cmp dword ptr es:[ebx + 0x40], ecx", "jne 49f",
    "dec ecx", "jnz 3b",
    "mov eax, ds", "cmp eax, 0x2b", "jne 49f", "mov eax, es", "cmp eax, 0x2b", "jne 49f",
    "mov eax, fs", "cmp eax, 0x63", "jne 49f",
    "39:",
    "mov edx, 0x600d",
    "38:",
    "jmp fword ptr [ebx + 0x58]",
    "41:", "mov eax, 1", "mov ebx, 42", "int 0x80", "jmp 49f",
    "42:", "mov ecx, esp", "mov edx, ebp", "sysenter", "jmp 49f",
    "43:", "mov eax, 1", "mov edi, 43", "syscall", "cmp eax, -38", "jne 49f", "jmp 39b",
    "44:", "ud2",
    "45:", "mov eax, 0xfffffff0", "jmp eax",
    // The first entry after the table.
    "46:", "mov eax, 0x6b", "mov fs, eax", "jmp 49f",
    "47:", "mov eax, 0x10", "mov ds, eax", "jmp 49f",
    // To the kernel's code segment.
    "48:", "mov dword ptr [ebx + 0x5c], 0x08", "jmp fword ptr [ebx + 0x58]",
    "49:", "xor edx, edx", "jmp 38b",
    ".code64",
    // Back in 64-bit code.
    "50:",
    "mov ebx, 6", "cmp edx, 0x600d", "jne 90f",
    "mov ebx, 7", "mov eax, ss", "cmp eax, 0x2b", "jne 90f",
    "91:", "mov ebx, 42",
    "90:", "mov edi, ebx", "mov eax, 1", "syscall", "ud2",
    // `verr` says whether a selector could be loaded, without an exception.
    "60:",
    "mov ecx, 8000000", "mov ebx, 1",
    "mov eax, 0x2b", "verr ax", "jnz 90b",
    "61:",
    "mov eax, 0x63", "verr ax", "jz 90b",
    "mov eax, 0x23", "verr ax", "jz 90b",
    "mov eax, ds", "mov edx, es", "or eax, edx", "mov edx, fs", "or eax, edx", "jnz 90b",
    "dec ecx", "jnz 61b",
    "jmp 91b",
    "toren_ut_compat_runtime:",
    "80:",
    // The second time it is a system call of the program, which is always to end: 81.
    "mov r15d, {data}", "bts dword ptr [r15 + 0x44], 0", "jc 81f",
    "lea rsi, [rip + 85f]", "lea rdx, [r15 + 0x900]", "xor edi, edi", "xor r10d, r10d", "xor r8d, r8d", "xor r9d, r9d",
    "mov eax, 56", "syscall", "test rax, rax", "jz 4b",
    "mov edi, 5",
    "81:", "mov eax, 1", "syscall",
    // The exception's number, and the segments that the program had.
    "85:",
    "mov ebx, 1", "cmp qword ptr [rdi + 19 * 8], 6", "jne 86f",
    "mov ebx, 2", "cmp qword ptr [rdi + 18 * 8], 0x2b0023", "jne 86f",
    "mov ebx, 3", "mov eax, cs", "cmp eax, 0x33", "jne 86f",
    "mov ebx, 4", "mov eax, fs", "cmp eax, 0x63", "jne 86f",
    "mov ebx, 42",
    "86:", "mov edi, ebx", "jmp 81b",
    ".global toren_ut_compat_end",
    "toren_ut_compat_end:",
    ".section .text",
    data = const DATA,
    ask = const ASK,
    confine = const CONFINE,
    handler = const HANDLER,
    probe = const PROBE,
    int = const INT,
    sysenter = const SYSENTER,
    syscall = const SYSCALL,
    undefined = const UNDEFINED,
    wild = const WILD,
    bad_selector = const BAD_SELECTOR,
    kernel_data = const KERNEL_DATA,
    far_call = const FAR_CALL,
);

unsafe extern "C" {
    static toren_ut_compat_start: u8;
    static toren_ut_compat_end: u8;
}

/// `number` tells the programs that run at the same time apart: each has its own base and its own tag.
fn start(personality: Personality, flags: u32, code: u32, number: u32, cpu: Option<usize>) -> Option<Arc<Process>> {
    let base = DATA as u32 + 0x100 * (1 + number % 3);
    let tag = 0xc0de_0000 | number;
    let mut data = [0; 0x404];
    for (at, word) in [(0, flags), (4, code), (8, base), (12, tag), (0x100 * (1 + number as usize % 3) + 4, tag)] {
        data.get_mut(at..at + 4)?.copy_from_slice(&word.to_le_bytes());
    }
    // SAFETY: symbols from the global_asm above, in this order.
    let program = unsafe { bytes(&toren_ut_compat_start, &toren_ut_compat_end) };
    let pages = program.len().div_ceil(PAGE_SIZE as usize) as u64;
    let segments = [
        Segment { vaddr: CODE, bytes: program, pages, flags: MapFlags::RX },
        Segment { vaddr: DATA, bytes: &data, pages: 1, flags: MapFlags::RW },
    ];
    process::spawn("user-32", personality, &segments, CODE, cpu).ok()
}

/// Several threads of 32-bit code on every CPU, each with a segment of its own, and native programs between
/// them that must see nothing of it. Then the ways that must be closed: for programs that did not ask, that
/// may not, and from 32-bit code to the kernel.
pub fn test_user_compat() -> bool {
    use Personality::{Linux, Native};
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut ok = true;

    let cpus = crate::arch::smp::online_count();
    let mut programs = Vec::new();
    for cpu in (0..cpus.min(8)).map(Some).chain([None]) {
        for number in 0..3 {
            let number = number + 3 * cpu.unwrap_or(cpus) as u32;
            programs.push(start(Linux, ASK, WORK, number, cpu));
        }
        programs.push(start(Native, PROBE, 0, 0, cpu));
        programs.push(start(Linux, PROBE, 0, 0, cpu));
    }
    for program in &programs {
        let got = program.as_ref().and_then(|p| p.wait(60_000));
        if got != Some(ExitStatus::Exited(42)) {
            crate::test::line(format_args!("user_compat together got={:?}", got));
            ok = false;
        }
    }
    drop(programs);

    const DONE: ExitStatus = ExitStatus::Exited(42);
    const UD: ExitStatus = ExitStatus::Faulted(6);
    const GP: ExitStatus = ExitStatus::Faulted(13);
    const PF: ExitStatus = ExitStatus::Faulted(14);
    let cases: [(&str, Personality, u32, u32, &[ExitStatus]); 12] = [
        ("not_asked", Linux, 0, WORK, &[GP]),
        ("native", Native, 0, WORK, &[GP]),
        // The number is refused, not only the base that the program tries first.
        ("native_asks", Native, ASK, WORK, &[ExitStatus::Exited(4)]),
        ("confined", Linux, ASK | CONFINE, WORK, &[GP]),
        ("int", Linux, ASK, INT, &[GP]),
        // Intel: SYSENTER_CS is 0. AMD does not have the instruction in long mode.
        ("sysenter", Linux, ASK, SYSENTER, &[GP, UD]),
        // AMD: refused with a number, and the program goes on. Intel does not have the instruction in 32-bit
        // code, and the handler gets the exception.
        ("syscall", Linux, ASK | HANDLER, SYSCALL, &[DONE]),
        ("wild", Linux, ASK, WILD, &[PF]),
        ("bad_selector", Linux, ASK, BAD_SELECTOR, &[GP]),
        ("kernel_data", Linux, ASK, KERNEL_DATA, &[GP]),
        ("far_call", Linux, ASK, FAR_CALL, &[GP]),
        ("handler", Linux, ASK | HANDLER, UNDEFINED, &[DONE]),
    ];
    for (name, personality, flags, code, want) in cases {
        if matches!(want, [ExitStatus::Faulted(_), ..]) {
            super::expect_user_fault();
        }
        let got = start(personality, flags, code, 1, None).and_then(|p| p.wait(10_000));
        if !got.is_some_and(|got| want.contains(&got)) {
            crate::test::line(format_args!("user_compat {name} got={got:?} want={want:?}"));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}
