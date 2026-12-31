//! Self-test-only pause points (DOS-058).
//!
//! Some races have a window of a few instructions that a stress test under
//! QEMU TCG almost never hits. A pause point lets a self-test stop one
//! thread exactly there, act from another thread, and then let it go on:
//! the race becomes deterministic.
//!
//! Without the `selftest` feature `pause` is an empty inline function, so
//! the release kernel has no code and no data for it.
//!
//! A pause point must be placed where the thread holds no lock and may
//! sleep (`yield_now` asserts that).

/// Where a thread can be paused.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub enum Point {
    /// `ipc::recv` is about to return an error after it was registered as
    /// a waiting receiver, the queue lock released.
    IpcRecvExit = 1,
    /// `AddressSpace::unmap_range` emptied a mapping's record and is about
    /// to reap it, the space's locks released.
    UnmapBeforeReap = 2,
}

#[cfg(not(feature = "selftest"))]
#[inline(always)]
pub fn pause(_: Point) {}

/// Inside a system call: the thread may move to another CPU here, if interrupts are on.
#[cfg(not(feature = "selftest"))]
#[inline(always)]
pub fn moved() {}

#[cfg(feature = "selftest")]
pub use imp::*;

#[cfg(feature = "selftest")]
mod imp {
    use super::Point;
    use core::sync::atomic::{AtomicU64, AtomicU8, Ordering};

    const IDLE: u8 = 0;
    const ARMED: u8 = 1;
    const PAUSED: u8 = 2;

    static STATE: AtomicU8 = AtomicU8::new(IDLE);
    static POINT: AtomicU64 = AtomicU64::new(0);
    static THREAD: AtomicU64 = AtomicU64::new(0);

    /// Stop the calling thread at `p` the next time it gets there (once).
    pub fn arm_me(p: Point) {
        POINT.store(p as u64, Ordering::Relaxed);
        THREAD.store(crate::sched::current_id(), Ordering::Relaxed);
        STATE.store(ARMED, Ordering::Release);
    }

    /// The armed thread is at `p`: wait until `release`.
    pub fn pause(p: Point) {
        if STATE.load(Ordering::Acquire) != ARMED
            || POINT.load(Ordering::Relaxed) != p as u64
            || THREAD.load(Ordering::Relaxed) != crate::sched::current_id()
        {
            return;
        }
        if STATE.compare_exchange(ARMED, PAUSED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            while STATE.load(Ordering::Acquire) == PAUSED {
                crate::sched::yield_now();
            }
        }
    }

    /// Wait up to `ms` for the armed thread to reach its point.
    pub fn wait_paused(ms: u64) -> bool {
        for _ in 0..ms {
            if STATE.load(Ordering::Acquire) == PAUSED {
                return true;
            }
            crate::sched::sleep_ms(1);
        }
        STATE.load(Ordering::Acquire) == PAUSED
    }

    /// Let a paused thread go on, or disarm one that never got there.
    pub fn release() {
        STATE.store(IDLE, Ordering::Release);
    }

    /// The process whose thread `moved` moves (0 = none), the mask that it leaves behind, and how often it has moved one.
    static MOVES: AtomicU64 = AtomicU64::new(0);
    static BEHIND: AtomicU64 = AtomicU64::new(0);
    static COUNT: AtomicU64 = AtomicU64::new(0);

    /// From now on the threads of `process` move to another CPU wherever `moved` lets them, and a program that has given
    /// up `mask` takes over the one that they leave. 0 for none. Returns how often it has happened since the last time.
    pub fn move_threads(process: u64, mask: u64) -> u64 {
        MOVES.store(0, Ordering::SeqCst);
        BEHIND.store(mask, Ordering::SeqCst);
        let count = COUNT.swap(0, Ordering::SeqCst);
        MOVES.store(process, Ordering::SeqCst);
        count
    }

    /// Inside a system call: the thread may move to another CPU here, if interrupts are on.
    pub fn moved() {
        let process = MOVES.load(Ordering::SeqCst);
        if process == 0 || !crate::arch::interrupts_enabled() || crate::sched::current_process().is_none_or(|p| p.id != process) {
            return;
        }
        let from = crate::arch::cpu_index();
        crate::sched::stay_on(from);
        crate::process::test_given_up(from, BEHIND.load(Ordering::SeqCst));
        crate::sched::stay_on((from + 1) % crate::arch::smp::online_count());
        crate::sched::roam();
        COUNT.fetch_add(1, Ordering::SeqCst);
    }
}
