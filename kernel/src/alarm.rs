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

/// How late the ticks were in microseconds, on average and at most, and how many there were.
pub fn latency_us() -> (u64, u64, u64) {
    let [sum, most, count] = [0, 1, 2].map(|i| LATE[i].load(Relaxed));
    (sum / count.max(1) / 1000, most / 1000, count)
}
