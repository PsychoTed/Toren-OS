// SPDX-License-Identifier: MIT OR Apache-2.0
//! When this CPU's timer interrupts next (ADR-0018 RT4, DOS-326).
//!
//! Each CPU has one timer, set to one time at once: its next tick, or earlier if something here ends earlier: the wait of a thread that
//! went to sleep on this CPU, or a guest's own timer. The ticks share a CPU between threads and come every [`NS_PER_TICK`], also
//! on a CPU that has nothing to do. An interrupt between two of them only wakes who waits: whoever runs keeps its turn.
//!
//! **How many there can be.** A program chooses how long it sleeps, and the interrupt may hit another program. So two that are not ticks lie at
//! least [`GAP_NS`] apart on a CPU, whatever anybody asks for. What ends in between comes with the next one.
//!
//! All of it belongs to one CPU, which reads and writes it with interrupts off. So there is no lock, and the atomics are only for the compiler.

use crate::arch;
use crate::sync::MAX_CPUS;
use crate::time::NS_PER_TICK;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Linux lets a wait be so much longer as well, unless a program asks for less.
pub const GAP_NS: u64 = 50_000;

struct Timer {
    /// The next tick.
    tick: AtomicU64,
    /// What the hardware is set to: the tick or something before it.
    set: AtomicU64,
    /// The last interrupt that was not a tick.
    last: AtomicU64,
    /// A tick has come, and the scheduler has not seen it yet.
    ticked: AtomicBool,
}

static TIMERS: [Timer; MAX_CPUS] = [const {
    Timer { tick: AtomicU64::new(0), set: AtomicU64::new(0), last: AtomicU64::new(0), ticked: AtomicBool::new(false) }
}; MAX_CPUS];

/// How late the ticks were: all of it, the most, and how many. Only for information: an emulator without the processor's
/// help is noisy.
static LATE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// The same ticks, counted by how late they were: below 1 µs, below 2, below 4 and so on, the last with the rest. The average says little in a self-test
/// kernel, where some tests keep interrupts off for most of a second on purpose (#643).
#[cfg(feature = "selftest")]
static LATE_BY_US: [AtomicU64; 21] = [const { AtomicU64::new(0) }; 21];

fn mine() -> &'static Timer {
    debug_assert!(!arch::interrupts_enabled());
    &TIMERS[arch::cpu_index()]
}

fn set(timer: &Timer, at: u64, now: u64) {
    timer.set.store(at, Relaxed);
    arch::set_timer(at.saturating_sub(now));
}

/// This CPU's ticks begin.
pub fn start() {
    crate::sync::without_interrupts(|| {
        let (timer, now) = (mine(), arch::monotonic_ns());
        let tick = now + NS_PER_TICK;
        timer.tick.store(tick, Relaxed);
        set(timer, tick, now);
    });
}

/// The timer's interrupt has come. Sets it to the next tick, so that there always is one, whatever the scheduler does.
pub fn interrupt() {
    let (timer, now) = (mine(), arch::monotonic_ns());
    let mut tick = timer.tick.load(Relaxed);
    if now >= tick {
        for (sum, late) in LATE.iter().zip([now - tick, 0, 1]) {
            sum.fetch_add(late, Relaxed);
        }
        LATE[1].fetch_max(now - tick, Relaxed);
        #[cfg(feature = "selftest")]
        LATE_BY_US[group(now - tick)].fetch_add(1, Relaxed);
        // A whole number of ticks after the last, so that they neither drift nor pile up after a long stop.
        tick += ((now - tick) / NS_PER_TICK + 1) * NS_PER_TICK;
        timer.tick.store(tick, Relaxed);
        timer.ticked.store(true, Relaxed);
    } else if now >= timer.set.load(Relaxed) {
        timer.last.store(now, Relaxed);
    }
    set(timer, tick, now);
}

/// Whether a tick has come since the last question.
pub fn take_tick() -> bool {
    mine().ticked.swap(false, Relaxed)
}

/// This CPU's timer interrupts at `at` in `monotonic_ns`, or up to [`GAP_NS`] later. Only once, and any interrupt of the timer before it takes that back:
/// whoever needs it asks again.
pub fn at(at: u64) {
    let timer = mine();
    let at = at.max(timer.last.load(Relaxed) + GAP_NS);
    if at < timer.set.load(Relaxed) {
        set(timer, at, arch::monotonic_ns());
    }
}

/// Where a tick that was `late` nanoseconds late is counted in `LATE_BY_US`.
#[cfg(feature = "selftest")]
fn group(late: u64) -> usize {
    ((u64::BITS - (late / 1000).leading_zeros()) as usize).min(LATE_BY_US.len() - 1)
}

/// Half of the ticks and 99 in 100 of them were less late than this, in microseconds: a power of two.
#[cfg(feature = "selftest")]
pub fn most_below_us() -> [u64; 2] {
    let counts = LATE_BY_US.each_ref().map(|n| n.load(Relaxed));
    [50, 99].map(|percent| below(&counts, percent))
}

#[cfg(feature = "selftest")]
fn below(counts: &[u64], percent: u64) -> u64 {
    let (all, mut seen) = (counts.iter().sum::<u64>(), 0);
    let group = counts.iter().position(|n| {
        seen += n;
        seen * 100 >= all * percent
    });
    1 << group.unwrap_or(0)
}

#[cfg(feature = "selftest")]
pub fn test_groups() -> bool {
    [0, 999, 1_000, 2_000, 7_999, u64::MAX].map(group) == [0, 0, 1, 2, 3, 20] && below(&[0, 97, 1, 0, 2], 50) == 2 && below(&[0, 97, 1, 0, 2], 99) == 16
}

/// How late the ticks were in microseconds, on average and at most, and how many there were.
pub fn latency_us() -> (u64, u64, u64) {
    let [sum, most, count] = [0, 1, 2].map(|i| LATE[i].load(Relaxed));
    (sum / count.max(1) / 1000, most / 1000, count)
}
