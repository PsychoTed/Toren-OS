//! Self-test for the floating-point and SIMD registers of user programs (DOS-233, `arch::fpu`).

use super::{CODE, bytes, run_wait};
use crate::mm::{MapFlags, PAGE_SIZE};
use crate::process::{self, ExitStatus, Process, Segment};
use alloc::sync::Arc;
use alloc::vec::Vec;

// One program, whose startup argument selects what it does:
//
//   bit 32 set: fill every register from the seed in bits 0-31 and exit 42 at once.
//   bit 33 set: fill them, start a second thread at `fresh`, and yield until that ends the process.
//   bit 34 set: raise an unmasked SSE exception (1/0), then exit 42 if nothing happened.
//   0:          `fresh`: exit 42 if every register has its initial value.
//   otherwise:  fill them, then compare them 300 times with system calls and long stretches without
//               any (so the timer interrupts) in between. Exits with 42 | (times on another CPU
//               than the last time, at most 255) << 8 (aarch64: 0).
//
// Exit 1 = a register had the wrong value, 2 = `thread_create` failed.
// The aarch64 version is in aarch64.s.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_usertest,\"a\"",
    ".global toren_ut_fpu_start",
    "toren_ut_fpu_start:",
    "test rdi, rdi",
    "jz 50f",
    "mov r12, rdi",
    "bt r12, 34", "jc 60f",
    // r14 = the wanted image, r13 = the registers read back, both 64-byte aligned.
    "and rsp, -64",
    "sub rsp, 512", "mov r14, rsp",
    "sub rsp, 512", "mov r13, rsp",
    // The upper halves of YMM0-15: those wanted at rsp + 256, those read back at rsp.
    "sub rsp, 512",
    "fxsave64 [r14]",
    // ST0-7 (80 bits each) and XMM0-15: bytes no other seed gives.
    "lea rdi, [r14 + 32]", "mov ecx, 48", "mov eax, r12d",
    "2: imul rax, rax, 0x41C64E6D", "add rax, 0x3039", "or rax, 1", "mov [rdi], rax", "add rdi, 8", "dec ecx", "jnz 2b",
    "lea rdi, [r14 + 32]", "mov ecx, 8",
    "2: and qword ptr [rdi + 8], 0xffff", "add rdi, 16", "dec ecx", "jnz 2b",
    // Control words: 53-bit precision, rounding mode from the seed. All tags in use.
    "mov eax, r12d", "and eax, 3", "mov ecx, eax",
    "shl eax, 10", "or eax, 0x027F", "mov [r14], ax",
    "mov byte ptr [r14 + 4], 0xFF",
    "shl ecx, 13", "or ecx, 0x1F80", "mov [r14 + 24], ecx",
    "fxrstor64 [r14]",
    // Leave x87 opcode, instruction and data pointers behind too: by the instructions, and from the
    // image on processors that load them from there. They are not compared below.
    "mov word ptr [r14 + 6], 0x123", "mov dword ptr [r14 + 8], 0x12345678", "mov dword ptr [r14 + 16], 0x23456789",
    "fld st(0)", "fstp tbyte ptr [r13]", "fxrstor64 [r14]",
    "mov eax, 1", "cpuid", "bt ecx, 27", "jnc 7f",
    "lea rdi, [rsp + 256]", "mov ecx, 32", "lea eax, [r12d + 77]",
    "2: imul rax, rax, 0x41C64E6D", "add rax, 0x3039", "or rax, 1", "mov [rdi], rax", "add rdi, 8", "dec ecx", "jnz 2b",
    ".irp i, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15",
    "vinsertf128 ymm\\i, ymm\\i, xmmword ptr [rsp + 256 + 16 * \\i], 1",
    ".endr",
    "7:",
    "bt r12, 32", "jc 42f",
    "bt r12, 33", "jc 30f",
    "mov eax, 1", "cpuid", "shr ebx, 24", "mov ebp, ebx",
    "xor r12d, r12d",
    "mov r15d, 300",
    "3:",
    "mov ecx, 100000", "4: dec ecx", "jnz 4b",
    "test r15d, 7", "jnz 5f",
    "mov eax, 2", "syscall",
    "5:",
    "fxsave64 [r13]",
    // Control, status and tag words, then MXCSR, then the registers.
    "mov eax, [r13]", "cmp eax, [r14]", "jne 41f",
    "mov al, [r13 + 4]", "cmp al, [r14 + 4]", "jne 41f",
    "mov eax, [r13 + 24]", "cmp eax, [r14 + 24]", "jne 41f",
    "lea rsi, [r13 + 32]", "lea rdi, [r14 + 32]", "mov ecx, 48", "repe cmpsq", "jne 41f",
    "mov eax, 1", "cpuid", "bt ecx, 27", "jnc 7f",
    ".irp i, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15",
    "vextractf128 xmmword ptr [rsp + 16 * \\i], ymm\\i, 1",
    ".endr",
    "mov rsi, rsp", "lea rdi, [rsp + 256]", "mov ecx, 32", "repe cmpsq", "jne 41f",
    "7:",
    "mov eax, 1", "cpuid", "shr ebx, 24", "cmp ebp, ebx", "je 6f",
    "mov ebp, ebx", "cmp r12d, 255", "je 6f", "inc r12d",
    "6:",
    "dec r15d", "jnz 3b",
    "mov edi, r12d", "shl edi, 8", "or edi, 42", "mov eax, 1", "syscall", "ud2",
    // A second thread of the same program.
    "30:",
    "mov eax, 6", "lea rdi, [rip + 50f]", "lea rsi, [rsp - 4096]", "xor edx, edx", "syscall",
    "test rax, rax", "jnz 43f",
    "31: mov eax, 2", "syscall", "jmp 31b",
    // `fresh`. First the x87 environment (the pointers are only visible there on some CPUs), then
    // the rest. FNSTENV masks the exceptions, so the control word is read from its copy.
    "50:",
    "and rsp, -64",
    "sub rsp, 512",
    "fnstenv [rsp]",
    "cmp word ptr [rsp], 0x037F", "jne 41f",
    "cmp word ptr [rsp + 4], 0", "jne 41f",
    "cmp word ptr [rsp + 8], 0xFFFF", "jne 41f",
    "cmp dword ptr [rsp + 12], 0", "jne 41f",
    "test word ptr [rsp + 18], 0x7FF", "jnz 41f",
    "cmp dword ptr [rsp + 20], 0", "jne 41f",
    "fxsave64 [rsp]",
    "cmp dword ptr [rsp + 24], 0x1F80", "jne 41f",
    "lea rdi, [rsp + 32]", "mov ecx, 48", "xor eax, eax", "repe scasq", "jne 41f",
    "mov eax, 1", "cpuid", "bt ecx, 27", "jnc 42f",
    ".irp i, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15",
    "vextractf128 xmmword ptr [rsp + 16 * \\i], ymm\\i, 1",
    ".endr",
    "mov rdi, rsp", "mov ecx, 32", "xor eax, eax", "repe scasq", "jne 41f",
    "jmp 42f",
    "60:",
    "push 0x1D80", "ldmxcsr dword ptr [rsp]",
    "mov eax, 0x3F800000", "movd xmm0, eax", "xorps xmm1, xmm1", "divss xmm0, xmm1",
    "42: mov edi, 42", "mov eax, 1", "syscall", "ud2",
    "41: mov edi, 1", "mov eax, 1", "syscall", "ud2",
    "43: mov edi, 2", "mov eax, 1", "syscall", "ud2",
    ".global toren_ut_fpu_end",
    "toren_ut_fpu_end:",
    ".text",
);

unsafe extern "C" {
    static toren_ut_fpu_start: u8;
    static toren_ut_fpu_end: u8;
}

const LEAVE: u64 = 1 << 32;
const THREAD: u64 = 1 << 33;
#[cfg(target_arch = "x86_64")]
const SSE_FAULT: u64 = 1 << 34;

fn code() -> &'static [u8] {
    // SAFETY: symbols from the global_asm above.
    unsafe { bytes(&toren_ut_fpu_start, &toren_ut_fpu_end) }
}

fn start(arg: u64, cpu: Option<usize>) -> Result<Arc<Process>, process::SpawnError> {
    let seg = Segment { vaddr: CODE, bytes: code(), pages: 1, flags: MapFlags::RX };
    process::spawn_with(process::Identity::native("user-fpu"), &[seg], CODE, cpu, &move |_| Ok(arg))
}

fn finish(what: &str, p: Result<Arc<Process>, process::SpawnError>) -> Option<u32> {
    let got = p.ok().and_then(|p| p.wait(20_000));
    match got {
        Some(ExitStatus::Exited(code)) if code & 0xFF == 42 => Some(code >> 8),
        _ => {
            crate::test::line(format_args!("user_fpu {what} got={got:?}"));
            None
        }
    }
}

/// The registers of a user thread are its own: they survive system calls, timer interrupts and moves
/// between CPUs while other programs use theirs; a new process and a new thread start with the
/// initial values, on a CPU where another program just ended or is still running; and running out of
/// memory for them is an error from the start, not a program without them.
pub fn test_user_fpu() -> bool {
    assert!(code().len() <= PAGE_SIZE as usize);
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let cpus = crate::arch::smp::online_count();
    let mut ok = control_bits();

    // More programs than CPUs, so they are switched against each other and move.
    let mut moves = 0;
    for round in 0..5u64 {
        let running: Vec<_> = (0..(cpus + 2).min(8) as u64).map(|k| start(1 + k + 16 * round, None)).collect();
        // A program cannot see which CPU it runs on there: the scheduler tells.
        #[cfg(target_arch = "aarch64")]
        {
            moves += moves_until_done(&running);
        }
        for p in running {
            match finish("keep", p) {
                Some(n) => moves += n,
                None => ok = false,
            }
        }
        ok &= crate::sched::wait_threads(threads, 5000);
        if cpus == 1 || moves > 0 {
            break;
        }
    }
    if cpus > 1 && moves == 0 {
        crate::test::line(format_args!("user_fpu no program changed CPU"));
        ok = false;
    }

    for (cpu, _) in crate::arch::smp::cpus() {
        // After a program that ended with its registers full, and next to one that keeps them full.
        ok &= finish("leave", start(LEAVE | 7, Some(cpu))).is_some();
        ok &= finish("fresh after exit", start(0, Some(cpu))).is_some();
        let busy = start(9, Some(cpu));
        for _ in 0..4 {
            ok &= finish("fresh beside", start(0, Some(cpu))).is_some();
        }
        ok &= finish("busy", busy).is_some();
    }
    for _ in 0..4 {
        ok &= finish("thread", start(THREAD | 11, None)).is_some();
    }
    ok &= crate::sched::wait_threads(threads, 5000);

    #[cfg(target_arch = "x86_64")]
    {
        // #XM ends the program, and only the program. QEMU's TCG never raises it (8.2, any CPU model).
        let tcg = core::arch::x86_64::__cpuid(0x4000_0000).ebx.to_le_bytes() == *b"TCGT";
        if !tcg {
            super::expect_user_fault();
        }
        let got = start(SSE_FAULT, None).ok().and_then(|p| p.wait(10_000));
        if got != Some(if tcg { ExitStatus::Exited(42) } else { ExitStatus::Faulted(19) }) {
            crate::test::line(format_args!("user_fpu sse exception tcg={tcg} got={got:?}"));
            ok = false;
        }
    }

    // No memory for the save area, whose size nothing else in `spawn` asks for.
    crate::mm::heap::fail_next_alloc(size_of::<crate::arch::fpu::State>(), Some(crate::arch::cpu_index()));
    let refused = start(0, None);
    crate::mm::heap::fail_next_alloc(0, None);
    if !matches!(refused, Err(process::SpawnError::Thread(crate::sched::SpawnError::NoMemory))) {
        crate::test::line(format_args!("user_fpu no memory: started={}", refused.is_ok()));
        ok = false;
    }
    drop(refused);
    ok & (run_wait("user-fpu", code(), None) == Some(ExitStatus::Exited(42)))
        & crate::sched::wait_threads(threads, 5000)
        & (crate::selftest::kept_frames() == kept)
}

/// How many times the threads of `running` were seen on another CPU than the last time.
#[cfg(target_arch = "aarch64")]
fn moves_until_done(running: &[Result<Arc<Process>, process::SpawnError>]) -> u32 {
    let mut last = alloc::collections::BTreeMap::new();
    let mut moves = 0;
    let deadline = crate::sched::deadline_after_ms(20_000);
    while running.iter().flatten().any(|p| p.status().is_none()) && crate::time::ticks() < deadline {
        for t in crate::sched::list() {
            if running.iter().flatten().any(|p| p.id == t.pid) && last.insert(t.id, t.cpu).is_some_and(|cpu| cpu != t.cpu) {
                moves += 1;
            }
        }
        crate::sched::sleep_ms(1);
    }
    moves
}

/// The control registers of every CPU that runs, read there.
fn control_bits() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static GOOD: AtomicU64 = AtomicU64::new(0);
    GOOD.store(0, Ordering::Relaxed);
    let mut want = 0u64;
    for (cpu, _) in crate::arch::smp::cpus() {
        want |= 1 << cpu;
        let _ = crate::sched::spawn_on(cpu, "fpu-check", move || {
            if crate::arch::cpu_index() == cpu && crate::arch::fpu::controls_ok() {
                GOOD.fetch_or(1 << cpu, Ordering::Release);
            }
        });
    }
    let deadline = crate::sched::deadline_after_ms(5000);
    while GOOD.load(Ordering::Acquire) != want && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
    let good = GOOD.load(Ordering::Acquire);
    if good != want {
        crate::test::line(format_args!("user_fpu cpus={want:#x} controls_ok={good:#x}"));
    }
    good == want
}
