// SPDX-License-Identifier: MIT OR Apache-2.0
//! `test=core_threads_speed`: what each way to use the threads of a core costs on this computer (DOS-267, ADR-0075).
//!
//! All in one boot. Only worth something on a real computer, or with KVM and CPUs that
//! are pinned like the real ones.
//!
//! - `program`: one program with as many threads as there are CPUs, as when something is built or a picture drawn.
//! - `programs`: as many programs with one thread each.
//! - `calls`: a program that asks another one, over and over, while the rest of the computer has nothing to do.
//!
//! And what the protections of the kernel cost (ADR-0076, DOS-304): an empty system call, and `calls`, with and without each.

use super::line;
use crate::arch::smp;
use crate::cpu::Threads;
use crate::sched;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// `Guard` is left out: programs that need no guard are as fast as with `Shared`, and the others as with `Apart`.
const MODES: [(&str, Threads); 3] = [("one", Threads::One), ("apart", Threads::Apart), ("shared", Threads::Shared)];
const REPEATS: usize = 3;
/// One measurement.
const MS: u64 = 400;
/// Words that each thread works with: 16 KiB, so that two of them fill the L1 cache of most cores.
const WORDS: usize = 2048;

static GO: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static ROUNDS: AtomicU64 = AtomicU64::new(0);

/// What a thread does. How much a second thread adds depends on how much of the core the first one leaves unused, so one kind of work says
/// little: `chain` leaves nearly all of it, `lanes` hardly any, and most programs are more like `sort`.
#[derive(Clone, Copy)]
enum Work {
    /// Each step waits for the one before. The most that a second thread can ever add.
    Chain,
    /// Eight sums that do not wait for each other, as in checksums and pictures.
    Lanes,
    /// Sorts numbers: branches that cannot be guessed, and reads and writes all over the cache.
    Sort,
}

fn round(work: Work, words: &mut [u64], x: &mut u64) {
    match work {
        Work::Chain => {
            for w in words {
                *x = (*x ^ *w).rotate_left(23).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                *w = *x;
            }
        }
        Work::Lanes => {
            let mut lanes = [*x; 8];
            for eight in words.as_chunks_mut::<8>().0 {
                for (lane, w) in lanes.iter_mut().zip(eight) {
                    *lane = (*lane ^ *w).rotate_left(23).wrapping_add(*w << 1);
                    *w = *lane;
                }
            }
            *x = lanes.iter().fold(0, |sum, lane| sum ^ lane);
        }
        Work::Sort => {
            for w in &mut *words {
                *x ^= *x << 13;
                *x ^= *x >> 7;
                *x ^= *x << 17;
                *w = *x;
            }
            words.sort_unstable();
        }
    }
}

fn work(work: Work) {
    let mut words = alloc::vec![1u64; WORDS];
    while !GO.load(Ordering::Acquire) {
        sched::yield_now();
    }
    let (mut x, mut rounds) = (1u64, 0);
    while !STOP.load(Ordering::Relaxed) {
        round(work, &mut words, &mut x);
        core::hint::black_box(&mut words);
        rounds += 1;
    }
    core::hint::black_box(x);
    ROUNDS.fetch_add(rounds, Ordering::Relaxed);
}

/// Rounds per second of all threads together.
fn compute(kind: Work, how: Threads, together: bool, cpus: usize) -> Option<u64> {
    if !sched::set_sharing(how) {
        return None;
    }
    GO.store(false, Ordering::Release);
    STOP.store(false, Ordering::Relaxed);
    ROUNDS.store(0, Ordering::Relaxed);
    let threads = sched::list().len();
    for i in 0..cpus {
        let group = if together { 1 } else { i as u32 + 1 };
        let body = move || {
            sched::join_test_group(group, true);
            work(kind);
        };
        sched::spawn("core-speed", body).ok()?;
    }
    sched::sleep_ms(30);
    let start = crate::arch::monotonic_ns();
    GO.store(true, Ordering::Release);
    sched::sleep_ms(MS);
    STOP.store(true, Ordering::Relaxed);
    let ms = (crate::arch::monotonic_ns() - start) / 1_000_000;
    sched::wait_threads(threads, 5000).then(|| ROUNDS.load(Ordering::Relaxed) * 1000 / ms.max(1))
}

fn report(what: &str, kind: &str, runs: &mut [[u64; REPEATS]; 3]) {
    let middle = runs.each_mut().map(|r| {
        r.sort_unstable();
        r[REPEATS / 2]
    });
    let percent = middle.map(|n| n.saturating_mul(100) / middle[2].max(1));
    // How far the runs of one way are from each other, at most: the numbers are worth no more than that.
    let spread = runs.iter().map(|r| (r[REPEATS - 1] - r[0]) * 100 / r[REPEATS / 2].max(1)).max().unwrap_or(0);
    line(format_args!(
        "core_threads_speed {what} {kind}: one {}%, apart {}%, shared 100% ({} rounds/s, spread {spread}%)",
        percent[0], percent[1], middle[2]
    ));
}

/// What a program loses that calls the kernel after each piece of work: its own branches must be learned anew after the barrier, which an
/// empty call does not show. The same numbers are sorted each time, so that there is something to learn. In nanoseconds for one piece,
/// without and with the guard.
fn work_between_calls() {
    let mut numbers = alloc::vec![0u64; WORDS];
    let mut x = 1u64;
    for w in &mut numbers {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *w = x;
    }
    let mut words = numbers.clone();
    for size in [64, 256, 1024, WORDS] {
        let mut best = [u64::MAX; 2];
        for _ in 0..REPEATS {
            for (guarded, best) in best.iter_mut().enumerate() {
                let start = crate::arch::monotonic_ns();
                let mut pieces = 0;
                while crate::arch::monotonic_ns() - start < 50_000_000 {
                    for _ in 0..8 {
                        words[..size].copy_from_slice(&numbers[..size]);
                        words[..size].sort_unstable();
                        core::hint::black_box(&mut words);
                        if guarded == 1 {
                            smp::test_guarded_call();
                        }
                    }
                    pieces += 8;
                }
                *best = (*best).min((crate::arch::monotonic_ns() - start) / pieces);
            }
        }
        line(format_args!("protection_speed work between calls: {} ns without, {} ns guarded", best[0], best[1]));
    }
}

/// What the kernel's protection against Spectre v2 at each entry (IBRS) and the clearing of buffers (`VERW`) cost, where this CPU has them.
fn protections() -> bool {
    use crate::arch::{Buffers, KernelBranches, cpu};
    use crate::cpu::Branches;
    let security = crate::arch::security();
    let guarded = security.branches == KernelBranches::EachEntry;
    let verw = security.buffers == Buffers::Cleared;
    line(format_args!(
        "protection_speed kernel_branches={:?} buffers={:?} microcode={:#x} barrier={:?}",
        security.branches, security.buffers, cpu::microcode(), smp::ibpb_cost()
    ));
    line(format_args!("cpu_clock steady={} behind={} lfence_before_now={:?}", cpu::has_invariant_tsc(), crate::arch::cores_behind(), cpu::lfence_state()));
    let chosen = smp::branches();
    let mut done = true;
    for repeat in 1..=2 {
        for (name, who, clear) in [
            ("neither", Branches::Off, false), ("branches", Branches::All, false), ("verw", Branches::Off, true), ("both", Branches::All, true),
        ] {
            if who == Branches::All && !guarded || clear && !verw {
                continue;
            }
            done &= smp::set_branches(who);
            smp::test_clearing(clear);
            let call = crate::usertest::syscall_tsc();
            let same = crate::usertest::ipc_roundtrip_us(0, 0);
            let other = if smp::online_count() > 1 { crate::usertest::ipc_roundtrip_us(0, 1) } else { None };
            line(format_args!("protection_speed {repeat} {name}: empty call {call:?} cycles, calls (mean, best us): same CPU {same:?}, next CPU {other:?}"));
            done &= call.is_some() && same.is_some();
        }
    }
    if guarded {
        work_between_calls();
    }
    smp::test_clearing(true);
    done & smp::set_branches(chosen)
}

/// Whether nothing failed. A computer without such cores has only the protections of the kernel to measure.
pub fn run() -> bool {
    // Last, so that the photograph of the screen has them.
    threads() & protections()
}

fn threads() -> bool {
    let chosen = sched::sharing();
    let cpus = smp::online_count();
    let first: alloc::vec::Vec<usize> = (0..cpus).filter(|&cpu| smp::siblings(cpu) & ((1 << cpu) - 1) == 0).collect();
    let Some(second) = (0..cpus).find(|cpu| !first.contains(cpu)) else {
        line(format_args!("core_threads_speed: nothing to measure, no core has two threads"));
        return true;
    };
    line(format_args!("core_threads_speed cores={} threads={cpus}", first.len()));
    let mut done = true;
    for (what, together) in [("program", true), ("programs", false)] {
        for (name, kind) in [("chain", Work::Chain), ("lanes", Work::Lanes), ("sort", Work::Sort)] {
            let mut runs = [[0; REPEATS]; 3];
            // In turn, so that a computer that gets warm is as unfair to each.
            for repeat in 0..REPEATS {
                for (mode, runs) in runs.iter_mut().enumerate() {
                    match compute(kind, MODES[mode].1, together, cpus) {
                        Some(n) => runs[repeat] = n,
                        None => done = false,
                    }
                }
            }
            report(what, name, &mut runs);
        }
    }
    // The other program on another core, and on the other thread of the same one.
    let other = first.get(1).copied().unwrap_or(second);
    for (place, cpu) in [("other core", other), ("same core", smp::siblings(0).trailing_zeros() as usize)] {
        for (name, how) in &MODES[1..] {
            done &= sched::set_sharing(*how);
            match crate::usertest::ipc_roundtrip_us(0, cpu) {
                Some((mean, best)) => line(format_args!("core_threads_speed calls, {place}, {name}: mean {mean} us, best {best} us")),
                None => done = false,
            }
        }
    }
    done & sched::set_sharing(chosen)
}
