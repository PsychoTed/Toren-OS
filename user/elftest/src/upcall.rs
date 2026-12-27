// SPDX-License-Identifier: MIT OR Apache-2.0
//! `elftest upcall ...`: faults and interruptions that go to a handler in the same process
//! (`thread_upcall`, ADR-0049).
//!
//! This whole program is the runtime. The program that faults is a few lines of assembler that are
//! copied to pages of their own.

use super::*;
use core::arch::{global_asm, naked_asm};

const SYS_SYSCALL_REDIRECT: u64 = 49;
const SYS_THREAD_UPCALL: u64 = 56;
const SYS_THREAD_SET_BASE: u64 = 9;
const SYS_CLOCK_GET: u64 = 7;
const SET: u64 = 0;
const INTERRUPT: u64 = 1;
const END: u64 = 2;
const INTERRUPTED: u64 = 0x100;

const PAGE: u64 = 4096;
/// More than this program is long, from its first byte on.
const OWN: u64 = 16 << 20;
const PROGRAM: u64 = SHARED;
const AREA: u64 = SHARED + PAGE;
/// The program's stack grows into the first half of this page.
const PROGRAM_STACK: u64 = SHARED + 2 * PAGE + 2048;
/// Never touched before the program does.
const UNTOUCHED: u64 = SHARED + 3 * PAGE;
/// Where GS points in the program. In the handler it points to `AREA`. Each has its own address
/// at `SELF`, which is behind the registers.
const PROGRAM_GS: u64 = SHARED + 4 * PAGE;
const SELF: u64 = 512;
/// The stacks of the handler and of the second thread.
const STACK: u64 = SHARED + 6 * PAGE;
const SECOND_STACK: u64 = SHARED + 8 * PAGE;
const PAGES: u64 = 8;
/// In the kernel's half: one address where every kernel has memory, one where none has.
const KERNEL_MEMORY: u64 = 0xffff_8000_0000_1000;
const KERNEL_NOTHING: u64 = 0xffff_f000_0000_0000;

/// The words of the area: rax, rbx, rcx, rdx, rsi, rdi, rbp, rsp, r8 to r15, and these.
const RBX: usize = 1;
const RSP: usize = 7;
const RIP: usize = 16;
const FLAGS: usize = 17;
/// 0 in 64-bit code (32-bit code: the kernel's self-test `user_compat`).
const SEGMENTS: usize = 18;
/// Then the error code and the address.
const CAUSE: usize = 19;
const WORDS: usize = 22;

const TRAP: u64 = 1 << 8;
const INTERRUPTS: u64 = 1 << 9;
const DIRECTION: u64 = 1 << 10;
const ALIGNMENT: u64 = 1 << 18;

global_asm!(
    ".section .rodata",
    ".balign 8",
    "upcall_program:",
    "20: ud2",
    "21: div rbx",
    "22: hlt",
    "23: mov [r8], al",
    "24: mov al, [r9]",
    "25: mov al, [r10]",
    "26: jmp r11",
    "27: int3",
    "pushfq",
    "or dword ptr [rsp], 0x100",
    "popfq",
    "nop",
    "28: std",
    "29: ud2",
    // The first touch of a page is not a fault that the handler hears of.
    "test [r12], al",
    "30: ud2",
    "upcall_loop:",
    "inc rbx",
    "cmp rax, rcx",
    "jne 32f",
    "cmp rdx, rsi",
    "jne 32f",
    "cmp rdi, rbp",
    "jne 32f",
    "cmp r8, r9",
    "jne 32f",
    "cmp r10, r11",
    "jne 32f",
    "cmp r12, r13",
    "jne 32f",
    "cmp r14, r15",
    "jne 32f",
    "cmp qword ptr gs:[{itself}], {program_gs}",
    "je upcall_loop",
    "32: ud2",
    "upcall_program_end:",
    ".balign 8",
    "upcall_places:",
    ".quad 20b - upcall_program, 21b - upcall_program, 22b - upcall_program, 23b - upcall_program",
    ".quad 24b - upcall_program, 25b - upcall_program, 26b - upcall_program, 27b - upcall_program",
    ".quad 28b - upcall_program, 29b - upcall_program, 30b - upcall_program",
    ".quad upcall_loop - upcall_program",
    ".text",
    itself = const SELF,
    program_gs = const PROGRAM_GS,
);

const STEPS: usize = 11;

unsafe extern "C" {
    static upcall_program: u8;
    static upcall_program_end: u8;
    static upcall_places: [u64; STEPS + 1];
    static __ehdr_start: u8;
}

/// What the handler does, and how often it has run.
static MODE: AtomicU64 = AtomicU64::new(0);
static CALLS: AtomicU64 = AtomicU64::new(0);
const FAULTS: u64 = 0;
const LOOP: u64 = 1;
const FAULT_IN_HANDLER: u64 = 2;
const END_PROCESS: u64 = 3;

fn upcall(op: u64, a: u64, b: u64) -> (u64, u64) {
    syscall(SYS_THREAD_UPCALL, op, a, b)
}

fn place(step: usize) -> u64 {
    // SAFETY: from the assembler above.
    let places = unsafe { &*(&raw const upcall_places) };
    PROGRAM + places.get(step).copied().unwrap_or(0)
}

/// The registers that the program starts with: all different, those that it uses with a purpose.
fn registers() -> [u64; WORDS] {
    let mut r = [0; WORDS];
    for (i, word) in r.iter_mut().enumerate() {
        *word = (i as u64 + 1) * 0x0101_0101_0101_0101;
    }
    // From rsp and r8 on.
    r[RSP..13].copy_from_slice(&[PROGRAM_STACK, 0, KERNEL_MEMORY, KERNEL_NOTHING, AREA, UNTOUCHED]);
    r[FLAGS] = INTERRUPTS | 2;
    r[RIP] = place(0);
    r
}

fn area() -> *mut [u64; WORDS] {
    AREA as *mut [u64; WORDS]
}

#[unsafe(naked)]
extern "C" fn entry(_: u64) -> ! {
    naked_asm!("mov esp, {stack}", "pushfq", "pop rsi", "mov rdx, gs:[{itself}]", "call {handler}", "jmp {resume}",
        stack = const STACK, itself = const SELF, handler = sym handler, resume = sym resume)
}

/// To the program, with its GS base and the registers in the area.
#[unsafe(naked)]
extern "C" fn resume() -> ! {
    naked_asm!(
        "mov esp, {stack}",
        "mov eax, {set_base}",
        "mov edi, 1",
        "mov esi, {program_gs}",
        "syscall",
        "push qword ptr [{area} + 136]",
        "popfq",
        "mov rax, [{area} + 0]",
        "mov rbx, [{area} + 8]",
        "mov rcx, [{area} + 16]",
        "mov rdx, [{area} + 24]",
        "mov rsi, [{area} + 32]",
        "mov rdi, [{area} + 40]",
        "mov rbp, [{area} + 48]",
        "mov rsp, [{area} + 56]",
        "mov r8, [{area} + 64]",
        "mov r9, [{area} + 72]",
        "mov r10, [{area} + 80]",
        "mov r11, [{area} + 88]",
        "mov r12, [{area} + 96]",
        "mov r13, [{area} + 104]",
        "mov r14, [{area} + 112]",
        "mov r15, [{area} + 120]",
        "jmp qword ptr [{area} + 128]",
        stack = const STACK,
        set_base = const SYS_THREAD_SET_BASE,
        program_gs = const PROGRAM_GS,
        area = const AREA,
    )
}

extern "C" fn handler(at: u64, flags: u64, gs: u64) {
    if at != AREA || gs != AREA || flags & (TRAP | DIRECTION | ALIGNMENT) != 0 || flags & INTERRUPTS == 0 {
        fail(150, b"the handler's start");
    }
    let call = CALLS.fetch_add(1, Ordering::AcqRel);
    match MODE.load(Ordering::Acquire) {
        FAULTS => fault(call as usize),
        LOOP => interruption(call),
        // SAFETY: a page fault, unlike the program's fault, ends the process. That is the point.
        FAULT_IN_HANDLER => unsafe { asm!("mov dword ptr [{}], 0", in(reg) 0u64) },
        _ => {
            upcall(END, 0, 0);
            fail(151, b"the end returned");
        }
    }
}

fn fault(step: usize) {
    // SAFETY: the area is this thread's while the handler runs.
    let now = unsafe { &mut *area() };
    let mut want = registers();
    want[RIP] = place(step);
    // Cause, error code, address.
    let what = match step {
        0 | 9 | 10 => [6, 0, 0],
        1 => [0, 0, 0],
        2 => [13, 0, 0],
        3 => [14, 0b110, 0],
        // As if there were a page at both: the program must not learn where the kernel's are.
        4 => [14, 0b101, KERNEL_MEMORY],
        5 => [14, 0b101, KERNEL_NOTHING],
        6 => {
            want[RIP] = AREA;
            [14, 0b10101, AREA]
        }
        // The gate is not for programs.
        7 => [13, 3 << 3 | 2, 0],
        8 => [1, 0, 0],
        _ => fail(152, b"too many faults"),
    };
    if now[CAUSE..] != what {
        fail(160 + step as u64, b"cause of a fault");
    }
    // The arithmetic flags are the last instruction's, and the processor may set RF.
    let flags = TRAP | INTERRUPTS | DIRECTION;
    let expected = match step {
        8 => TRAP | INTERRUPTS,
        9 | 10 => INTERRUPTS | DIRECTION,
        _ => INTERRUPTS,
    };
    if now[FLAGS] & flags != expected || now[..=RIP] != want[..=RIP] || now[SEGMENTS] != 0 {
        fail(172 + step as u64, b"registers of a fault");
    }
    now[FLAGS] &= !TRAP;
    // Behind the instruction. The trap comes after one, and `std` makes the next step different.
    now[RIP] = match step {
        0..6 => place(step + 1),
        6 => place(7),
        7 => place(7) + 1,
        8 => place(8),
        9 => place(9) + 2,
        _ => return go_on(now, interruptions),
    };
}

/// Not back to the program, but to the next part of the test.
fn go_on(now: &mut [u64; WORDS], next: extern "C" fn() -> !) {
    now[RIP] = next as *const () as u64;
    // As after a call.
    now[RSP] = STACK - 8;
    now[FLAGS] = INTERRUPTS | 2;
}

fn clock() -> u64 {
    syscall(SYS_CLOCK_GET, 0, 0, 0).1
}

const ROUNDS: u64 = 300;
/// So many come from the second thread. The others are the thread's own.
const FROM_THREAD: u64 = 200;
static FIRST: AtomicU64 = AtomicU64::new(0);
static ASKED_FOR: AtomicU64 = AtomicU64::new(0);

/// The registers of the loop: pairs that stay the same.
fn loop_registers() -> [u64; WORDS] {
    let mut r = registers();
    for [a, b] in [[0, 2], [3, 4], [5, 6], [8, 9], [10, 11], [12, 13], [14, 15]] {
        r[b] = r[a];
    }
    r[RBX] = 0;
    r[RIP] = place(STEPS);
    r
}

extern "C" fn interruptions() -> ! {
    let (status, id) = upcall(SET, entry as *const () as u64, AREA);
    if status != 0 {
        fail(153, b"set again");
    }
    FIRST.store(id, Ordering::Release);
    MODE.store(LOOP, Ordering::Release);
    CALLS.store(0, Ordering::Release);
    // In the runtime nothing comes, however long it takes.
    if upcall(INTERRUPT, id, 0) != (0, 0) {
        fail(154, b"interrupt");
    }
    let end = clock() + 50_000_000;
    while clock() < end {
        // Most of the time here, and not in the kernel, where no interrupt finds a program.
        for i in 0..100_000 {
            core::hint::black_box(i);
        }
    }
    if CALLS.load(Ordering::Acquire) != 0 {
        fail(155, b"the runtime was interrupted");
    }
    if syscall(SYS_THREAD_CREATE, thread as *const () as u64, SECOND_STACK, 0).0 != 0 {
        fail(156, b"thread");
    }
    // SAFETY: this thread's.
    unsafe { *area() = loop_registers() };
    resume()
}

extern "C" fn thread(_: u64) -> ! {
    // The one from before the start is delivered first.
    for round in 1..=FROM_THREAD {
        while CALLS.load(Ordering::Acquire) < round {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        if upcall(INTERRUPT, FIRST.load(Ordering::Acquire), 0) != (0, 0) {
            fail(157, b"interrupt from a thread");
        }
    }
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(158, b"thread_exit returned")
}

fn interruption(call: u64) {
    // SAFETY: as in `fault`.
    let now = unsafe { &mut *area() };
    let mut want = loop_registers();
    want[RBX] = now[RBX];
    let code = place(STEPS)..PROGRAM + PAGE;
    if now[CAUSE..] != [INTERRUPTED, 0, 0] || now[..RIP] != want[..RIP] || !code.contains(&now[RIP]) {
        fail(190, b"registers of an interruption");
    }
    if call < FROM_THREAD {
        return;
    }
    // Now at a time that this thread wants. Not before it, and not much later.
    let asked_for = ASKED_FOR.load(Ordering::Relaxed);
    if clock() < asked_for {
        fail(191, b"interrupted too early");
    }
    if call == ROUNDS {
        // Never means never.
        let id = FIRST.load(Ordering::Acquire);
        if upcall(INTERRUPT, id, 0) != (0, 0) || upcall(INTERRUPT, id, u64::MAX) != (0, 0) {
            fail(192, b"no interruption");
        }
        write(b"elftest: upcalls work\n");
        exit(0);
    }
    let next = clock() + 1_000_000;
    ASKED_FOR.store(next, Ordering::Relaxed);
    if upcall(INTERRUPT, FIRST.load(Ordering::Acquire), next) != (0, 0) {
        fail(193, b"interrupt itself");
    }
}

#[unsafe(naked)]
extern "C" fn no_calls() -> ! {
    naked_asm!("ud2")
}

/// The refused calls, then `what`: `check` goes on to all the faults and the interruptions, the
/// others have to end the process.
pub fn probe(right: u64, what: &[u8]) -> ! {
    let own = &raw const __ehdr_start as u64;
    let handler = entry as *const () as u64;
    if syscall(SYS_MEM_MAP, SHARED, PAGES * PAGE, MAP_WRITE | MAP_ON_DEMAND) != (0, PAGES) {
        fail(140, b"map");
    }
    if what == b"native" {
        for op in [SET, INTERRUPT, END] {
            if upcall(op, handler, AREA) != (NOT_SUPPORTED, 0) {
                fail(141, b"a native program may");
            }
        }
        if syscall(SYS_THREAD_SET_BASE, 2, AREA, 0) != (INVALID_ARGUMENT, 0) {
            fail(141, b"a native program has no runtime");
        }
        exit(0);
    }
    // Before the kernel knows which code is the runtime's, and with nothing that has happened.
    if upcall(SET, handler, AREA).0 != INVALID_ARGUMENT || upcall(END, 0, 0).0 != INVALID_ARGUMENT {
        fail(142, b"too early");
    }
    if syscall(SYS_SYSCALL_REDIRECT, no_calls as *const () as u64, own, OWN) != (0, 0) {
        fail(143, b"redirect");
    }
    for (a, b) in [(PROGRAM, AREA), (0, AREA), (handler, 0), (handler, AREA + 4), (handler, USER_END - 8), (handler, KERNEL_MEMORY), (KERNEL_MEMORY, AREA)] {
        if upcall(SET, a, b) != (INVALID_ARGUMENT, 0) {
            fail(144, b"a bad handler or area");
        }
    }
    if upcall(3, 0, 0).0 != INVALID_ARGUMENT
        || upcall(INTERRUPT, u64::MAX, 0).0 != INVALID_ARGUMENT
        || upcall(END, 0, 1).0 != INVALID_ARGUMENT
        || syscall5(SYS_THREAD_UPCALL, SET, handler, AREA, 1, 0).0 != INVALID_ARGUMENT
    {
        fail(145, b"a bad call");
    }
    for base in [AREA, PROGRAM_GS] {
        // SAFETY: both are there, and nothing else is.
        unsafe { *((base + SELF) as *mut u64) = base };
    }
    // SAFETY: both pages are there, and the program is shorter than one.
    unsafe {
        let start = &raw const upcall_program;
        let len = (&raw const upcall_program_end as usize) - start as usize;
        for i in 0..len {
            (PROGRAM as *mut u8).add(i).write_volatile(start.add(i).read_volatile());
        }
        *area() = registers();
    }
    if syscall5(SYS_MEM_PROTECT, PROGRAM, PAGE, 5, right, 0) != (0, 1) || syscall(SYS_THREAD_SET_BASE, 2, AREA, 0).0 != 0
        || syscall(SYS_THREAD_SET_BASE, 2, KERNEL_MEMORY, 0).0 != INVALID_ARGUMENT
        || syscall(SYS_THREAD_SET_BASE, 4, AREA, 0).0 != INVALID_ARGUMENT
    {
        fail(146, b"code");
    }
    let mut to = AREA;
    let mut mode = FAULTS;
    match what {
        b"check" => {}
        b"handler" => mode = FAULT_IN_HANDLER,
        b"end" => mode = END_PROCESS,
        // The program's own code, no memory at all, and an area that is only half there.
        b"read-only" => to = PROGRAM,
        b"no-area" | b"no-area-interrupt" => to = SHARED + PAGES * PAGE,
        b"half-area" => to = SHARED + PAGES * PAGE - 8,
        b"off" => {}
        _ => fail(147, b"unknown case"),
    }
    MODE.store(mode, Ordering::Release);
    let (status, id) = upcall(SET, handler, to);
    if status != 0 {
        fail(148, b"set");
    }
    if what == b"off" && upcall(SET, 0, 0) != (0, id) {
        fail(149, b"switch off");
    }
    if what == b"no-area-interrupt" {
        // SAFETY: as above.
        unsafe { *area() = loop_registers() };
        upcall(INTERRUPT, id, 0);
    }
    write(b"elftest: start\n");
    resume()
}
