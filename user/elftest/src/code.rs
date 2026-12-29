// SPDX-License-Identifier: MIT OR Apache-2.0
//! `elftest code ...`: pages that become code while the program runs (`mem_protect` with a
//! `new-code` capability, ADR-0047).

use super::*;

const PAGE: u64 = 4096;
const READ: u64 = 1;
const READ_WRITE: u64 = 3;
const READ_EXEC: u64 = 5;
const ROUNDS: u64 = 1000;

/// Code that never changes. The other thread runs it all the time.
const STEADY: u64 = SHARED;
/// Three pages, never touched before they become code. The code is in the second.
const CHANGING: u64 = SHARED + 2 * PAGE;
const CHANGING_CODE: u64 = CHANGING + PAGE;
const STACK_END: u64 = SHARED + 8 * PAGE;
/// Code that is there from the start (`MAP_FILLED`, ADR-0061).
const FILLED: u64 = SHARED + 10 * PAGE;
/// The page that is lent, and where it is mapped once more (ADR-0066).
const TO_LEND: u64 = SHARED + 12 * PAGE;
const LENT: u64 = SHARED + 14 * PAGE;

/// A function that returns `value`. The kernel makes the instruction cache see it (`mem_protect`).
fn write_code(at: u64, value: u32) {
    // mov eax, value; ret
    #[cfg(target_arch = "x86_64")]
    let code = {
        let [a, b, c, d] = value.to_le_bytes();
        [0xb8, a, b, c, d, 0xc3]
    };
    // movz w0, low; movk w0, high, lsl #16; ret
    #[cfg(target_arch = "aarch64")]
    let code = {
        let ([a, b, c, d], [e, f, g, h]) =
            ((0x5280_0000 | (value & 0xffff) << 5).to_le_bytes(), (0x72a0_0000 | (value >> 16) << 5).to_le_bytes());
        [a, b, c, d, e, f, g, h, 0xc0, 0x03, 0x5f, 0xd6]
    };
    for (i, byte) in code.into_iter().enumerate() {
        // SAFETY: the callers pass a page that is mapped and writable, and nobody runs it now.
        unsafe { (at as *mut u8).add(i).write_volatile(byte) };
    }
}

fn run(at: u64) -> u32 {
    // SAFETY: `write_code` put a whole function there. The accesses that must fault come here too.
    unsafe { core::mem::transmute::<u64, extern "C" fn() -> u32>(at)() }
}

extern "C" fn thread(_: u64) -> ! {
    for round in 1..=ROUNDS {
        while ROUND.load(Ordering::Acquire) < round {
            if run(STEADY) != 7 {
                fail(134, b"steady code");
            }
        }
        // This CPU may know the page as writable, and has run what was there before.
        if run(CHANGING_CODE) != round as u32 {
            fail(135, b"old code");
        }
        DONE.store(round, Ordering::Release);
    }
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(136, b"thread_exit returned")
}

/// `mem_map` with `MAP_FILLED`: the refused calls, then code from the page at `STEADY`, which stays as it is.
fn filled(right: u64, weak: u64) {
    let map = |len, flags, source, code| syscall5(SYS_MEM_MAP, FILLED, len, flags, source, code);
    for (flags, source, code, status) in [
        (MAP_FILLED | MAP_EXEC | MAP_WRITE, STEADY, right, WX_VIOLATION),
        (MAP_FILLED | MAP_EXEC, STEADY, 0, INVALID_HANDLE),
        (MAP_FILLED | MAP_EXEC, STEADY, weak, CAP_DENIED),
        (MAP_EXEC, STEADY, right, NOT_SUPPORTED),
        (MAP_FILLED, STEADY, right, INVALID_ARGUMENT),
        (MAP_FILLED | MAP_ON_DEMAND, STEADY, 0, INVALID_ARGUMENT),
        // Memory outside the program's own quota is for the desktop only (ADR-0074).
        (MAP_FOR_APPS | MAP_WRITE, 0, 0, CAP_DENIED),
        (MAP_FOR_APPS, 0, 0, INVALID_ARGUMENT),
        (MAP_FOR_APPS | MAP_WRITE | MAP_EXEC, 0, 0, INVALID_ARGUMENT),
        (MAP_FOR_APPS | MAP_WRITE, STEADY, 0, INVALID_ARGUMENT),
        // Nothing is mapped there, and an address that no program has.
        (MAP_FILLED, FILLED, 0, INVALID_ARGUMENT),
        (MAP_FILLED | MAP_EXEC, u64::MAX - PAGE, right, INVALID_ARGUMENT),
    ] {
        if map(PAGE, flags, source, code) != (status, 0) {
            fail(138, b"filled pages that must be refused");
        }
    }
    if map(PAGE, MAP_FILLED | MAP_EXEC, STEADY, right) != (0, 1) || run(FILLED) != 7 || syscall(SYS_RANDOM_FILL, FILLED, 8, 0).0 == 0 {
        fail(139, b"filled code");
    }
    if syscall(SYS_MEM_UNMAP, FILLED, PAGE, 0) != (0, 1) {
        fail(140, b"unmap filled code");
    }
}

/// `mem_create` and `mem_map` with pages that a program lends: the refused calls, then the page with the code of `STEADY` as code in
/// a second place, where it stays as it is when the first one is written to. `object` is an ordinary one.
fn lent(right: u64, weak: u64, object: u64) {
    let map = |at, flags, source, code, first| syscall6(SYS_MEM_MAP, at, PAGE, flags, source, code, first);
    let lend = |from, pages| syscall(SYS_MEM_CREATE, pages, from, 0);
    if map(TO_LEND, MAP_FILLED | MAP_TO_LEND, STEADY, 0, 0) != (0, 1) || syscall(SYS_RANDOM_FILL, TO_LEND, 8, 0).0 == 0 {
        fail(141, b"a page to lend");
    }
    // Nothing there, code, a page that is open for writing, the middle of a page, one page too many, and the kernel's half.
    let refused = [(LENT, 1), (STEADY, 1), (STACK_END - PAGE, 1), (TO_LEND + 8, 1), (TO_LEND, 2), (USER_END, 1), (u64::MAX, 1)];
    for (from, pages) in refused {
        if lend(from, pages) != (INVALID_ARGUMENT, 0) {
            fail(142, b"lent what must stay");
        }
    }
    let (made, page) = lend(TO_LEND, 1);
    let (derived, only_read) = syscall(SYS_CAP_DERIVE, page, RIGHT_READ, 0);
    if made != 0 || derived != 0 || lend(TO_LEND, u64::MAX) != (NO_MEMORY, 0) {
        fail(143, b"lend");
    }
    if syscall(SYS_CAP_DERIVE, page, RIGHT_WRITE, 0).0 != CAP_DENIED || syscall(SYS_MEM_MAP_OBJECT, page, LENT, MAP_WRITE) != (CAP_DENIED, 0) {
        fail(144, b"a lent page for writing");
    }
    for (flags, source, code, first, status) in [
        (MAP_TO_LEND, STEADY, 0, 0, INVALID_ARGUMENT),
        (MAP_FILLED | MAP_TO_LEND | MAP_WRITE, STEADY, 0, 0, INVALID_ARGUMENT),
        (MAP_FILLED | MAP_TO_LEND | MAP_EXEC, STEADY, right, 0, INVALID_ARGUMENT),
        (MAP_LENT | MAP_WRITE, page, 0, 0, INVALID_ARGUMENT),
        (MAP_LENT | MAP_FILLED, page, 0, 0, INVALID_ARGUMENT),
        (MAP_LENT | 1 << 6, page, 0, 0, INVALID_ARGUMENT),
        (MAP_LENT, page, right, 0, INVALID_ARGUMENT),
        (MAP_LENT, page, 0, 1, INVALID_ARGUMENT),
        (MAP_LENT, page, 0, u64::MAX, INVALID_ARGUMENT),
        (MAP_LENT, object, 0, 0, INVALID_ARGUMENT),
        (MAP_LENT, 0, 0, 0, INVALID_HANDLE),
        (MAP_LENT, right, 0, 0, CAP_DENIED),
        (MAP_LENT, only_read, 0, 0, CAP_DENIED),
        (MAP_LENT | MAP_EXEC, page, 0, 0, INVALID_HANDLE),
        (MAP_LENT | MAP_EXEC, page, weak, 0, CAP_DENIED),
    ] {
        if map(LENT, flags, source, code, first) != (status, 0) {
            fail(145, b"lent pages that must be refused");
        }
    }
    if map(LENT, MAP_LENT | MAP_EXEC, page, right, 0) != (0, 1) || run(LENT) != 7 || syscall(SYS_RANDOM_FILL, LENT, 8, 0).0 == 0 {
        fail(146, b"lent code");
    }
    // Whoever lent it writes to a page of its own.
    if syscall5(SYS_MEM_PROTECT, TO_LEND, PAGE, READ_WRITE, 0, 0) != (0, 1) {
        fail(147, b"open the page again");
    }
    write_code(TO_LEND, 9);
    let closed = [page, only_read].iter().all(|handle| syscall(SYS_CAP_CLOSE, *handle, 0, 0).0 == 0);
    if !closed || run(LENT) != 7 || syscall(SYS_MEM_UNMAP, TO_LEND, 3 * PAGE, 0) != (0, 2) {
        fail(148, b"lent code changed");
    }
}

/// The refused calls, new code in the same place many times with two threads that run it, and then
/// `last`, which must fault. `native`: the program may not do any of this.
pub fn probe(right: u64, last: &[u8]) -> ! {
    let protect = |addr, pages, access, right| syscall5(SYS_MEM_PROTECT, addr, pages * PAGE, access, right, 0);
    let writable = |addr| syscall(SYS_RANDOM_FILL, addr, 8, 0).0 == 0;
    if syscall(SYS_MEM_MAP, SHARED, 8 * PAGE, MAP_WRITE | MAP_ON_DEMAND) != (0, 8) {
        fail(120, b"map");
    }
    if last == b"native" {
        if protect(STEADY, 1, READ_EXEC, right) != (NOT_SUPPORTED, 0) {
            fail(121, b"a native program made code");
        }
        if syscall5(SYS_MEM_MAP, FILLED, PAGE, MAP_FILLED | MAP_EXEC, STEADY, right) != (NOT_SUPPORTED, 0) {
            fail(121, b"a native program got filled code");
        }
        if syscall5(SYS_MEM_MAP, FILLED, PAGE, MAP_LENT | MAP_EXEC, right, right) != (NOT_SUPPORTED, 0) {
            fail(121, b"a native program got lent code");
        }
        exit(0);
    }
    // No handle, a capability without `EXECUTE`, another object, and an access that has no use for it.
    let (derived, weak) = syscall(SYS_CAP_DERIVE, right, RIGHT_GRANT, 0);
    let (made, object) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    if derived != 0 || made != 0 {
        fail(122, b"capabilities");
    }
    for (access, handle, status) in [
        (READ_EXEC, 0, INVALID_HANDLE),
        (READ_EXEC, 1 << 32 | right, INVALID_HANDLE),
        (READ_EXEC, weak, CAP_DENIED),
        (READ_EXEC, object, CAP_DENIED),
        (READ_WRITE | READ_EXEC, right, WX_VIOLATION),
        (READ_EXEC & !READ, right, INVALID_ARGUMENT),
        (READ, right, INVALID_ARGUMENT),
    ] {
        if protect(STEADY, 1, access, handle) != (status, 0) {
            fail(123, b"a call that must be refused");
        }
    }
    // A page of an object could be written through another mapping.
    if syscall(SYS_MEM_MAP_OBJECT, object, SHARED + 9 * PAGE, MAP_WRITE) != (0, 1) || protect(SHARED + 9 * PAGE, 1, READ_EXEC, right) != (INVALID_ARGUMENT, 0) {
        fail(124, b"code in a memory object");
    }
    if !writable(STEADY) {
        fail(125, b"a refused call changed a page");
    }
    write_code(STEADY, 7);
    if protect(STEADY, 1, READ_EXEC, right) != (0, 1) || run(STEADY) != 7 || writable(STEADY) {
        fail(126, b"first code");
    }
    filled(right, weak);
    lent(right, weak, object);
    if protect(CHANGING, 3, READ_EXEC, right) != (0, 3) || writable(CHANGING) {
        fail(127, b"untouched pages");
    }
    // SAFETY: readable, and nobody writes there.
    if unsafe { (CHANGING_CODE as *const u64).read_volatile() } != 0 {
        fail(128, b"untouched pages are not zero");
    }
    if syscall(SYS_THREAD_CREATE, thread as *const () as u64, STACK_END, 0).0 != 0 {
        fail(129, b"thread");
    }
    for round in 1..=ROUNDS {
        if protect(CHANGING, 3, READ_WRITE, 0) != (0, 3) {
            fail(130, b"code to data");
        }
        write_code(CHANGING_CODE, round as u32);
        // The other thread is running the first page. It must not notice.
        if protect(CHANGING, 3, READ_EXEC, right) != (0, 3) || protect(STEADY, 1, READ_EXEC, right) != (0, 1) {
            fail(131, b"data to code");
        }
        ROUND.store(round, Ordering::Release);
        if run(CHANGING_CODE) != round as u32 {
            fail(132, b"old code");
        }
        while DONE.load(Ordering::Acquire) < round {
            syscall(SYS_YIELD, 0, 0, 0);
        }
    }
    let access = match last {
        b"write" => READ_EXEC,
        b"data" => READ,
        _ => 0,
    };
    if protect(CHANGING, 3, access, if access == READ_EXEC { right } else { 0 }) != (0, 3) {
        fail(133, b"last change");
    }
    write(b"elftest: last access\n");
    if last == b"write" {
        write_code(CHANGING_CODE, 0);
    }
    run(CHANGING_CODE);
    fail(137, b"the page could be used")
}
