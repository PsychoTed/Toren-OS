// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calls that only the thread which makes them has to do with. Programs make them all the time, and a host with one lock
//! around the [`Process`] can answer them without it: everything they need is in a [`Quick`], and in memory that the host
//! knows to stay ([`Process::steady`]).
//!
//! To the other threads such a call looks as if the thread had not left the program. So the host still has to stop the
//! thread as it would there, and see to it that no signal is forgotten: whoever has the lock first says that a signal waits
//! ([`Process::has_signal`]) and then looks at the mask ([`Process::must_stop`]). A thread that has changed its mask looks
//! whether one waits after that. So at least one of the two notices.

use crate::Process;
use crate::memory::Range;
use crate::process::Registers;
use crate::signals::{Mask, SIGNAL_SET, changed_mask};
use crate::small_calls::usage;
use linux_raw_sys::general as raw;

/// The program's memory, as far as the thread can use it without the lock. Both do nothing and return `None` if some of it
/// is not such memory.
pub trait SteadyMemory {
    fn read(&mut self, addr: u64) -> Option<u64>;
    fn write(&mut self, addr: u64, data: &[u8]) -> Option<()>;
    fn now(&mut self) -> u64;
}

/// What the quick calls of a thread need. It is right until the thread makes another call.
#[derive(Debug)]
pub struct Quick {
    mask: Mask,
    started: u64,
}

/// What came of a quick call, which cannot fail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Done {
    Nothing,
    /// The mask is another one: a signal that waited may have to be delivered now.
    Mask,
    /// The thread wants others to run first.
    Yield,
}

/// The program's memory that such a call uses, 0 for none. `None` for all other calls.
pub fn quick_memory(registers: &Registers) -> Option<[u64; 2]> {
    let Registers { rsi, rdx, .. } = *registers;
    match registers.rax as u32 {
        raw::__NR_rt_sigprocmask => Some([rsi, rdx]),
        raw::__NR_getrusage => Some([rsi, 0]),
        raw::__NR_sched_yield => Some([0; 2]),
        _ => None,
    }
}

impl Quick {
    /// Make the call. `None` if it has to be made the ordinary way, and nothing has happened then.
    pub fn answer(
        &self,
        memory: &mut impl SteadyMemory,
        registers: &mut Registers,
    ) -> Option<Done> {
        let Registers { rdi, rsi, rdx, .. } = *registers;
        let done = match registers.rax as u32 {
            raw::__NR_rt_sigprocmask => {
                if registers.r10 != SIGNAL_SET {
                    return None;
                }
                let before = self.mask.get();
                let new = match rsi {
                    0 => None,
                    set => Some(changed_mask(before, rdi as u32, memory.read(set)?)?),
                };
                if rdx != 0 {
                    memory.write(rdx, &before.to_le_bytes())?;
                }
                match new {
                    Some(new) if new != before => {
                        self.mask.set(new);
                        Done::Mask
                    }
                    _ => Done::Nothing,
                }
            }
            raw::__NR_getrusage => {
                let time = memory.now().saturating_sub(self.started);
                memory.write(rsi, &usage(rdi as i32, time)?)?;
                Done::Nothing
            }
            raw::__NR_sched_yield => Done::Yield,
            _ => return None,
        };
        registers.rax = 0;
        Some(done)
    }

    /// Whether it is still what [`Process::quick`] would make for this thread.
    fn is_for(&self, mask: &Mask, started: u64) -> bool {
        self.mask.is_same(mask) && self.started == started
    }
}

impl Process {
    /// Bring `quick` up to date for the current thread, before it goes on in the program. `None` if all its calls have to be
    /// made the ordinary way: because a filter wants to see them, or because it runs in the memory of another program, with
    /// the calls of its own.
    pub fn keep_quick(&self, quick: &mut Option<Quick>) {
        if !self.thread.filters.is_empty() || self.parent.is_some() || self.locks_at_start {
            *quick = None;
            return;
        }
        let mask = self.signals.own.shared_mask();
        if !quick
            .as_ref()
            .is_some_and(|quick| quick.is_for(mask, self.started))
        {
            *quick = Some(Quick {
                mask: mask.share(),
                started: self.started,
            });
        }
    }

    /// The memory around `addr` that the program has for itself, that is there, and that stays there until the host is asked
    /// to change it. The second one says whether it can write there.
    pub fn steady(&self, addr: u64) -> Option<(Range, bool)> {
        self.memory.steady(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_calls::tests::start;
    use crate::host::testing::{self, TestHost};
    use crate::memory::PAGE;
    use crate::{Clock, Host, Outcome};
    use alloc::vec::Vec;
    use proptest::prelude::*;

    const HERE: u64 = 0x10_0000;

    /// Uses memory as a host may: only what [`Process::steady`] says.
    struct Steady<'a>(&'a Process, &'a mut TestHost);

    impl Steady<'_> {
        fn has(&self, addr: u64, len: u64, to_write: bool) -> Option<()> {
            let (range, writable) = self.0.steady(addr)?;
            let is_inside = range.contains(&addr) && range.end.checked_sub(addr)? >= len;
            (is_inside && (writable || !to_write)).then_some(())
        }
    }

    impl SteadyMemory for Steady<'_> {
        fn read(&mut self, addr: u64) -> Option<u64> {
            self.has(addr, 8, false)?;
            let mut bytes = [0; 8];
            self.1.read_memory(addr, &mut bytes).ok()?;
            Some(u64::from_le_bytes(bytes))
        }

        fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
            self.has(addr, data.len() as u64, true)?;
            self.1.write_memory(addr, data).ok()
        }

        fn now(&mut self) -> u64 {
            self.1.now(Clock::Monotonic)
        }
    }

    fn call(number: u32, [rdi, rsi, rdx, r10]: [u64; 4]) -> Registers {
        Registers {
            rax: number.into(),
            rdi,
            rsi,
            rdx,
            r10,
            ..Registers::default()
        }
    }

    /// Two pages to write and one to read, with something in each.
    fn prepare(host: &mut TestHost) -> Process {
        let mut p = start(host);
        let flags = raw::MAP_PRIVATE | raw::MAP_ANONYMOUS | raw::MAP_FIXED;
        let mut map = Registers {
            r8: u64::MAX,
            ..call(raw::__NR_mmap, [HERE, 3 * PAGE, 3, flags.into()])
        };
        testing::syscall(&mut p, host, &mut map);
        assert_eq!(map.rax, HERE);
        for i in 0..3 {
            let set = 0x1234_5678_9abc_def0_u64.rotate_left(i * 5);
            let at = HERE + u64::from(i) * PAGE + 8;
            p.memory.write(host, at, &set.to_le_bytes()).unwrap();
        }
        let mut protect = call(raw::__NR_mprotect, [HERE + 2 * PAGE, PAGE, 1, 0]);
        testing::syscall(&mut p, host, &mut protect);
        assert_eq!(protect.rax, 0);
        p
    }

    fn contents(p: &Process, host: &mut TestHost) -> Vec<u8> {
        let mut all = alloc::vec![0; 3 * PAGE as usize];
        p.memory.read(host, HERE, &mut all).unwrap();
        all
    }

    fn address() -> impl Strategy<Value = u64> {
        let offsets = prop_oneof![
            4 => 0..3 * PAGE,
            // Around the edges.
            2 => (1..4u64, 0..160u64).prop_map(|(page, before)| page * PAGE - before),
            2 => (0..3u64).prop_map(|page| page * PAGE + 8),
        ];
        prop_oneof![
            6 => offsets.prop_map(|offset| HERE + offset),
            2 => Just(0),
            1 => any::<u64>(),
        ]
    }

    fn quick_calls() -> impl Strategy<Value = (u32, [u64; 4])> {
        const NUMBERS: [u32; 5] = [
            raw::__NR_rt_sigprocmask,
            raw::__NR_rt_sigprocmask,
            raw::__NR_getrusage,
            raw::__NR_sched_yield,
            raw::__NR_getpid,
        ];
        let first = prop_oneof![8 => 0..4u64, 1 => Just(u64::MAX), 1 => any::<u64>()];
        let size = prop_oneof![9 => Just(8), 1 => 0..16u64];
        (
            prop::sample::select(&NUMBERS[..]),
            (first, address(), address(), size),
        )
            .prop_map(|(number, (a, b, c, d))| (number, [a, b, c, d]))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        /// A quick call answers and does what the ordinary one does, or nothing.
        #[test]
        fn quick_calls_are_like_the_others(calls in prop::collection::vec(quick_calls(), 1..16)) {
            let (mut host, mut other_host) = (TestHost::default(), TestHost::default());
            let mut p = prepare(&mut host);
            let mut other = prepare(&mut other_host);
            let mut quick = None;
            for (number, args) in calls {
                p.keep_quick(&mut quick);
                host.time += 1_234_567;
                other_host.time = host.time;
                let before = (p.signals.mask(), contents(&p, &mut host));
                let mut registers = call(number, args);
                let done = quick.as_ref().unwrap().answer(&mut Steady(&p, &mut host), &mut registers);
                let mut expected = call(number, args);
                let outcome = testing::syscall(&mut other, &mut other_host, &mut expected);
                prop_assert_eq!(outcome, Outcome::Continue);
                match done {
                    None => {
                        prop_assert_eq!(registers, call(number, args));
                        prop_assert_eq!(before, (p.signals.mask(), contents(&p, &mut host)));
                        testing::syscall(&mut p, &mut host, &mut registers);
                    }
                    Some(done) => {
                        prop_assert_eq!(done == Done::Mask, before.0 != p.signals.mask());
                        prop_assert!(quick_memory(&call(number, args)).is_some());
                    }
                }
                prop_assert_eq!(registers, expected);
                prop_assert_eq!(p.signals.mask(), other.signals.mask());
                prop_assert_eq!(contents(&p, &mut host), contents(&other, &mut other_host));
            }
        }
    }

    #[test]
    fn a_child_has_a_mask_of_its_own() {
        let mut host = TestHost::default();
        let p = prepare(&mut host);
        let mut quick = None;
        p.keep_quick(&mut quick);
        let copy = p.clone();
        let mut set = call(raw::__NR_rt_sigprocmask, [0, HERE + 8, 0, 8]);
        let done = quick
            .as_ref()
            .unwrap()
            .answer(&mut Steady(&p, &mut host), &mut set);
        assert_eq!((done, set.rax), (Some(Done::Mask), 0));
        assert_ne!(p.signals.mask(), 0);
        assert_eq!(copy.signals.mask(), 0);
        // The one for `p` is not the one for its copy.
        copy.keep_quick(&mut quick);
        let mut ask = call(raw::__NR_rt_sigprocmask, [0, 0, HERE, 8]);
        quick
            .unwrap()
            .answer(&mut Steady(&copy, &mut host), &mut ask);
        assert_eq!(contents(&copy, &mut host)[..8], [0; 8]);
    }

    #[test]
    fn a_filter_sees_every_call() {
        let mut host = TestHost::default();
        let mut p = prepare(&mut host);
        let mut quick = None;
        p.keep_quick(&mut quick);
        assert!(quick.is_some());
        // One instruction: allow.
        let filter = crate::bpf::Filter::new(&0x7fff_0000_0000_0006_u64.to_le_bytes());
        p.thread.filters = p.thread.filters.with(filter.unwrap()).unwrap();
        p.keep_quick(&mut quick);
        assert!(quick.is_none());
    }
}
