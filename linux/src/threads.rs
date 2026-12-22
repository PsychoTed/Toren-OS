// SPDX-License-Identifier: MIT OR Apache-2.0

//! Threads: what each has of its own, the call it is waiting in, and `futex`.
//!
//! The library never blocks. A call that has to wait ends with [`Outcome::Wait`] and leaves the
//! registers alone; the host makes the same call again when [`Process::can_continue`] says so. What the
//! call has done so far is kept in [`Call`].

use crate::calls::{Reply, int};
use crate::memory::check_user;
use crate::signal_calls::Alarm;
use crate::signals::{Info, Own};
use crate::{Clock, Errno, Host, Outcome, Process, Registers, Source};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// `clone` for a thread, as every C library does it. Fewer flags would share only some things.
const THREAD: u32 = raw::CLONE_VM
    | raw::CLONE_FS
    | raw::CLONE_FILES
    | raw::CLONE_SIGHAND
    | raw::CLONE_THREAD
    | raw::CLONE_SYSVSEM;
const THREAD_OPTIONS: u32 = raw::CLONE_SETTLS
    | raw::CLONE_PARENT_SETTID
    | raw::CLONE_CHILD_SETTID
    | raw::CLONE_CHILD_CLEARTID
    | raw::CLONE_DETACHED;
/// Locks that a thread may hold when it ends (Linux: `ROBUST_LIST_LIMIT`).
const MAX_ROBUST: u32 = 2048;
const EVERY_BIT: u32 = raw::FUTEX_BITSET_MATCH_ANY;

/// What a thread does not share with the others.
#[derive(Clone, Debug)]
pub struct Thread {
    /// The host's name for it. Stays the same when `execve` or `vfork` changes the number.
    pub key: u32,
    /// Its number (`gettid`). The first thread has the number of the program.
    pub number: u32,
    /// While it is not the current thread; else it is in `Process::signals`.
    pub own: Own,
    pub fs_base: u64,
    /// Number, error code and address of the last exception.
    pub trap: [u64; 3],
    /// Short name (`prctl`), padded with zeroes.
    pub name: [u8; 16],
    /// Set to 0 when the thread ends, for those who wait for that. 0 for nowhere.
    pub clear: u64,
    /// The list of locks to release when the thread ends, 0 for none.
    pub robust: u64,
    /// The call that has not ended yet.
    pub call: Option<Call>,
}

/// What a call remembers while it waits.
#[derive(Clone, Debug, Default)]
pub struct Call {
    pub sources: Vec<Source>,
    /// When the wait is over; `None` before it has started.
    pub deadline: Option<u64>,
    /// It has returned [`Outcome::Wait`].
    pub waits: bool,
    /// Bytes that it has transferred, and how many of them the repeated call still has to pass over.
    pub done: u64,
    pub skip: u64,
    /// It has set the signal mask that is only for the wait.
    pub masked: bool,
    /// Signals that it waits for although they are blocked.
    pub signals: u64,
    pub futex: Option<Futex>,
}

/// A place in the queue of those that wait for a `futex`.
#[derive(Clone, Copy, Debug)]
pub struct Futex {
    address: u64,
    bits: u32,
    /// Lower ones are woken first.
    order: u64,
    woken: bool,
}

impl Thread {
    pub fn new(number: u32, name: [u8; 16]) -> Thread {
        Thread {
            key: number,
            number,
            own: Own::new(),
            fs_base: 0,
            trap: [0; 3],
            name,
            clear: 0,
            robust: 0,
            call: None,
        }
    }

    fn is_queued(&self, address: u64, bits: u32) -> Option<u64> {
        let futex = self.call.as_ref()?.futex?;
        let found = futex.address == address && futex.bits & bits != 0 && !futex.woken;
        found.then_some(futex.order)
    }

    fn is_woken(&self) -> bool {
        let futex = self.call.as_ref().and_then(|call| call.futex);
        futex.is_some_and(|futex| futex.woken)
    }
}

impl Process {
    /// The host's name for the current thread: the one that the last call was about. After
    /// [`Process::load`] and in a new process it is the only one.
    pub fn thread(&self) -> u32 {
        self.thread.key
    }

    /// Make `key` the current thread. False when there is no such thread now: it has ended, or its
    /// program lends its memory to a child (`vfork`) and goes on later.
    pub(crate) fn select(&mut self, key: u32) -> bool {
        if self.thread.key == key {
            return true;
        }
        let Some(mut thread) = self.threads.remove(&key) else {
            return false;
        };
        // The current thread's signals are kept with those of the program.
        core::mem::swap(&mut self.signals.own, &mut thread.own);
        let mut before = core::mem::replace(&mut self.thread, thread);
        core::mem::swap(&mut before.own, &mut self.thread.own);
        self.threads.insert(before.key, before);
        true
    }

    /// What the current call remembers.
    pub(crate) fn call(&mut self) -> &mut Call {
        self.thread.call.get_or_insert_default()
    }

    /// The end of a wait of this length (nanoseconds) that the current call makes. Stays the same when
    /// the call is repeated.
    pub(crate) fn deadline(&mut self, host: &mut impl Host, time: u64) -> u64 {
        if let Some(deadline) = self.call().deadline {
            return deadline;
        }
        let deadline = host.now(Clock::Monotonic).saturating_add(time);
        self.call().deadline = Some(deadline);
        deadline
    }

    fn other(&self, key: u32) -> Option<(&Thread, &Own)> {
        if self.thread.key == key {
            Some((&self.thread, &self.signals.own))
        } else {
            self.threads.get(&key).map(|thread| (thread, &thread.own))
        }
    }

    /// Whether a thread that is running has to be stopped for a signal, with
    /// [`Process::interrupt`]. The host asks after every call, for all threads.
    pub fn must_stop(&self, key: u32) -> bool {
        self.other(key)
            .is_some_and(|(_, own)| self.signals.interrupts(own))
    }

    /// Whether a thread that got [`Outcome::Wait`] can go on. The host repeats its call then.
    pub fn can_continue(&self, host: &mut impl Host, key: u32) -> bool {
        let Some((thread, own)) = self.other(key) else {
            return false;
        };
        let Some(call) = thread.call.as_ref().filter(|call| call.waits) else {
            return true;
        };
        self.signals.interrupts(own)
            || self.signals.waiting(own) & call.signals != 0
            || thread.is_woken()
            || call.sources.iter().any(|source| host.is_ready(*source))
            || call
                .deadline
                .is_some_and(|deadline| host.now(Clock::Monotonic) >= deadline)
    }

    /// When a thread that waits can go on although nothing happens; `u64::MAX` for never.
    pub fn wakes_at(&self, key: u32) -> u64 {
        self.other(key)
            .and_then(|(thread, _)| thread.call.as_ref()?.deadline)
            .unwrap_or(u64::MAX)
    }

    /// `clone` with `CLONE_THREAD`. The registers are those of the program that asked.
    pub(crate) fn new_thread(&mut self, host: &mut impl Host, r: &Registers) -> Reply {
        let flags = int(r.rdi);
        // The signal number in the lowest bits means nothing for threads.
        if flags & THREAD != THREAD || flags & !(THREAD | THREAD_OPTIONS | raw::CSIGNAL) != 0 {
            return Err(Errno::EINVAL);
        }
        let has = |flag: u32| flags & flag != 0;
        let fs_base = if has(raw::CLONE_SETTLS) {
            r.r8
        } else {
            self.thread.fs_base
        };
        if fs_base >= self.config.space.end {
            return Err(Errno::EPERM);
        }
        let registers = Registers {
            rax: 0,
            rsp: if r.rsi == 0 { r.rsp } else { r.rsi },
            ..*r
        };
        let number = host
            .new_thread(&registers, fs_base)
            .map_err(|_| Errno::EAGAIN)?;
        let mut thread = Thread::new(number, self.thread.name);
        thread.own = self.signals.own.for_new_thread();
        thread.fs_base = fs_base;
        if has(raw::CLONE_CHILD_CLEARTID) {
            thread.clear = r.r10;
        }
        self.threads.insert(number, thread);
        for (flag, addr) in [
            (raw::CLONE_PARENT_SETTID, r.rdx),
            (raw::CLONE_CHILD_SETTID, r.r10),
        ] {
            if has(flag) {
                // As on Linux, a bad address is the program's problem.
                let _ = self.memory.write(host, addr, &number.to_le_bytes());
            }
        }
        Ok(number.into())
    }

    /// `exit`: only this thread ends, unless it is the last.
    pub(crate) fn exit_thread(&mut self, host: &mut impl Host, status: u8) -> Outcome {
        if self.thread.number == self.config.pid {
            self.first_status = Some(status);
        }
        self.release_locks(host);
        if self.thread.clear != 0 {
            let _ = self.memory.write(host, self.thread.clear, &[0; 4]);
            self.wake(self.thread.clear, 1, EVERY_BIT);
        }
        let Some(next) = self.threads.keys().next().copied() else {
            return Outcome::Exit(self.first_status.unwrap_or(status));
        };
        let ended = self.thread.key;
        self.select(next);
        self.threads.remove(&ended);
        Outcome::EndThread
    }

    /// Mark the locks that the thread still holds (`set_robust_list`), and wake one that waits for
    /// each. The list is the program's, and anything can be in it.
    fn release_locks(&mut self, host: &mut impl Host) {
        let head = self.thread.robust;
        if head == 0 {
            return;
        }
        // The first entry, the distance from an entry to its lock, and one that is being changed.
        let Ok(list) = self.get::<24>(host, head) else {
            return;
        };
        let [first, distance, pending] = crate::layout::words(&list).unwrap_or_default();
        let mut entry = first;
        for _ in 0..MAX_ROBUST {
            // The lowest bit is for another kind of lock (priority inheritance).
            let at = entry & !1;
            if at == head || at == 0 {
                break;
            }
            let next = self.get::<8>(host, at).map(u64::from_le_bytes);
            if at != pending & !1 {
                self.release_lock(host, at.wrapping_add(distance));
            }
            let Ok(next) = next else {
                break;
            };
            entry = next;
        }
        if pending & !1 != 0 {
            self.release_lock(host, (pending & !1).wrapping_add(distance));
        }
    }

    fn release_lock(&mut self, host: &mut impl Host, lock: u64) {
        let Ok(value) = self.get::<4>(host, lock).map(u32::from_le_bytes) else {
            return;
        };
        if value & raw::FUTEX_TID_MASK != self.thread.number {
            return;
        }
        let value = value & raw::FUTEX_WAITERS | raw::FUTEX_OWNER_DIED;
        let _ = self.memory.write(host, lock, &value.to_le_bytes());
        // Also when nobody seems to wait: somebody may just have said so.
        self.wake(lock, 1, EVERY_BIT);
    }

    /// Wake up to `count` threads that wait at `address`, the first come first. Returns how many.
    fn wake(&mut self, address: u64, count: u32, bits: u32) -> u64 {
        self.take_waiting(address, count, bits, |futex, _| futex.woken = true)
    }

    /// Call `change` for the first `count`, with a number for the end of a queue.
    fn take_waiting(
        &mut self,
        address: u64,
        count: u32,
        bits: u32,
        change: impl Fn(&mut Futex, u64),
    ) -> u64 {
        let mut found: Vec<(u64, u32)> = self
            .threads
            .iter()
            .filter_map(|(key, thread)| Some((thread.is_queued(address, bits)?, *key)))
            .collect();
        found.sort_unstable();
        found.truncate(count as usize);
        for (_, key) in &found {
            let thread = self.threads.get_mut(key);
            let futex = thread.and_then(|thread| thread.call.as_mut()?.futex.as_mut());
            if let Some(futex) = futex {
                self.futexes = self.futexes.saturating_add(1);
                change(futex, self.futexes);
            }
        }
        found.len() as u64
    }

    pub(crate) fn futex(&mut self, host: &mut impl Host, r: &Registers) -> Reply {
        let (addr, op, value, time) = (r.rdi, int(r.rsi), int(r.rdx), r.r10);
        let (second, third) = (r.r8, int(r.r9));
        let command = op & !(raw::FUTEX_PRIVATE_FLAG | raw::FUTEX_CLOCK_REALTIME);
        if !addr.is_multiple_of(4) {
            return Err(Errno::EINVAL);
        }
        check_user(addr, 4)?;
        // A count that is not positive wakes one.
        let count = (value as i32).max(1) as u32;
        match command {
            raw::FUTEX_WAKE => Ok(self.wake(addr, count, EVERY_BIT)),
            raw::FUTEX_WAKE_BITSET | raw::FUTEX_WAIT_BITSET if third == 0 => Err(Errno::EINVAL),
            raw::FUTEX_WAKE_BITSET => Ok(self.wake(addr, count, third)),
            raw::FUTEX_WAIT => self.futex_wait(host, op, [addr, time], value, EVERY_BIT),
            raw::FUTEX_WAIT_BITSET => self.futex_wait(host, op, [addr, time], value, third),
            raw::FUTEX_REQUEUE | raw::FUTEX_CMP_REQUEUE => {
                // How many to move, in the place of the time.
                let moves = int(time);
                if !second.is_multiple_of(4) || (value as i32) < 0 || (moves as i32) < 0 {
                    return Err(Errno::EINVAL);
                }
                if command == raw::FUTEX_CMP_REQUEUE
                    && u32::from_le_bytes(self.get(host, addr)?) != third
                {
                    return Err(Errno::EAGAIN);
                }
                let woken = self.wake(addr, value, EVERY_BIT);
                let moved = self.take_waiting(addr, moves, EVERY_BIT, |futex, last| {
                    futex.address = second;
                    futex.order = last;
                });
                // The older of the two calls does not count those that moved.
                Ok(if command == raw::FUTEX_REQUEUE {
                    woken
                } else {
                    woken.saturating_add(moved)
                })
            }
            _ => Err(Errno::ENOSYS),
        }
    }

    fn futex_wait(
        &mut self,
        host: &mut impl Host,
        op: u32,
        [address, time]: [u64; 2],
        value: u32,
        bits: u32,
    ) -> Reply {
        if self.call().futex.is_none() {
            let time = self.duration(host, time)?;
            if u32::from_le_bytes(self.get(host, address)?) != value {
                return Err(Errno::EAGAIN);
            }
            let clock = if op & raw::FUTEX_CLOCK_REALTIME != 0 {
                Clock::Real
            } else {
                Clock::Monotonic
            };
            // A length for the first, a time on the clock for the second.
            let command = op & !(raw::FUTEX_PRIVATE_FLAG | raw::FUTEX_CLOCK_REALTIME);
            let deadline = if command == raw::FUTEX_WAIT {
                host.now(Clock::Monotonic).saturating_add(time)
            } else {
                Self::monotonic(host, clock, time)
            };
            self.futexes = self.futexes.saturating_add(1);
            let futex = Futex {
                address,
                bits,
                order: self.futexes,
                woken: false,
            };
            let call = self.call();
            call.futex = Some(futex);
            call.deadline = Some(deadline);
        }
        if self.thread.is_woken() {
            return Ok(0);
        }
        let deadline = self.deadline(host, 0);
        self.wait(host, &[], deadline)?;
        Err(Errno::ETIMEDOUT)
    }

    /// Send a signal to one of the threads. `None` if none has that number.
    pub(crate) fn send_to_thread(&mut self, number: u32, info: Info) -> Option<Result<(), Errno>> {
        if self.thread.number == number {
            return Some(self.signals.send_to_current(info));
        }
        let mut threads = self.threads.values_mut();
        let thread = threads.find(|thread| thread.number == number)?;
        Some(self.signals.send_to(&mut thread.own, info))
    }

    /// The signals that the first thread blocks: they decide whether one that the program ignores is
    /// kept.
    fn first_mask(&self) -> u64 {
        let mut others = self.threads.values();
        let first = others.find(|thread| thread.number == self.config.pid);
        first.map_or(self.signals.mask(), |thread| thread.own.mask())
    }

    /// Send the program a signal. Any thread that does not block it can take it.
    pub(crate) fn send_to_program(&mut self, info: Info) -> Result<(), Errno> {
        self.signals.send(info, self.first_mask())
    }

    pub(crate) fn has_thread(&self, number: u32) -> bool {
        let mut others = self.threads.values();
        self.thread.number == number || others.any(|thread| thread.number == number)
    }

    /// `execve` keeps only this thread, as the program's first.
    pub(crate) fn end_other_threads(&mut self, host: &mut impl Host) {
        if !self.threads.is_empty() {
            self.threads.clear();
            host.end_other_threads();
        }
        self.thread.number = self.config.pid;
        self.thread.clear = 0;
        self.thread.robust = 0;
        self.first_status = None;
    }

    /// Something can have happened outside: the time of [`Host::interrupt_at`], or a signal from
    /// another program. The host calls this, and then asks [`Process::must_stop`] for the threads that
    /// run and [`Process::can_continue`] for those that wait.
    pub fn look(&mut self, host: &mut impl Host) {
        self.collect(host);
    }

    /// Only the current thread goes along to a child.
    pub(crate) fn alone(&mut self, number: u32) {
        self.threads.clear();
        self.thread.key = number;
        self.thread.number = number;
        self.thread.clear = 0;
        self.thread.robust = 0;
        self.thread.call = None;
        self.first_status = None;
        self.alarm = Alarm::OFF;
    }
}
