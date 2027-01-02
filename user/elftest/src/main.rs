//! Test program for the kernel's ELF loader (boot module `elftest`).
//!
//! It checks what the loader promises (docs/ABI.md, "Process startup"): the
//! startup block in the first argument register, initialized data, zeroed `.bss`, read-only data,
//! and the arguments. Started by `pair` it finds a capability named `test`
//! and becomes the server (RECEIVE) or the client (SEND + GRANT) of a short
//! IPC exchange that also passes a notification capability and a shared
//! memory object (writable for the client, read-only for the server).
//!
//! Output goes through `debug_write`; the exit code is 0 on success and a
//! check number otherwise, so the self-test can name what failed. Kept free
//! of any library on purpose: it tests the loader, not a runtime.

#![no_std]
#![no_main]

mod code;
#[cfg(target_arch = "x86_64")]
mod copy;
#[cfg(target_arch = "x86_64")]
mod upcall;
#[cfg(target_arch = "x86_64")]
mod vm;

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

const SYS_EXIT: u64 = 1;
const SYS_DEBUG_WRITE: u64 = 3;
const SYS_CAP_INFO: u64 = 13;
const SYS_PCI_CONFIG_READ: u64 = 27;
const SYS_PCI_DMA_ALLOC_MAP: u64 = 29;
const SYS_PCI_ENABLE_BUS_MASTER: u64 = 30;
const SYS_PCI_IRQ_BIND: u64 = 31;
const SYS_PCI_MAP_MMIO: u64 = 28;
const SYS_IPC_CALL: u64 = 15;
const SYS_IPC_RECV: u64 = 16;
const SYS_IPC_REPLY: u64 = 17;
const SYS_NOTIFY_CREATE: u64 = 18;
const SYS_NOTIFY_SIGNAL: u64 = 19;
const SYS_NOTIFY_WAIT: u64 = 20;
const SYS_MEM_CREATE: u64 = 21;
const SYS_MEM_MAP_OBJECT: u64 = 22;
const SYS_DISPLAY_INFO: u64 = 23;
const SYS_INPUT_READ: u64 = 24;
const SYS_INPUT_BIND: u64 = 25;
const SYS_MEM_UNMAP: u64 = 5;
const SYS_CAP_DERIVE: u64 = 10;
const SYS_CAP_REVOKE: u64 = 11;
const SYS_CAP_CLOSE: u64 = 12;
const SYS_ABI_VERSION: u64 = 0;
const SYS_MEM_MAP: u64 = 4;
const SYS_RANDOM_FILL: u64 = 36;
const SYS_MEM_READ_ONLY: u64 = 48;
const SYS_MEM_PROTECT: u64 = 50;
const SYS_PROTECTION_SET: u64 = 65;
const SYS_DRIVER_PACKAGE: u64 = 67;
const SYS_THREAD_CREATE: u64 = 6;
const SYS_CLOCK: u64 = 7;
const SYS_THREAD_EXIT: u64 = 8;
const SYS_YIELD: u64 = 2;
const SYS_PROCESS_SPAWN: u64 = 37;
const SYS_PROCESS_CTL: u64 = 38;
const WOULD_BLOCK: u64 = 6;
const NOT_SUPPORTED: u64 = 9;
const WX_VIOLATION: u64 = 10;

const RIGHT_READ: u64 = 1 << 0;
const RIGHT_WRITE: u64 = 1 << 1;
const RIGHT_MAP: u64 = 1 << 3;
const MAP_WRITE: u64 = 1;
const MAP_EXEC: u64 = 2;
const MAP_ON_DEMAND: u64 = 4;
const MAP_FILLED: u64 = 8;
const MAP_TO_LEND: u64 = 16;
const MAP_LENT: u64 = 32;
const MAP_FOR_APPS: u64 = 64;
const USER_END: u64 = 0x0000_8000_0000_0000;
const INVALID_HANDLE: u64 = 1;
const NO_MEMORY: u64 = 4;
const INVALID_ARGUMENT: u64 = 5;
const CAP_DENIED: u64 = 2;
/// Where the shared buffer is mapped (client and server).
const SHARED: u64 = 0x1000_0000;
const SHARED_PAGES: u64 = 2;

const RIGHT_GRANT: u64 = 1 << 4;
const RIGHT_SEND: u64 = 1 << 6;
const RIGHT_RECEIVE: u64 = 1 << 7;
const KIND_ENDPOINT: u64 = 1;
const NEVER: u64 = u64::MAX;

/// Raw syscall: (status, value).
fn syscall(nr: u64, a: u64, b: u64, c: u64) -> (u64, u64) {
    syscall5(nr, a, b, c, 0, 0)
}

/// Raw syscall with five arguments (the 4th in r10, the 5th in r8).
fn syscall5(nr: u64, a: u64, b: u64, c: u64, d: u64, e: u64) -> (u64, u64) {
    syscall6(nr, a, b, c, d, e, 0)
}

/// Raw syscall with six arguments (the last in r9).
fn syscall6(nr: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> (u64, u64) {
    let (status, value);
    // SAFETY: the native ABI (docs/ABI.md): the kernel validates every
    // argument and clobbers only rcx and r11 besides rax and rdx.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        asm!("syscall", inlateout("rax") nr => status, in("rdi") a, in("rsi") b, inlateout("rdx") c => value,
             in("r10") d, in("r8") e, in("r9") f, out("rcx") _, out("r11") _, options(nostack));
    }
    // SAFETY: as above, and no register but x0 and x1 changes.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        asm!("svc #0", in("x8") nr, inlateout("x0") a => status, inlateout("x1") b => value,
             in("x2") c, in("x3") d, in("x4") e, in("x5") f, options(nostack));
    }
    (status, value)
}

fn write(s: &[u8]) {
    syscall(SYS_DEBUG_WRITE, s.as_ptr() as u64, s.len() as u64, 0);
}

fn exit(code: u64) -> ! {
    syscall(SYS_EXIT, code, 0, 0);
    loop {}
}

fn fail(code: u64, what: &[u8]) -> ! {
    write(b"elftest: FAIL ");
    write(what);
    write(b"\n");
    exit(code)
}

/// `mem_read_only` (DOS-234): takes write access from exactly the pages named,
/// all or nothing. Ends with a write to the relocated table, which start-up
/// code made read-only: the kernel's self-test expects that page fault.
fn read_only_probe() -> ! {
    const PAGE: u64 = 4096;
    let read_only = |addr, len| syscall(SYS_MEM_READ_ONLY, addr, len, 0);
    // The kernel writes 8 bytes there for us, if the page is writable.
    let writable = |addr| syscall(SYS_RANDOM_FILL, addr, 8, 0).0 == 0;
    if syscall(SYS_MEM_MAP, SHARED, 3 * PAGE, MAP_WRITE) != (0, 3) {
        fail(80, b"map");
    }
    // Unaligned, empty, past the user half, with a hole at the end, an extra argument.
    for (addr, len) in [(SHARED + 1, PAGE), (SHARED, 1), (SHARED, 0), (USER_END, PAGE), (SHARED, u64::MAX & !(PAGE - 1)), (SHARED, 4 * PAGE)] {
        if read_only(addr, len) != (INVALID_ARGUMENT, 0) {
            fail(81, b"bad range accepted");
        }
    }
    if syscall(SYS_MEM_READ_ONLY, SHARED, PAGE, 1) != (INVALID_ARGUMENT, 0) {
        fail(82, b"extra argument accepted");
    }
    if !(0..3).all(|i| writable(SHARED + i * PAGE)) {
        fail(83, b"a refused call changed a page");
    }
    if read_only(SHARED + PAGE, PAGE) != (0, 1) || read_only(SHARED + PAGE, PAGE) != (0, 1) {
        fail(84, b"read-only");
    }
    if !writable(SHARED) || writable(SHARED + PAGE) || !writable(SHARED + 2 * PAGE) {
        fail(85, b"wrong pages changed");
    }
    // A memory object's pages have their rights from the capability.
    let (status, object) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    let at = SHARED + 3 * PAGE;
    if status != 0 || syscall(SYS_MEM_MAP_OBJECT, object, at, MAP_WRITE) != (0, 1) {
        fail(86, b"object");
    }
    if read_only(at, PAGE) != (INVALID_ARGUMENT, 0) || read_only(SHARED + 2 * PAGE, 2 * PAGE) != (INVALID_ARGUMENT, 0) || !writable(at) || !writable(SHARED + 2 * PAGE) {
        fail(87, b"object page changed");
    }
    write(b"elftest: relro write\n");
    let table = &raw const TABLE;
    // SAFETY: this must fault, which is the test. If it does not, nothing
    // uses the table afterwards.
    unsafe { core::ptr::write_volatile(table.cast_mut().cast::<u64>(), 0) };
    fail(88, b"wrote to a relocated table")
}

/// The round that `protect_probe` has prepared, and the last one that `other_thread` has done.
static ROUND: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);

/// Reads the page in odd rounds and writes to it in even ones, so that its CPU
/// has the translation from before when the next round allows more.
extern "C" fn other_thread(page: *mut u64) -> ! {
    let mut round = 1;
    while round <= PROTECT_ROUNDS {
        while ROUND.load(Ordering::Acquire) < round {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        // SAFETY: the page is mapped, and the other thread waits for `DONE`
        // before it changes what is allowed.
        unsafe {
            let value = page.read_volatile();
            if round % 2 == 0 {
                page.write_volatile(value + 1);
            }
        }
        DONE.store(round, Ordering::Release);
        round += 1;
    }
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(105, b"thread_exit returned")
}

const PROTECT_ROUNDS: u64 = 2000;

/// `mem_protect`: the arguments, which pages change, what the kernel does with
/// a buffer there, and a second thread that uses the page. Ends with an access
/// that must fault.
fn protect_probe(last: &[u8]) -> ! {
    const PAGE: u64 = 4096;
    const READ: u64 = 1;
    const WRITE: u64 = 2;
    const EXEC: u64 = 4;
    let protect = |addr, len, access| syscall(SYS_MEM_PROTECT, addr, len, access);
    // The kernel writes 8 bytes there for us, if the page is writable.
    let writable = |addr| syscall(SYS_RANDOM_FILL, addr, 8, 0).0 == 0;
    if syscall(SYS_MEM_MAP, SHARED, 4 * PAGE, MAP_WRITE) != (0, 4) {
        fail(90, b"map");
    }
    for (addr, len) in [(SHARED + 1, PAGE), (SHARED, 1), (SHARED, 0), (USER_END, PAGE), (SHARED, !(PAGE - 1)), (SHARED, 5 * PAGE)] {
        if protect(addr, len, 0) != (INVALID_ARGUMENT, 0) {
            fail(91, b"bad range accepted");
        }
    }
    for (access, status) in [(WRITE, INVALID_ARGUMENT), (8, INVALID_ARGUMENT), (1 << 63, INVALID_ARGUMENT), (EXEC, INVALID_ARGUMENT), (READ | EXEC, NOT_SUPPORTED), (WRITE | EXEC, WX_VIOLATION), (READ | WRITE | EXEC, WX_VIOLATION)] {
        if protect(SHARED, PAGE, access) != (status, 0) {
            fail(92, b"bad access accepted");
        }
    }
    if syscall5(SYS_MEM_PROTECT, SHARED, PAGE, 0, 1, 0) != (INVALID_ARGUMENT, 0) {
        fail(93, b"extra argument accepted");
    }
    if !(0..4).all(|i| writable(SHARED + i * PAGE)) {
        fail(94, b"a refused call changed a page");
    }
    // The program's own code, data and stack, a memory object, and a locked page.
    let local = 0u8;
    let (status, object) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    let at = SHARED + 5 * PAGE;
    if status != 0 || syscall(SYS_MEM_MAP_OBJECT, object, at, MAP_WRITE) != (0, 1) || syscall(SYS_MEM_READ_ONLY, SHARED + 3 * PAGE, PAGE, 0) != (0, 1) {
        fail(95, b"object");
    }
    for addr in [start as *const () as u64, &raw const DATA as u64, &raw const local as u64, at, SHARED + 3 * PAGE] {
        for access in [0, READ, READ | WRITE] {
            if protect(addr & !(PAGE - 1), PAGE, access) != (INVALID_ARGUMENT, 0) {
                fail(96, b"changed a page that is not from mem_map");
            }
        }
    }
    // The kernel does not use a buffer that the program could not.
    let page = (SHARED + PAGE) as *mut u64;
    // SAFETY: mapped and writable, and used by nothing else.
    unsafe { page.write_volatile(7) };
    if protect(SHARED + PAGE, PAGE, 0) != (0, 1) || writable(SHARED + PAGE) || syscall(SYS_DEBUG_WRITE, SHARED + PAGE, 1, 0).0 != INVALID_ARGUMENT {
        fail(97, b"no access");
    }
    if protect(SHARED + PAGE, PAGE, READ) != (0, 1) || writable(SHARED + PAGE) {
        fail(98, b"read-only");
    }
    // SAFETY: readable, and used by nothing else.
    if unsafe { page.read_volatile() } != 7 || !writable(SHARED) || !writable(SHARED + 2 * PAGE) {
        fail(99, b"contents or neighbours");
    }
    // The other thread's stack is the third page.
    if syscall(SYS_THREAD_CREATE, thread_entry as *const () as u64, SHARED + 3 * PAGE, page as u64).0 != 0 {
        fail(100, b"thread");
    }
    for round in 1..=PROTECT_ROUNDS {
        let access = if round % 2 == 0 { READ | WRITE } else { READ };
        // Every other time by way of no access.
        if round % 4 < 2 && protect(SHARED + PAGE, PAGE, 0) != (0, 1) || protect(SHARED + PAGE, PAGE, access) != (0, 1) {
            fail(101, b"round");
        }
        ROUND.store(round, Ordering::Release);
        while DONE.load(Ordering::Acquire) < round {
            syscall(SYS_YIELD, 0, 0, 0);
        }
    }
    // SAFETY: readable and writable since the last round, and the other thread is done with it.
    if unsafe { page.read_volatile() } != 7 + PROTECT_ROUNDS / 2 {
        fail(102, b"a write was lost");
    }
    let access = if last.ends_with(b"none") { 0 } else { READ };
    if protect(SHARED + PAGE, PAGE, access) != (0, 1) {
        fail(103, b"last change");
    }
    write(b"elftest: last access\n");
    // SAFETY: this must fault, which is the test. If it does not, nothing uses the page afterwards.
    unsafe {
        if last.starts_with(b"read") {
            page.read_volatile();
        } else {
            page.write_volatile(0);
        }
    }
    fail(104, b"the page could be used")
}

/// Reads the page after each time that `replace_probe` has put a new one there, and sometimes lets other programs run in between, so that
/// its CPU leaves this one and comes back. What it reads has to be of the new page.
extern "C" fn replace_thread(page: *const u64) -> ! {
    for round in 1..=REPLACE_ROUNDS {
        // Sometimes the CPU stays with this program all the time, and sometimes it does not.
        let mut looks = 0;
        while ROUND.load(Ordering::Acquire) < round {
            looks += 1;
            if round % 4 == 0 || looks % 5_000 == 0 {
                syscall(SYS_YIELD, 0, 0, 0);
            }
            core::hint::spin_loop();
        }
        // SAFETY: the page is mapped, and the first thread waits for `DONE` before it takes it away.
        if unsafe { page.read_volatile() } != SECRET.load(Ordering::Relaxed) ^ round {
            fail(171, b"a CPU still had a page that was given back");
        }
        DONE.fetch_add(1, Ordering::Release);
    }
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(172, b"thread_exit returned")
}

const REPLACE_ROUNDS: u64 = 500;
const REPLACE_THREADS: u64 = 3;
/// What this copy of the program writes, which no other one does.
static SECRET: AtomicU64 = AtomicU64::new(0);

/// Give a page back and take a new one at the same address, many times, while other threads read there. The kernel's self-test has two
/// of these programs run at once, so that one often gets the page that the other gave back.
fn replace_probe() -> ! {
    const PAGE: u64 = 4096;
    let mut secret = [0u8; 8];
    if syscall(SYS_RANDOM_FILL, secret.as_mut_ptr() as u64, 8, 0).0 != 0 || syscall(SYS_MEM_MAP, SHARED, (REPLACE_THREADS + 1) * PAGE, MAP_WRITE).0 != 0 {
        fail(173, b"start");
    }
    SECRET.store(u64::from_le_bytes(secret), Ordering::Relaxed);
    for thread in 1..=REPLACE_THREADS {
        // Its stack is a page of its own.
        if syscall(SYS_THREAD_CREATE, replace_entry as *const () as u64, SHARED + (thread + 1) * PAGE, SHARED).0 != 0 {
            fail(174, b"thread");
        }
    }
    for round in 1..=REPLACE_ROUNDS {
        if syscall(SYS_MEM_UNMAP, SHARED, PAGE, 0) != (0, 1) || syscall(SYS_MEM_MAP, SHARED, PAGE, MAP_WRITE) != (0, 1) {
            fail(175, b"a new page");
        }
        // SAFETY: mapped just now, and the others read it when they see the round.
        unsafe { (SHARED as *mut u64).write_volatile(SECRET.load(Ordering::Relaxed) ^ round) };
        ROUND.store(round, Ordering::Release);
        while DONE.load(Ordering::Acquire) < round * REPLACE_THREADS {
            syscall(SYS_YIELD, 0, 0, 0);
        }
    }
    exit(0)
}

const DEMAND_ROUNDS: u64 = 20;
const DEMAND_PAGES: u64 = 1000;

/// Add one in every page of the area at `first`, as soon as each round begins.
fn add_everywhere(first: *mut u64, round: u64) {
    while ROUND.load(Ordering::Acquire) < round {
        core::hint::spin_loop();
    }
    for page in 0..DEMAND_PAGES as usize {
        // SAFETY: mapped, and both threads use it only through atomics.
        unsafe { AtomicU64::from_ptr(first.add(page * 512 + page % 512)) }.fetch_add(1, Ordering::Relaxed);
    }
}

extern "C" fn demand_thread(first: *mut u64) -> ! {
    for round in 1..=DEMAND_ROUNDS {
        add_everywhere(first, round);
        DONE.store(round, Ordering::Release);
    }
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(118, b"thread_exit returned")
}

/// Take all the memory that a program can have, say so in red, and keep it for half a minute (tests/memory_full.py).
fn hoard() -> ! {
    const PAGE: u64 = 4096;
    const HELD: u64 = 30_000_000_000;
    let (st, never) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 {
        fail(119, b"notify_create");
    }
    let (mut at, mut pages, mut flags) = (SHARED, 1 << 20, MAP_WRITE);
    while pages > 0 {
        // Every other piece is there from the start, the rest when it is touched, which nobody does.
        match syscall(SYS_MEM_MAP, at, pages * PAGE, flags) {
            (0, _) => {
                at += pages * PAGE;
                flags ^= MAP_ON_DEMAND;
            }
            (NO_MEMORY, _) => pages /= 2,
            _ => fail(119, b"mem_map"),
        }
    }
    write(b"\x1b[91mAll memory is taken, all memory is taken, all memory is taken\x1b[0m\n");
    let deadline = syscall(SYS_CLOCK, 0, 0, 0).1 + HELD;
    syscall(SYS_NOTIFY_WAIT, never, deadline, 0);
    write(b"\x1b[91mThe memory is free, the memory is free, the memory is free\x1b[0m\n");
    exit(0)
}

/// Use `mib` MiB, more with the other programs than the computer has, and see that each page is what it was: in order, and then here and
/// there with changes (`test=swap`). One page in four cannot be compressed, and each says what the disk must not show.
/// With `stays`: only that, and then it sleeps and never comes back to its memory.
fn swap_probe(mib: u64, stays: bool) -> ! {
    const WORDS: usize = 512;
    let pages = mib * 256;
    if syscall(SYS_MEM_MAP, SHARED, pages * 4096, MAP_WRITE | MAP_ON_DEMAND) != (0, pages) {
        fail(160, b"mem_map");
    }
    // SAFETY: mapped above, and used by nothing else.
    let memory = unsafe { core::slice::from_raw_parts_mut(SHARED as *mut [u64; WORDS], pages as usize) };
    let next = |x: &mut u64| {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x
    };
    let word = |page: usize, round: u64, at: usize, x: &mut u64| match at {
        0..8 => u64::from_le_bytes(*b"NotSeen!"),
        8 => page as u64,
        9 => round,
        _ if page % 4 == 3 || at % 16 < page % 11 => next(x),
        _ => round,
    };
    let seed = |page: usize, round: u64| (page as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ round;
    let fill = |page: usize, round: u64, to: &mut [u64; WORDS]| {
        let mut x = seed(page, round);
        for (at, to) in to.iter_mut().enumerate() {
            *to = word(page, round, at, &mut x);
        }
    };
    let is_right = |page: usize, what: &[u64; WORDS]| {
        let (round, mut x) = (what[9], seed(page, what[9]));
        what.iter().enumerate().all(|(at, is)| *is == word(page, round, at, &mut x))
    };
    for (page, to) in memory.iter_mut().enumerate() {
        fill(page, 0, to);
    }
    if stays {
        let (_, never) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
        loop {
            syscall(SYS_NOTIFY_WAIT, never, NEVER, 0);
        }
    }
    if !memory.iter().enumerate().all(|(page, what)| what[9] == 0 && is_right(page, what)) {
        fail(161, b"a page is not what it was");
    }
    let mut x = 0x2545_F491_4F6C_DD1D;
    for round in 1..=pages / 4 {
        // Most of them in an eighth, as programs do.
        let at = next(&mut x);
        let of = if at >> 60 < 13 { pages / 8 } else { pages };
        let page = (at % of) as usize;
        if !is_right(page, &memory[page]) {
            fail(162, b"a page is not what was written last");
        }
        if at >> 63 == 0 {
            fill(page, round, &mut memory[page]);
        }
    }
    if !memory.iter().enumerate().all(|(page, what)| is_right(page, what)) {
        fail(163, b"a page is not what it was at the end");
    }
    write(b"elftest: swap OK\n");
    exit(0)
}

/// `mem_map` with bit 2: the arguments, what the kernel does with a buffer there, two threads that
/// touch the same new pages at once, and a last access that must fault (but for `end`).
fn demand_probe(last: &[u8]) -> ! {
    const PAGE: u64 = 4096;
    const EXEC: u64 = 2;
    let map = |addr, pages, flags| syscall(SYS_MEM_MAP, addr, pages * PAGE, flags | MAP_ON_DEMAND);
    for (flags, status) in [(EXEC, NOT_SUPPORTED), (EXEC | MAP_WRITE, WX_VIOLATION), (8, INVALID_ARGUMENT)] {
        if map(SHARED, 1, flags) != (status, 0) {
            fail(110, b"bad flags accepted");
        }
    }
    // Until there is no more memory: pages that nobody has touched count.
    let mut mapped = 0;
    while map(SHARED + mapped * PAGE, 4096, MAP_WRITE).0 == 0 {
        mapped += 4096;
    }
    // More than the 64 MiB that a program could have before ADR-0039.
    if mapped <= 16384 || syscall(SYS_MEM_UNMAP, SHARED, mapped * PAGE, 0) != (0, mapped) {
        fail(111, b"quota");
    }
    if map(SHARED, 4, MAP_WRITE) != (0, 4) || map(SHARED + 4 * PAGE, 1, 0) != (0, 1) || map(SHARED + 4 * PAGE, 1, 0) != (INVALID_ARGUMENT, 0) {
        fail(112, b"map");
    }
    // The kernel writes there for us, over a border, and not where we could not.
    if syscall(SYS_RANDOM_FILL, SHARED + PAGE - 8, 16, 0).0 != 0 || syscall(SYS_RANDOM_FILL, SHARED + 4 * PAGE - 8, 16, 0).0 != INVALID_ARGUMENT {
        fail(113, b"written by the kernel");
    }
    let word = |addr: u64| {
        // SAFETY: mapped above, and used by nothing else.
        unsafe { (addr as *const u64).read_volatile() }
    };
    if word(SHARED + PAGE - 8) == 0 || word(SHARED + PAGE) == 0 || word(SHARED + PAGE + 8) != 0 || word(SHARED + 3 * PAGE) != 0 || word(SHARED + 4 * PAGE) != 0 {
        fail(114, b"contents");
    }
    let area = SHARED + 16 * PAGE;
    // The other thread's stack is touched for the first time by its first call.
    if syscall(SYS_THREAD_CREATE, demand_entry as *const () as u64, SHARED + 3 * PAGE, area).0 != 0 {
        fail(115, b"thread");
    }
    for round in 1..=DEMAND_ROUNDS {
        if map(area, DEMAND_PAGES, MAP_WRITE) != (0, DEMAND_PAGES) {
            fail(116, b"map again");
        }
        ROUND.store(round, Ordering::Release);
        add_everywhere(area as *mut u64, round);
        while DONE.load(Ordering::Acquire) < round {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        if (0..DEMAND_PAGES).any(|page| word(area + page * PAGE + page % 512 * 8) != 2) || syscall(SYS_MEM_UNMAP, area, DEMAND_PAGES * PAGE, 0) != (0, DEMAND_PAGES) {
            fail(117, b"an addition was lost");
        }
    }
    let page = area as *mut u64;
    if map(area, 1, if last == b"read-only" { 0 } else { MAP_WRITE }) != (0, 1) {
        fail(119, b"last map");
    }
    if last == b"none" && syscall(SYS_MEM_PROTECT, area, PAGE, 0) != (0, 1) {
        fail(120, b"last change");
    }
    write(b"elftest: last access\n");
    // SAFETY: this must fault, which is the test. If it does not, nothing uses the page afterwards.
    unsafe {
        match last {
            b"end" => {
                syscall(SYS_EXIT, 0, 0, 0);
            }
            b"read-only" => page.write_volatile(1),
            b"none" => {
                page.read_volatile();
            }
            b"below" => {
                page.sub(1).read_volatile();
            }
            #[cfg(target_arch = "aarch64")]
            _ => asm!("br {}", in(reg) page, options(noreturn)),
            #[cfg(target_arch = "x86_64")]
            _ => asm!("jmp {}", in(reg) page, options(noreturn)),
        }
    }
    fail(121, b"the page could be used")
}

unsafe extern "C" {
    fn thread_entry();
    fn demand_entry();
    fn replace_entry();
    fn change_entry();
}

// A thread starts with an aligned stack, and a function expects one after a call.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(".hidden thread_entry", ".global thread_entry", "thread_entry:", "bl {}", "udf #0", sym other_thread);
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(".hidden thread_entry", ".global thread_entry", "thread_entry:", "call {}", "ud2", sym other_thread);
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(".hidden demand_entry", ".global demand_entry", "demand_entry:", "bl {}", "udf #0", sym demand_thread);
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(".hidden replace_entry", ".global replace_entry", "replace_entry:", "bl {}", "udf #0", sym replace_thread);
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(".hidden replace_entry", ".global replace_entry", "replace_entry:", "call {}", "ud2", sym replace_thread);
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(".hidden change_entry", ".global change_entry", "change_entry:", "bl {}", "udf #0", sym change_thread);
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(".hidden demand_entry", ".global demand_entry", "demand_entry:", "call {}", "ud2", sym demand_thread);
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(".hidden change_entry", ".global change_entry", "change_entry:", "call {}", "ud2", sym change_thread);

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Initialized data (`.data`): must arrive with these values, writable.
static mut DATA: [u32; 4] = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];
/// `.bss`: must arrive zeroed (8 KiB, so it spans pages past the file).
static mut BSS: [u64; 1024] = [0; 1024];
/// Read-only data.
static RODATA: &[u8; 8] = b"toren-ro";
/// A table of pointers, so it is relocated at start (`.data.rel.ro`).
static TABLE: [&[u8; 8]; 2] = [b"toren-r0", b"toren-r1"];

/// The IPC message descriptor (docs/ABI.md, 40 bytes).
#[repr(C)]
struct Msg {
    data: u64,
    len: u32,
    capacity: u32,
    caps: [u32; 4],
    cap_count: u32,
    reply_capacity: u32,
}

impl Msg {
    fn new(buf: &mut [u8], len: u32) -> Msg {
        Msg { data: buf.as_mut_ptr() as u64, len, capacity: buf.len() as u32, caps: [0; 4], cap_count: 0, reply_capacity: 0 }
    }
}

// The entry point. The relocation code is the same as in `libtoren::entry!`.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".global _start",
    ".type _start,@function",
    "_start:",
    // As for x86-64 below: x0 holds the startup block, and the relocations are
    // R_AARCH64_RELATIVE (1027).
    ".hidden _DYNAMIC",
    ".hidden __ehdr_start",
    "adrp x1, _DYNAMIC",
    "add x1, x1, :lo12:_DYNAMIC",
    "adrp x2, __ehdr_start",
    "add x2, x2, :lo12:__ehdr_start",
    "mov x3, xzr",
    "mov x4, xzr",
    "2:",
    "ldp x5, x6, [x1], #16",
    "cmp x5, #7",
    "csel x3, x6, x3, eq",
    "cmp x5, #8",
    "csel x4, x6, x4, eq",
    "cbnz x5, 2b",
    "add x3, x3, x2",
    "add x4, x4, x3",
    "3:",
    "cmp x3, x4",
    "b.hs 4f",
    "ldp x5, x6, [x3]",
    "cmp x6, #1027",
    "b.ne 5f",
    "ldr x7, [x3, #16]",
    "add x7, x7, x2",
    "str x7, [x5, x2]",
    "add x3, x3, #24",
    "b 3b",
    "5:",
    "udf #0",
    "4:",
    // PT_GNU_RELRO
    "ldr x3, [x2, #32]",
    "add x3, x3, x2",
    "ldrh w4, [x2, #56]",
    "movz w6, #0xe552",
    "movk w6, #0x6474, lsl #16",
    "6:",
    "cbz w4, 5b",
    "ldr w5, [x3]",
    "cmp w5, w6",
    "b.eq 7f",
    "add x3, x3, #56",
    "sub w4, w4, #1",
    "b 6b",
    "7:",
    "mov x9, x0",
    "ldr x0, [x3, #16]",
    "ldr x1, [x3, #40]",
    "add x1, x1, x0",
    "and x0, x0, #-4096",
    "and x1, x1, #-4096",
    "sub x1, x1, x0",
    "add x0, x0, x2",
    "mov x2, xzr",
    "mov x3, xzr",
    "mov x4, xzr",
    "mov x5, xzr",
    "mov x8, #48",
    "svc #0",
    "cbnz x0, 5b",
    "mov x0, x9",
    "bl {entry}",
    "udf #0",
    entry = sym start,
);

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".global _start",
    ".type _start,@function",
    "_start:",
    // Static PIE: the kernel loaded the program at a random address and
    // rdi holds the startup block. Before any Rust code runs, add the
    // load address (rdx; the file is linked at 0) to every pointer in
    // the image: each entry in the DT_RELA (7) table, DT_RELASZ (8)
    // bytes long. The linker emits only R_X86_64_RELATIVE (8) for a
    // static program (user/check-elf.py); anything else stops here.
    ".hidden _DYNAMIC",
    ".hidden __ehdr_start",
    "lea rsi, [rip + _DYNAMIC]",
    "lea rdx, [rip + __ehdr_start]",
    "xor r8d, r8d",
    "xor ecx, ecx",
    "2:",
    "mov rax, [rsi]",
    "mov r9, [rsi + 8]",
    "add rsi, 16",
    "cmp rax, 7",
    "cmove r8, r9",
    "cmp rax, 8",
    "cmove rcx, r9",
    "test rax, rax",
    "jnz 2b",
    "add r8, rdx",
    "add rcx, r8",
    "3:",
    "cmp r8, rcx",
    "jae 4f",
    "cmp qword ptr [r8 + 8], 8",
    "jne 5f",
    "mov rax, [r8]",
    "mov r9, [r8 + 16]",
    "add r9, rdx",
    "mov [rax + rdx], r9",
    "add r8, 24",
    "jmp 3b",
    "5:",
    "ud2",
    "4:",
    // The relocated tables are done. Make them read-only: find
    // PT_GNU_RELRO (0x6474e552) among the e_phnum (+56) program headers
    // (56 bytes each, from e_phoff, +32) ...
    "mov r8, [rdx + 32]",
    "add r8, rdx",
    "movzx ecx, word ptr [rdx + 56]",
    "6:",
    "test ecx, ecx",
    "jz 5b",
    "cmp dword ptr [r8], 0x6474e552",
    "je 7f",
    "add r8, 56",
    "dec ecx",
    "jmp 6b",
    "7:",
    // ... and give its pages to mem_read_only (48).
    "push rdi",
    "mov rdi, [r8 + 16]",
    "mov rsi, [r8 + 40]",
    "add rsi, rdi",
    "and rdi, -4096",
    "and rsi, -4096",
    "sub rsi, rdi",
    "add rdi, rdx",
    "xor edx, edx",
    "xor r10d, r10d",
    "xor r8d, r8d",
    "xor r9d, r9d",
    "mov eax, 48",
    "syscall",
    "pop rdi",
    "test rax, rax",
    "jnz 5b",
    "call {entry}",
    "ud2",
    entry = sym start,
);

extern "C" fn start(startup: *const u8) -> ! {
    // The header first, then the whole block by the size it states.
    if startup.is_null() {
        fail(2, b"no startup block");
    }
    // SAFETY: the kernel maps the block read-only at this address; its
    // header is 32 bytes and `size` is at most one page.
    let head = unsafe { core::slice::from_raw_parts(startup, 32) };
    let size = u32_at(head, 4) as usize;
    if u32_at(head, 0) != 0x3142_5354 || !(32..=4096).contains(&size) {
        fail(3, b"startup header");
    }
    // SAFETY: as above, `size` checked against one page.
    let block = unsafe { core::slice::from_raw_parts(startup, size) };
    let abi = u64::from(u32_at(block, 8)) | u64::from(u32_at(block, 12)) << 32;
    let (caps, args_len, args_off) = (u32_at(block, 16) as usize, u32_at(block, 20) as usize, u32_at(block, 24) as usize);
    if abi != syscall(SYS_ABI_VERSION, 0, 0, 0).1 || caps > 16 || args_off != 32 + caps * 32 || args_off + args_len != size || u32_at(block, 28) != 0 {
        fail(4, b"startup fields");
    }
    let args = &block[args_off..];

    // Loader checks: data, bss, rodata.
    // SAFETY: single-threaded; plain reads and writes of our own statics.
    unsafe {
        let data = &mut *core::ptr::addr_of_mut!(DATA);
        let bss = &mut *core::ptr::addr_of_mut!(BSS);
        if *data != [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444] {
            fail(5, b"data");
        }
        if bss.iter().any(|&w| w != 0) {
            fail(6, b"bss not zero");
        }
        data[0] = 7;
        bss[1023] = 9;
        if core::ptr::read_volatile(&data[0]) != 7 || core::ptr::read_volatile(&bss[1023]) != 9 {
            fail(7, b"write");
        }
    }
    if core::hint::black_box(RODATA) != b"toren-ro" {
        fail(8, b"rodata");
    }

    // A capability named "test" makes this a server or a client; one named
    // "display" makes it draw on the screen.
    let mut test = None;
    let (mut screen, mut input) = (None, None);
    for i in 0..caps {
        let e = &block[32 + i * 32..64 + i * 32];
        let name = &e[..24];
        let len = name.iter().position(|&b| b == 0).unwrap_or(24);
        if &name[..len] == b"test" && e[24 + 4..32] == [0; 4] {
            test = Some(u64::from(u32_at(e, 24)));
        }
        if &name[..len] == b"display" && e[24 + 4..32] == [0; 4] {
            screen = Some(u64::from(u32_at(e, 24)));
        }
        if &name[..len] == b"input" && e[24 + 4..32] == [0; 4] {
            input = Some(u64::from(u32_at(e, 24)));
        }
    }
    if let (Some(s), Some(i)) = (screen, input) {
        display(s, i);
    }
    // A `session` client: its `gui` endpoint, send and grant only.
    for i in 0..caps {
        let e = &block[32 + i * 32..64 + i * 32];
        let len = e[..24].iter().position(|&b| b == 0).unwrap_or(24);
        if &e[..len] == b"boot-file" {
            let handle = u64::from(u32_at(e, 24));
            let probe = || {
                let args = core::str::from_utf8(args.strip_prefix(b"boot-file ")?).ok()?;
                let (size, checksum) = args.split_once(' ')?;
                let size: usize = size.parse().ok()?;
                let checksum: u64 = checksum.parse().ok()?;
                let pages = size.div_ceil(4096);
                let (status, info) = syscall(SYS_CAP_INFO, handle, 0, 0);
                if status != 0 || info & 0xff_ffff_ffff != (RIGHT_READ | RIGHT_MAP)
                    || syscall(SYS_MEM_MAP_OBJECT, handle, SHARED, MAP_WRITE).0 != CAP_DENIED
                    || syscall(SYS_MEM_MAP_OBJECT, handle, SHARED, 0) != (0, pages as u64)
                {
                    return None;
                }
                // SAFETY: map returned precisely this read-only range, with
                // no writers. It stays mapped through both reads below.
                let bytes = unsafe { core::slice::from_raw_parts(SHARED as *const u8, pages * 4096) };
                let actual = bytes[..size].iter().fold(0u64,
                    |hash, &byte| hash.rotate_left(5) ^ u64::from(byte));
                (actual == checksum && bytes[size..].iter().all(|&byte| byte == 0)).then_some(())
            };
            if probe().is_none() {
                fail(61, b"boot-file");
            }
            exit(0);
        }
        if &e[..len] == b"protection" {
            let handle = u64::from(u32_at(e, 24));
            let &[which, b' ', value] = args.strip_prefix(b"protection ").unwrap_or(b"") else { fail(150, b"arguments") };
            for (which, value, more) in [(0, 1, 0), (3, 0, 0), (3, 3, 0), (3, 1, 1), (5, 1, 0), (1, 0, 0), (1, 5, 0), (2, 0, 0), (2, 3, 0), (1, 3, 1), (2, 1, 1), (4, 0, 0), (4, 4, 0), (4, 2, 1)] {
                if syscall5(SYS_PROTECTION_SET, handle, which, value, more, 0) != (INVALID_ARGUMENT, 0) {
                    fail(151, b"bad protection accepted");
                }
            }
            let (status, info) = syscall(SYS_CAP_INFO, handle, 0, 0);
            if status != 0 || (info >> 40) & 0xff != 18 || syscall(SYS_PROTECTION_SET, handle + 1, 1, 4).0 == 0 {
                fail(152, b"protection without the right");
            }
            // The kernel's test looks at what holds now.
            exit(syscall(SYS_PROTECTION_SET, handle, (which - b'0').into(), (value - b'0').into()).0);
        }
        if &e[..len] == b"driver-packages" {
            let packages = u64::from(u32_at(e, 24));
            let named = |name: &[u8]| {
                (0..caps).map(|i| &block[32 + i * 32..64 + i * 32]).find(|e| e[..24].strip_prefix(name).is_some_and(|rest| rest[0] == 0))
                    .map_or(0, |e| u32_at(e, 24))
            };
            let files = [named(b"linux"), named(b"ramdisk")];
            let start = |handle: u64, index: u64, files: &[u32]| syscall5(SYS_DRIVER_PACKAGE, handle, 2, index, files.as_ptr() as u64, files.len() as u64);
            // Too much for the stack.
            static TEXT: [AtomicU64; 2048] = [const { AtomicU64::new(0) }; 2048];
            let at = TEXT.as_ptr() as u64;
            match args {
                b"packages denied" => {
                    if syscall5(SYS_DRIVER_PACKAGE, packages, 1, 0, at, 16384).0 != CAP_DENIED || start(packages, 0, &files).0 != CAP_DENIED {
                        fail(160, b"packages without the right");
                    }
                    exit(0);
                }
                b"packages query" => {
                    let (status, answer) = syscall5(SYS_DRIVER_PACKAGE, packages, 1, 0, at, 16384);
                    let length = answer >> 32;
                    // SAFETY: the kernel wrote there, within the array.
                    let written = unsafe { core::ptr::read_volatile(at as *const [u8; 21]) };
                    if status != 0 || answer as u32 != 2 || &written != b"package test sound\nfi" {
                        fail(161, b"query of a package");
                    }
                    let refused = |got: (u64, u64), want| if got != want { fail(162, b"a wrong call for a package") };
                    refused(syscall5(SYS_DRIVER_PACKAGE, packages, 1, 0, at, length - 1), (INVALID_ARGUMENT, answer));
                    refused(syscall5(SYS_DRIVER_PACKAGE, packages, 1, 0, 8, 16384), (INVALID_ARGUMENT, 0));
                    refused(syscall5(SYS_DRIVER_PACKAGE, packages, 1, 1, at, 16384), (INVALID_ARGUMENT, 0));
                    refused(syscall5(SYS_DRIVER_PACKAGE, packages, 3, 0, at, 2), (INVALID_ARGUMENT, 0));
                    refused(start(packages, 1, &files), (INVALID_ARGUMENT, 0));
                    refused(start(packages, 0, &files[..1]), (INVALID_ARGUMENT, 0));
                    // No memory, and the files the wrong way round: the first is too long.
                    refused(start(packages, 0, &[files[0], packages as u32]), (CAP_DENIED, 0));
                    refused(start(packages, 0, &[files[1], files[0]]), (INVALID_ARGUMENT, 1));
                    if start(u64::from(files[0]), 0, &files).0 != CAP_DENIED {
                        fail(163, b"a file as the right to start");
                    }
                    exit(0);
                }
                _ => exit(start(packages, 0, &files).0),
            }
        }
        if &e[..len] == b"new-code" {
            let right = u64::from(u32_at(e, 24));
            #[cfg(target_arch = "x86_64")]
            if let Some(what) = args.strip_prefix(b"upcall ") {
                upcall::probe(right, what);
            }
            code::probe(right, args.strip_prefix(b"code ").unwrap_or(b""));
        }
        #[cfg(target_arch = "x86_64")]
        if &e[..len] == b"copier" {
            copy::probe(u64::from(u32_at(e, 24)), args.strip_prefix(b"copy ").unwrap_or(b""));
        }
        #[cfg(target_arch = "x86_64")]
        if &e[..len] == b"vm-creator" {
            vm::probe(u64::from(u32_at(e, 24)), args.strip_prefix(b"vm ").unwrap_or(b""));
        }
        if &e[..len] == b"pci-device" {
            if args == b"pci-fault" {
                // SAFETY: deliberately run an undefined instruction in this test process.
                #[cfg(target_arch = "x86_64")]
                unsafe { asm!("ud2", options(noreturn, nostack)) };
                // SAFETY: as above.
                #[cfg(target_arch = "aarch64")]
                unsafe { asm!("udf #0", options(noreturn, nostack)) };
            }
            let handle = u64::from(u32_at(e, 24));
            if args == b"pci-irq" || args == b"pci-irq-storm" {
                pci_irq_probe(handle, args == b"pci-irq-storm");
            }
            if args == b"pci-dma" {
                pci_dma_probe(handle);
            }
            pci_probe(handle, args == b"pci-revoke");
        }
        if &e[..len] == b"gui" {
            let (st, info) = syscall(SYS_CAP_INFO, u64::from(u32_at(e, 24)), 0, 0);
            if st != 0 || (info >> 40) & 0xff != KIND_ENDPOINT || info & 0xffff_ffff != RIGHT_SEND | RIGHT_GRANT {
                fail(60, b"gui endpoint");
            }
            write(b"elftest: gui OK\n");
            exit(0)
        }
    }
    if args.starts_with(b"boot-file ") {
        exit(61);
    }
    if args == b"guarded" {
        // The kernel's test counts them.
        for _ in 0..200 {
            if syscall(SYS_CAP_INFO, 0xffff, 0, 0).0 == 0 {
                fail(154, b"info about nothing");
            }
        }
        exit(0);
    }
    if args == b"layout" {
        // Where the kernel put the code, the stack and the startup page
        // (DOS-228); the kernel's self-test compares two starts.
        let local = 0u8;
        write(b"elftest: layout");
        for address in [start as *const () as u64, &raw const local as u64, startup as u64] {
            let hex: [u8; 16] = core::array::from_fn(|i| b"0123456789abcdef"[(address >> (60 - 4 * i)) as usize & 15]);
            write(b" ");
            write(&hex);
        }
        write(b"\n");
        exit(0);
    }
    if args == b"relro" {
        read_only_probe();
    }
    if args == b"hoard" {
        hoard();
    }
    if let Some(mib) = args.strip_prefix(b"swap ") {
        let (mib, stays) = mib.strip_suffix(b" stay").map_or((mib, false), |mib| (mib, true));
        match core::str::from_utf8(mib).ok().and_then(|mib| mib.parse().ok()) {
            Some(mib) => swap_probe(mib, stays),
            None => fail(160, b"arguments"),
        }
    }
    if let Some(last) = args.strip_prefix(b"demand ") {
        demand_probe(last);
    }
    if args == b"replace" {
        replace_probe();
    }
    if let Some(last) = args.strip_prefix(b"protect ") {
        protect_probe(last);
    }
    if args == b"quiet" {
        exit(0);
    }
    if args == b"wait" {
        // A child for `spawn` to kill: runs until it is ended.
        loop {
            syscall(SYS_YIELD, 0, 0, 0);
        }
    }
    let no_memory = args.strip_prefix(b"spawn-no-memory ");
    let changing = args.strip_prefix(b"spawn-changing ");
    if let Some(len) = args.strip_prefix(b"spawn ").or(no_memory).or(changing) {
        let named = |want: &[u8]| (0..caps).find_map(|i| {
            let e = &block[32 + i * 32..64 + i * 32];
            let l = e[..24].iter().position(|&b| b == 0).unwrap_or(24);
            (&e[..l] == want).then(|| u64::from(u32_at(e, 24)))
        });
        let len = core::str::from_utf8(len).ok().and_then(|l| l.parse::<u64>().ok());
        match (named(b"spawner"), named(b"image"), len) {
            (Some(s), Some(i), Some(len)) if no_memory.is_some() => spawn_without_memory(s, i, len),
            (Some(s), Some(i), Some(len)) if changing.is_some() => spawn_changing(s, i, len),
            (Some(s), Some(i), Some(len)) => spawn_probe(s, i, len),
            _ => fail(70, b"spawn grants"),
        }
    }
    let Some(h) = test else {
        write(b"elftest: OK args=");
        write(args);
        write(b"\n");
        exit(0)
    };
    let (st, info) = syscall(SYS_CAP_INFO, h, 0, 0);
    if st != 0 || (info >> 40) & 0xff != KIND_ENDPOINT {
        fail(10, b"cap info");
    }
    let rights = info & 0xffff_ffff;
    if rights == RIGHT_RECEIVE {
        server(h)
    } else if rights == RIGHT_SEND | RIGHT_GRANT {
        client(h)
    } else {
        fail(11, b"rights")
    }
}

fn pci_irq_probe(handle: u64, storm: bool) -> ! {
    let (status, notification) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    let bind = |device, notification, bits| syscall6(SYS_PCI_IRQ_BIND, device, notification, bits, 0, 0, 0);
    let (receive_status, receive_only) = syscall(SYS_CAP_DERIVE, notification, RIGHT_RECEIVE, 0);
    let (device_status, read_only) = syscall(SYS_CAP_DERIVE, handle, RIGHT_READ, 0);
    if status != 0 || receive_status != 0 || device_status != 0
        || bind(handle, notification, 0).0 != INVALID_ARGUMENT
        || bind(handle, handle, 1).0 != CAP_DENIED
        || bind(handle, receive_only, 8).0 != CAP_DENIED
        || bind(read_only, notification, 8).0 != CAP_DENIED
        || bind(handle, notification, 8) != (0, 0)
    {
        fail(80, b"PCI IRQ binding");
    }
    let deadline = syscall(7, 0, 0, 0).1.saturating_add(5_000_000_000);
    if storm {
        loop {
            let status = syscall(SYS_PCI_CONFIG_READ, handle, 0, 0).0;
            if status == 3 {
                exit(0);
            }
            if status != 0 || syscall(7, 0, 0, 0).1 >= deadline {
                fail(81, b"PCI IRQ storm did not revoke the grant");
            }
            syscall(2, 0, 0, 0);
        }
    }
    if syscall(SYS_NOTIFY_WAIT, notification, deadline, 0) != (0, 8) {
        fail(81, b"PCI IRQ delivery");
    }
    exit(0);
}

fn pci_dma_probe(handle: u64) -> ! {
    const VA: u64 = 0x3100_0000;
    const LENGTH: u64 = 8192;
    let alloc = |addr, len, reserved| syscall6(SYS_PCI_DMA_ALLOC_MAP, handle, addr, len, reserved, 0, 0);
    for (addr, len, reserved) in [(VA + 1, LENGTH, 0), (VA, 0, 0), (VA, 12_288, 0), (VA, LENGTH, 1)] {
        if alloc(addr, len, reserved).0 != INVALID_ARGUMENT {
            fail(75, b"invalid DMA allocation accepted");
        }
    }
    let status = syscall6(SYS_PCI_DMA_ALLOC_MAP, 0, VA, LENGTH, 0, 0, 0).0;
    if status != INVALID_HANDLE {
        fail(75, b"DMA allocation without a grant");
    }
    let (status, memory) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    if status != 0
        || syscall6(SYS_PCI_DMA_ALLOC_MAP, memory, VA, LENGTH, 0, 0, 0).0 != CAP_DENIED
        || syscall(SYS_CAP_CLOSE, memory, 0, 0).0 != 0
    {
        fail(75, b"DMA accepted a normal memory capability");
    }
    let enable = |grant| syscall6(SYS_PCI_ENABLE_BUS_MASTER, grant, 0, 0, 0, 0, 0);
    if enable(0) != (INVALID_HANDLE, 0) || enable(handle) != (CAP_DENIED, 0)
        || syscall6(SYS_PCI_ENABLE_BUS_MASTER, handle, 1, 0, 0, 0, 0) != (INVALID_ARGUMENT, 0)
    {
        fail(79, b"invalid bus master request accepted");
    }
    let (status, address) = alloc(VA, LENGTH, 0);
    if status != 0 || address % LENGTH != 0 || address > (1 << 32) - LENGTH {
        fail(76, b"DMA address or allocation");
    }
    if alloc(VA, LENGTH, 0).0 != INVALID_ARGUMENT {
        fail(76, b"overlapping DMA map accepted");
    }
    const TEMP: u64 = VA + 0x20_0000;
    // Fill the 512-page assignment budget exactly, including the two
    // pages above. CPU unmap must not refund published backing.
    for pages in [256, 128, 64, 32, 16, 8, 4, 2] {
        let bytes = pages * 4096;
        let (status, address) = alloc(TEMP, bytes, 0);
        if status != 0 || !address.is_multiple_of(bytes) || address + bytes > 1 << 32
            || syscall(SYS_MEM_UNMAP, TEMP, bytes, 0) != (0, pages)
        {
            fail(78, b"DMA assignment budget boundary");
        }
    }
    if alloc(TEMP, 4096, 0) != (NO_MEMORY, 0) {
        fail(78, b"unmap refunded pinned DMA quota");
    }
    let (status, read_only) = syscall(SYS_CAP_DERIVE, handle, RIGHT_READ, 0);
    if status != 0 || enable(read_only) != (CAP_DENIED, 0)
        || syscall(SYS_CAP_CLOSE, read_only, 0, 0) != (0, 0)
    {
        fail(79, b"bus master request without MAP");
    }
    let (status, command) = syscall(SYS_PCI_CONFIG_READ, handle, 4, 0);
    match enable(handle) {
        (0, 0) => {}
        (6, 0) => {
            fail(79, b"unexpected PCI probe contention");
        }
        _ => fail(79, b"could not enable bus mastering"),
    }
    let (after_status, after) = syscall(SYS_PCI_CONFIG_READ, handle, 4, 0);
    if status != 0 || after_status != 0 || command as u16 & 4 != 0
        || after as u16 != command as u16 | 4 || enable(handle) != (0, 0)
        || alloc(TEMP, 4096, 0) != (CAP_DENIED, 0)
    {
        fail(79, b"bus master readback or DMA allocation while enabled");
    }
    // SAFETY: the successful call mapped this writable, aligned range.
    unsafe {
        let first = core::ptr::without_provenance_mut::<u64>(VA as usize);
        let last = core::ptr::without_provenance::<u64>((VA + LENGTH - 8) as usize);
        if first.read_volatile() != 0 || last.read_volatile() != 0 {
            fail(76, b"DMA backing was not zeroed");
        }
        first.add(1).write_volatile(address);
        first.write_volatile(0x1234_5678_aabb_ccdd);
    }
    let start = syscall(7, 0, 0, 0).1;
    loop {
        match syscall(SYS_PCI_CONFIG_READ, handle, 0, 0).0 {
            3 if alloc(VA, LENGTH, 0).0 == 3 && enable(handle) == (3, 0) => exit(0),
            0 => {}
            _ => fail(77, b"DMA after revoke"),
        }
        if syscall(7, 0, 0, 0).1.saturating_sub(start) > 5_000_000_000 {
            fail(77, b"DMA grant was not revoked");
        }
        syscall(2, 0, 0, 0);
    }
}

/// How long `pci-revoke` waits for the kernel test before it gives up.
const REVOKE_BACKSTOP_NS: u64 = 60_000_000_000;

fn pci_probe(handle: u64, wait_for_revoke: bool) -> ! {
    if wait_for_revoke {
        let (status, inspected) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
        if status != 0 {
            fail(73, b"PCI inspection notification");
        }
        const MMIO_READ: u64 = 0x3000_0000;
        const MMIO_WRITE: u64 = MMIO_READ + 0x1000;
        let map = |bar, offset, addr, flags| syscall6(SYS_PCI_MAP_MMIO, handle, bar, offset, addr, 4096, flags);
        if map(6, 0, MMIO_READ, 0).0 != INVALID_ARGUMENT
            || map(0, u64::MAX - 4095, MMIO_READ, 0).0 != INVALID_ARGUMENT
            || map(0, 0, MMIO_READ, 2).0 != INVALID_ARGUMENT
        {
            fail(70, b"invalid PCI MMIO request");
        }
        // DOS-199: a writable mapping needs WRITE, READ alone is refused.
        const MMIO_DENIED: u64 = MMIO_READ + 0x2000;
        let (status, read_only) = syscall(SYS_CAP_DERIVE, handle, RIGHT_READ, 0);
        if status != 0
            || syscall6(SYS_PCI_MAP_MMIO, read_only, 0, 0, MMIO_DENIED, 4096, 1).0 != CAP_DENIED
            || syscall(SYS_CAP_CLOSE, read_only, 0, 0).0 != 0
        {
            fail(85, b"PCI MMIO write mapping without WRITE");
        }
        let (status, pages) = map(0, 0, MMIO_READ, 0);
        if (status, pages) != (0, 1) || map(0, 0, MMIO_WRITE, 1) != (0, 1) {
            fail(71, b"PCI BAR0 mapping failed");
        }
        let start = syscall(7, 0, 0, 0).1;
        loop {
            match syscall(SYS_PCI_CONFIG_READ, handle, 0, 0).0 {
                3 => {
                    if map(0, 0, MMIO_READ, 0).0 != 3 {
                        fail(72, b"PCI MMIO remap after revoke");
                    }
                    // Keep the address space and handles alive until the
                    // kernel has inspected both revoked PTEs and the grant.
                    let deadline = syscall(7, 0, 0, 0).1.saturating_add(REVOKE_BACKSTOP_NS);
                    if syscall(SYS_NOTIFY_WAIT, inspected, deadline, 0) != (0, 1) {
                        fail(74, b"PCI inspection not acknowledged");
                    }
                    write(b"elftest: PCI revoked\n");
                    exit(0);
                }
                0 => {}
                _ => fail(69, b"unexpected PCI revoke status"),
            }
            // DOS-218: only a backstop for a kernel test that failed before
            // revoking. The kernel bounds its own wait for the helper thread
            // (`under_alias_contention`); if this fires first, this process's
            // exit, not the revocation under test, takes the grant back.
            if syscall(7, 0, 0, 0).1.saturating_sub(start) > REVOKE_BACKSTOP_NS {
                fail(69, b"PCI grant was not revoked");
            }
            syscall(2, 0, 0, 0);
        }
    }
    if syscall(SYS_CAP_INFO, handle, 0, 0) != (0, (5 << 40) | RIGHT_READ | RIGHT_WRITE | RIGHT_MAP) {
        fail(65, b"PCI grant kind and rights");
    }
    let (status, id) = syscall(SYS_PCI_CONFIG_READ, handle, 0, 0);
    let (class_status, class) = syscall(SYS_PCI_CONFIG_READ, handle, 8, 0);
    if status != 0 || id as u16 == u16::MAX || class_status != 0 || class >> 8 != 0x0c0330 {
        fail(66, b"xHCI config reads");
    }
    for offset in [1, 4096, u64::MAX] {
        if syscall(SYS_PCI_CONFIG_READ, handle, offset, 0) != (INVALID_ARGUMENT, 0) {
            fail(67, b"invalid PCI config offset");
        }
    }
    if syscall(SYS_CAP_DERIVE, handle, RIGHT_READ, 1).0 != CAP_DENIED
        || syscall(SYS_MEM_MAP_OBJECT, handle, SCREEN, 0).0 != CAP_DENIED
    {
        fail(68, b"PCI grant must not transfer or map config");
    }
    write(b"elftest: PCI OK\n");
    exit(0)
}

/// Where the screen is mapped.
const SCREEN: u64 = 0x2000_0000;

/// Started by `display`: read the screen's format, map it writable, fill a
/// 32x32 square with green and read it back. The capability cannot be
/// passed on. Then wait (with a notification) for the key events the
/// kernel's self-test sends: 'A' (scancode 0x1E) pressed and released.
fn display(h: u64, input: u64) -> ! {
    let mut info = [0u8; 24];
    if syscall(SYS_DISPLAY_INFO, h, info.as_mut_ptr() as u64, 8).0 == 0 {
        fail(50, b"display info short buffer");
    }
    let buf = info.as_mut_ptr() as u64;
    for len in [u64::MAX, USER_END - buf + 1] {
        if syscall(SYS_DISPLAY_INFO, h, buf, len) != (INVALID_ARGUMENT, 0) {
            fail(60, b"display info invalid range");
        }
    }
    for buf in [u64::MAX - 7, USER_END - 8] {
        if syscall(SYS_INPUT_READ, input, buf, 1) != (INVALID_ARGUMENT, 0) {
            fail(61, b"input read invalid range");
        }
    }
    let (st, n) = syscall(SYS_DISPLAY_INFO, h, info.as_mut_ptr() as u64, 24);
    let (w, hgt, pitch, bpp) = (u32_at(&info, 0) as u64, u32_at(&info, 4) as u64, u32_at(&info, 8) as u64, info[12] as u64);
    if st != 0 || n != 24 || w < 32 || hgt < 32 || bpp != 32 || pitch < w * 4 || info[21..] != [0; 3] {
        fail(51, b"display info");
    }
    if syscall(SYS_CAP_DERIVE, h, RIGHT_READ | RIGHT_MAP, 1).0 != CAP_DENIED {
        fail(52, b"display transferable");
    }
    // Another memory object is not the screen.
    let (st, mem) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    if st != 0 || syscall(SYS_DISPLAY_INFO, mem, info.as_mut_ptr() as u64, 24).0 != CAP_DENIED {
        fail(55, b"display info on memory");
    }
    let (st, pages) = syscall(SYS_MEM_MAP_OBJECT, h, SCREEN, MAP_WRITE);
    if st != 0 || pages * 4096 < pitch * hgt {
        fail(53, b"display map");
    }
    let green = (0xffu32 >> (8 - u32::from(info[16].min(8)))) << info[15];
    for y in 0..32u64 {
        for x in 0..32u64 {
            // SAFETY: inside the mapping (32 <= width, height; pitch >= 4 * width).
            unsafe { core::ptr::write_volatile((SCREEN + y * pitch + x * 4) as *mut u32, green) };
        }
    }
    for y in 0..32u64 {
        // SAFETY: as above.
        if unsafe { core::ptr::read_volatile((SCREEN + y * pitch + 31 * 4) as *const u32) } != green {
            fail(54, b"display readback");
        }
    }
    // Input: bind a notification (bit 1), wait, read both events.
    let (st, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 || syscall(SYS_INPUT_BIND, input, n, 1) != (0, 0) {
        fail(56, b"input bind");
    }
    let mut ev = [0u8; 32];
    let mut got = 0;
    while got < 2 {
        if syscall(SYS_NOTIFY_WAIT, n, NEVER, 0).0 != 0 {
            fail(57, b"input wait");
        }
        let (st, k) = syscall(SYS_INPUT_READ, input, ev[got * 16..].as_mut_ptr() as u64, 2 - got as u64);
        if st != 0 {
            fail(58, b"input read");
        }
        got += k as usize;
    }
    // kind, code, value of both: key 0x1E down, then up.
    let key = |i: usize| (ev[i * 16], u16::from_le_bytes([ev[i * 16 + 2], ev[i * 16 + 3]]), u32_at(&ev, i * 16 + 4));
    if key(0) != (1, 0x1E, 1) || key(1) != (1, 0x1E, 0) {
        fail(59, b"input events");
    }
    write(b"elftest: display OK\n");
    exit(0)
}

/// Answer `ping n` with `n + 1`; signal bit 1 on a notification that comes
/// with a call; sum a shared buffer (`mem`); map one with a revocation
/// notification (`rev`) and check after the client revoked it (`check`);
/// end after `bye`.
fn server(ep: u64) -> ! {
    let mut buf = [0u8; 64];
    let mut revoke_notify = 0;
    loop {
        let mut m = Msg::new(&mut buf, 0);
        let (st, token) = syscall(SYS_IPC_RECV, ep, &mut m as *mut Msg as u64, NEVER);
        if st != 0 {
            fail(20, b"server recv");
        }
        let n = m.len as usize;
        if m.cap_count == 1 && &buf[..n] == b"mem" {
            // A memory object: map it read-only, check the client's
            // pattern, and make sure it cannot be mapped writable.
            let h = u64::from(m.caps[0]);
            if syscall(SYS_MEM_MAP_OBJECT, h, SHARED, 0) != (0, SHARED_PAGES) {
                fail(23, b"server map");
            }
            if syscall(SYS_MEM_MAP_OBJECT, h, SHARED + 0x10_0000, MAP_WRITE).0 != CAP_DENIED {
                fail(24, b"server map writable");
            }
            // SAFETY: mapped read-only just above, `SHARED_PAGES` pages.
            let mem = unsafe { core::slice::from_raw_parts(SHARED as *const u8, (SHARED_PAGES * 4096) as usize) };
            let mut sum = 0u32;
            for (i, &b) in mem.iter().enumerate() {
                if b != (i % 251) as u8 {
                    fail(25, b"server pattern");
                }
                sum = sum.wrapping_add(u32::from(b));
            }
            if syscall(SYS_MEM_UNMAP, SHARED, SHARED_PAGES * 4096, 0) != (0, SHARED_PAGES) {
                fail(26, b"server unmap");
            }
            buf[..4].copy_from_slice(&sum.to_le_bytes());
            let mut r = Msg::new(&mut buf, 4);
            if syscall(SYS_IPC_REPLY, token, &mut r as *mut Msg as u64, 0).0 != 0 {
                fail(22, b"server reply");
            }
            continue;
        }
        if m.cap_count == 1 && &buf[..n] == b"rev" {
            // Map read-only with a notification for revocation (bit 4).
            let (st, notify) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
            if st != 0 || syscall5(SYS_MEM_MAP_OBJECT, u64::from(m.caps[0]), SHARED, 0, notify, 4) != (0, SHARED_PAGES) {
                fail(27, b"server map with notification");
            }
            revoke_notify = notify;
            let mut r = Msg::new(&mut buf, 0);
            if syscall(SYS_IPC_REPLY, token, &mut r as *mut Msg as u64, 0).0 != 0 {
                fail(22, b"server reply");
            }
            continue;
        }
        if &buf[..n] == b"check" {
            // The client revoked the object: the notification says so, the
            // pages read as zeros (no fault), and they can still be unmapped.
            if syscall(SYS_NOTIFY_WAIT, revoke_notify, NEVER, 0) != (0, 4) {
                fail(28, b"revocation notification");
            }
            // SAFETY: still mapped read-only (now the zero page).
            let mem = unsafe { core::slice::from_raw_parts(SHARED as *const u8, (SHARED_PAGES * 4096) as usize) };
            if mem.iter().any(|&b| b != 0) || syscall(SYS_MEM_UNMAP, SHARED, SHARED_PAGES * 4096, 0) != (0, SHARED_PAGES) {
                fail(29, b"revoked pages");
            }
            let mut r = Msg::new(&mut buf, 0);
            if syscall(SYS_IPC_REPLY, token, &mut r as *mut Msg as u64, 0).0 != 0 {
                fail(22, b"server reply");
            }
            continue;
        }
        if m.cap_count == 1 {
            let (st, _) = syscall(SYS_NOTIFY_SIGNAL, u64::from(m.caps[0]), 2, 0);
            if st != 0 {
                fail(21, b"server signal");
            }
        }
        let bye = &buf[..n] == b"bye";
        if n == 4 && !bye {
            let v = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]).wrapping_add(1);
            buf[..4].copy_from_slice(&v.to_le_bytes());
        }
        let mut r = Msg::new(&mut buf, n as u32);
        let (st, _) = syscall(SYS_IPC_REPLY, token, &mut r as *mut Msg as u64, 0);
        if st != 0 {
            fail(22, b"server reply");
        }
        if bye {
            write(b"elftest: server OK\n");
            exit(0)
        }
    }
}

fn client(ep: u64) -> ! {
    let mut buf = [0u8; 64];
    for data in [u64::MAX - 7, USER_END - 8] {
        let mut m = Msg::new(&mut buf, 0);
        m.data = data;
        let descriptor = &mut m as *mut Msg as u64;
        for nr in [SYS_IPC_CALL, SYS_IPC_RECV] {
            // Validate the declared receive capacity before looking up the endpoint.
            if syscall(nr, 0, descriptor, 0) != (INVALID_ARGUMENT, 0) {
                fail(62, b"ipc receive range");
            }
        }
        m.len = m.capacity;
        if syscall(SYS_IPC_REPLY, 0, &mut m as *mut Msg as u64, 0) != (INVALID_ARGUMENT, 0) {
            fail(63, b"ipc reply range");
        }
    }
    for i in 0..10u32 {
        buf[..4].copy_from_slice(&(i * 3).to_le_bytes());
        let mut m = Msg::new(&mut buf, 4);
        let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
        if st != 0 || m.len != 4 || u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) != i * 3 + 1 {
            fail(30, b"client ping");
        }
    }
    // Pass a notification (needs GRANT on the endpoint); the server signals.
    let (st, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 {
        fail(31, b"notify create");
    }
    let mut keep = [0u8; 1];
    let mut m = Msg::new(&mut keep, 0);
    // Keep a handle: the one sent is moved. Derive a send-only copy that can
    // be transferred.
    let (st, copy) = syscall(10, n, RIGHT_SEND, 1);
    if st != 0 {
        fail(32, b"derive");
    }
    m.caps[0] = copy as u32;
    m.cap_count = 1;
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 {
        fail(33, b"call with cap");
    }
    let (st, bits) = syscall(SYS_NOTIFY_WAIT, n, NEVER, 0);
    if st != 0 || bits != 2 {
        fail(34, b"notify wait");
    }
    // Share a memory object: map it writable, fill it, pass a read-only
    // copy of the capability; the server sums what it sees.
    let (st, mem) = syscall(SYS_MEM_CREATE, SHARED_PAGES, 0, 0);
    if st != 0 || syscall(SYS_MEM_MAP_OBJECT, mem, SHARED, MAP_WRITE) != (0, SHARED_PAGES) {
        fail(36, b"mem create/map");
    }
    // SAFETY: mapped writable just above, `SHARED_PAGES` pages.
    let shared = unsafe { core::slice::from_raw_parts_mut(SHARED as *mut u8, (SHARED_PAGES * 4096) as usize) };
    let mut sum = 0u32;
    for (i, b) in shared.iter_mut().enumerate() {
        *b = (i % 251) as u8;
        sum = sum.wrapping_add(u32::from(*b));
    }
    let (st, ro) = syscall(SYS_CAP_DERIVE, mem, RIGHT_READ | RIGHT_MAP, 1);
    if st != 0 {
        fail(37, b"mem derive");
    }
    // Only its last page, and no pages that it does not have (ABI 0.61).
    let last = SHARED_PAGES - 1;
    let at = SHARED + 0x20_0000;
    let part = |first: u64, pages: u64| syscall6(SYS_MEM_MAP_OBJECT, ro, at, 0, 0, 0, first | pages << 32);
    let refused = [(1, 0), (last, 2), (SHARED_PAGES, 1), (0, SHARED_PAGES + 1), (0xffff_ffff, 0xffff_ffff)];
    if refused.iter().any(|(first, pages)| part(*first, *pages) != (INVALID_ARGUMENT, 0)) || part(last, 1) != (0, 1) {
        fail(36, b"mem map part");
    }
    // SAFETY: just mapped, one page.
    let same = (0..4096).all(|i| unsafe { ((at + i) as *const u8).read_volatile() } == ((last * 4096 + i) % 251) as u8);
    if !same || syscall(SYS_MEM_UNMAP, at, 4096, 0) != (0, 1) {
        fail(36, b"mem part");
    }
    buf[..3].copy_from_slice(b"mem");
    let mut m = Msg::new(&mut buf, 3);
    m.caps[0] = ro as u32;
    m.cap_count = 1;
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 || m.len != 4 || u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) != sum {
        fail(38, b"mem exchange");
    }
    // Revocation: pass another read-only copy, which the server maps with a
    // notification, then revoke everything below `mem`. The server's
    // mapping is cut; this one (made through `mem` itself) is not.
    let (st, ro) = syscall(SYS_CAP_DERIVE, mem, RIGHT_READ | RIGHT_MAP, 1);
    if st != 0 {
        fail(39, b"mem derive");
    }
    buf[..3].copy_from_slice(b"rev");
    let mut m = Msg::new(&mut buf, 3);
    m.caps[0] = ro as u32;
    m.cap_count = 1;
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 {
        fail(40, b"rev");
    }
    let (st, freed) = syscall(SYS_CAP_REVOKE, mem, 0, 0);
    if st != 0 || freed < 2 || shared.iter().enumerate().any(|(i, &b)| b != (i % 251) as u8) {
        fail(41, b"revoke");
    }
    buf[..5].copy_from_slice(b"check");
    let mut m = Msg::new(&mut buf, 5);
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 {
        fail(42, b"check");
    }
    buf[..3].copy_from_slice(b"bye");
    let mut m = Msg::new(&mut buf, 3);
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 {
        fail(35, b"bye");
    }
    write(b"elftest: client OK\n");
    exit(0)
}

/// A `process_spawn` request (docs/ABI.md, ADR-0030).
struct Spawn<'a> {
    image: u64,
    len: u64,
    flags: u32,
    personality: u32,
    grants: &'a [[u8; 40]],
    args: &'a [u8],
}

fn spawn_req(spawner: u64, r: &Spawn, size: u64) -> (u64, u64) {
    let mut q = [0u8; 48];
    q[0..4].copy_from_slice(&(r.image as u32).to_le_bytes());
    q[4..8].copy_from_slice(&r.flags.to_le_bytes());
    q[8..16].copy_from_slice(&r.len.to_le_bytes());
    q[16..20].copy_from_slice(&r.personality.to_le_bytes());
    q[20..24].copy_from_slice(&(r.grants.len() as u32).to_le_bytes());
    q[24..32].copy_from_slice(&(r.grants.as_ptr() as u64).to_le_bytes());
    q[32..40].copy_from_slice(&(r.args.as_ptr() as u64).to_le_bytes());
    q[40..48].copy_from_slice(&(r.args.len() as u64).to_le_bytes());
    syscall(SYS_PROCESS_SPAWN, spawner, q.as_ptr() as u64, size)
}

fn grant(name: &[u8], handle: u64, rights: u64, flags: u64) -> [u8; 40] {
    let mut g = [0u8; 40];
    g[..name.len()].copy_from_slice(name);
    g[24..28].copy_from_slice(&(handle as u32).to_le_bytes());
    g[28..32].copy_from_slice(&(rights as u32).to_le_bytes());
    g[32..36].copy_from_slice(&(flags as u32).to_le_bytes());
    g
}

const OP_STATUS: u64 = 1;
const OP_KILL: u64 = 2;
const OP_BIND: u64 = 3;
const OP_OUTPUT: u64 = 5;
const OP_LABEL: u64 = 6;
const KILL_ON_CLOSE: u32 = 1;
const CAPTURE_OUTPUT: u32 = 2;
const EXITED_0: u64 = 1 << 32;
const KILLED: u64 = 4 << 32;

/// Wait until child `p` has fully ended (bound to bit 1 of `n`); its status.
fn reap(p: u64, n: u64) -> u64 {
    if syscall5(SYS_PROCESS_CTL, p, OP_BIND, n, 1, 0).0 != 0 || syscall(SYS_NOTIFY_WAIT, n, NEVER, 0).0 != 0 {
        fail(71, b"spawn bind/wait");
    }
    let (st, status) = syscall(SYS_PROCESS_CTL, p, OP_STATUS, 0);
    if st != 0 {
        fail(72, b"spawn status");
    }
    status
}

/// Started with a `spawner` (budget 2) and this file as `image`: start
/// copies of itself and check the ADR-0030 rules.
fn spawn_probe(spawner: u64, image: u64, len: u64) -> ! {
    let ok = |args: &'static [u8]| Spawn { image, len, flags: 0, personality: 0, grants: &[], args };
    let (st, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 {
        fail(73, b"notify");
    }
    // A child that runs and exits 0, with a granted notification.
    let g = [grant(b"note", n, RIGHT_SEND, 0)];
    let (st, p) = spawn_req(spawner, &Spawn { grants: &g, ..ok(b"hello") }, 48);
    if st != 0 || reap(p, n) != EXITED_0 || syscall(SYS_CAP_CLOSE, p, 0, 0).0 != 0 {
        fail(74, b"spawn hello");
    }
    // Refusals, each before anything is created.
    let all = [grant(b"note", n, 0xff, 0)];
    let own = [grant(b"spawner", spawner, RIGHT_SEND, 0)];
    let twice = [grant(b"a", n, RIGHT_SEND, 0), grant(b"a", n, RIGHT_SEND, 0)];
    let (_, junk) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    let checks: [(&[u8], u64, u64); 8] = [
        (b"more rights", spawn_req(spawner, &Spawn { grants: &all, ..ok(b"x") }, 48).0, CAP_DENIED),
        (b"spawner grant", spawn_req(spawner, &Spawn { grants: &own, ..ok(b"x") }, 48).0, CAP_DENIED),
        (b"same name", spawn_req(spawner, &Spawn { grants: &twice, ..ok(b"x") }, 48).0, INVALID_ARGUMENT),
        (b"no elf", spawn_req(spawner, &Spawn { image: junk, len: 4096, ..ok(b"x") }, 48).0, INVALID_ARGUMENT),
        (b"too long", spawn_req(spawner, &Spawn { len: 1 << 40, ..ok(b"x") }, 48).0, INVALID_ARGUMENT),
        (b"personality", spawn_req(spawner, &Spawn { personality: 2, ..ok(b"x") }, 48).0, NOT_SUPPORTED),
        (b"flags", spawn_req(spawner, &Spawn { flags: 4, ..ok(b"x") }, 48).0, INVALID_ARGUMENT),
        (b"size", spawn_req(spawner, &ok(b"x"), 40).0, INVALID_ARGUMENT),
    ];
    for (what, got, want) in checks {
        if got != want {
            write(b"elftest: spawn refusal ");
            write(what);
            write(b"\n");
            exit(75);
        }
    }
    if syscall(SYS_PROCESS_CTL, n, OP_STATUS, 0).0 != CAP_DENIED || syscall(SYS_PROCESS_CTL, 0, 9, 0).0 != INVALID_ARGUMENT {
        fail(76, b"ctl refusals");
    }
    // Kill, and the budget of two live children.
    let (s1, a) = spawn_req(spawner, &ok(b"wait"), 48);
    let (s2, b) = spawn_req(spawner, &Spawn { flags: KILL_ON_CLOSE, ..ok(b"wait") }, 48);
    if s1 != 0 || s2 != 0 || syscall(SYS_PROCESS_CTL, a, OP_STATUS, 0) != (0, 0) {
        fail(77, b"spawn wait");
    }
    if spawn_req(spawner, &ok(b"x"), 48).0 != WOULD_BLOCK {
        fail(78, b"budget");
    }
    // A label is printable ASCII, at most 32 bytes. Only a Linux program chooses its own.
    let label = |process: u64, text: &[u8]| syscall5(SYS_PROCESS_CTL, process, OP_LABEL, text.as_ptr() as u64, text.len() as u64, 0).0;
    let good: [&[u8]; 3] = [b"two words", &[b'x'; 32], b""];
    let bad: [&[u8]; 8] = [&[b'x'; 33], b"a\nb", b"a\0b", b" a", b"a ", b"\x7f", "a\u{200b}".as_bytes(), "\u{0430}".as_bytes()];
    let (st, weak) = syscall(SYS_CAP_DERIVE, a, RIGHT_READ, 0);
    if good.iter().any(|text| label(a, text) != 0)
        || bad.iter().any(|text| label(a, text) != INVALID_ARGUMENT)
        || syscall5(SYS_PROCESS_CTL, a, OP_LABEL, 8, 1, 0).0 != INVALID_ARGUMENT
        || (st, label(weak, b"x"), label(0, b"x"), label(n, b"x")) != (0, CAP_DENIED, CAP_DENIED, CAP_DENIED)
        || syscall(SYS_CAP_CLOSE, weak, 0, 0).0 != 0
    {
        fail(85, b"label");
    }
    if syscall(SYS_PROCESS_CTL, a, OP_KILL, 0).0 != 0 || reap(a, n) != KILLED || label(a, b"late") != 0 {
        fail(79, b"kill");
    }
    // Closing the last handle of a KILL_ON_CLOSE child ends it; a derived
    // copy keeps it alive until it goes too.
    let (st, copy) = syscall(SYS_CAP_DERIVE, b, RIGHT_READ, 0);
    if st != 0 || syscall(SYS_CAP_CLOSE, b, 0, 0).0 != 0 || syscall(SYS_PROCESS_CTL, copy, OP_STATUS, 0) != (0, 0) {
        fail(80, b"kill on close copy");
    }
    if syscall5(SYS_PROCESS_CTL, copy, OP_BIND, n, 2, 0).0 != 0 || syscall(SYS_CAP_CLOSE, copy, 0, 0).0 != 0 || syscall(SYS_NOTIFY_WAIT, n, NEVER, 0) != (0, 2) {
        fail(81, b"kill on close");
    }
    // Both units came back: two more children fit. `c` keeps its output
    // for this parent (ABI 0.30); `d` prints it, so it has none to read. `d`
    // has the Linux personality, which changes nothing until it asks (ABI 0.46).
    let (s1, c) = spawn_req(spawner, &Spawn { flags: CAPTURE_OUTPUT, ..ok(b"captured") }, 48);
    let (s2, d) = spawn_req(spawner, &Spawn { personality: 1, ..ok(b"hello") }, 48);
    if s1 != 0 || s2 != 0 || reap(c, n) != EXITED_0 || reap(d, n) != EXITED_0 {
        fail(82, b"budget returned");
    }
    let want: &[u8] = b"elftest: OK args=captured\n";
    let mut out = [0u8; 64];
    // Waiting bytes first, then a partial read, then the rest.
    let waiting = syscall5(SYS_PROCESS_CTL, c, OP_OUTPUT, 0, 0, 0);
    let first = syscall5(SYS_PROCESS_CTL, c, OP_OUTPUT, out.as_mut_ptr() as u64, 8, 0);
    let rest = syscall5(SYS_PROCESS_CTL, c, OP_OUTPUT, out[8..].as_mut_ptr() as u64, 56, 0);
    let empty = syscall5(SYS_PROCESS_CTL, c, OP_OUTPUT, out.as_mut_ptr() as u64, 8, 0);
    if waiting != (0, want.len() as u64) || first != (0, 8) || rest != (0, want.len() as u64 - 8) || empty != (0, 0) || &out[..want.len()] != want {
        fail(83, b"captured output");
    }
    if syscall5(SYS_PROCESS_CTL, d, OP_OUTPUT, out.as_mut_ptr() as u64, 8, 0).0 != NOT_SUPPORTED {
        fail(84, b"output without capture");
    }
    for h in [a, c, d, junk, n] {
        syscall(SYS_CAP_CLOSE, h, 0, 0);
    }
    write(b"elftest: spawn OK\n");
    exit(0)
}

/// Started with a `spawner` (budget 1) and this file as `image`. The kernel lets an allocation fail in each start, a later one each
/// time, so the starts fail until it has come past the last one. A failed start must give the budget back.
fn spawn_without_memory(spawner: u64, image: u64, len: u64) -> ! {
    let (st, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 {
        fail(73, b"notify");
    }
    let g = [grant(b"note", n, RIGHT_SEND, 0)];
    let mut in_a_row = 0;
    while in_a_row < 8 {
        match spawn_req(spawner, &Spawn { image, len, flags: 0, personality: 0, grants: &g, args: b"quiet" }, 48) {
            (0, p) => {
                if reap(p, n) != EXITED_0 || syscall(SYS_CAP_CLOSE, p, 0, 0).0 != 0 {
                    fail(86, b"spawn without memory: child");
                }
                in_a_row += 1;
            }
            (NO_MEMORY, _) => in_a_row = 0,
            // A child that started before its handle could be made is still ending.
            (WOULD_BLOCK, _) => {
                syscall(SYS_YIELD, 0, 0, 0);
            }
            _ => fail(87, b"spawn without memory: another error"),
        }
    }
    syscall(SYS_CAP_CLOSE, n, 0, 0);
    write(b"elftest: spawn without memory OK\n");
    exit(0)
}

/// The file whose header `change_thread` changes, and a stack for that thread below it.
const CHANGING: u64 = SHARED + 0x100_0000;
/// Two words of the ELF header: the entry, and the one with the number of program headers in its first two bytes.
const ENTRY_WORD: u64 = 24 / 8;
const COUNT_WORD: u64 = 56 / 8;

/// Change the header until `DONE`: right, an entry in the kernel's half, right, far too many program headers.
extern "C" fn change_thread(file: *mut u64) -> ! {
    // SAFETY: mapped and writable, and the other thread reads it no longer.
    let word = |at: u64| unsafe { AtomicU64::from_ptr(file.add(at as usize)) };
    let (entry, count) = (word(ENTRY_WORD).load(Ordering::Relaxed), word(COUNT_WORD).load(Ordering::Relaxed));
    let mut round = 0u64;
    while DONE.load(Ordering::Acquire) == 0 {
        word(ENTRY_WORD).store(if round % 4 == 1 { 0xffff_8000_0000_0000 } else { entry }, Ordering::Relaxed);
        word(COUNT_WORD).store(if round % 4 == 3 { count | 0xffff } else { count }, Ordering::Relaxed);
        round += 1;
        // Not in step with the starts, and sometimes long enough for a whole one.
        for _ in 0..round * 37 % 5000 {
            core::hint::spin_loop();
        }
    }
    word(ENTRY_WORD).store(entry, Ordering::Relaxed);
    word(COUNT_WORD).store(count, Ordering::Relaxed);
    DONE.store(2, Ordering::Release);
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(88, b"thread_exit returned")
}

/// Started with a `spawner` and this file as `image`: start a copy of the file while another thread changes its header. The kernel
/// checks a copy of the header and uses only that, so each start is refused or gives a whole program, never a mix.
fn spawn_changing(spawner: u64, image: u64, len: u64) -> ! {
    let pages = len.div_ceil(4096);
    let original = CHANGING + pages * 4096;
    let (st, copy) = syscall(SYS_MEM_CREATE, pages, 0, 0);
    if st != 0
        || syscall(SYS_MEM_MAP_OBJECT, copy, CHANGING, MAP_WRITE) != (0, pages)
        || syscall(SYS_MEM_MAP_OBJECT, image, original, 0).0 != 0
        || syscall(SYS_MEM_MAP, CHANGING - 2 * 4096, 4096, MAP_WRITE) != (0, 1)
    {
        fail(89, b"spawn changing: memory");
    }
    // SAFETY: both mapped with at least `len` bytes, and apart.
    unsafe { core::ptr::copy_nonoverlapping(original as *const u8, CHANGING as *mut u8, len as usize) };
    let (st, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 || syscall(SYS_THREAD_CREATE, change_entry as *const () as u64, CHANGING - 4096, CHANGING).0 != 0 {
        fail(90, b"spawn changing: thread");
    }
    let start = || match spawn_req(spawner, &Spawn { image: copy, len, flags: 0, personality: 0, grants: &[], args: b"quiet" }, 48) {
        (0, p) => {
            if reap(p, n) != EXITED_0 || syscall(SYS_CAP_CLOSE, p, 0, 0).0 != 0 {
                fail(91, b"spawn changing: a program that is not whole");
            }
            true
        }
        (INVALID_ARGUMENT, _) => false,
        _ => fail(92, b"spawn changing: another error"),
    };
    for _ in 0..100 {
        start();
    }
    DONE.store(1, Ordering::Release);
    while DONE.load(Ordering::Acquire) != 2 {
        syscall(SYS_YIELD, 0, 0, 0);
    }
    if !start() {
        fail(93, b"spawn changing: the right file was refused");
    }
    write(b"elftest: spawn changing OK\n");
    exit(0)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    fail(99, b"panic")
}
