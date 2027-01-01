// SPDX-License-Identifier: MIT OR Apache-2.0

//! Self-tests of pages that one program lends to others (`AddressSpace::lend`, ADR-0066). What a program sees is in
//! `elftest code`.

use super::addrspace::{AddressSpace, MAX_FILLED, MapNewError, left_beside, left_beside_lent, most_to_lend};
use super::frame::{self, Account};
use super::given_back;
use super::memobj::{CreateError, MemObject};
use super::tryarc::TryArc;
use super::{MapFlags, PAGE_SIZE};
use crate::arch::paging::Access;
use crate::selftest::kept_frames;
use crate::sync::Mutex;
use alloc::sync::Arc;
use alloc::vec::Vec;

const X: u64 = 0x40_0000;
/// Where the lender has what it fills the pages with.
const FROM: u64 = 1000;
/// Less than what a trusted program may have to lend, so that this shows what comes out of the budget.
const LIMIT: u64 = 600;
const N: u64 = 16;

fn at(page: u64) -> u64 {
    X + page * PAGE_SIZE
}

struct Checks(bool);

impl Checks {
    fn that(&mut self, what: &str, good: bool) {
        if !good {
            crate::test::line(format_args!("lend {what}"));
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

/// Whether the page can be written to and run.
fn access(space: &AddressSpace, page: u64) -> Option<(bool, bool)> {
    space.translate(at(page)).map(|(_, f)| (f.write, f.exec))
}

/// A trusted program with `N` pages to lend from page 0, which begin with 1, 2, 3...
fn lender() -> Option<Arc<AddressSpace>> {
    let space = AddressSpace::new_for(Account::Trusted).ok()?;
    space.map_new(at(FROM), N, MapFlags::RW, LIMIT).ok()?;
    let filled = (0..N).all(|i| set(&space, FROM + i, i + 1));
    (filled && space.map_to_lend(at(0), N, at(FROM), LIMIT).is_ok()).then_some(space)
}

fn everything(space: &AddressSpace, object: &MemObject, to: u64, access: Access) -> Result<(), MapNewError> {
    space.map_lent(at(to), object, object.whole(), access, LIMIT)
}

/// Who has which page, who pays, what each may do with it, and that the one who writes gets a page of its own.
pub fn test_lend() -> bool {
    let lent = given_back::kept_now();
    let (kept, promised, before) = (kept_frames(), frame::promised(), frame::charged());
    let mut c = Checks(true);
    let (Some(server), Ok(a), Ok(b)) = (lender(), AddressSpace::new(), AddressSpace::new()) else { return false };
    // Only what it was filled from and the tables come out of the budget. The pages are of the programs' memory.
    c.that("beside the budget", server.pages() == N && server.charged_pages() == 2 * N + server.table_pages());
    let now = frame::charged();
    c.that("whose memory", now.trusted == before.trusted + N + server.table_pages() && now.apps == before.apps + N + a.table_pages() + b.table_pages());

    let Ok(object) = server.lend(at(0), N, LIMIT) else { return false };
    let tables = || a.table_pages() + b.table_pages();
    let (apps, before) = (frame::charged().apps, tables());
    c.that("an object of the budget", server.charged_pages() == 3 * N + server.table_pages());
    c.that("as code", everything(&a, &object, 0, Access::ReadExecute).is_ok());
    c.that("a part to read", b.map_lent(at(3), &object, object.part(4, 2).unwrap_or(object.whole()), Access::Read, LIMIT).is_ok());
    c.that("no new pages", frame::charged().apps - apps == tables() - before);
    c.that("the same pages", (0..N).all(|i| phys(&a, i).is_some() && phys(&a, i) == phys(&server, i)) && phys(&b, 3) == phys(&server, 4));
    c.that("what is in them", (0..N).all(|i| word(&a, i) == Some(i + 1)) && word(&b, 3) == Some(5) && word(&b, 4) == Some(6) && word(&b, 5).is_none());
    c.that("they pay as for their own", a.pages() == N && b.pages() == 2);
    c.that("access", access(&a, 0) == Some((false, true)) && access(&b, 3) == Some((false, false)) && access(&server, 0) == Some((false, false)));
    c.that("nobody writes", !set(&a, 0, 9) && !set(&b, 3, 9) && !set(&server, 0, 9));

    // A program that opens its page for writing gets one of its own, and the lender too.
    c.that("opened", a.protect(at(4), 1, Access::ReadWrite).is_ok() && set(&a, 4, 50) && phys(&a, 4) != phys(&server, 4));
    c.that("the others do not see it", word(&server, 4) == Some(5) && word(&b, 3) == Some(5));
    c.that("opened by the lender", server.protect(at(5), 1, Access::ReadWrite).is_ok() && set(&server, 5, 60) && word(&a, 5) == Some(6) && word(&b, 4) == Some(6));
    c.that("not in the object", b.map_lent(at(20), &object, object.whole(), Access::Read, LIMIT).is_ok() && (0..N).all(|i| word(&b, 20 + i) == Some(i + 1)));
    // Pages that are open for writing cannot be lent.
    c.that("open pages", server.lend(at(0), N, LIMIT).err() == Some(CreateError::BadSize) && server.lend(at(0), 5, LIMIT).is_ok());

    // A copy of the program has the pages too, and they stay when the lender and the object are gone.
    let Ok(child) = a.copy(LIMIT) else { return false };
    c.that("after a copy", phys(&child, 0) == phys(&server, 0) && word(&child, 4) == Some(50));
    c.that("taken away", server.unmap_range(at(0), N) == N && server.charged_pages() == 2 * N + server.table_pages());
    drop((object, server));
    c.that("still there", (0..N).filter(|i| *i != 4).all(|i| word(&a, i) == Some(i + 1) && word(&child, i) == Some(i + 1)));
    drop((a, b, child));
    c.that("nothing counts as lent", given_back::kept_now() == lent);
    c.that("the pages came back", kept_frames() == kept && frame::promised() == promised && frame::accounts_add_up());
    c.0
}

/// What is refused, and that nothing is left of it: wrong pages, too many, the budget, the room beside it, and too little memory left.
/// A page with as many owners as it can have is copied.
pub fn test_lend_limits() -> bool {
    let lent = given_back::kept_now();
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    let (Some(server), Ok(a)) = (lender(), AddressSpace::new()) else { return false };
    let Ok(object) = server.lend(at(0), N, LIMIT) else { return false };
    let (state, mine) = ((kept_frames(), frame::promised()), server.charged_pages());
    let lend = |page, pages| server.lend(at(page), pages, LIMIT).err();
    c.that("nothing there", lend(N - 1, 2) == Some(CreateError::BadSize) && lend(500, 1) == Some(CreateError::BadSize));
    c.that("open or of the budget", lend(FROM, 1) == Some(CreateError::BadSize));
    c.that("how many", lend(0, 0) == Some(CreateError::BadSize) && lend(0, MAX_FILLED + 1) == Some(CreateError::Quota) && lend(0, u64::MAX) == Some(CreateError::Quota));
    c.that("the object is paid for", server.lend(at(0), N, mine - 1).err() == Some(CreateError::Quota));
    // A page that the trusted program pays for itself does not go to others, also if nobody can write to it.
    c.that("closed", server.map_filled(at(40), 1, at(FROM), Access::Read, LIMIT).is_ok() && lend(40, 1) == Some(CreateError::BadSize) && server.unmap_range(at(40), 1) == 1);

    let Ok(plain) = MemObject::create(Account::Apps, 1, &Arc::new(0.into()), 0, LIMIT) else { return false };
    c.that("an ordinary object", matches!(a.map_lent(at(0), &plain, plain.whole(), Access::Read, LIMIT), Err(MapNewError::BadRange)));
    c.that("to write", matches!(everything(&a, &object, 0, Access::ReadWrite), Err(MapNewError::BadRange)));
    c.that("into a trusted program", matches!(everything(&server, &object, 100, Access::Read), Err(MapNewError::BadRange)));
    c.that("the budget", matches!(a.map_lent(at(0), &object, object.whole(), Access::Read, N), Err(MapNewError::Quota)));
    drop(plain);
    c.that("nothing changed", (kept_frames(), frame::promised()) == state && server.charged_pages() == mine);
    c.that("in the way", a.map_new(at(N - 1), 1, MapFlags::RW, LIMIT).is_ok() && everything(&a, &object, 0, Access::Read).is_err());
    c.that("undone", word(&a, 0).is_none() && a.pages() == 1 && a.unmap_range(at(N - 1), 1) == 1);

    // More owners than a page can have: the rest get copies, with the same in them.
    let many: Vec<_> = (0..u64::from(frame::MAX_OWNERS) + 5).filter_map(|_| AddressSpace::new().ok()).collect();
    c.that("many", many.iter().all(|s| everything(s, &object, 0, Access::Read).is_ok() && (0..N).all(|i| word(s, i) == Some(i + 1))));
    let same = many.iter().filter(|s| phys(s, 0) == phys(&server, 0)).count();
    c.that("as many as can be", same == usize::from(frame::MAX_OWNERS) - 2);
    drop(many);

    // All that it may have to lend, and not a page more, or as much as leaves the others enough. The budget has room for the page
    // tables. On a big machine not all, or this takes too long.
    let total = frame::stats().0;
    let (most, tables) = (most_to_lend(), LIMIT + total / 256);
    let room = most.min((768 << 20) / PAGE_SIZE) - N;
    let more = |page, pages| server.map_to_lend(at(page), pages, at(FROM), tables);
    let (mut got, mut next) = (0, 10_000);
    while got + N <= room && more(next, N).is_ok() {
        (got, next) = (got + N, next + N);
    }
    if got + N <= room {
        let left = frame::available(Account::Apps);
        c.that("a quarter is left", left < total / 4 + 2 * N && left + 2 * N >= total / 4);
    } else if room + N == most {
        c.that("no more", more(next, 2 * N).is_err());
    }
    c.that("more than the first of them", got + N > (total / 8).min((256 << 20) / PAGE_SIZE));

    // A program that wants more than is left waits until it is given back. `killed` is asked each time, so the lender does its part there.
    if let Some(asked) = crate::ipc::Notification::create() {
        let wanted = frame::available(Account::Apps) + got / 2;
        let (given, refused) = (core::cell::Cell::new(false), core::cell::Cell::new(false));
        let before = given_back::ask_instead(Some((asked.clone(), 4)));
        let lender = || {
            if !given.get() && asked.take_bits() == 4 {
                refused.set(matches!(more(next + N, 1), Err(MapNewError::NoMemory)));
                given.set(server.unmap_range(at(10_000), next - 10_000) == got);
            }
            false
        };
        let short = |e: &MapNewError| matches!(e, MapNewError::NoMemory);
        let ask = |pages, killed: &dyn Fn() -> bool| given_back::wait_for(given_back::Need::Pages(pages), short, killed, || a.map_on_demand(at(0), pages, true, u64::MAX));
        c.that("more than there is", ask(u64::from(u32::MAX), &|| false).is_err() && asked.take_bits() == 0);
        c.that("ended meanwhile", ask(wanted, &|| true).is_err());
        c.that("waited for it", ask(wanted, &lender).is_ok() && given.get());
        c.that("nothing to lend meanwhile", refused.get());
        c.that("given back by the program", a.unmap_range(at(0), wanted) == wanted);
        c.that("a copy waits too", copy_waits(&server, &asked, tables));
        c.that("with a disk to swap to", waits_with_swap(&server, &asked, tables));
        drop(given_back::ask_instead(before));
    }
    c.that("the same room again", more(10_000, N).is_ok());

    // Little memory left for the programs: no more to lend, although it has had less than it may.
    let mut taken = 0;
    while let Some(more) = frame::available(Account::Apps).checked_sub(left_beside(2 * N, total)).filter(|more| *more > 0) {
        if a.map_on_demand(at(taken), more.min(512), true, u64::MAX).is_err() {
            break;
        }
        taken += more.min(512);
    }
    c.that("little memory", frame::available(Account::Apps) <= left_beside(2 * N, total) && matches!(server.map_to_lend(at(20_000), 1, at(FROM), LIMIT), Err(MapNewError::NoMemory)));
    drop(a);
    c.that("enough again", server.map_to_lend(at(20_000), 1, at(FROM), LIMIT).is_ok());
    drop((object, server));
    c.that("nothing counts as lent", given_back::kept_now() == lent);
    c.that("the pages came back", kept_frames() == kept && frame::promised() == promised && frame::accounts_add_up());
    c.0
}

/// With a disk to swap to there is room for a large memory object, but not in memory, where all of it has to be. What is lent is given back
/// for it, and it is not tried again and again before.
fn waits_with_swap(server: &AddressSpace, asked: &crate::ipc::Notification, tables: u64) -> bool {
    const PAGES: u64 = 8 * N;
    let _ = asked.take_bits();
    if !(0..PAGES / N).all(|i| server.map_to_lend(at(10_000 + i * N), N, at(FROM), tables).is_ok()) {
        return false;
    }
    frame::with_swap(frame::stats().0, || {
        let wanted = frame::room_for_fixed(Account::Apps) + PAGES / 2;
        // Like `tfs-server`, a part at a time and no more than what is wanted.
        let given = core::cell::Cell::new(0);
        let lender = || {
            if asked.take_bits() == 4 && given.get() < PAGES && frame::spare() < given_back::wanted() {
                given.set(given.get() + server.unmap_range(at(10_000 + given.get()), N));
            }
            false
        };
        let mut tries = 0;
        let made = given_back::wait_for(given_back::Need::Fixed(wanted), |_| true, &lender, || {
            tries += 1;
            if frame::room_for_fixed(Account::Apps) >= wanted { Ok(()) } else { Err(()) }
        });
        made.is_ok() && tries < 10 && server.unmap_range(at(10_000), PAGES) == PAGES - given.get()
    })
}

/// A program of 6,000 pages, of which it can write to 2,000, is copied when 1,000 are free and 2,000 lent. That is enough, although the
/// program has more pages than both (DOS-349).
fn copy_waits(server: &AddressSpace, asked: &TryArc<crate::ipc::Notification>, limit: u64) -> bool {
    const LENT: u64 = 2_000;
    let (Ok(program), Ok(others)) = (AddressSpace::new(), AddressSpace::new()) else { return false };
    let lent = (0..LENT / N).all(|i| server.map_to_lend(at(10_000 + i * N), N, at(FROM), limit).is_ok());
    let source = at(5_000);
    let made = program.map_new(source, 2_000, MapFlags::RW, u64::MAX).is_ok()
        && (0..20).all(|i| program.map_filled(at(10_000 + i * 200), 200, source, Access::Read, u64::MAX).is_ok());
    // In steps, and asked again after each: the page tables take of the same memory, and more of it on a large machine.
    let mut next = 0;
    let full = loop {
        let step = frame::available(Account::Apps).saturating_sub(1_000).min(512);
        if step == 0 {
            break true;
        }
        if others.map_on_demand(at(next), step, true, u64::MAX).is_err() {
            break false;
        }
        next += step;
    };
    let given = core::cell::Cell::new(false);
    let lender = || {
        if !given.get() && asked.take_bits() != 0 {
            given.set(server.unmap_range(at(10_000), LENT) == LENT);
        }
        false
    };
    let short = |e: &MapNewError| matches!(e, MapNewError::NoMemory);
    let need = given_back::Need::AtMost(program.pages());
    let refused = matches!(program.copy(u64::MAX), Err(MapNewError::NoMemory));
    let copied = given_back::wait_for(need, short, &lender, || program.copy(u64::MAX)).is_ok();
    lent && made && full && refused && copied && given.get()
}

/// The memory for ordinary programs that the desktop keeps their windows in (ADR-0074): it is theirs, zeroed, and not in
/// the desktop's budget; none is left to give long before they have none; and an ordinary program cannot ask.
pub fn test_for_apps() -> bool {
    let lent = given_back::kept_now();
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    let (Some(desktop), Ok(a)) = (lender(), AddressSpace::new()) else { return false };
    let own = desktop.pages();
    let mine = desktop.charged_pages();
    // A budget with room for nothing but the page tables.
    let tight = own + desktop.table_pages() + 2;
    c.that("mapped", desktop.map_for_apps(at(100), N, tight).is_ok());
    c.that("theirs", phys(&desktop, 100).is_some_and(frame::is_for_apps) && desktop.pages() == own);
    c.that("counted", desktop.charged_pages() >= mine + N);
    c.that("zeroed and writable", (0..N).all(|i| word(&desktop, 100 + i) == Some(0) && set(&desktop, 100 + i, i)));
    c.that("its own budget is as it was", matches!(desktop.map_new(at(200), N, MapFlags::RW, tight), Err(MapNewError::Quota)));
    // A memory object of the same kind.
    let before = desktop.charged_pages();
    let trusted = frame::charged().trusted;
    let object = desktop.create_object_for_apps(N);
    c.that("an object of theirs", object.as_ref().is_ok_and(|object| (0..N).all(|i| frame::is_for_apps(object.frame(i)))));
    c.that("not of the reserve", frame::charged().trusted == trusted);
    c.that("the object is counted", desktop.charged_pages() == before + N && desktop.object_charge().1.load(core::sync::atomic::Ordering::Acquire) == 0);
    drop(object);
    c.that("the object is gone", desktop.charged_pages() == before);
    c.that("too large", matches!(desktop.create_object_for_apps(super::addrspace::most_in_objects() + 1), Err(CreateError::Quota | CreateError::NoMemory)));
    c.that("no object for an ordinary program", matches!(a.create_object_for_apps(1), Err(CreateError::BadSize)));
    c.that("in the way", desktop.map_for_apps(at(100 + N - 1), 2, tight).is_err() && word(&desktop, 100 + N).is_none());
    c.that("an ordinary program", matches!(a.map_for_apps(at(0), 1, LIMIT), Err(MapNewError::BadRange)));
    c.that("too much at once", matches!(desktop.map_for_apps(at(0), 4097, LIMIT), Err(MapNewError::BadRange)));
    c.that("given back", desktop.unmap_range(at(100), N) == N && desktop.pages() == own);

    let mut taken = 0;
    while let Some(more) = frame::available(Account::Apps).checked_sub(left_beside_lent()).filter(|more| *more > 0) {
        if a.map_on_demand(at(taken), more.min(512), true, u64::MAX).is_err() {
            break;
        }
        taken += more.min(512);
    }
    c.that("little memory", matches!(desktop.map_for_apps(at(100), 1, LIMIT), Err(MapNewError::NoMemory)));
    c.that("the desktop has its own", desktop.map_new(at(200), N, MapFlags::RW, LIMIT).is_ok());
    drop(a);
    c.that("enough again", desktop.map_for_apps(at(100), 1, LIMIT).is_ok());
    drop(desktop);
    c.that("nothing counts as lent", given_back::kept_now() == lent);
    c.that("the pages came back", kept_frames() == kept && frame::promised() == promised && frame::accounts_add_up());
    c.0
}

/// One CPU lends pages, takes them away and lends new ones, while another maps what is lent, writes to a page of its own and unmaps. The
/// one that maps always sees whole pages of one round.
pub fn test_lend_smp() -> bool {
    let lent = given_back::kept_now();
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static LENT: Mutex<Option<TryArc<MemObject>>> = Mutex::new(None);
    static STOP: AtomicBool = AtomicBool::new(false);
    static MAPPED: AtomicU64 = AtomicU64::new(0);
    static WRONG: AtomicU64 = AtomicU64::new(0);
    const ROUNDS: u64 = 300;
    let (kept, promised) = (kept_frames(), frame::promised());
    let threads = crate::sched::list().len();
    let mut c = Checks(true);
    STOP.store(false, Ordering::SeqCst);
    MAPPED.store(0, Ordering::SeqCst);
    WRONG.store(0, Ordering::SeqCst);
    let (Some(server), Ok(a)) = (lender(), AddressSpace::new()) else { return false };
    let reader = a.clone();
    let started = crate::sched::spawn_on(1 % crate::arch::smp::online_count(), "lend-race", move || {
        while !STOP.load(Ordering::SeqCst) {
            let Some(object) = LENT.lock().clone() else {
                crate::sched::yield_now();
                continue;
            };
            if everything(&reader, &object, 0, Access::Read).is_err() {
                WRONG.fetch_add(1, Ordering::SeqCst);
                break;
            }
            let first = word(&reader, 0);
            let good = first.is_some() && (0..N).all(|i| word(&reader, i) == first)
                && reader.protect(at(1), 1, Access::ReadWrite).is_ok() && set(&reader, 1, 0) && word(&reader, 2) == first;
            WRONG.fetch_add((!good).into(), Ordering::SeqCst);
            reader.unmap_range(at(0), N);
            MAPPED.fetch_add(1, Ordering::SeqCst);
        }
    });
    c.that("thread", started.is_ok());
    for round in 0..ROUNDS {
        server.unmap_range(at(0), N);
        let filled = (0..N).all(|i| set(&server, FROM + i, round)) && server.map_to_lend(at(0), N, at(FROM), LIMIT).is_ok();
        let object = server.lend(at(0), N, LIMIT);
        c.that("lent", filled && object.is_ok());
        let old = core::mem::replace(&mut *LENT.lock(), object.ok());
        drop(old);
        // Give the other one time with some of them.
        let before = MAPPED.load(Ordering::SeqCst);
        while round % 8 == 0 && MAPPED.load(Ordering::SeqCst) == before && WRONG.load(Ordering::SeqCst) == 0 {
            crate::sched::yield_now();
        }
    }
    STOP.store(true, Ordering::SeqCst);
    c.that("thread ended", crate::sched::wait_threads(threads, 30_000));
    c.that("whole pages", WRONG.load(Ordering::SeqCst) == 0 && MAPPED.load(Ordering::SeqCst) > 0);
    let last = LENT.lock().take();
    drop((last, server, a));
    c.that("nothing counts as lent", given_back::kept_now() == lent);
    c.that("the pages came back", kept_frames() == kept && frame::promised() == promised && frame::accounts_add_up());
    c.0
}
