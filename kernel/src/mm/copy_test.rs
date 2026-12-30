// SPDX-License-Identifier: MIT OR Apache-2.0

//! Self-tests of spaces that share their pages until one of them writes (`AddressSpace::copy`,
//! ADR-0050). What a program sees is in `elftest copy`.

use super::addrspace::{AddressSpace, MapNewError, ProtectError};
use super::memobj::MemObject;
use super::{MapFlags, PAGE_SIZE, frame};
use crate::arch::paging::Access;
use crate::selftest::kept_frames;
use alloc::sync::Arc;
use alloc::vec::Vec;

const X: u64 = 0x40_0000;
const LIMIT: u64 = 1 << 20;

fn at(page: u64) -> u64 {
    X + page * PAGE_SIZE
}

/// Named checks: the failed ones go to the test log.
struct Checks(bool);

impl Checks {
    fn that(&mut self, what: &str, good: bool) {
        if !good {
            crate::test::line(format_args!("copy {what}"));
            self.0 = false;
        }
    }
}

fn word(space: &AddressSpace, page: u64) -> Option<u64> {
    let mut b = [0; 8];
    space.copy_from_user(at(page), &mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

fn set(space: &AddressSpace, page: u64, value: u64) -> bool {
    space.copy_to_user(at(page), &value.to_le_bytes()).is_ok()
}

fn phys(space: &AddressSpace, page: u64) -> Option<u64> {
    space.translate(at(page)).map(|(phys, _)| phys)
}

/// One thread: who has which page when, what is promised, and that all of it comes back.
pub fn test_copy() -> bool {
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    let (Ok(a), Ok(object)) = (AddressSpace::new(), MemObject::create(crate::mm::frame::Account::Apps, 1, &Arc::new(0.into()), 0, LIMIT)) else { return false };
    // Pages 0 to 7 written, 8 to 11 untouched, 12 from a memory object, 20 far away.
    c.that("mapped", a.map_new(X, 8, MapFlags::RW, LIMIT).is_ok() && a.map_on_demand(at(8), 4, true, LIMIT).is_ok());
    c.that("far away", a.map_new(at(1 << 20), 1, MapFlags::RW, LIMIT).is_ok() && set(&a, 1 << 20, 99));
    c.that("object", a.map_object(&object, object.whole(), at(12), true, LIMIT, &|| true).is_ok());
    c.that("filled", (0..8).all(|i| set(&a, i, i)));
    c.that("read only", a.protect(at(4), 1, Access::Read).is_ok() && a.make_read_only(at(5), 1));
    c.that("closed", a.protect(at(6), 1, Access::None).is_ok() && a.protect(at(7), 1, Access::ReadExecute).is_ok());
    let (free, before) = (frame::stats().1, frame::promised());

    let Ok(b) = a.copy(LIMIT) else { return false };
    // 9 pages that are there, and the 4 that are untouched.
    c.that("counted in both", b.pages() == a.pages() && b.pages() == 13);
    c.that("only tables", free - frame::stats().1 == b.table_pages());
    // Of the 9, only these 5 can be written to.
    c.that("promised", frame::promised() == before + 5 + 4);
    c.that("the same pages", (0..8).chain([1 << 20]).filter(|i| *i != 6).all(|i| phys(&a, i).is_some() && phys(&a, i) == phys(&b, i)));
    c.that("no object", word(&b, 12).is_none() && word(&a, 12) == Some(0));
    c.that("nobody writes", (0..4).all(|i| [&a, &b].iter().all(|s| s.translate(at(i)).is_some_and(|(_, f)| !f.write))));

    // The first to write gets a page, the last one keeps the page.
    let old = phys(&a, 0);
    c.that("the copy writes", set(&b, 0, 100) && phys(&b, 0) != old && frame::promised() == before + 8);
    c.that("the original does not see it", word(&a, 0) == Some(0) && phys(&a, 0) == old);
    c.that("the original writes", a.touch(at(0), true, false) && phys(&a, 0) == old && frame::promised() == before + 8);
    c.that("the program writes", a.touch(at(1), true, false) && phys(&a, 1) != phys(&b, 1) && word(&a, 1) == Some(1));
    c.that("only read", b.touch(at(2), false, false) && phys(&a, 2) == phys(&b, 2));
    c.that("untouched", set(&b, 8, 5) && word(&a, 8) == Some(0) && set(&a, 9, 6) && word(&b, 9) == Some(0));

    // The access goes with the page, and changes for one of them.
    c.that("still read only", [4, 5].iter().all(|i| !set(&b, *i, 1) && !b.touch(at(*i), true, false) && word(&b, *i) == Some(*i)));
    c.that("for good", b.protect(at(5), 1, Access::ReadWrite).is_err());
    c.that("opened", b.protect(at(4), 1, Access::ReadWrite).is_ok() && phys(&a, 4) == phys(&b, 4) && b.translate(at(4)).is_some_and(|(_, f)| !f.write));
    c.that("written", set(&b, 4, 44) && word(&a, 4) == Some(4) && !set(&a, 4, 1));
    c.that("still closed", word(&b, 6).is_none() && b.protect(at(6), 1, Access::ReadWrite).is_ok() && set(&b, 6, 66));
    c.that("the other is closed", word(&a, 6).is_none() && a.protect(at(6), 1, Access::Read).is_ok() && word(&a, 6) == Some(6));
    c.that("code", b.touch(at(7), false, true) && !set(&b, 7, 1) && b.protect(at(7), 1, Access::ReadWrite).is_ok());
    c.that("no longer code", set(&b, 7, 77) && !b.touch(at(7), false, true) && a.touch(at(7), false, true) && word(&a, 7) == Some(7));
    c.that("read only for good", b.make_read_only(at(2), 1) && !set(&b, 2, 1) && set(&a, 2, 22) && word(&b, 2) == Some(2));

    // Three owners, and one that unmaps.
    let Ok(d) = b.copy(LIMIT) else { return false };
    let page = phys(&a, 3);
    c.that("three", phys(&b, 3) == page && phys(&d, 3) == page);
    c.that("unmapped", b.unmap(at(3)) && word(&b, 3).is_none() && word(&a, 3) == Some(3) && word(&d, 3) == Some(3));
    c.that("two left", set(&d, 3, 33) && phys(&d, 3) != page && set(&a, 3, 34) && phys(&a, 3) == page);
    // The original goes first.
    drop(a);
    c.that("without the original", word(&b, 1) == Some(1) && set(&b, 1, 11) && word(&d, 1) == Some(1) && word(&d, 1 << 20) == Some(99));
    drop(b);
    c.that("the last one", (0..2).all(|i| set(&d, i, 7)));
    drop(d);
    drop(object);
    c.that("the promises came back", frame::promised() == promised);
    c.that("the pages came back", kept_frames() == kept);
    c.0
}

/// What a copy is refused for. Nothing is left of it, and the original goes on.
pub fn test_copy_limits() -> bool {
    const N: u64 = 200;
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    let Ok(a) = AddressSpace::new() else { return false };
    c.that("mapped", a.map_new(X, N, MapFlags::RW, LIMIT).is_ok() && (0..N).all(|i| set(&a, i, i)));
    let intact = |c: &mut Checks, what: &str| {
        c.that(what, frame::promised() == promised && (0..N).all(|i| word(&a, i) == Some(i)));
    };

    c.that("quota", matches!(a.copy(N + a.table_pages() - 1), Err(MapNewError::Quota)));
    intact(&mut c, "after the quota");
    c.that("at the quota", a.copy(N + a.table_pages()).is_ok());
    intact(&mut c, "after a copy");

    // Memory for the tables and half of the pages: the promises run out in the middle.
    {
        let mut rest = frame::Promise::new(frame::Account::Apps);
        c.that("little memory", rest.add(frame::available(frame::Account::Apps) - N / 2));
        c.that("no memory", matches!(a.copy(LIMIT), Err(MapNewError::NoMemory | MapNewError::Map(_))));
        drop(rest);
    }
    intact(&mut c, "after no memory");
    // With a copy, all other memory is gone, and both can still write everywhere.
    match a.copy(LIMIT) {
        Ok(b) => {
            let mut rest = frame::Promise::new(frame::Account::Apps);
            c.that("no memory left", rest.add(frame::available(frame::Account::Apps)));
            c.that("writes never fail", (0..N).all(|i| set(&a, i, i) && set(&b, i, 0)));
        }
        Err(_) => c.that("copy", false),
    }
    intact(&mut c, "after the writes");

    // As many owners as can be counted, and one more.
    let Ok(one) = AddressSpace::new() else { return false };
    c.that("one page", one.map_new(X, 1, MapFlags::RW, LIMIT).is_ok() && set(&one, 0, 5));
    let copies: Vec<_> = (1..frame::MAX_OWNERS).map_while(|_| one.copy(LIMIT).ok()).collect();
    c.that("many owners", copies.len() == usize::from(frame::MAX_OWNERS) - 1);
    // The next one gets a page of its own at once.
    let before = frame::promised();
    let Ok(extra) = one.copy(LIMIT) else { return false };
    c.that("one too many", phys(&extra, 0) != phys(&one, 0) && word(&extra, 0) == Some(5) && frame::promised() == before);
    c.that("the extra writes", set(&extra, 0, 99) && word(&one, 0) == Some(5) && word(&copies[0], 0) == Some(5));
    drop(extra);
    // Not without memory for it.
    {
        let mut rest = frame::Promise::new(frame::Account::Apps);
        c.that("all but the tables", rest.add(frame::available(frame::Account::Apps)));
        c.that("no page for it", one.copy(LIMIT).is_err() && frame::promised() == before + rest.pages());
    }
    c.that("each its own", copies.iter().zip(6..).all(|(s, i)| set(s, 0, i)) && word(&one, 0) == Some(5));
    c.that("and nobody else's", copies.iter().zip(6..).all(|(s, i)| word(s, 0) == Some(i)));
    c.that("room again", one.copy(LIMIT).is_ok());
    drop(copies);
    drop(one);
    drop(a);
    c.that("the promises came back", frame::promised() == promised);
    c.that("the pages came back", kept_frames() == kept);
    c.0
}

/// Pages that no owner may write to: nothing is promised for them until one of them gets the right to.
pub fn test_copy_read_only() -> bool {
    /// More than `AddressSpace::protect` does in one step.
    const N: u64 = 4096 + 100;
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    let Ok(a) = AddressSpace::new() else { return false };
    let ends = [0, 1, 4095, 4096, N - 1];
    c.that("mapped", a.map_new(X, N, MapFlags::RW, LIMIT).is_ok() && ends.iter().all(|i| set(&a, *i, *i)));
    c.that("read only", a.protect(at(0), N, Access::Read).is_ok());
    let (Ok(b), Ok(d)) = (a.copy(LIMIT), a.copy(LIMIT)) else { return false };
    let more = || frame::promised() - promised;
    c.that("nothing promised", more() == 0 && b.pages() == N && phys(&a, 0) == phys(&d, 0));

    // Memory for all but one of the copies: not one page changes, whether it is one step or two.
    for pages in [100, N] {
        let mut rest = frame::Promise::new(frame::Account::Apps);
        c.that("little memory", rest.add(frame::available(frame::Account::Apps) - (2 * pages - 1)));
        let before = frame::promised();
        c.that("no memory", b.protect(at(0), pages, Access::ReadWrite) == Err(ProtectError::NoMemory));
        c.that("nothing kept", frame::promised() == before);
        c.that("nobody writes", ends.iter().all(|i| [&a, &b, &d].iter().all(|s| !set(s, *i, 9) && word(s, *i) == Some(*i))));
    }

    // With the memory: a page for each owner but one, once, whoever asks for the right.
    c.that("opened", b.protect(at(0), N, Access::ReadWrite).is_ok() && more() == 2 * N);
    c.that("only one", phys(&a, 0) == phys(&b, 0) && !set(&a, 0, 9));
    c.that("the next one", a.protect(at(0), 100, Access::ReadWrite).is_ok() && more() == 2 * N);
    {
        let mut rest = frame::Promise::new(frame::Account::Apps);
        c.that("all memory", rest.add(frame::available(frame::Account::Apps)));
        c.that("no write fails", (0..N).all(|i| set(&b, i, 50 + i)) && (0..100).all(|i| set(&a, i, 60 + i)));
        c.that("the last one", d.protect(at(0), N, Access::ReadWrite).is_ok() && (0..100).all(|i| set(&d, i, 70 + i)));
    }
    c.that("each its own", word(&a, 1) == Some(61) && word(&b, 1) == Some(51) && word(&d, 1) == Some(71));
    c.that("the rest", word(&a, N - 1) == Some(N - 1) && word(&b, N - 1) == Some(50 + N - 1) && word(&d, N - 1) == Some(N - 1));
    // `a` and `d` still share all but the first 100. Without the right, the promise stays until one lets go.
    c.that("two left", more() == N - 100);
    c.that("closed again", d.protect(at(0), N, Access::Read).is_ok() && more() == N - 100 && !set(&d, N - 1, 9));
    c.that("unmapped", a.unmap(at(N - 1)) && more() == N - 101 && word(&d, N - 1) == Some(N - 1));
    // An owner more of both kinds: the pages that could be written to stay as they were.
    let Ok(e) = d.copy(LIMIT) else { return false };
    c.that("copied again", more() == 2 * (N - 101) && e.pages() == N);
    drop(d);
    c.that("one less", more() == N - 101);
    drop(a);
    c.that("alone", more() == 0 && e.protect(at(0), N, Access::ReadWrite).is_ok() && more() == 0 && set(&e, N - 1, 1));

    // Code for one, data for the other.
    let Ok(f) = AddressSpace::new() else { return false };
    c.that("code", f.map_new(X, 1, MapFlags::RW, LIMIT).is_ok() && set(&f, 0, 5) && f.protect(at(0), 1, Access::ReadExecute).is_ok());
    let Ok(g) = f.copy(LIMIT) else { return false };
    c.that("shared code", more() == 0 && g.protect(at(0), 1, Access::ReadWrite).is_ok() && more() == 1);
    c.that("no longer code", set(&g, 0, 6) && more() == 0 && word(&f, 0) == Some(5) && f.touch(at(0), false, true) && !g.touch(at(0), false, true));

    // As many owners as can be counted, and one more. Then all of them get the right to write.
    let copies: Vec<_> = (1..frame::MAX_OWNERS).map_while(|_| f.copy(LIMIT).ok()).collect();
    c.that("many owners", copies.len() == usize::from(frame::MAX_OWNERS) - 1 && more() == 0);
    let Ok(extra) = f.copy(LIMIT) else { return false };
    c.that("one too many", phys(&extra, 0) != phys(&f, 0) && word(&extra, 0) == Some(5) && more() == 0);
    c.that("still code", extra.touch(at(0), false, true) && !set(&extra, 0, 1));
    // The extra page is shared as any other.
    let Ok(next) = extra.copy(LIMIT) else { return false };
    c.that("shared again", phys(&extra, 0) == phys(&next, 0) && more() == 0);
    c.that("its own data", extra.protect(at(0), 1, Access::ReadWrite).is_ok() && more() == 1 && set(&extra, 0, 9) && word(&next, 0) == Some(5) && word(&f, 0) == Some(5));
    drop((extra, next));
    c.that("all open", copies.iter().all(|s| s.protect(at(0), 1, Access::ReadWrite).is_ok()) && more() == u64::from(frame::MAX_OWNERS) - 1);
    let Ok(extra) = copies[0].copy(LIMIT) else { return false };
    c.that("one too many that writes", phys(&extra, 0) != phys(&f, 0) && set(&extra, 0, 8) && more() == u64::from(frame::MAX_OWNERS) - 1);
    drop(extra);
    c.that("all write", copies.iter().zip(6..).all(|(s, i)| set(s, 0, i)) && more() == 0 && word(&f, 0) == Some(5));
    drop((copies, b, e, f, g));
    c.that("the promises came back", frame::promised() == promised);
    c.that("the pages came back", kept_frames() == kept);
    c.0
}

/// Several CPUs ask for the right to write to the same pages, in spaces that share them and in one space, while
/// others make copies and let go. Each write works, nobody sees another's, and the promises add up.
pub fn test_copy_read_only_smp() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static GO: AtomicU64 = AtomicU64::new(0);
    static BAD: AtomicU64 = AtomicU64::new(0);
    const N: u64 = 20;
    const ROUNDS: u64 = 5;
    let cpus = crate::arch::smp::online_count();
    let threads = crate::sched::list().len();
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    BAD.store(0, Ordering::SeqCst);
    for _ in 0..ROUNDS {
        GO.store(0, Ordering::SeqCst);
        let Ok(space) = AddressSpace::new() else { return false };
        c.that("mapped", space.map_new(X, N, MapFlags::RW, LIMIT).is_ok() && (0..N).all(|i| set(&space, i, i)));
        c.that("read only", space.protect(at(0), N, Access::Read).is_ok());
        for w in 0..cpus.clamp(2, 4) {
            // Two of them in the same space, the others in copies.
            let own = if w < 2 { Ok(space.clone()) } else { space.copy(LIMIT) };
            let Ok(own) = own else { return false };
            let me = w as u64 + 1;
            let started = crate::sched::spawn_on(w % cpus, "right-race", move || {
                while GO.load(Ordering::SeqCst) == 0 {
                    core::hint::spin_loop();
                }
                for i in 0..N {
                    let mine = at(i) + 8 * me;
                    // The other thread of the space never takes the right away.
                    let good = own.protect(at(i), 1, Access::ReadWrite).is_ok()
                        && own.copy_to_user(mine, &me.to_le_bytes()).is_ok()
                        && match own.copy(LIMIT) {
                            // The copy has the same right, or gets it, and what it writes stays there.
                            Ok(copy) => {
                                copy.protect(at(0), N, Access::ReadWrite).is_ok()
                                    && copy.copy_to_user(mine, &[0xFF; 8]).is_ok()
                                    && copy.protect(at(0), N, Access::Read).is_ok()
                            }
                            Err(_) => false,
                        };
                    BAD.fetch_add((!good).into(), Ordering::SeqCst);
                }
                for i in 0..N {
                    let mut words = [0; 64];
                    let read = own.copy_from_user(at(i), &mut words).is_ok();
                    let mut words = words.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap_or_default()));
                    let others = if me <= 2 { 1..3 } else { me..me + 1 };
                    let good = read && words.next() == Some(i)
                        && (1..).zip(words).all(|(k, v)| if k == me { v == me } else { v == 0 || others.contains(&k) && v == k });
                    BAD.fetch_add((!good).into(), Ordering::SeqCst);
                }
            });
            c.that("thread", started.is_ok());
        }
        GO.store(1, Ordering::SeqCst);
        drop(space);
        c.that("threads ended", crate::sched::wait_threads(threads, 30_000));
        c.that("contents", BAD.load(Ordering::SeqCst) == 0);
        c.that("the promises came back", frame::promised() == promised);
        c.that("the pages came back", kept_frames() == kept);
        if !c.0 {
            return false;
        }
    }
    true
}

/// Several CPUs with the same pages: all write at once, each in its own space, and some let go of it while
/// others write. Nobody sees another's writes, no page is lost and none is freed twice.
pub fn test_copy_smp() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static GO: AtomicU64 = AtomicU64::new(0);
    static BAD: AtomicU64 = AtomicU64::new(0);
    const N: u64 = 40;
    const ROUNDS: u64 = 20;
    let cpus = crate::arch::smp::online_count();
    let workers = cpus.clamp(2, 4);
    let threads = crate::sched::list().len();
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    BAD.store(0, Ordering::SeqCst);
    for round in 0..ROUNDS {
        GO.store(0, Ordering::SeqCst);
        let Ok(space) = AddressSpace::new() else { return false };
        c.that("mapped", space.map_new(X, N, MapFlags::RW, LIMIT).is_ok() && (0..N).all(|i| set(&space, i, i)));
        for w in 0..workers {
            // Two of them in the same space, the others in copies.
            let own = if w < 2 { Ok(space.clone()) } else { space.copy(LIMIT) };
            let copy = space.copy(LIMIT);
            let (Ok(own), Ok(copy)) = (own, copy) else { return false };
            let me = w as u64 + 1;
            let started = crate::sched::spawn_on(w % cpus, "copy-race", move || {
                while GO.load(Ordering::SeqCst) == 0 {
                    core::hint::spin_loop();
                }
                let mine = |i: u64| at(i) + 8 * me;
                for i in 0..N {
                    let good = own.copy_to_user(mine(i), &(round + me).to_le_bytes()).is_ok()
                        // Another owner of the same page goes away in between.
                        && copy.unmap(at(i))
                        && word(&own, i) == Some(i);
                    BAD.fetch_add((!good).into(), Ordering::SeqCst);
                }
                drop(copy);
                for i in 0..N {
                    let mut words = [0; 64];
                    let read = own.copy_from_user(at(i), &mut words).is_ok();
                    let mut words = words.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap_or_default()));
                    let others = if me <= 2 { 1..3 } else { me..me + 1 };
                    let good = read && words.next() == Some(i)
                        && (1..).zip(words).all(|(k, v)| if k == me { v == round + me } else { v == 0 || others.contains(&k) && v == round + k });
                    BAD.fetch_add((!good).into(), Ordering::SeqCst);
                }
            });
            c.that("thread", started.is_ok());
        }
        GO.store(1, Ordering::SeqCst);
        // The original lets go while they write, or after.
        if round % 2 == 0 {
            crate::sched::yield_now();
        }
        drop(space);
        c.that("threads ended", crate::sched::wait_threads(threads, 10_000));
        c.that("contents", BAD.load(Ordering::SeqCst) == 0);
        c.that("the promises came back", frame::promised() == promised);
        c.that("the pages came back", kept_frames() == kept);
        if !c.0 {
            return false;
        }
    }
    true
}

/// Pages that begin as a copy of the program's memory (`map_filled`, ADR-0061): what is in them, what is refused, and
/// a source that another CPU unmaps meanwhile. Nothing half done is seen, and every page comes back.
pub fn test_map_filled() -> bool {
    use super::addrspace::MAX_FILLED;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static STOP: AtomicBool = AtomicBool::new(false);
    static RUNS: AtomicBool = AtomicBool::new(false);
    static UNMAPPED: AtomicU64 = AtomicU64::new(0);
    const N: u64 = 16;
    const FROM: u64 = 100;
    const ROUNDS: u64 = 300;
    let (kept, promised) = (kept_frames(), frame::promised());
    let threads = crate::sched::list().len();
    let mut c = Checks(true);
    let Ok(a) = AddressSpace::new() else { return false };
    let fill = |to, pages, from, access| a.map_filled(at(to), pages, from, access, LIMIT);
    let source = || a.map_new(at(FROM), N, MapFlags::RW, LIMIT).is_ok() && (0..N).all(|i| set(&a, FROM + i, i + 1));
    c.that("source", source());
    // Not from the start of a page, and the bytes are read once.
    let shifted = at(FROM) + 8;
    c.that("code", fill(0, 2, at(FROM), Access::ReadExecute).is_ok() && fill(2, 1, shifted, Access::Read).is_ok());
    c.that("data", fill(3, 1, at(FROM + 3), Access::ReadWrite).is_ok());
    c.that("changed later", set(&a, FROM, 50) && word(&a, 0) == Some(1) && word(&a, 1) == Some(2) && word(&a, 2) == Some(0) && word(&a, 3) == Some(4));
    let access = |page| a.translate(at(page)).map(|(_, f)| (f.write, f.exec));
    c.that("access", access(0) == Some((false, true)) && access(2) == Some((false, false)) && access(3) == Some((true, false)));
    c.that("no writing", !set(&a, 0, 1) && !set(&a, 2, 1) && set(&a, 3, 1));
    c.that("may change later", a.protect(at(0), 4, Access::ReadWrite).is_ok() && set(&a, 0, 9) && access(0) == Some((true, false)));

    let (pages, before) = (a.pages(), (kept_frames(), frame::promised()));
    c.that("in the way", fill(3, 2, at(FROM), Access::Read).is_err() && word(&a, 4).is_none());
    // The last page of the source is missing, and none of it can be read.
    c.that("no source", fill(4, 2, at(FROM + N - 1), Access::ReadExecute).is_err() && fill(4, 1, at(50), Access::Read).is_err());
    c.that("too many", fill(4, MAX_FILLED + 1, at(FROM), Access::Read).is_err() && fill(4, 0, at(FROM), Access::Read).is_err());
    c.that("over the limit", a.map_filled(at(4), 1, at(FROM), Access::Read, pages).is_err());
    c.that("nothing changed", (4..8).all(|i| word(&a, i).is_none()) && a.pages() == pages && (kept_frames(), frame::promised()) == before);

    STOP.store(false, Ordering::SeqCst);
    RUNS.store(false, Ordering::SeqCst);
    UNMAPPED.store(0, Ordering::SeqCst);
    let other = a.clone();
    let started = crate::sched::spawn_on(1 % crate::arch::smp::online_count(), "fill-race", move || {
        RUNS.store(true, Ordering::SeqCst);
        while !STOP.load(Ordering::SeqCst) {
            if other.unmap_range(at(FROM + N / 2), 1) > 0 {
                UNMAPPED.fetch_add(1, Ordering::SeqCst);
            }
            crate::sched::yield_now();
        }
    });
    c.that("thread", started.is_ok());
    // A CPU that rests can take until its next tick to start it, and a fast one does all the rounds before that.
    let deadline = crate::arch::monotonic_ns() + 5_000_000_000;
    while started.is_ok() && !RUNS.load(Ordering::SeqCst) && crate::arch::monotonic_ns() < deadline {
        crate::sched::yield_now();
    }
    for _ in 0..ROUNDS {
        a.unmap_range(at(FROM), N);
        if !source() && word(&a, FROM + N / 2 - 1).is_none() {
            c.that("source again", false);
        }
        crate::sched::yield_now();
        match fill(200, N, at(FROM), Access::ReadExecute) {
            // The other CPU can have come between the page and what is written to it.
            Ok(()) => c.that("whole", (0..N).all(|i| word(&a, 200 + i).is_some_and(|w| w == i + 1 || w == 0))),
            Err(_) => c.that("nothing", (0..N).all(|i| word(&a, 200 + i).is_none())),
        }
        a.unmap_range(at(200), N);
    }
    STOP.store(true, Ordering::SeqCst);
    c.that("thread ended", crate::sched::wait_threads(threads, 30_000));
    c.that("it unmapped", UNMAPPED.load(Ordering::SeqCst) > 0);
    drop(a);
    c.that("the pages came back", kept_frames() == kept && frame::promised() == promised);
    c.0
}
