// SPDX-License-Identifier: MIT OR Apache-2.0
//! `elftest copy ...`: a process that starts copies of itself (`process_clone`, ADR-0050).
//!
//! A copy starts in `copied` with a number that says what to do, and tells what it found with how it
//! ends: `GOOD`, or the code of a failed check.

use super::*;
use core::arch::naked_asm;
use core::sync::atomic::AtomicU32;

const SYS_PROCESS_CLONE: u64 = 57;
const RIGHT_EXECUTE: u64 = 1 << 2;
const TRANSFERABLE: u64 = 1;
const PAGE: u64 = 4096;
const GOOD: u64 = EXITED_0 + 77;
/// Living copies in the spawner's budget (`test_user_copy`).
const BUDGET: usize = 4;

/// Pages that the thread and the copies use, and the ends of their stacks.
const PAGES: u64 = 64;
const COPY_STACK: u64 = SHARED + 70 * PAGE;
const THREAD_STACK: u64 = SHARED + 74 * PAGE;
const ALL_PAGES: u64 = 74;
/// A page of a memory object, which no copy gets.
const OBJECT: u64 = SHARED + 80 * PAGE;
const ROUNDS: u64 = 40;

/// 1 asks `writer` to stop, and 2 says that it has.
static HOLD: AtomicU64 = AtomicU64::new(0);
static VALUE: AtomicU64 = AtomicU64::new(1);
/// The handles that a copy got.
static HANDLES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

#[unsafe(naked)]
extern "C" fn copied_entry() -> ! {
    naked_asm!("call {copied}", "ud2", copied = sym copied)
}

#[unsafe(naked)]
extern "C" fn writer_entry() -> ! {
    naked_asm!("call {writer}", "ud2", writer = sym writer)
}

fn page(i: u64) -> &'static AtomicU64 {
    // SAFETY: `probe` maps these pages before anything uses them, and they stay.
    unsafe { &*((SHARED + i * PAGE) as *const AtomicU64) }
}

fn handle(i: usize) -> u64 {
    HANDLES[i].load(Ordering::Relaxed).into()
}

fn request(start: [u64; 3], flags: u32, grants: &[[u8; 40]], handles: u64) -> [u64; 6] {
    [start[0], start[1], start[2], u64::from(flags) | (grants.len() as u64) << 32, grants.as_ptr() as u64, handles]
}

fn clone_with(spawner: u64, request: &[u64; 6]) -> (u64, u64) {
    syscall(SYS_PROCESS_CLONE, spawner, request.as_ptr() as u64, 48)
}

/// Start a copy that does `what`.
fn copy(spawner: u64, what: u64, grants: &[[u8; 40]]) -> (u64, u64) {
    let start = [copied_entry as *const () as u64, COPY_STACK, what];
    clone_with(spawner, &request(start, 0, grants, HANDLES.as_ptr() as u64))
}

/// Start a copy that does `what`, and wait for it.
fn status_of(spawner: u64, what: u64, grants: &[[u8; 40]], n: u64) -> u64 {
    let (status, child) = copy(spawner, what, grants);
    if status != 0 {
        fail(150, b"no copy");
    }
    let end = reap(child, n);
    syscall(SYS_CAP_CLOSE, child, 0, 0);
    end
}

const MEMORY: u64 = 0;
const GRANTS: u64 = 1;
const COPY_OF_COPY: u64 = 2;
const READ_OBJECT: u64 = 3;
const WAIT: u64 = 4;
const STEADY: u64 = 5;

extern "C" fn copied(what: u64) -> ! {
    match what {
        MEMORY => {
            // Give the original time to write.
            for _ in 0..20 {
                if VALUE.load(Ordering::Relaxed) != 1 {
                    fail(151, b"the original's write is in the copy");
                }
                syscall(SYS_YIELD, 0, 0, 0);
            }
            VALUE.store(2, Ordering::Relaxed);
            // The kernel writes for us too, into a page of our own, and one that nobody has touched.
            if syscall(SYS_RANDOM_FILL, page(1).as_ptr() as u64, 16, 0).0 != 0 || page(1).load(Ordering::Relaxed) == 1 {
                fail(152, b"written by the kernel");
            }
            if page(PAGES - 1).load(Ordering::Relaxed) != 0 {
                fail(153, b"an untouched page");
            }
            // Read only stays so, also for the kernel.
            if syscall(SYS_RANDOM_FILL, RODATA.as_ptr() as u64, 8, 0).0 != INVALID_ARGUMENT || RODATA != b"toren-ro" {
                fail(154, b"wrote to read-only data");
            }
        }
        GRANTS => {
            // Exactly what was given, with these rights.
            let (status, info) = syscall(SYS_CAP_INFO, handle(0), 0, 0);
            if status != 0 || info & 0xffff_ffff != RIGHT_SEND || syscall(SYS_NOTIFY_SIGNAL, handle(0), 4, 0).0 != 0 {
                fail(155, b"the capability");
            }
            for other in (0..64).filter(|other| *other != handle(0)) {
                if syscall(SYS_CAP_INFO, other, 0, 0).0 == 0 {
                    fail(156, b"another capability");
                }
            }
        }
        COPY_OF_COPY => {
            let (status, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
            VALUE.store(1, Ordering::Relaxed);
            if status != 0 || status_of(handle(0), MEMORY, &[], n) != GOOD {
                fail(157, b"a copy of a copy");
            }
        }
        READ_OBJECT => {
            // SAFETY: not mapped here: this must fault.
            unsafe { (OBJECT as *const u64).read_volatile() };
            fail(158, b"read a page of a memory object");
        }
        WAIT => loop {
            syscall(SYS_YIELD, 0, 0, 0);
        },
        _ => {
            // `writer` filled the pages in order, over and over: at one moment, some first pages have a
            // number and the others the one before. But the pages are shared one batch after the
            // other, so later ones may be further on. They never change again.
            let now = |i: u64| page(i).load(Ordering::Relaxed);
            let before: [u64; PAGES as usize] = core::array::from_fn(|i| now(i as u64));
            for _ in 0..5 {
                syscall(SYS_YIELD, 0, 0, 0);
                if (0..PAGES).any(|i| now(i) != before[i as usize]) {
                    fail(159, b"the copy changes");
                }
            }
        }
    }
    exit(GOOD - EXITED_0)
}

/// Writes to the pages all the time, while they are shared and copied, and never loses a write.
extern "C" fn writer(_: u64) -> ! {
    let mut round = 1;
    while DONE.load(Ordering::Acquire) == 0 {
        while HOLD.load(Ordering::Acquire) != 0 {
            let _ = HOLD.compare_exchange(1, 2, Ordering::AcqRel, Ordering::Relaxed);
            syscall(SYS_YIELD, 0, 0, 0);
        }
        for i in 0..PAGES {
            page(i).store(round, Ordering::Relaxed);
        }
        for i in 0..PAGES {
            if page(i).load(Ordering::Relaxed) != round {
                fail(160, b"a write is lost");
            }
        }
        round += 1;
        ROUND.store(round, Ordering::Release);
    }
    DONE.store(2, Ordering::Release);
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(161, b"thread_exit returned")
}

pub fn probe(spawner: u64, what: &[u8]) -> ! {
    if what == b"native" {
        exit(u64::from(copy(spawner, MEMORY, &[]) != (NOT_SUPPORTED, 0)));
    }
    let (status, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if status != 0 || syscall(SYS_MEM_MAP, SHARED, ALL_PAGES * PAGE, MAP_WRITE | MAP_ON_DEMAND) != (0, ALL_PAGES) {
        fail(162, b"map");
    }
    let (status, object) = syscall(SYS_MEM_CREATE, 1, 0, 0);
    if status != 0 || syscall(SYS_MEM_MAP_OBJECT, object, OBJECT, MAP_WRITE) != (0, 1) {
        fail(163, b"memory object");
    }

    // What is refused, before anything is made.
    let good = [copied_entry as *const () as u64, COPY_STACK, 0];
    let handles = HANDLES.as_ptr() as u64;
    let send = [grant(b"note", n, RIGHT_SEND, 0)];
    let more = [grant(b"note", n, 0xff, 0)];
    let itself = [grant(b"spawner", spawner, RIGHT_SEND | RIGHT_EXECUTE, 0)];
    let refused: [(&[u8], u64, [u64; 6], u64); 9] = [
        (b"entry in the kernel", spawner, request([1 << 63, COPY_STACK, 0], 0, &[], 0), INVALID_ARGUMENT),
        (b"entry 0", spawner, request([0, COPY_STACK, 0], 0, &[], 0), INVALID_ARGUMENT),
        (b"stack", spawner, request([good[0], COPY_STACK + 8, 0], 0, &[], 0), INVALID_ARGUMENT),
        (b"flags", spawner, request(good, 4, &[], 0), INVALID_ARGUMENT),
        (b"more rights", spawner, request(good, 0, &more, handles), CAP_DENIED),
        (b"right to start programs", spawner, request(good, 0, &itself, handles), CAP_DENIED),
        (b"handles nowhere", spawner, request(good, 0, &send, u64::MAX - 3), INVALID_ARGUMENT),
        (b"handles in read-only memory", spawner, request(good, 0, &send, RODATA.as_ptr() as u64), INVALID_ARGUMENT),
        (b"not a spawner", n, request(good, 0, &[], 0), CAP_DENIED),
    ];
    for (what, spawner, request, want) in refused {
        if clone_with(spawner, &request) != (want, 0) {
            write(b"elftest: copy refusal ");
            write(what);
            write(b"\n");
            exit(164);
        }
    }
    let whole = request(good, 0, &[], 0);
    if syscall(SYS_PROCESS_CLONE, spawner, whole.as_ptr() as u64, 40).0 != INVALID_ARGUMENT
        || syscall(SYS_PROCESS_CLONE, spawner, 8, 48).0 != INVALID_ARGUMENT
        || syscall(SYS_PROCESS_SPAWN, spawner, whole.as_ptr() as u64, 48).0 != CAP_DENIED
    {
        fail(165, b"a bad call");
    }

    // A Linux program may say what it is called now.
    let label = |text: &[u8]| crate::syscall5(SYS_PROCESS_CTL, 0, crate::OP_LABEL, text.as_ptr() as u64, text.len() as u64, 0).0;
    if (label(b"a copy"), label(b"\n")) != (0, INVALID_ARGUMENT) {
        fail(175, b"label");
    }

    // Each keeps what it had, and sees nothing that the other writes.
    page(1).store(1, Ordering::Relaxed);
    let (status, child) = copy(spawner, MEMORY, &[]);
    VALUE.store(3, Ordering::Relaxed);
    if status != 0 || reap(child, n) != GOOD || VALUE.load(Ordering::Relaxed) != 3 || page(1).load(Ordering::Relaxed) != 1 {
        fail(166, b"memory");
    }
    syscall(SYS_CAP_CLOSE, child, 0, 0);
    let (status, m) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    let other = [grant(b"note", m, RIGHT_SEND, 0)];
    if status != 0 || status_of(spawner, GRANTS, &other, n) != GOOD || syscall(SYS_NOTIFY_WAIT, m, NEVER, 0) != (0, 4) {
        fail(167, b"capabilities");
    }
    let onward = [grant(b"spawner", spawner, RIGHT_EXECUTE, TRANSFERABLE)];
    if status_of(spawner, COPY_OF_COPY, &onward, n) != GOOD {
        fail(168, b"copy of copy");
    }
    // Page fault.
    if status_of(spawner, READ_OBJECT, &[], n) != (2 << 32 | 14) {
        fail(169, b"memory object in the copy");
    }
    // The budget, and that it comes back.
    let children: [(u64, u64); BUDGET] = core::array::from_fn(|_| copy(spawner, WAIT, &[]));
    if children.iter().any(|child| child.0 != 0) || copy(spawner, WAIT, &[]) != (WOULD_BLOCK, 0) {
        fail(170, b"budget");
    }
    for (_, child) in children {
        if syscall(SYS_PROCESS_CTL, child, OP_KILL, 0).0 != 0 || reap(child, n) != KILLED {
            fail(171, b"kill");
        }
        syscall(SYS_CAP_CLOSE, child, 0, 0);
    }

    // Copies while another thread writes.
    if syscall(SYS_THREAD_CREATE, writer_entry as *const () as u64, THREAD_STACK, 0).0 != 0 {
        fail(172, b"thread");
    }
    for round in 0..ROUNDS {
        while ROUND.load(Ordering::Acquire) < 2 * round {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        // In every other round `writer` waits until this CPU has used the shared pages.
        let hold = round % 2;
        HOLD.store(hold, Ordering::Release);
        while HOLD.load(Ordering::Acquire) == 1 {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        let (status, child) = copy(spawner, STEADY, &[]);
        let mut written = ROUND.load(Ordering::Acquire);
        if hold != 0 {
            let _: u64 = (0..PAGES).map(|i| page(i).load(Ordering::Relaxed)).sum();
        }
        HOLD.store(0, Ordering::Release);
        // `writer` gets new pages now, and this CPU must not go on with the old ones. No system call here,
        // it could make the CPU forget them anyway.
        let enough = written + 3;
        while written < enough {
            written = ROUND.load(Ordering::Acquire);
            if (0..PAGES).any(|i| page(i).load(Ordering::Relaxed) + 1 < written) {
                fail(174, b"an old page");
            }
        }
        if status != 0 || reap(child, n) != GOOD {
            fail(173, b"copies while a thread writes");
        }
        syscall(SYS_CAP_CLOSE, child, 0, 0);
    }
    DONE.store(1, Ordering::Release);
    while DONE.load(Ordering::Acquire) != 2 {
        syscall(SYS_YIELD, 0, 0, 0);
    }
    write(b"elftest: copies work\n");
    exit(0)
}
