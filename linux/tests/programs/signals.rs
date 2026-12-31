// SPDX-License-Identifier: MIT OR Apache-2.0

//! Signals with handlers, through the C library. Prints what the handlers see.

#[macro_use]
mod call;

use std::arch::asm;
use std::ffi::{c_int, c_void};
use std::hint::black_box;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering::Relaxed};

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
    old_mask: u64,
    fault_address: u64,
    extended: *mut u8,
    reserved: [u64; 8],
    mask: u64,
}

const RBX: usize = 11;
const RIP: usize = 16;

unsafe extern "C" {
    fn sigaction(signal: c_int, new: *const Action, old: *mut Action) -> c_int;
    fn raise(signal: c_int) -> c_int;
    fn sigaltstack(new: *const [u64; 3], old: *mut [u64; 3]) -> c_int;
    fn setitimer(which: c_int, new: *const [u64; 4], old: *mut [u64; 4]) -> c_int;
}

const SIGUSR1: c_int = 10;
const SIGSEGV: c_int = 11;
const SIGUSR2: c_int = 12;
const SIGPIPE: c_int = 13;
const SIGALRM: c_int = 14;
const SIGTERM: c_int = 15;
const SIGFPE: c_int = 8;
const SIGILL: c_int = 4;
const SIGTRAP: c_int = 5;

const SA_SIGINFO: c_int = 4;
const SA_ONSTACK: c_int = 0x0800_0000;
const SA_RESTART: c_int = 0x1000_0000;
const SA_NODEFER: c_int = 0x4000_0000;
const SA_RESETHAND: c_int = 0x8000_0000u32 as c_int;
const SS_AUTODISARM: u64 = 1 << 31;

const READ: usize = 0;
const POLL: usize = 7;
const SIGPROCMASK: usize = 14;
const PAUSE: usize = 34;
const NANOSLEEP: usize = 35;
const GETITIMER: usize = 36;
const ALARM: usize = 37;
const SETITIMER: usize = 38;
const GETPID: usize = 39;
const KILL: usize = 62;
const SIGPENDING: usize = 127;
const SIGTIMEDWAIT: usize = 128;
const SIGSUSPEND: usize = 130;
const TKILL: usize = 200;
const PPOLL: usize = 271;
const PIPE: usize = 22;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const PIPE2: usize = 293;
const EPOLL_WAIT: usize = 232;
const EPOLL_CREATE1: usize = 291;
const SOCKETPAIR: usize = 53;
const RECVFROM: usize = 45;
const MSG_DONTWAIT: usize = 0x40;
const O_NONBLOCK: usize = 0o4000;
const EAGAIN: isize = -11;

type Handler = extern "C" fn(c_int, *const [i32; 32], *mut Context);

fn handle(signal: c_int, handler: Handler, flags: c_int, mask: u64) {
    let mut set = [0; 16];
    set[0] = mask;
    let action = Action { handler: handler as usize, mask: set, flags: flags | SA_SIGINFO, restorer: 0 };
    // SAFETY: a valid action.
    assert_eq!(unsafe { sigaction(signal, &action, null_mut()) }, 0);
}

fn default(signal: c_int) {
    let action = Action { handler: 0, mask: [0; 16], flags: 0, restorer: 0 };
    // SAFETY: a valid action.
    assert_eq!(unsafe { sigaction(signal, &action, null_mut()) }, 0);
}

fn send(signal: c_int) {
    // SAFETY: no memory involved.
    unsafe { raise(signal) };
}

fn mask(how: usize, set: u64) -> u64 {
    let mut old = 0u64;
    call::call(SIGPROCMASK, [how, &raw const set as usize, &raw mut old as usize, 8, 0, 0]);
    old
}

fn current_mask() -> u64 {
    let mut now = 0u64;
    call::call(SIGPROCMASK, [0, 0, &raw mut now as usize, 8, 0, 0]);
    now
}

static COUNT: AtomicI32 = AtomicI32::new(0);
/// A place below which a handler on the ordinary stack runs.
static STACK: AtomicU64 = AtomicU64::new(0);

extern "C" fn report(signal: c_int, info: *const [i32; 32], context: *mut Context) {
    COUNT.fetch_add(1, Relaxed);
    let here = 0u8;
    // SAFETY: Linux passes both structures.
    let (info, context) = unsafe { (&*info, &*context) };
    let near = STACK.load(Relaxed).abs_diff(&raw const here as u64) < 0x10000;
    println!(
        "  handler of {signal}: number {}, error {}, code {}, sent by me {}, ordinary stack {near}",
        info[0],
        info[1],
        info[2],
        info[4] as isize == call::call(GETPID, [0; 6]),
    );
    println!(
        "  flags {}, segments {:x}, before {:x}, now {:x}, stack flags {:x}",
        context.flags,
        context.segments,
        context.mask,
        current_mask(),
        context.stack[1] as u32,
    );
}

/// Sends another signal from the handler, to see the order.
extern "C" fn nested(signal: c_int, _: *const [i32; 32], _: *mut Context) {
    println!("  {signal} begins");
    if signal == SIGUSR1 && COUNT.fetch_add(1, Relaxed) < 2 {
        send(SIGUSR2);
        send(SIGUSR1);
    }
    println!("  {signal} ends");
}

fn sending() {
    println!("a handler");
    handle(SIGUSR1, report, 0, 1 << 20);
    send(SIGUSR1);
    show!("kill", KILL, call::call(GETPID, [0; 6]) as usize, SIGUSR1 as usize);
    show!("tkill", TKILL, call::call(GETPID, [0; 6]) as usize, SIGUSR1 as usize);
    show!("kill with a bad signal", KILL, 0, 65);
    show!("kill with no signal", KILL, 0, 0);

    println!("blocked");
    let old = mask(0, 1 << (SIGUSR1 - 1) | 1 << (SIGUSR2 - 1));
    println!("mask was {old:x}");
    handle(SIGUSR2, report, 0, 0);
    send(SIGUSR2);
    send(SIGUSR1);
    send(SIGUSR1);
    let mut pending = 0u64;
    show!("pending", SIGPENDING, &raw mut pending as usize, 8);
    println!("{pending:x}");
    println!("unblock");
    mask(1, u64::MAX);

    println!("nested");
    COUNT.store(0, Relaxed);
    handle(SIGUSR1, nested, 0, 1 << (SIGUSR2 - 1));
    handle(SIGUSR2, nested, 0, 0);
    send(SIGUSR1);
    println!("nested, not deferred");
    COUNT.store(0, Relaxed);
    handle(SIGUSR1, nested, SA_NODEFER, 0);
    send(SIGUSR1);

    println!("once");
    handle(SIGUSR1, report, SA_RESETHAND, 0);
    send(SIGUSR1);
    let mut now = Action { handler: 1, mask: [0; 16], flags: 0, restorer: 0 };
    // SAFETY: only reads the action.
    unsafe { sigaction(SIGUSR1, null_mut(), &mut now) };
    println!("handler afterwards {}, mask {:x}", now.handler, current_mask());
}

fn other_stack() {
    let stack = vec![0u8; 65536];
    println!("another stack");
    let mut old = [0; 3];
    let new = [stack.as_ptr() as u64, 0, 65536];
    // SAFETY: the memory lives until the stack is disabled below.
    println!("{}", unsafe { sigaltstack(&new, &mut old) });
    println!("before: flags {}", old[1]);
    handle(SIGUSR1, report, SA_ONSTACK, 0);
    handle(SIGUSR2, report, 0, 0);
    send(SIGUSR1);
    send(SIGUSR2);
    extern "C" fn change(_: c_int, _: *const [i32; 32], _: *mut Context) {
        let mut old = [0; 3];
        // SAFETY: reads and tries to disable the stack in use.
        unsafe {
            println!("  change it in use: {}", sigaltstack(&[0, 2, 0], &mut old));
            println!("  read: {}, flags {:x}", sigaltstack(null_mut(), &mut old), old[1] as u32);
        }
    }
    handle(SIGUSR1, change, SA_ONSTACK, 0);
    send(SIGUSR1);
    println!("disabled while the handler runs");
    let new = [stack.as_ptr() as u64, SS_AUTODISARM, 65536];
    // SAFETY: as above.
    println!("{}", unsafe { sigaltstack(&new, null_mut()) });
    send(SIGUSR1);
    // The handler's own change is undone, too.
    // SAFETY: as above.
    unsafe { sigaltstack(&[0, 2, 0], &mut old) };
    println!("afterwards: flags {:x}, size {}", old[1] as u32, old[2]);
}

static FIX: AtomicUsize = AtomicUsize::new(0);

/// Lets the program continue after the instruction that failed.
extern "C" fn repair(signal: c_int, info: *const [i32; 32], context: *mut Context) {
    // SAFETY: Linux passes both structures; the address is at the third word.
    let (info, context) = unsafe { (&*info, &mut *context) };
    let address = u64::from(info[4] as u32) | u64::from(info[5] as u32) << 32;
    println!(
        "  signal {signal}, code {}, at the instruction {}, address {}",
        info[2],
        address == context.registers[RIP],
        if signal == SIGSEGV { address } else { 0 },
    );
    context.registers[RIP] += FIX.load(Relaxed) as u64;
    context.registers[RBX] = 77;
}

/// Run an instruction of `$size` bytes that fails.
macro_rules! failing {
    ($what:literal, $size:literal, $code:literal) => {{
        println!($what);
        FIX.store($size, Relaxed);
        let result: u64;
        // SAFETY: the handler skips the instruction. It changes only registers that are named.
        unsafe {
            asm!("push rbx", "xor ecx, ecx", "xor edx, edx", $code, "mov {out}, rbx", "pop rbx",
                out = out(reg) result, out("rcx") _, out("rdx") _, out("rax") _, out("rdi") _);
        }
        println!("  rbx is {result}");
    }};
}

fn faults() {
    for signal in [SIGSEGV, SIGFPE, SIGILL, SIGTRAP] {
        handle(signal, repair, 0, 0);
    }
    failing!("read address 0", 3, "mov rax, [rcx]");
    failing!("write address 64", 4, "mov [rcx + 64], rax");
    failing!("an address that cannot exist", 3, "mov rdi, 1\n rol rdi, 62\n mov rax, [rdi]");
    failing!("divide by 0", 2, "div ecx");
    failing!("an undefined instruction", 2, "ud2");
    failing!("a breakpoint", 0, "int3");
    // SAFETY: a new page without access.
    let page = call::call(9, [0, 4096, 0, 0x22, usize::MAX, 0]) as usize;
    handle(SIGSEGV, open_page, 0, 0);
    println!("a page without access");
    // SAFETY: the handler makes the page writable.
    unsafe {
        (page as *mut u8).write_volatile(5);
        println!("  written: {}", (page as *const u8).read_volatile());
    }
    default(SIGSEGV);
}

/// What garbage collectors and guard pages do.
extern "C" fn open_page(_: c_int, info: *const [i32; 32], _: *mut Context) {
    // SAFETY: Linux passes the structure.
    let info = unsafe { &*info };
    let address = info[4] as u32 as usize | (info[5] as u32 as usize) << 32;
    println!("  code {}", info[2]);
    show!("  open it", 10, address & !4095, 4096, 3);
}

/// Destroys every register that a function may use, and looks at the saved floating point state.
extern "C" fn floating(_: c_int, _: *const [i32; 32], context: *mut Context) {
    // SAFETY: Linux passes the structure and the state it points to.
    unsafe {
        let extended = (*context).extended;
        let magic = extended.add(464).cast::<u32>().read_unaligned();
        let size = extended.add(480).cast::<u32>().read_unaligned() as usize;
        let end = extended.add(size).cast::<u32>().read_unaligned();
        let whole = extended.add(468).cast::<u32>().read_unaligned() as usize - size;
        println!("  aligned {}, {magic:x}, {end:x}, {whole}", extended as usize % 64);
        let mut control = 0u32;
        asm!("stmxcsr [{}]", in(reg) &raw mut control);
        println!("  control {control:x}, saved {:x}", extended.add(24).cast::<u32>().read());
        // xmm1 in the saved state: the program sees another value afterwards.
        extended.add(160 + 16).cast::<f64>().write(2.5);
        asm!("pcmpeqd xmm0, xmm0", "movdqa xmm1, xmm0", "movdqa xmm7, xmm0", out("xmm0") _, out("xmm1") _, out("xmm7") _);
    }
}

fn floating_point() {
    println!("floating point");
    handle(SIGUSR1, floating, 0, 0);
    let (mut a, mut b, mut c) = (0.5f64, 1.5f64, 7.5f64);
    let control = 0x9FC0u32;
    let normal = 0x1F80u32;
    let pid = call::call(GETPID, [0; 6]);
    // SAFETY: tkill(pid, SIGUSR1) with values in registers that only the handler could change.
    unsafe {
        asm!("ldmxcsr [{control}]", "syscall", "ldmxcsr [{normal}]",
            control = in(reg) &control, normal = in(reg) &normal,
            inlateout("rax") TKILL => _, in("rdi") pid, in("rsi") SIGUSR1,
            inout("xmm0") a, inout("xmm1") b, inout("xmm7") c, out("rcx") _, out("r11") _);
    }
    println!("{a} {b} {c}");
}

extern "C" fn count(_: c_int, info: *const [i32; 32], _: *mut Context) {
    // SAFETY: Linux passes the structure.
    println!("  signal {}, code {}", unsafe { (*info)[0] }, unsafe { (*info)[2] });
    COUNT.fetch_add(1, Relaxed);
}

fn waiting() {
    const MS: u64 = 1000;
    let once = |us: u64| {
        // SAFETY: valid times.
        assert_eq!(unsafe { setitimer(0, &[0, 0, 0, us], null_mut()) }, 0);
    };
    let block = |on: bool| mask(usize::from(!on), 1 << (SIGALRM - 1));
    COUNT.store(0, Relaxed);
    handle(SIGALRM, count, 0, 0);
    println!("while the program runs");
    once(20 * MS);
    while COUNT.load(Relaxed) == 0 {
        black_box(0);
    }
    println!("while it waits");
    once(20 * MS);
    show!("pause", PAUSE);
    once(20 * MS);
    let mut left = [0u64; 2];
    show!("sleep", NANOSLEEP, [5u64, 0].as_ptr() as usize, left.as_mut_ptr() as usize);
    println!("left {}, more than 0.9 s of the last: {}", left[0], left[1] > 900_000_000);
    once(20 * MS);
    show!("poll", POLL, 0, 0, 5000);
    let mut fds = [0u32; 2];
    show!("pipe", PIPE, fds.as_mut_ptr() as usize);
    once(20 * MS);
    let mut byte = 0u8;
    show!("read from a pipe", READ, fds[0] as usize, &raw mut byte as usize, 1);

    println!("begin again after the handler");
    extern "C" fn fill(_: c_int, _: *const [i32; 32], _: *mut Context) {
        show!("  write", WRITE, COUNT.load(Relaxed) as usize, b"x".as_ptr() as usize, 1);
    }
    COUNT.store(fds[1] as i32, Relaxed);
    handle(SIGALRM, fill, SA_RESTART, 0);
    once(20 * MS);
    show!("read from a pipe", READ, fds[0] as usize, &raw mut byte as usize, 1);
    println!("{}", byte as char);
    let mut pair = [0u32; 2];
    // Streams and datagrams of `AF_UNIX`.
    for kind in [1, 2] {
        show!("socketpair", SOCKETPAIR, 1, kind, 0, pair.as_mut_ptr() as usize);
        COUNT.store(pair[1] as i32, Relaxed);
        once(20 * MS);
        show!("receive from a socket", RECVFROM, pair[0] as usize, &raw mut byte as usize, 1, 0, 0, 0);
        show!("close", CLOSE, pair[0] as usize);
        show!("close", CLOSE, pair[1] as usize);
    }
    handle(SIGALRM, count, SA_RESTART, 0);
    once(20 * MS);
    show!("a sleep never begins again", NANOSLEEP, [5u64, 0].as_ptr() as usize, 0);
    show!("close", CLOSE, fds[0] as usize);
    show!("close", CLOSE, fds[1] as usize);

    println!("a call that does not wait is not interrupted");
    // Silent, because there can be more signals than needed before the timer is stopped.
    extern "C" fn tick(_: c_int, _: *const [i32; 32], _: *mut Context) {
        COUNT.fetch_add(1, Relaxed);
    }
    handle(SIGALRM, tick, 0, 0);
    show!("pipe", PIPE2, fds.as_mut_ptr() as usize, O_NONBLOCK);
    show!("socketpair", SOCKETPAIR, 1, 1, 0, pair.as_mut_ptr() as usize);
    let epoll = call::call(EPOLL_CREATE1, [0; 6]) as usize;
    let mut event = [0u32; 3];
    let (byte, event) = (&raw mut byte as usize, event.as_mut_ptr() as usize);
    let mut others = [0; 3];
    COUNT.store(0, Relaxed);
    // SAFETY: valid times.
    unsafe { setitimer(0, &[0, 2 * MS, 0, 2 * MS], null_mut()) };
    while COUNT.load(Relaxed) < 60 {
        let read = call::call(READ, [fds[0] as usize, byte, 1, 0, 0, 0]);
        let receive = call::call(RECVFROM, [pair[0] as usize, byte, 1, MSG_DONTWAIT, 0, 0]);
        let wait = call::call(EPOLL_WAIT, [epoll, event, 1, 0, 0, 0]);
        for (other, wrong) in others.iter_mut().zip([read != EAGAIN, receive != EAGAIN, wait != 0]) {
            *other += u32::from(wrong);
        }
    }
    once(0);
    println!("other answers from read, recvfrom and epoll_wait: {others:?}");
    for fd in fds.into_iter().chain(pair) {
        show!("close", CLOSE, fd as usize);
    }
    show!("close", CLOSE, epoll);
    handle(SIGALRM, count, SA_RESTART, 0);

    println!("with another mask");
    block(true);
    once(MS);
    let none = 0u64;
    show!("suspend", SIGSUSPEND, &raw const none as usize, 8);
    println!("mask {:x}", current_mask());
    once(MS);
    show!("ppoll", PPOLL, 0, 0, 0, &raw const none as usize, 8);
    println!("mask {:x}", current_mask());
    show!("ppoll that is ready", PPOLL, 0, 0, [0u64; 2].as_ptr() as usize, &raw const none as usize, 8);
    println!("mask {:x}", current_mask());

    println!("without a handler");
    once(MS);
    let set = 1u64 << (SIGALRM - 1);
    let mut info = [9i32; 32];
    show!("wait for it", SIGTIMEDWAIT, &raw const set as usize, info.as_mut_ptr() as usize, 0, 8);
    println!("{:?}", &info[..6]);
    show!("wait too long", SIGTIMEDWAIT, &raw const set as usize, 0, [0u64, 1000].as_ptr() as usize, 8);
    show!("a bad size", SIGTIMEDWAIT, &raw const set as usize, 0, 0, 4);

    println!("again and again");
    COUNT.store(0, Relaxed);
    // On a busy machine there can be more before the timer is stopped.
    extern "C" fn first_three(signal: c_int, info: *const [i32; 32], context: *mut Context) {
        if COUNT.load(Relaxed) < 3 {
            report(signal, info, context);
        }
    }
    handle(SIGALRM, first_three, 0, 0);
    block(false);
    // SAFETY: valid times.
    unsafe { setitimer(0, &[0, 5 * MS, 0, 5 * MS], null_mut()) };
    while COUNT.load(Relaxed) < 3 {
        call::call(PAUSE, [0; 6]);
    }
    let mut timer = [9u64; 4];
    // SAFETY: valid times.
    unsafe { setitimer(0, &[0; 4], &mut timer) };
    println!("interval {:?}, less than that left: {}", &timer[..2], timer[3] <= 5 * MS);
    show!("read it", GETITIMER, 0, timer.as_mut_ptr() as usize);
    println!("{timer:?}");
    show!("bad time", SETITIMER, 0, [0u64, 0, 0, 1_000_000].as_ptr() as usize, 0);
    show!("no such timer", SETITIMER, 9, timer.as_ptr() as usize, 0);
    show!("alarm", ALARM, 100);
    show!("how long", ALARM, 0);
    show!("off", ALARM, 0);
}

/// Uses stack without end.
fn overflow(depth: u64) -> u64 {
    let room = black_box([depth; 128]);
    if black_box(true) { overflow(depth + 1) + room[3] } else { 0 }
}

extern "C" fn break_frame(_: c_int, _: *const [i32; 32], context: *mut Context) {
    // SAFETY: Linux passes the structure. The return leads nowhere.
    unsafe { (*context).registers[RIP] = 1 << 62 };
}

extern "C" fn no_room(_: c_int, info: *const [i32; 32], _: *mut Context) {
    // SAFETY: Linux passes the structure.
    println!("out of stack, code {}", unsafe { (*info)[2] });
    std::process::abort();
}

extern "C" fn silent(_: c_int, _: *const [i32; 32], _: *mut Context) {}

/// Ways to end.
fn end(how: &str) {
    let null = black_box(null_mut::<c_void>()).cast::<u8>();
    match how {
        "null" => {
            default(SIGSEGV);
            // SAFETY: it is not; that is the point.
            unsafe { null.write_volatile(1) };
        }
        "blocked-fault" => {
            handle(SIGSEGV, silent, 0, 0);
            mask(0, u64::MAX);
            // SAFETY: as above.
            unsafe { null.write_volatile(1) };
        }
        "no-stack" => {
            default(SIGSEGV);
            handle(SIGUSR1, silent, 0, 0);
            let pid = call::call(GETPID, [0; 6]);
            // SAFETY: never returns.
            unsafe { asm!("mov rsp, 4096", "syscall", "ud2", in("rax") TKILL, in("rdi") pid, in("rsi") SIGUSR1) };
        }
        "broken-frame" => {
            default(SIGSEGV);
            handle(SIGUSR1, break_frame, 0, 0);
            send(SIGUSR1);
        }
        "pipe" => {
            // The Rust runtime ignores it.
            default(SIGPIPE);
            let mut fds = [0u32; 2];
            call::call(PIPE, [fds.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
            call::call(CLOSE, [fds[0] as usize, 0, 0, 0, 0, 0]);
            call::call(WRITE, [fds[1] as usize, b"x".as_ptr() as usize, 1, 0, 0, 0]);
        }
        "alarm" => {
            // SAFETY: valid times.
            unsafe { setitimer(0, &[0, 0, 0, 1000], null_mut()) };
            loop {
                black_box(0);
            }
        }
        "unblock" => {
            mask(0, 1 << (SIGTERM - 1));
            send(SIGTERM);
            println!("still here");
            mask(1, 1 << (SIGTERM - 1));
        }
        // The Rust runtime has set up the other stack.
        "overflow" => {
            handle(SIGSEGV, no_room, SA_ONSTACK, 0);
            println!("{}", overflow(0));
        }
        _ => {}
    }
    println!("survived");
}

fn main() {
    let here = 0u8;
    STACK.store(&raw const here as u64, Relaxed);
    if let Some(how) = std::env::args().nth(1) {
        return end(&how);
    }
    sending();
    other_stack();
    faults();
    floating_point();
    waiting();
}
