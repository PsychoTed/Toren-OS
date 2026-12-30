//! Self-tests of memory that is zeroed and mapped when it is first touched
//! (`AddressSpace::map_on_demand`). What a program sees is in `elftest demand`.

use super::addrspace::{AddressSpace, MapNewError, TOUCH_AHEAD};
use super::{MapError, MapFlags, PAGE_SIZE, frame, phys_to_virt};
use crate::arch::paging::Access;
use crate::selftest::kept_frames;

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
            crate::test::line(format_args!("on_demand {what}"));
            self.0 = false;
        }
    }
}

/// One thread: what is counted when, every way to touch a page and to be
/// refused, and that all of it comes back.
pub fn test_on_demand() -> bool {
    const N: u64 = 512;
    let (kept, promised) = (kept_frames(), frame::promised());
    let page_zero = frame::page_state(0);
    let mut c = Checks(true);
    let Ok(space) = AddressSpace::new() else { return false };
    let free = || frame::stats().1;

    // Counted in the quota, exactly as pages that are there. The range needs
    // three tables below the root, which is two pages with page table isolation.
    let tables = crate::arch::paging::root_pages() + 3;
    c.that("quota", matches!(space.map_on_demand(X, N, true, N + tables - 1), Err(MapNewError::Quota)) && space.pages() == 0);
    for (virt, pages) in [(X, 0), (X + 1, 1), (0, 1), (crate::arch::paging::USER_END - PAGE_SIZE, 2), (X, u64::MAX / 2)] {
        c.that("bad range", matches!(space.map_on_demand(virt, pages, true, LIMIT), Err(MapNewError::BadRange)));
    }
    c.that("mapped", space.map_on_demand(X, N, true, N + tables).is_ok() && space.pages() == N);
    c.that("promised", frame::promised() == promised + N);
    let before = free();
    c.that("not there", (0..N).all(|i| space.translate(at(i)).is_none()));

    // The kernel's reads cost nothing, its writes and the program's touches one page each.
    let mut buf = [0xFFu8; 64];
    c.that("read by the kernel", space.copy_from_user(at(1) - 32, &mut buf).is_ok() && buf == [0; 64]);
    c.that("still untouched", free() == before && frame::promised() == promised + N);
    c.that("written by the kernel", space.copy_to_user(at(3) - 2, b"over").is_ok());
    c.that("read back", space.copy_from_user(at(3) - 3, &mut buf[..6]).is_ok() && buf[..6] == *b"\0over\0");
    c.that("touched", space.touch(at(5) + 123, true, false) && space.touch(at(5), false, false));
    c.that("three pages", free() == before - 3 && frame::promised() == promised + N - 3 && space.pages() == N);
    // SAFETY: the page is mapped in the space, which stays; only read, through the direct map.
    let zeroed = space.translate(at(5)).is_some_and(|(phys, fl)| {
        fl == MapFlags { user: true, ..MapFlags::RW }
            && unsafe { core::slice::from_raw_parts(phys_to_virt(phys), PAGE_SIZE as usize) }.iter().all(|b| *b == 0)
    });
    c.that("zeroed, for the program, not executable", zeroed);

    // The access that the program asked for, before and after the touch.
    c.that("closed", space.protect(at(10), 2, Access::None).is_ok());
    c.that("no touch", !space.touch(at(10), false, false) && !space.touch(at(10), true, false));
    c.that("no copy", space.copy_from_user(at(11), &mut buf).is_err() && space.copy_to_user(at(9) + 4095, b"ab").is_err());
    // Refused as a whole: page 9 did not get a page either.
    c.that("nothing touched", free() == before - 3);
    c.that("not mapped over", matches!(space.map_new(at(10), 1, MapFlags { user: true, ..MapFlags::RW }, LIMIT), Err(MapNewError::Map(MapError::AlreadyMapped))));
    c.that("cannot be locked", !space.make_read_only(at(10), 1));
    c.that("read only", space.protect(at(10), 2, Access::Read).is_ok() && !space.touch(at(10), true, false) && space.touch(at(10), false, false));
    c.that("no write there", space.copy_to_user(at(10), b"a").is_err() && space.copy_to_user(at(11), b"a").is_err());
    c.that("open again", space.protect(at(10), 2, Access::ReadWrite).is_ok() && space.touch(at(11), true, false) && space.copy_to_user(at(10), b"a").is_ok());
    c.that("closed when touched", space.protect(at(10), 2, Access::None).is_ok() && !space.touch(at(10), false, false) && !space.touch(at(11), false, false));
    // `mem_read_only`: for good, also what was never touched.
    c.that("locked", space.make_read_only(at(20), 3));
    c.that("never writable again", space.protect(at(21), 1, Access::ReadWrite).is_err() && !space.touch(at(21), true, false) && space.copy_to_user(at(21), b"a").is_err());
    c.that("readable", space.copy_from_user(at(21), &mut buf).is_ok() && space.touch(at(21), false, false) && !space.touch(at(21), true, false));
    c.that("in use", matches!(space.map_on_demand(at(22), 1, true, LIMIT), Err(MapNewError::Map(MapError::AlreadyMapped))));

    // One page at a time, but several when the one before is there: up to one that is closed.
    let now = free();
    c.that("alone", space.touch(at(100), true, false) && free() == now - 1);
    c.that("ahead", space.touch(at(101), true, false) && free() == now - 1 - TOUCH_AHEAD);
    c.that("only so far", space.translate(at(100 + TOUCH_AHEAD)).is_some() && space.translate(at(101 + TOUCH_AHEAD)).is_none());
    c.that("closed ahead", space.protect(at(103 + TOUCH_AHEAD), 1, Access::None).is_ok() && space.touch(at(101 + TOUCH_AHEAD), false, false));
    c.that("up to there", free() == now - 3 - TOUCH_AHEAD && space.translate(at(103 + TOUCH_AHEAD)).is_none());

    // A page in the way: exactly what the call added goes away again.
    let (pages, now) = (space.pages(), frame::promised());
    c.that("in the way", space.unmap(at(N - 8)) && space.unmap(at(N - 7)) && frame::promised() == now - 2);
    c.that("undone", matches!(space.map_on_demand(at(N - 8), 3, true, LIMIT), Err(MapNewError::Map(MapError::AlreadyMapped))));
    c.that("nothing left of it", space.pages() == pages - 2 && frame::promised() == now - 2 && !space.touch(at(N - 8), false, false));

    // Unmapping: only batches with a page need the other CPUs.
    #[cfg(target_arch = "x86_64")]
    {
        c.that("more", space.map_on_demand(at(N), 4 * 64, false, LIMIT).is_ok() && space.touch(at(N + 70), false, false));
        let shootdowns = crate::arch::smp::shootdowns();
        c.that("unmapped", space.unmap_range(at(N), 4 * 64) == 4 * 64);
        // Others may do some of their own meanwhile.
        c.that("shot down", crate::arch::smp::shootdowns() > shootdowns);
    }
    c.that("some unmapped", space.unmap_range(X, 100) == 100 && space.pages() == N - 102);
    c.that("nothing there", !space.touch(X, false, false) && space.copy_from_user(X, &mut buf).is_err());
    drop(space);
    c.that("the promises came back", frame::promised() == promised);
    c.that("the pages came back", kept_frames() == kept);
    c.that("page 0 is as before", frame::page_state(0) == page_zero);
    c.0
}

/// Several threads at once in one space: all touch the same pages, while one
/// of them changes the access, unmaps and maps again. No page is lost, none is
/// counted twice, and no promise is left.
pub fn test_on_demand_smp() -> bool {
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static STOP: AtomicBool = AtomicBool::new(false);
    static RUNNING: AtomicU64 = AtomicU64::new(0);
    static TOUCHED: AtomicU64 = AtomicU64::new(0);
    const N: u64 = 96;
    let cpus = crate::arch::smp::online_count();
    let threads = crate::sched::list().len();
    let (kept, promised) = (kept_frames(), frame::promised());
    let mut c = Checks(true);
    let Ok(space) = AddressSpace::new() else { return false };
    STOP.store(false, Ordering::SeqCst);
    RUNNING.store(0, Ordering::SeqCst);
    TOUCHED.store(0, Ordering::SeqCst);
    let racing = cpus.clamp(2, 4);
    c.that("mapped", space.map_on_demand(X, N, true, LIMIT).is_ok());
    for i in 0..racing {
        let s = space.clone();
        let started = crate::sched::spawn_on(i % cpus, "touch-race", move || {
            RUNNING.fetch_add(1, Ordering::SeqCst);
            while !STOP.load(Ordering::SeqCst) {
                for page in 0..N {
                    let touched = if page % 3 == i as u64 % 3 {
                        s.copy_to_user(at(page), &[1]).is_ok()
                    } else {
                        s.touch(at(page), page % 2 == 0, false)
                    };
                    TOUCHED.fetch_add(touched.into(), Ordering::Relaxed);
                }
                crate::sched::yield_now();
            }
        });
        c.that("thread", started.is_ok());
    }
    // A CPU that rests can take until its next tick to start its thread, and a fast one does all the rounds before that.
    let deadline = crate::arch::monotonic_ns() + 5_000_000_000;
    while RUNNING.load(Ordering::SeqCst) < racing as u64 && crate::arch::monotonic_ns() < deadline {
        crate::sched::yield_now();
    }
    c.that("threads running", RUNNING.load(Ordering::SeqCst) == racing as u64);
    for round in 0..200u64 {
        let first = round % 40;
        c.that("closed", space.protect(at(first), 50, Access::None).is_ok());
        c.that("opened", space.protect(at(first), 50, if round % 2 == 0 { Access::Read } else { Access::ReadWrite }).is_ok());
        c.that("unmapped", space.unmap_range(at(first), 30) == 30);
        c.that("mapped again", space.map_on_demand(at(first), 30, round % 5 != 0, LIMIT).is_ok());
        crate::sched::yield_now();
    }
    STOP.store(true, Ordering::SeqCst);
    c.that("threads ended", crate::sched::wait_threads(threads, 10_000));
    c.that("touched", TOUCHED.load(Ordering::SeqCst) > N);
    let there = (0..N).filter(|page| space.translate(at(*page)).is_some()).count() as u64;
    // Every page is open or has been touched: closed ones were opened again.
    let promises = frame::promised() - promised;
    c.that("each page once", space.pages() == N && there + promises == N);
    drop(space);
    c.that("the promises came back", frame::promised() == promised);
    c.that("the pages came back", kept_frames() == kept);
    c.0
}
