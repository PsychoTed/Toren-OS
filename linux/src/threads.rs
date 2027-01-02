// SPDX-License-Identifier: MIT OR Apache-2.0

//! Threads: what each has of its own, the call it is waiting in, and `futex`.
//!
//! The library never blocks. A call that has to wait ends with [`Outcome::Wait`] and leaves the
//! registers alone; the host makes the same call again when [`Process::can_continue`] says so. What the
//! call has done so far is kept in [`Call`].

use crate::calls::{Reply, int};
use crate::memory::check_user;
use crate::seccomp::Filters;
use crate::signal_calls::Alarm;
use crate::signals::{Info, Own, cancelled};
use crate::timer_files::are_ready;
use crate::{
    Bases, Clock, ErrandId, Errno, Host, OpenFile, Outcome, Passed, Process, Processes, Registers,
    Source,
};
use alloc::boxed::Box;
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
    pub bases: Bases,
    /// Where its segment for 32-bit code begins, if it asked for one (`set_thread_area`).
    pub data32: Option<u32>,
    /// The instruction that reaches into a next page that was not executable, if that was the last one.
    pub crosses: Option<u64>,
    /// Where it was sent back to a page that another thread had just made its program's own, if that was its last fault.
    pub retried: Option<u64>,
    /// Number, error code and address of the last exception.
    pub trap: [u64; 3],
    /// Short name (`prctl`), padded with zeroes.
    pub name: [u8; 16],
    /// Set to 0 when the thread ends, for those who wait for that. 0 for nowhere.
    pub clear: u64,
    /// The list of locks to release when the thread ends, 0 for none.
    pub robust: u64,
    /// What decides about its system calls.
    pub filters: Filters,
    /// The call that has not ended yet.
    pub call: Option<Call>,
    /// The host has said that it sleeps ([`Process::set_sleeps`]).
    sleeps: bool,
}

/// What a call remembers while it waits.
#[derive(Clone, Debug, Default)]
pub struct Call {
    pub sources: Vec<Source>,
    /// When the wait is over; `None` before it has started.
    pub deadline: Option<u64>,
    /// It has returned [`Outcome::Wait`].
    pub waits: bool,
    /// The host may do its steps while other threads go on: when it is repeated, it comes to the same step again.
    pub may_be_later: bool,
    /// The last one waits for [`Later::Soon`](crate::Later::Soon), and for nothing else.
    pub soon: bool,
    /// Bytes that it has transferred, and how many of them the repeated call still has to pass over.
    pub done: u64,
    pub skip: u64,
    /// The part of a file that is only for it, if it has one.
    pub taken: Option<Taken>,
    /// It has set the signal mask that is only for the wait.
    pub masked: bool,
    /// Signals that it waits for although they are blocked.
    pub signals: u64,
    pub futex: Option<Futex>,
    /// Each `epoll` that it waits for, and whether what one of them watches has changed.
    pub epolls: Vec<OpenFile>,
    pub again: bool,
    /// `MSG_*` of a socket: do not wait, send no signal, wait for everything, leave the bytes there.
    pub now: bool,
    pub quiet: bool,
    pub all: bool,
    pub peek: bool,
    /// `MSG_TRUNC`: tell how long a message was, not how much of it fit. And that one did not fit.
    pub whole: bool,
    pub cut: bool,
    /// Open files that a socket's message brings, or takes along, and how much of the message is left to read.
    pub passed: Vec<Passed>,
    pub rest: Option<usize>,
    /// Who sent it, if the program asked for that. And that nobody will send anything more.
    pub from: Option<u32>,
    pub end: bool,
    /// Whether it did, if a read said that.
    pub named: Option<bool>,
    /// What it waits for another program to do.
    pub errand: Option<ErrandId>,
}

/// What [`Files::take_position`](crate::Files::take_position) gave a call.
#[derive(Clone, Copy, Debug)]
pub struct Taken {
    pub open: OpenFile,
    /// Where its first byte goes, or comes from.
    pub start: u64,
    pub end: u64,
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

/// What `FUTEX_WAKE_OP` does with the second number (`futex(2)`), and when it wakes there.
#[derive(Clone, Copy, Debug)]
struct WakeOp {
    operation: u32,
    operand: u32,
    comparison: u32,
    /// What the old number is compared with.
    other: i32,
}

/// The lowest 12 bits, with their sign.
fn signed(bits: u32) -> i32 {
    (bits << 20) as i32 >> 20
}

impl WakeOp {
    /// `None` for one that does not exist.
    fn new(encoded: u32) -> Option<WakeOp> {
        let operation = encoded >> 28 & 7;
        let comparison = encoded >> 24 & 15;
        let operand = signed(encoded >> 12) as u32;
        let is_shift = encoded >> 28 & raw::FUTEX_OP_OPARG_SHIFT != 0;
        let known = operation <= raw::FUTEX_OP_XOR && comparison <= raw::FUTEX_OP_CMP_GE;
        known.then_some(WakeOp {
            operation,
            operand: match is_shift {
                true => 1u32.wrapping_shl(operand),
                false => operand,
            },
            comparison,
            other: signed(encoded),
        })
    }

    fn apply(self, old: u32) -> u32 {
        match self.operation {
            raw::FUTEX_OP_SET => self.operand,
            raw::FUTEX_OP_ADD => old.wrapping_add(self.operand),
            raw::FUTEX_OP_OR => old | self.operand,
            raw::FUTEX_OP_ANDN => old & !self.operand,
            _ => old ^ self.operand,
        }
    }

    fn wakes(self, old: u32) -> bool {
        let old = old as i32;
        match self.comparison {
            raw::FUTEX_OP_CMP_EQ => old == self.other,
            raw::FUTEX_OP_CMP_NE => old != self.other,
            raw::FUTEX_OP_CMP_LT => old < self.other,
            raw::FUTEX_OP_CMP_LE => old <= self.other,
            raw::FUTEX_OP_CMP_GT => old > self.other,
            _ => old >= self.other,
        }
    }
}

impl Thread {
    pub fn new(number: u32, name: [u8; 16]) -> Thread {
        Thread {
            key: number,
            number,
            own: Own::new(),
            bases: Bases::default(),
            data32: None,
            crosses: None,
            retried: None,
            trap: [0; 3],
            name,
            clear: 0,
            robust: 0,
            filters: Filters::default(),
            call: None,
            sleeps: false,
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
    pub(crate) fn make_current(&mut self, key: u32) -> bool {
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

    /// The current call goes on when the host has done a step of it, whatever else comes.
    pub(crate) fn soon(&mut self) -> Errno {
        let call = self.call();
        call.soon = true;
        call.sources = Vec::new();
        Errno::WAIT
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

    /// Another call has changed what one of these watches.
    pub(crate) fn look_again(&mut self, epolls: &[OpenFile]) {
        let calls = self.threads.values_mut().filter_map(|t| t.call.as_mut());
        for call in calls.filter(|call| call.epolls.iter().any(|epoll| epolls.contains(epoll))) {
            call.again = true;
        }
    }

    fn other(&self, key: u32) -> Option<(&Thread, &Own)> {
        if self.thread.key == key {
            Some((&self.thread, &self.signals.own))
        } else {
            self.threads
                .get(&key)
                .map(|thread| (&**thread, &thread.own))
        }
    }

    /// Whether a thread that is running has to be stopped for a signal, with
    /// [`Process::interrupt`]. The host asks after every call, for all threads.
    pub fn must_stop(&self, key: u32) -> bool {
        self.other(key)
            .is_some_and(|(_, own)| self.stopped || self.signals.interrupts(own))
    }

    /// Whether a thread that got [`Outcome::Wait`] can go on. The host repeats its call then.
    pub fn can_continue(&self, host: &mut impl Host, key: u32) -> bool {
        let found = self.other(key);
        found.is_some_and(|(thread, own)| self.can_thread_continue(host, thread, own))
    }

    fn can_thread_continue(&self, host: &mut impl Host, thread: &Thread, own: &Own) -> bool {
        if self.stopped {
            return self.signals.is_killed(own);
        }
        let Some(call) = thread.call.as_ref().filter(|call| call.waits) else {
            return true;
        };
        if call.soon {
            return true;
        }
        // Linux does not wait for another program here, so signals wait until it is done.
        let interrupted = match call.errand {
            Some(_) => self.signals.is_killed(own),
            None => self.signals.interrupts(own),
        };
        interrupted
            || call.again
            || self.signals.waiting(own) & call.signals != 0
            || thread.is_woken()
            || !call.sources.is_empty() && are_ready(host, &call.sources).contains(&true)
            || call
                .deadline
                .is_some_and(|deadline| host.now(Clock::Monotonic) >= deadline)
    }

    /// Whether the thread `key` sleeps until the host wakes it. For [`Process::sleepers_wait_for`] and [`Process::who_can_continue`],
    /// which the host asks after every call: programs have a hundred threads, and looking each of them up takes longer than most
    /// calls.
    pub fn set_sleeps(&mut self, key: u32, sleeps: bool) {
        if self.thread.key == key {
            self.thread.sleeps = sleeps;
        } else if let Some(thread) = self.threads.get_mut(&key) {
            thread.sleeps = sleeps;
        }
    }

    fn sleepers(&self) -> impl Iterator<Item = (&Thread, &Own)> {
        let others = self.threads.values().map(|thread| (&**thread, &thread.own));
        let all = others.chain([(&*self.thread, &self.signals.own)]);
        all.filter(|(thread, _)| thread.sleeps)
    }

    /// What those that sleep wait for, as [`Process::waits_for`] says it of one.
    pub fn sleepers_wait_for(&self) -> impl Iterator<Item = &Source> {
        let calls = self
            .sleepers()
            .filter_map(|(thread, _)| thread.call.as_ref());
        calls.flat_map(|call| &call.sources)
    }

    /// Those that sleep for which [`Process::can_continue`] says yes.
    pub fn who_can_continue(&self, host: &mut impl Host) -> Vec<u32> {
        let can = |(thread, own): &(&Thread, &Own)| self.can_thread_continue(host, thread, own);
        let ready = self.sleepers().filter(can);
        ready.map(|(thread, _)| thread.key).collect()
    }

    /// What a thread waits for, and [`Process::can_continue`] asks the host about.
    pub fn waits_for(&self, key: u32) -> &[Source] {
        let call = self.other(key).and_then(|(thread, _)| thread.call.as_ref());
        call.map_or(&[], |call| &call.sources)
    }

    /// When a thread that waits can go on although nothing happens; `u64::MAX` for never.
    pub fn wakes_at(&self, key: u32) -> u64 {
        if self.stopped {
            return u64::MAX;
        }
        let call = self.other(key).and_then(|(thread, _)| thread.call.as_ref());
        let sources = call.into_iter().flat_map(|call| &call.sources);
        let times = sources.filter_map(|source| match source {
            Source::Time(time) => Some(*time),
            _ => None,
        });
        let deadline = call.and_then(|call| call.deadline);
        times.chain(deadline).min().unwrap_or(u64::MAX)
    }

    /// `clone` with `CLONE_THREAD`. The registers are those of the program that asked.
    pub(crate) fn new_thread(&mut self, host: &mut impl Host, r: &Registers) -> Reply {
        let flags = int(r.rdi);
        // The signal number in the lowest bits means nothing for threads.
        if flags & THREAD != THREAD || flags & !(THREAD | THREAD_OPTIONS | raw::CSIGNAL) != 0 {
            return Err(Errno::EINVAL);
        }
        let has = |flag: u32| flags & flag != 0;
        let mut bases = self.thread.bases;
        if has(raw::CLONE_SETTLS) {
            bases.fs = r.r8;
        }
        if bases.fs >= self.config.space.end {
            return Err(Errno::EPERM);
        }
        let registers = Registers {
            rax: 0,
            rsp: if r.rsi == 0 { r.rsp } else { r.rsi },
            ..*r
        };
        let number = host
            .new_thread(&registers, bases)
            .map_err(|_| Errno::EAGAIN)?;
        let mut thread = Thread::new(number, self.thread.name);
        thread.own = self.signals.own.for_new_thread();
        thread.bases = bases;
        thread.filters = self.thread.filters.clone();
        if has(raw::CLONE_CHILD_CLEARTID) {
            thread.clear = r.r10;
        }
        self.threads.insert(number, Box::new(thread));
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

    /// `exit`: only this thread ends, unless it is the last, whose status is the program's.
    pub(crate) fn exit_thread(&mut self, host: &mut impl Host, status: u8) -> Outcome {
        self.release_locks(host);
        if self.thread.clear != 0 {
            let _ = self.memory.write(host, self.thread.clear, &[0; 4]);
            self.wake(self.thread.clear, 1, EVERY_BIT);
        }
        let Some(next) = self.threads.keys().next().copied() else {
            return Outcome::Exit(status);
        };
        let ended = self.thread.key;
        let number = self.thread.number;
        self.make_current(next);
        self.threads.remove(&ended);
        // The first one's is the program's.
        if number != self.config.pid {
            host.processes().threads_ended(&[number]);
        }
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
        let number = self.shown(self.thread.number);
        let is_ours = |value: u32| value & raw::FUTEX_TID_MASK == number;
        // Somebody can say at this moment that he waits.
        let old = self.memory.update(host, lock, |value| {
            is_ours(value).then_some(value & raw::FUTEX_WAITERS | raw::FUTEX_OWNER_DIED)
        });
        if old.is_ok_and(is_ours) {
            // Also when nobody seems to wait.
            self.wake(lock, 1, EVERY_BIT);
        }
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
                Ok(woken.saturating_add(moved))
            }
            raw::FUTEX_WAKE_OP => {
                if !second.is_multiple_of(4) {
                    return Err(Errno::EINVAL);
                }
                check_user(second, 4)?;
                let change = WakeOp::new(third).ok_or(Errno::ENOSYS)?;
                let old = self
                    .memory
                    .update(host, second, |old| Some(change.apply(old)))?;
                let mut woken = self.wake(addr, count, EVERY_BIT);
                if change.wakes(old) {
                    let count = (int(time) as i32).max(1) as u32;
                    woken = woken.saturating_add(self.wake(second, count, EVERY_BIT));
                }
                Ok(woken)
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
        if !self.has_thread(number) {
            return None;
        }
        self.cancel(info.signal);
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
        self.cancel(info.signal);
        self.signals.send(info, self.first_mask())
    }

    /// What this signal means for others that wait.
    fn cancel(&mut self, signal: u32) {
        let set = cancelled(signal);
        self.signals.forget(set);
        for thread in self.threads.values_mut() {
            thread.own.forget(set);
        }
        if signal == raw::SIGCONT {
            self.stopped = false;
        }
    }

    pub(crate) fn has_thread(&self, number: u32) -> bool {
        let mut others = self.threads.values();
        self.thread.number == number || others.any(|thread| thread.number == number)
    }

    /// `execve` keeps only this thread, as the program's first.
    pub(crate) fn end_other_threads(&mut self, host: &mut impl Host) {
        let others = self.threads.values().map(|thread| thread.number);
        let mut ended: Vec<u32> = others.chain([self.thread.number]).collect();
        ended.retain(|number| *number != self.config.pid);
        if !ended.is_empty() {
            host.processes().threads_ended(&ended);
        }
        if !self.threads.is_empty() {
            self.threads.clear();
            host.end_other_threads();
            self.files.end_other_waits(host, self.thread.key);
        }
        self.thread.number = self.config.pid;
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
        self.thread.sleeps = false;
        self.alarm = Alarm::OFF;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_calls::tests::{DATA, start};
    use crate::host::testing::TestHost;
    use linux_raw_sys::general::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    /// Three words in the part of the page that holds nothing else. Their value is always 0.
    fn word(i: u8) -> u64 {
        DATA + 0xF00 + 4 * u64::from(i % 3)
    }

    #[derive(Clone, Debug)]
    enum Op {
        Start,
        /// The thread that acts, then what it does.
        Wait(u8, u8, u8),
        Wake(u8, u8, u8, u8),
        Move(u8, u8, u8, u8, u8),
        Signal(u8, u8),
        Exit(u8),
        TimePasses,
    }

    fn op() -> impl Strategy<Value = Op> {
        let any = any::<u8>;
        prop_oneof![
            4 => Just(Op::Start),
            8 => (any(), any(), 1..4u8).prop_map(|(t, a, bits)| Op::Wait(t, a, bits)),
            4 => (any(), any(), 0..4u8, 1..4u8).prop_map(|(t, a, n, bits)| Op::Wake(t, a, n, bits)),
            3 => (any(), any(), any(), 0..3u8, 0..3u8)
                .prop_map(|(t, a, b, n, m)| Op::Move(t, a, b, n, m)),
            1 => (any(), any()).prop_map(|(t, to)| Op::Signal(t, to)),
            1 => any().prop_map(Op::Exit),
            1 => Just(Op::TimePasses),
        ]
    }

    /// What the queues must look like: address, bits and thread, the first come first.
    #[derive(Default)]
    struct Model {
        queue: Vec<(u64, u8, u32)>,
        /// Threads that wait, with their calls and how these have to end.
        waiting: BTreeMap<u32, (Registers, Option<u64>)>,
    }

    impl Model {
        fn end(&mut self, thread: u32, result: u64) {
            self.queue.retain(|(_, _, waiter)| *waiter != thread);
            self.waiting
                .get_mut(&thread)
                .unwrap()
                .1
                .get_or_insert(result);
        }

        fn first(&self, address: u64, bits: u8, count: u8) -> Vec<u32> {
            let wanted = |(at, own, _): &&(u64, u8, u32)| *at == address && own & bits != 0;
            let found = self.queue.iter().filter(wanted).take(count.into());
            found.map(|(_, _, thread)| *thread).collect()
        }

        fn wake(&mut self, address: u64, bits: u8, count: u8) -> u64 {
            let found = self.first(address, bits, count);
            found.iter().for_each(|thread| self.end(*thread, 0));
            found.len() as u64
        }
    }

    fn registers(number: u32, args: [u64; 6]) -> Registers {
        let [rdi, rsi, rdx, r10, r8, r9] = args;
        Registers {
            rax: number.into(),
            rdi,
            rsi,
            rdx,
            r10,
            r8,
            r9,
            rsp: 0x40_1E00,
            ..Registers::default()
        }
    }

    proptest! {
        /// Whoever waits is woken in the right order, exactly once, and nobody is forgotten.
        #[test]
        fn waiters_are_woken_as_the_model_says(ops in prop::collection::vec(op(), 1..120)) {
            let mut host = TestHost::default();
            let mut p = start(&mut host);
            // A handler for one signal, so that it ends a wait. It never returns, so it must not
            // block the signal.
            let action = [0x40_0100u64, (SA_RESTORER | SA_NODEFER).into(), 0x40_0200, 0].map(u64::to_le_bytes);
            host.write_memory(DATA + 0xE00, &action.concat()).unwrap();
            let mut set = registers(__NR_rt_sigaction, [SIGUSR1.into(), DATA + 0xE00, 0, 8, 0, 0]);
            let first = p.thread();
            prop_assert_eq!(p.syscall(&mut host, first, &mut set), Outcome::Continue);
            prop_assert_eq!(set.rax, 0);

            let mut threads = vec![first];
            let mut model = Model::default();
            for op in ops {
                let free: Vec<u32> = threads
                    .iter()
                    .copied()
                    .filter(|thread| !model.waiting.contains_key(thread))
                    .collect();
                let pick = |n: u8| free.get(usize::from(n) % free.len().max(1)).copied();
                let mut call = |thread: u32, number: u32, args: [u64; 6]| {
                    let mut r = registers(number, args);
                    let before = r;
                    let outcome = p.syscall(&mut host, thread, &mut r);
                    if outcome == Outcome::Wait {
                        assert_eq!(r, before);
                    }
                    (outcome, r.rax)
                };
                match op {
                    Op::Start => {
                        let Some(thread) = pick(0) else { continue };
                        let flags = THREAD | CLONE_CHILD_CLEARTID;
                        let made = call(thread, __NR_clone, [flags.into(), 0x40_1D00, 0, word(2), 0, 0]);
                        prop_assert_eq!(made.0, Outcome::Continue);
                        threads.push(made.1 as u32);
                    }
                    Op::Wait(thread, a, bits) => {
                        let Some(thread) = pick(thread) else { continue };
                        let args = [word(a), FUTEX_WAIT_BITSET.into(), 0, 0, 0, bits.into()];
                        prop_assert_eq!(call(thread, __NR_futex, args).0, Outcome::Wait);
                        model.queue.push((word(a), bits, thread));
                        model.waiting.insert(thread, (registers(__NR_futex, args), None));
                    }
                    Op::Wake(thread, a, n, bits) => {
                        let Some(thread) = pick(thread) else { continue };
                        let args = [word(a), FUTEX_WAKE_BITSET.into(), n.into(), 0, 0, bits.into()];
                        let expected = model.wake(word(a), bits, n.max(1));
                        prop_assert_eq!(call(thread, __NR_futex, args), (Outcome::Continue, expected));
                    }
                    Op::Move(thread, a, b, n, m) => {
                        let Some(thread) = pick(thread) else { continue };
                        let args = [word(a), FUTEX_CMP_REQUEUE.into(), n.into(), m.into(), word(b), 0];
                        let woken = model.wake(word(a), u8::MAX, n);
                        let moved = model.first(word(a), u8::MAX, m);
                        for thread in &moved {
                            let at = model.queue.iter().position(|(_, _, t)| t == thread).unwrap();
                            let (_, bits, thread) = model.queue.remove(at);
                            model.queue.push((word(b), bits, thread));
                        }
                        let expected = woken + moved.len() as u64;
                        prop_assert_eq!(call(thread, __NR_futex, args), (Outcome::Continue, expected));
                    }
                    Op::Signal(thread, to) => {
                        let Some(thread) = pick(thread) else { continue };
                        let to = threads[usize::from(to) % threads.len()];
                        let args = [1, to.into(), SIGUSR1.into(), 0, 0, 0];
                        prop_assert_eq!(call(thread, __NR_tgkill, args).0, Outcome::Continue);
                        if model.waiting.contains_key(&to) {
                            model.end(to, Errno::EINTR.to_register());
                        } else if to != thread {
                            prop_assert!(p.must_stop(to));
                            let mut r = registers(0, [0; 6]);
                            prop_assert_eq!(p.interrupt(&mut host, to, &mut r), Outcome::Continue);
                            prop_assert_eq!(r.rip, 0x40_0100);
                        }
                    }
                    Op::Exit(thread) => {
                        let Some(thread) = pick(thread) else { continue };
                        if threads.len() == 1 {
                            continue;
                        }
                        prop_assert_eq!(call(thread, __NR_exit, [0; 6]).0, Outcome::EndThread);
                        threads.retain(|t| *t != thread);
                        if thread != first {
                            model.wake(word(2), u8::MAX, 1);
                        }
                    }
                    Op::TimePasses => host.time += 1_000_000_000,
                }
                // The same for all at once. Those that the host does not call sleepers do not count.
                for (i, thread) in threads.iter().enumerate() {
                    p.set_sleeps(*thread, model.waiting.contains_key(thread) && i % 5 != 4);
                }
                let sleeps = |thread: &&u32| threads.iter().position(|t| t == *thread).unwrap() % 5 != 4;
                let ends = model.waiting.iter().filter(|(_, (_, end))| end.is_some());
                let mut expected: Vec<u32> = ends.map(|(thread, _)| thread).filter(sleeps).copied().collect();
                let mut found = p.who_can_continue(&mut host);
                expected.sort();
                found.sort();
                prop_assert_eq!(found, expected);
                for thread in &threads {
                    let Some((call, end)) = model.waiting.get(thread) else {
                        prop_assert!(!p.must_stop(*thread));
                        continue;
                    };
                    let mut r = *call;
                    prop_assert_eq!(p.can_continue(&mut host, *thread), end.is_some());
                    let outcome = p.syscall(&mut host, *thread, &mut r);
                    let Some(end) = end else {
                        prop_assert_eq!(outcome, Outcome::Wait);
                        continue;
                    };
                    prop_assert_eq!(outcome, Outcome::Continue);
                    if *end == 0 {
                        prop_assert_eq!(r.rax, 0);
                    } else {
                        // In the handler.
                        prop_assert_eq!(r.rip, 0x40_0100);
                    }
                    model.waiting.remove(thread);
                }
            }
        }
    }
}
