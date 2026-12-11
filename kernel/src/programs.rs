//! Built-in user-mode programs for `run` (0.4 step 4).
//!
//! There is no filesystem in the kernel yet (TFS comes in 0.8), so the
//! programs that `run` can start are small position-independent assembler
//! programs compiled into the kernel. Like the self-test programs they live
//! in `.rodata` and are only ever copied into a new address space, never
//! executed where they are. They call the kernel per docs/ABI.md.

use crate::i18n::Msg;
use crate::mm::{MapFlags, PAGE_SIZE};
use crate::process::{self, Personality, Process, Segment, SpawnError};
use alloc::sync::Arc;

/// Where a program is placed in its address space.
const CODE: u64 = 0x40_0000;

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.toren_programs,\"a\"",
    // hello: writes one line and exits with 0.
    ".global toren_prog_hello_start",
    "toren_prog_hello_start:",
    "lea rdi, [rip + 1f]",
    "lea rsi, [rip + 2f]",
    "sub rsi, rdi",
    "mov eax, 3",
    "syscall",
    "xor edi, edi",
    "mov eax, 1",
    "syscall",
    "ud2",
    "1:", ".ascii \"Hello from user mode (ring 3).\\n\"",
    "2:",
    ".global toren_prog_hello_end",
    "toren_prog_hello_end:",
    // ticker: writes "tick 1" .. "tick 5", one per second by the clock
    // (`clock_get`), yielding the CPU in between, then exits with 0. Lives
    // long enough to be seen in `ps`.
    ".global toren_prog_ticker_start",
    "toren_prog_ticker_start:",
    "mov r12d, 1",
    "3:",
    "sub rsp, 16",
    "mov dword ptr [rsp], 0x6b636974", // "tick"
    "mov byte ptr [rsp + 4], 0x20",
    "lea eax, [r12 + 0x30]",
    "mov byte ptr [rsp + 5], al",
    "mov byte ptr [rsp + 6], 0x0a",
    "mov rdi, rsp",
    "mov esi, 7",
    "mov eax, 3",
    "syscall",
    "add rsp, 16",
    "cmp r12d, 5",
    "je 5f",
    "mov eax, 7",
    "syscall",
    "mov r14, rdx",
    "add r14, 1000000000",
    "4:",
    "mov eax, 2",
    "syscall",
    "mov eax, 7",
    "syscall",
    "cmp rdx, r14",
    "jb 4b",
    "inc r12d",
    "jmp 3b",
    "5:",
    "xor edi, edi",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global toren_prog_ticker_end",
    "toren_prog_ticker_end:",
);

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    static toren_prog_hello_start: u8;
    static toren_prog_hello_end: u8;
    static toren_prog_ticker_start: u8;
    static toren_prog_ticker_end: u8;
}

/// A built-in program.
pub struct Program {
    /// The name given to `run` (never translated, like command names).
    pub name: &'static str,
    pub help: Msg,
    code: fn() -> &'static [u8],
}

/// Bytes from `start` to `end` (symbols in `.rodata` above).
#[cfg(target_arch = "x86_64")]
fn bytes(start: &'static u8, end: &'static u8) -> &'static [u8] {
    let (s, e) = (start as *const u8, end as *const u8);
    // SAFETY: both symbols are in the same section, `start` before `end`.
    unsafe { core::slice::from_raw_parts(s, e as usize - s as usize) }
}

#[cfg(target_arch = "x86_64")]
fn hello() -> &'static [u8] {
    // SAFETY: symbols from the global_asm above.
    bytes(unsafe { &toren_prog_hello_start }, unsafe { &toren_prog_hello_end })
}

#[cfg(target_arch = "x86_64")]
fn ticker() -> &'static [u8] {
    // SAFETY: symbols from the global_asm above.
    bytes(unsafe { &toren_prog_ticker_start }, unsafe { &toren_prog_ticker_end })
}

#[cfg(not(target_arch = "x86_64"))]
fn hello() -> &'static [u8] {
    &[]
}

#[cfg(not(target_arch = "x86_64"))]
fn ticker() -> &'static [u8] {
    &[]
}

pub static PROGRAMS: &[Program] = &[
    Program { name: "hello", help: Msg::ProgHello, code: hello },
    Program { name: "ticker", help: Msg::ProgTicker, code: ticker },
];

pub fn find(name: &str) -> Option<&'static Program> {
    PROGRAMS.iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// Start `program` as a new native process on any CPU. The image is checked
/// like any other (`process::spawn`).
pub fn start(program: &'static Program) -> Result<Arc<Process>, SpawnError> {
    let code = (program.code)();
    if code.is_empty() {
        return Err(SpawnError::NotSupported);
    }
    let pages = code.len().div_ceil(PAGE_SIZE as usize) as u64;
    let seg = Segment { vaddr: CODE, bytes: code, pages, flags: MapFlags::RX };
    process::spawn(program.name, Personality::Native, &[seg], CODE, None)
}

/// Self-test: every built-in program starts as its own process, is listed
/// by `sched::processes` with its name, the native personality and one
/// thread while it runs, writes exactly its expected output and exits with
/// 0. Unknown names are not found. Like the other user-mode tests it waits
/// until the threads are reaped and every page is back, so nothing it
/// started is still being freed when the next test measures memory.
#[cfg(feature = "selftest")]
pub fn test_programs() -> bool {
    use process::ExitStatus;
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let expected: [(&str, &[u8]); 2] = [
        ("hello", b"Hello from user mode (ring 3).\n"),
        ("ticker", b"tick 1\ntick 2\ntick 3\ntick 4\ntick 5\n"),
    ];
    let mut ok = find("nope").is_none() && find("HELLO").is_some_and(|p| p.name == "hello");
    for (name, want) in expected {
        let Some(program) = find(name) else { return false };
        let mut status = None;
        let mut listed = false;
        let out = crate::syscall::capture_debug_write(|| {
            let Ok(p) = start(program) else { return };
            // `ticker` runs for about 4 s, long enough to be seen.
            if name == "ticker" {
                listed = crate::sched::processes().iter().any(|q| {
                    q.id == p.id && q.name() == "ticker" && q.personality() == Personality::Native && q.threads() == 1
                });
            }
            status = p.wait(15_000);
        });
        ok &= status == Some(ExitStatus::Exited(0)) && out == want && (name != "ticker" || listed);
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}
