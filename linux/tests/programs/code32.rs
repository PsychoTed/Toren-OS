// SPDX-License-Identifier: MIT OR Apache-2.0

//! 32-bit code in a 64-bit program, as Wine has it for a 32-bit Windows program: the program gets a segment
//! for FS and jumps between the two by itself. Prints what it finds.

mod call;

use call::call;
use std::arch::{asm, global_asm};
use std::ffi::c_int;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

const MMAP: usize = 9;
const MPROTECT: usize = 10;
const SETITIMER: usize = 38;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const ARCH_PRCTL: usize = 158;
const ARCH_SET_GS: usize = 0x1001;
const ARCH_SET_FS: usize = 0x1002;
const ARCH_GET_FS: usize = 0x1003;

const SIGILL: c_int = 4;
const SIGSEGV: c_int = 11;
const SIGALRM: c_int = 14;
const SA_SIGINFO: c_int = 4;
const SA_ONSTACK: c_int = 0x0800_0000;

/// Below 4 GiB: the 32-bit code, and after it two pages for each thread that runs it.
const CODE: usize = 0x1000_0000;
const PAGE: usize = 4096;

/// musl's `struct sigaction`.
#[repr(C)]
struct Action {
    handler: usize,
    mask: [u64; 16],
    flags: c_int,
    restorer: usize,
}

/// `struct ucontext` and the start of `struct sigcontext`.
#[repr(C)]
struct Context {
    flags: u64,
    link: u64,
    stack: [u64; 3],
    registers: [u64; 18],
    segments: u64,
    error: u64,
    trap: u64,
}

const RIP: usize = 16;

unsafe extern "C" {
    fn sigaction(signal: c_int, new: *const Action, old: *mut Action) -> c_int;
    fn sigaltstack(new: *const [u64; 3], old: *mut [u64; 3]) -> c_int;
    static code32: u8;
    static code64: u8;
    static code32_end: u8;
}

/// What the 32-bit code does.
const LOOP: u32 = 0;
const UNDEFINED: u32 = 1;
const NULL: u32 = 2;

/// The first words of a thread's pages. Its segment begins there too.
#[repr(C)]
struct Own {
    tag: u32,
    _unused: u32,
    stack: u64,
    /// Far addresses: `code32`, and `code64` for the way back.
    there: [u32; 2],
    back: [u32; 2],
    /// Where `code64` goes, which can be above 4 GiB.
    end: u64,
    /// What the C library has in FS.
    fs: u64,
}

// `ebx`: the thread's `Own`, `edi`: what to do, `ecx`: how many times. The answer is in `eax`.
global_asm!(
    ".global code32",
    "code32:",
    ".code32",
    "mov eax, 0x2b", "mov ds, eax", "mov es, eax", "mov eax, 0x63", "mov fs, eax",
    "cmp edi, {undefined}", "je 4f",
    "cmp edi, {null}", "je 5f",
    "3:",
    "mov eax, dword ptr fs:[0]", "cmp eax, dword ptr [ebx]", "jne 8f",
    "push ecx", "pop edx", "cmp edx, ecx", "jne 8f",
    "dec ecx", "jnz 3b",
    "jmp 9f",
    // Both have two bytes, which the handler skips.
    "4:", "mov eax, 5", "ud2", "inc eax", "jmp 9f",
    "5:", "xor ecx, ecx", "mov eax, 7", "mov edx, dword ptr [ecx]", "inc eax", "jmp 9f",
    "8:", "xor eax, eax",
    "9:", "jmp fword ptr [ebx + 24]",
    ".code64",
    ".global code64",
    "code64:",
    "mov ebx, ebx", "jmp qword ptr [rbx + 32]",
    ".global code32_end",
    "code32_end:",
    undefined = const UNDEFINED,
    null = const NULL,
);

/// Go to the 32-bit code and back. FS is the segment's until then, and the C library needs its own again.
fn run(own: *mut Own, what: u32, count: u32) -> u32 {
    let result: u32;
    // SAFETY: `own` is this thread's, with a stack behind it, and every register that such code can change is
    // named or put back.
    unsafe {
        asm!(
            "push rbx", "push rbp",
            "mov rbx, r8",
            "lea rax, [rip + 2f]", "mov [rbx + 32], rax",
            "mov [rbx + 8], rsp",
            "lea esp, [rbx + 0x1000]",
            "jmp fword ptr [rbx + 16]",
            "2:",
            "mov rsp, [rbx + 8]",
            "mov r12, rax",
            "mov edi, {set_fs}", "mov rsi, [rbx + 40]", "mov eax, {arch_prctl}", "syscall",
            "pop rbp", "pop rbx",
            set_fs = const ARCH_SET_FS, arch_prctl = const ARCH_PRCTL,
            in("r8") own, in("rdi") u64::from(what), in("rcx") u64::from(count),
            lateout("r12") result,
            lateout("rax") _, lateout("rcx") _, lateout("rdx") _, lateout("rsi") _, lateout("rdi") _, lateout("r8") _,
            lateout("r9") _, lateout("r10") _, lateout("r11") _, lateout("r13") _, lateout("r14") _, lateout("r15") _,
        );
    }
    result
}

/// `set_thread_area`, which only 32-bit Linux has. `int 0x80` is the way there, and its addresses have 32 bits.
fn set_thread_area(wanted: u64) -> i32 {
    const SET_THREAD_AREA: u64 = 243;
    let result: u64;
    // SAFETY: Linux writes one word, if the address is one of this program's.
    unsafe {
        asm!("xchg rbx, {0}", "int 0x80", "xchg rbx, {0}", inout(reg) wanted => _, inlateout("rax") SET_THREAD_AREA => result);
    }
    result as i32
}

/// Ask for a segment as Wine does, for the thread that has `own`. Returns the answer and the entry.
fn segment(own: *mut Own, entry: i32) -> (i32, i32) {
    const FLAGS: u32 = 1 | 1 << 6;
    let wanted = (own as usize + 0x100) as *mut [u32; 4];
    // SAFETY: in the thread's own pages, behind `Own` and far from the stack.
    unsafe {
        wanted.write([entry as u32, own as u32, u32::MAX, FLAGS]);
        (set_thread_area(wanted as u64), (*wanted)[0] as i32)
    }
}

/// The two pages of thread `number`, ready for `run` in the thread that calls.
fn own(number: usize) -> *mut Own {
    let own = (CODE + (1 + 2 * number) * PAGE) as *mut Own;
    let mut fs = 0;
    assert_eq!(call(ARCH_PRCTL, [ARCH_GET_FS, &raw mut fs as usize, 0, 0, 0, 0]), 0);
    let back = CODE + (&raw const code64 as usize - &raw const code32 as usize);
    let tag = 0xc0de_0000 + number as u32;
    // SAFETY: mapped by `main`, and only for this thread.
    unsafe {
        own.write(Own { tag, _unused: 0, stack: 0, there: [CODE as u32, 0x23], back: [back as u32, 0x33], end: 0, fs });
    }
    own
}

static TICKS_IN_32: AtomicU32 = AtomicU32::new(0);
/// The segments that `fault` puts where the program goes on, if not 0.
static SEGMENTS: AtomicU64 = AtomicU64::new(0);
/// Where that is, if not behind the instruction.
static NEXT: AtomicU64 = AtomicU64::new(0);

extern "C" fn fault(signal: c_int, info: *const [i32; 32], context: *mut Context) {
    let (cs, fs): (u32, u32);
    // SAFETY: only reads two registers.
    unsafe { asm!("mov {:e}, cs", "mov {:e}, fs", out(reg) cs, out(reg) fs) };
    // The first thread's, before anything uses the C library.
    // SAFETY: only that thread has faults here, and it is not in `run`'s part of the pages now.
    let base = unsafe { (*((CODE + PAGE) as *const Own)).fs };
    call(ARCH_PRCTL, [ARCH_SET_FS, base as usize, 0, 0, 0, 0]);
    // SAFETY: the kernel passes both, for as long as the handler runs.
    let (info, context) = unsafe { (&*info, &mut *context) };
    println!(
        "signal {signal}, code {}, trap {}, error {}, at {:#x} in {:#x} with stack {:#x}, handler in {cs:#x} with fs {fs:#x}",
        info[2],
        context.trap,
        context.error,
        context.registers[RIP] - CODE as u64,
        context.segments & 0xffff,
        context.segments >> 48,
    );
    context.registers[RIP] = match NEXT.load(Relaxed) {
        0 => context.registers[RIP] + 2,
        next => next,
    };
    if SEGMENTS.load(Relaxed) != 0 {
        context.segments = SEGMENTS.load(Relaxed);
    }
}

/// FS can be that of the 32-bit code here, so nothing of the C library.
extern "C" fn tick(_: c_int, _: *const [i32; 32], context: *mut Context) {
    // SAFETY: as in `fault`.
    if unsafe { (*context).segments } & 0xffff == 0x23 {
        TICKS_IN_32.fetch_add(1, Relaxed);
    }
}

fn handle(signal: c_int, handler: usize) {
    let action = Action { handler, mask: [0; 16], flags: SA_SIGINFO | SA_ONSTACK, restorer: 0 };
    // SAFETY: a valid action.
    assert_eq!(unsafe { sigaction(signal, &action, null_mut()) }, 0);
}

/// How a copy of the program ends that ends with what `f` returns.
fn in_copy(f: impl FnOnce() -> u32) -> i32 {
    let pid = call(FORK, [0; 6]);
    if pid == 0 {
        call(EXIT, [f() as usize & 0xff, 0, 0, 0, 0, 0]);
    }
    let mut status = 0i32;
    assert_eq!(call(WAIT4, [pid as usize, &raw mut status as usize, 0, 0, 0, 0]), pid);
    // Whether a crash leaves a core file (0x80) is a setting of the system.
    status & !0x80
}

fn every(microseconds: u64) {
    let timer = [0, microseconds, 0, microseconds];
    assert_eq!(call(SETITIMER, [0, &raw const timer as usize, 0, 0, 0, 0]), 0);
}

fn main() {
    let len = 9 * PAGE;
    let (read_write, read_execute, fixed) = (3, 5, 0x32);
    assert_eq!(call(MMAP, [CODE, len, read_write, fixed, usize::MAX, 0]), CODE as isize);
    // SAFETY: the two symbols surround the code, and the page is new.
    unsafe {
        let size = &raw const code32_end as usize - &raw const code32 as usize;
        std::ptr::copy_nonoverlapping(&raw const code32, CODE as *mut u8, size);
    }
    assert_eq!(call(MPROTECT, [CODE, PAGE, read_execute, 0, 0, 0]), 0);
    let stack = vec![0u8; 1 << 16].leak();
    // SAFETY: memory that stays.
    assert_eq!(unsafe { sigaltstack(&[stack.as_ptr() as u64, 0, stack.len() as u64], null_mut()) }, 0);

    let first = own(0);
    println!("as a system call of 64-bit Linux: {}", call(205, [8, 0, 0, 0, 0, 0]));
    println!("bad address: {}", set_thread_area(8));
    println!("bad entry: {:?}", segment(first, 5));
    println!("first: {:?}", segment(first, -1));
    println!("again: {:?}", segment(first, 12));
    println!("loop: {:#x}", run(first, LOOP, 1000));

    handle(SIGILL, fault as *const () as usize);
    handle(SIGSEGV, fault as *const () as usize);
    println!("undefined: {}", run(first, UNDEFINED, 0));
    println!("null: {}", run(first, NULL, 0));

    // As every Windows program.
    let word = 0x1234_5678u64;
    let mut seen = 0u64;
    assert_eq!(call(ARCH_PRCTL, [ARCH_SET_GS, &raw const word as usize, 0, 0, 0, 0]), 0);
    println!("with gs: {:#x}, {}", run(first, LOOP, 1000), run(first, UNDEFINED, 0));
    // SAFETY: GS is at `word`.
    unsafe { asm!("mov {}, gs:[0]", out(reg) seen) };
    println!("gs: {seen:#x}");

    // A signal in the middle of it.
    handle(SIGALRM, tick as *const () as usize);
    every(500);
    let mut right = true;
    while TICKS_IN_32.load(Relaxed) < 20 {
        right &= run(first, LOOP, 200_000) == 0xc0de_0000;
    }
    every(0);
    println!("signals: {right}");

    // A copy still has the segment, and here a handler can also go on in 64-bit code.
    println!("copy: {:#x}", in_copy(|| run(first, LOOP, 1000) + 7));
    NEXT.store(CODE as u64 + (&raw const code64 as u64 - &raw const code32 as u64), Relaxed);
    SEGMENTS.store(0x33 | 0x2b << 48, Relaxed);
    println!("to 64-bit code: {}", run(first, UNDEFINED, 0));
    // The kernel's code segment.
    NEXT.store(0, Relaxed);
    SEGMENTS.store(0x10 | 0x2b << 48, Relaxed);
    println!("bad segment: {:#x}", in_copy(|| {
        handle(SIGSEGV, 0);
        run(first, UNDEFINED, 0)
    }));

    let threads: Vec<_> = (1..4)
        .map(|number| {
            std::thread::spawn(move || {
                let own = own(number);
                let answer = segment(own, 12);
                let right = (0..200).all(|_| run(own, LOOP, 50_000) == 0xc0de_0000 + number as u32);
                (answer, right)
            })
        })
        .collect();
    for thread in threads {
        println!("thread: {:?}", thread.join().unwrap());
    }
    println!("first thread: {:#x}", run(first, LOOP, 1000));
}
