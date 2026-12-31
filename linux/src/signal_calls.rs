// SPDX-License-Identifier: MIT OR Apache-2.0

//! Signals: the system calls about them, waiting, and running handlers.

use crate::calls::{Reply, int};
use crate::layout::{self, bytes, words};
use crate::memory::{Missing, PAGE, align_down};
use crate::signal_frame::{self, Context, RED_ZONE};
use crate::signals::{Action, Delivery, Detail, Info};
use crate::timer_files::are_ready;
use crate::{
    Clock, Errno, Host, HostError, Letter, Outcome, Process, Processes, Protection, Registers,
    Source,
};
use linux_raw_sys::general as raw;

/// `sizeof(sigset_t)` in the system calls.
const SIGNAL_SET: u64 = 8;
/// The processor's number for a page fault, and the bit of its error code for reading an instruction.
const PAGE_FAULT: u32 = 14;
/// In the error code: there was a page, but not for that access.
const PRESENT: u32 = 1;
const WRITE: u32 = 1 << 1;
const FETCH: u32 = 1 << 4;
/// The length of the `syscall` instruction.
const SYSCALL: u64 = 2;
const USER_END: u64 = 1 << 47;
const NS_PER_SEC: u64 = 1_000_000_000;

/// Whether an access allows what the program did when it got a page fault with this error code.
fn wanted(error: u32) -> fn(Protection) -> bool {
    match error {
        _ if error & FETCH != 0 => Protection::executable,
        _ if error & WRITE != 0 => Protection::writable,
        _ => Protection::readable,
    }
}

/// What a processor exception in the program looks like (`struct siginfo` and `sigcontext`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault {
    /// `SIGSEGV`, `SIGBUS`, `SIGFPE`, `SIGILL` or `SIGTRAP`.
    pub signal: u32,
    pub code: i32,
    pub address: u64,
    /// The processor's exception number and error code.
    pub trap: u32,
    pub error: u32,
}

/// The timer of `alarm` and `setitimer`.
#[derive(Clone, Copy, Debug)]
pub struct Alarm {
    /// Monotonic; `u64::MAX` when it is off.
    pub(crate) deadline: u64,
    /// Nanoseconds between further ones, 0 for one only.
    interval: u64,
}

impl Alarm {
    pub const OFF: Alarm = Alarm {
        deadline: u64::MAX,
        interval: 0,
    };
}

/// Calls that begin again after a handler with `SA_RESTART` (`signal(7)`). The waits with a time
/// limit never do.
fn restarts(number: u32) -> bool {
    matches!(
        number,
        raw::__NR_read
            | raw::__NR_readv
            | raw::__NR_write
            | raw::__NR_writev
            | raw::__NR_sendfile
            | raw::__NR_futex
            | raw::__NR_wait4
            | raw::__NR_waitid
            | raw::__NR_fcntl
            // A program in the background that changes its terminal.
            | raw::__NR_ioctl
            | raw::__NR_flock
            // Not with a time limit of the socket's, which makes the wait a limited one.
            | raw::__NR_connect
            | raw::__NR_accept
            | raw::__NR_accept4
            | raw::__NR_sendto
            | raw::__NR_recvfrom
            | raw::__NR_sendmsg
            | raw::__NR_recvmsg
            | raw::__NR_sendmmsg
            | raw::__NR_recvmmsg
    )
}

/// The descriptors whose files a call keeps while it waits. A call that is made again reads the others anew, as those that
/// `poll` and `select` have a list of: Linux promises nothing for them (`select(2)`).
fn waits_with(number: u32, registers: &Registers) -> [Option<u64>; 2] {
    let first = Some(registers.rdi);
    match number {
        raw::__NR_read
        | raw::__NR_readv
        | raw::__NR_write
        | raw::__NR_writev
        | raw::__NR_pread64
        | raw::__NR_pwrite64
        | raw::__NR_fsync
        | raw::__NR_fdatasync
        | raw::__NR_fcntl
        | raw::__NR_ioctl
        | raw::__NR_flock
        | raw::__NR_connect
        | raw::__NR_accept
        | raw::__NR_accept4
        | raw::__NR_recvfrom
        | raw::__NR_recvmsg
        | raw::__NR_sendto
        | raw::__NR_sendmsg
        | raw::__NR_sendmmsg
        | raw::__NR_epoll_wait
        | raw::__NR_epoll_pwait
        | raw::__NR_epoll_pwait2 => [first, None],
        raw::__NR_sendfile => [first, Some(registers.rsi)],
        _ => [None; 2],
    }
}

/// Calls that find what they have done when they are made again, at every step that the host may do later.
pub(crate) fn may_be_later(number: u32) -> bool {
    matches!(
        number,
        raw::__NR_read
            | raw::__NR_readv
            | raw::__NR_write
            | raw::__NR_writev
            | raw::__NR_pread64
            | raw::__NR_pwrite64
            | raw::__NR_fsync
            | raw::__NR_fdatasync
            | raw::__NR_recvfrom
            | raw::__NR_recvmsg
            | raw::__NR_sendto
            | raw::__NR_sendmsg
    )
}

impl Process {
    pub(crate) fn send(&mut self, signal: u32, code: i32) -> Result<(), Errno> {
        self.send_to_program(self.info(signal, code))
    }

    /// A signal that the program sends.
    pub(crate) fn info(&self, signal: u32, code: i32) -> Info {
        Info {
            signal,
            code,
            detail: Detail::Sender {
                pid: self.shown(self.config.pid),
                user: self.config.user,
            },
        }
    }

    /// Take what others sent, and look at the timer.
    pub(crate) fn collect(&mut self, host: &mut impl Host) {
        while let Some(letter) = host.processes().next_letter() {
            let (thread, mut info) = match letter {
                Letter::Signal(thread, info) => (thread, info),
                Letter::Errand(id, errand) => {
                    let result = match self.rights.is_dumpable() {
                        true => self.run_errand(host, &errand),
                        false => Err(HostError::Denied),
                    };
                    host.processes().answer(id, result);
                    continue;
                }
            };
            if let Detail::Sender { pid, .. } = &mut info.detail {
                *pid = self.shown(*pid);
            }
            let about_stop = info.signal == raw::SIGCHLD
                && [raw::CLD_STOPPED, raw::CLD_CONTINUED].contains(&(info.code as u32));
            if about_stop
                && let Delivery::Handler([_, flags, ..]) = self.signals.delivery(raw::SIGCHLD)
                && flags & u64::from(raw::SA_NOCLDSTOP) != 0
            {
                continue;
            }
            // Other programs send only valid numbers. The thread can have ended since.
            let _ = match thread {
                Some(thread) => self.send_to_thread(thread, info).unwrap_or(Ok(())),
                None => self.send_to_program(info),
            };
        }
        let Alarm { deadline, interval } = self.alarm;
        if deadline == u64::MAX {
            return;
        }
        let late = host.now(Clock::Monotonic).checked_sub(deadline);
        if let Some(late) = late {
            let info = Info {
                signal: raw::SIGALRM,
                code: raw::SI_KERNEL as i32,
                detail: Detail::None,
            };
            // The number is valid.
            let _ = self.send_to_program(info);
            // Missed ones are skipped, not made up for.
            let missed = late.checked_div(interval).unwrap_or(0).saturating_add(1);
            self.alarm.deadline = match interval {
                0 => u64::MAX,
                _ => deadline.saturating_add(interval.saturating_mul(missed)),
            };
            host.interrupt_at(self.alarm.deadline);
        }
    }

    /// Whether one of `sources` is ready. False when that did not happen until `deadline`
    /// (monotonic, `u64::MAX` for no limit), `EINTR` when a signal has to be delivered. A call that does not wait at all
    /// has 0, and is not interrupted: programs take any other answer than `EAGAIN` for a broken connection. With
    /// [`Errno::WAIT`] the call ends for now, and is made again from the beginning.
    pub(crate) fn wait(
        &mut self,
        host: &mut impl Host,
        sources: &[Source],
        deadline: u64,
    ) -> Result<bool, Errno> {
        self.collect(host);
        if deadline != 0 && self.signals.interrupt() {
            return Err(Errno::EINTR);
        }
        if are_ready(host, sources).contains(&true) {
            return Ok(true);
        }
        if host.now(Clock::Monotonic) >= deadline {
            return Ok(false);
        }
        let call = self.call();
        call.soon = false;
        call.sources = sources.into();
        call.again = false;
        call.deadline = Some(deadline);
        Err(Errno::WAIT)
    }

    /// Whether the program is stopped, perhaps by a signal that waits for this thread. Nothing but
    /// `SIGCONT` and `SIGKILL` reaches it then.
    pub(crate) fn is_stopped(&mut self, host: &mut impl Host) -> bool {
        while !self.stopped
            && let Some(info) = self.signals.next_stop()
        {
            self.stopped = host.processes().stop(info.signal);
        }
        self.stopped && !self.signals.is_killed(&self.signals.own)
    }

    /// The processor stopped a thread of the program with an exception.
    pub fn fault(
        &mut self,
        host: &mut impl Host,
        thread: u32,
        registers: &mut Registers,
        fault: Fault,
    ) -> Outcome {
        if !self.make_current(thread) {
            return Outcome::Wait;
        }
        let mut fault = fault;
        if fault.trap == PAGE_FAULT && fault.signal == raw::SIGSEGV {
            let retried = self.thread.retried.take();
            // What the program may read and has a page for can only have been a write, or code that it runs; not every host
            // says which writes were.
            let error = fault.error;
            let takes = error & (PRESENT | WRITE) != 0;
            let may = match error & FETCH {
                0 => Protection::writable,
                _ => Protection::executable,
            };
            let loaded = match takes {
                true => self.memory.take_own(host, fault.address, may),
                false => Ok(false),
            };
            let loaded = loaded.and_then(|own| match own {
                true => Ok(()),
                false => self.memory.load_part(host, fault.address),
            });
            match loaded {
                Ok(()) => return Outcome::Continue,
                // Another thread touched the same part, and was first. Not if the page does not allow this: the program
                // would come back for ever. The host can have a page that the processor does not see before it is
                // touched, so the error code does not tell the two apart.
                Err(Missing::Nothing)
                    if fault.error & PRESENT == 0
                        && self.memory.is_loaded(fault.address, wanted(fault.error)) =>
                {
                    return Outcome::Continue;
                }
                // Another thread may just have got the page of its own that this one wanted. The same address
                // twice is something else, such as no memory for the kernel's copy of a page.
                Err(Missing::Nothing)
                    if takes
                        && retried != Some(fault.address)
                        && self.memory.is_loaded(fault.address, may) =>
                {
                    self.thread.retried = Some(fault.address);
                    return Outcome::Continue;
                }
                Err(Missing::Nothing) => {}
                Err(Missing::Contents) => {
                    fault.signal = raw::SIGBUS;
                    fault.code = raw::BUS_ADRERR as i32;
                }
                Err(Missing::Memory) => return Outcome::Killed(raw::SIGKILL),
            }
        }
        if self.allows_both(host, registers, fault) {
            return Outcome::Continue;
        }
        self.thread.trap = [fault.trap.into(), fault.error.into(), fault.address];
        let info = Info {
            signal: fault.signal,
            code: fault.code,
            detail: Detail::Address(fault.address),
        };
        let outcome = self.force(host, registers, info);
        self.settle(host, registers, outcome)
    }

    /// Whether the program was promised what it just tried, and the page allows it now: see
    /// [`Access::WRITE_AND_EXECUTE`].
    fn allows_both(&mut self, host: &mut impl Host, registers: &Registers, fault: Fault) -> bool {
        if fault.trap != PAGE_FAULT || !self.memory.is_both(fault.address) {
            return false;
        }
        let page = align_down(fault.address);
        let code = align_down(registers.rip);
        let now = if fault.error & FETCH != 0 {
            self.thread.crosses = (page != code).then_some(registers.rip);
            Protection::ReadExecute
        } else {
            // An instruction that writes to a page that it is in itself would never get done.
            let crosses = self.thread.crosses == Some(registers.rip);
            if page == code || crosses && page == code.saturating_add(PAGE) {
                return false;
            }
            Protection::ReadWrite
        };
        let end = page.saturating_add(PAGE);
        self.memory.switch(host, page..end, now).is_ok()
    }

    /// The host stopped a thread that was running, because of [`Process::must_stop`] or
    /// [`Host::interrupt_at`].
    pub fn interrupt(
        &mut self,
        host: &mut impl Host,
        thread: u32,
        registers: &mut Registers,
    ) -> Outcome {
        if !self.make_current(thread) {
            return Outcome::Wait;
        }
        self.collect(host);
        let outcome = self.deliver(host, registers, None);
        self.settle(host, registers, outcome)
    }

    /// A signal the program cannot put off: without a handler that can run now, it ends.
    pub(crate) fn force(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        info: Info,
    ) -> Outcome {
        match self.signals.delivery(info.signal) {
            Delivery::Handler(action) if !self.signals.is_blocked(info.signal) => {
                self.start_handler(host, registers, info, action)
            }
            _ => Outcome::Killed(info.signal),
        }
    }

    /// After a system call: put its result in place and start the handlers of signals that wait.
    pub(crate) fn finish(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        number: u32,
        result: Reply,
    ) -> Outcome {
        if result == Err(Errno::WAIT) {
            let call = self.call();
            call.waits = true;
            call.skip = call.done;
            let descriptors = waits_with(number, registers);
            self.files.keep(self.thread.key, descriptors);
            return Outcome::Wait;
        }
        self.files.end_wait(host, self.thread.key);
        let call = self.thread.call.take();
        let limited = call.is_some_and(|call| call.deadline.is_some_and(|end| end != u64::MAX));
        registers.rax = result.unwrap_or_else(Errno::to_register);
        self.collect(host);
        // The other mask was only for the wait, which did not end by a signal.
        if result != Err(Errno::EINTR)
            && let Some(mask) = self.signals.own.mask_after.take()
        {
            self.signals.set_mask(mask);
        }
        let restart =
            (result == Err(Errno::EINTR) && restarts(number) && !limited).then_some(number);
        self.deliver(host, registers, restart)
    }

    fn deliver(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        mut restart: Option<u32>,
    ) -> Outcome {
        if self.stopped && !self.signals.is_killed(&self.signals.own) {
            return Outcome::Stop;
        }
        // Several handlers are stacked: the last one started runs first.
        while let Some(info) = self.signals.next() {
            match self.signals.delivery(info.signal) {
                Delivery::Ignored | Delivery::Stop => {}
                Delivery::Kill => return Outcome::Killed(info.signal),
                Delivery::Handler(action) => {
                    if let Some(number) = restart.take()
                        && action[1] & u64::from(raw::SA_RESTART) != 0
                    {
                        registers.rax = number.into();
                        registers.rip = registers.rip.saturating_sub(SYSCALL);
                    }
                    match self.start_handler(host, registers, info, action) {
                        Outcome::Continue => {}
                        end => return end,
                    }
                }
            }
        }
        // The handlers run when the program goes on.
        match self.is_stopped(host) {
            true => Outcome::Stop,
            false => Outcome::Continue,
        }
    }

    /// Let the program continue in a handler.
    fn start_handler(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        info: Info,
        action: Action,
    ) -> Outcome {
        if self.push_frame(host, registers, info, action).is_ok() {
            self.signals.handling(info.signal, action);
            return Outcome::Continue;
        }
        // No room on the stack. The program can learn that on another stack.
        if info.signal == raw::SIGSEGV {
            Outcome::Killed(raw::SIGSEGV)
        } else {
            self.segfault(host, registers)
        }
    }

    fn segfault(&mut self, host: &mut impl Host, registers: &mut Registers) -> Outcome {
        let info = Info {
            signal: raw::SIGSEGV,
            code: raw::SI_KERNEL as i32,
            detail: Detail::None,
        };
        self.force(host, registers, info)
    }

    fn push_frame(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        info: Info,
        action: Action,
    ) -> Result<(), Errno> {
        let [handler, flags, restorer, _] = action;
        // Without it the handler has no way back. Every C library sets it.
        if flags & u64::from(raw::SA_RESTORER) == 0 {
            return Err(Errno::EFAULT);
        }
        let stack = registers.rsp;
        let other = if flags & u64::from(raw::SA_ONSTACK) != 0 {
            self.signals.alt_stack_top(stack)
        } else {
            None
        };
        let top = other.unwrap_or(stack.saturating_sub(RED_ZONE));
        let extended = host.extended_state()?;
        let place = signal_frame::place(top, &extended).ok_or(Errno::EFAULT)?;
        let context = Context {
            registers: *registers,
            mask: self.signals.own.mask_after.unwrap_or(self.signals.mask()),
            alt_stack: self.signals.alt_stack(stack),
            trap: self.thread.trap,
        };
        let frame = signal_frame::build(place, restorer, &context, &info);
        self.memory
            .write(host, place.extended, &signal_frame::mark(&extended))?;
        self.memory.write(host, place.stack, &frame)?;
        host.set_extended_state(&[])?;
        self.signals.own.mask_after = None;
        *registers = signal_frame::handler_registers(place, handler, info.signal, registers);
        Ok(())
    }

    /// The way back from a handler. The program can have changed everything on its stack.
    pub(crate) fn rt_sigreturn(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
    ) -> Outcome {
        match self.pop_frame(host, registers) {
            Ok(()) => {
                self.collect(host);
                self.deliver(host, registers, None)
            }
            Err(_) => self.segfault(host, registers),
        }
    }

    fn pop_frame(&mut self, host: &mut impl Host, registers: &mut Registers) -> Result<(), Errno> {
        // `ret` in the handler has taken the return address.
        let raw = self.get::<{ signal_frame::CONTEXT_SIZE }>(host, registers.rsp)?;
        let (context, extended) = signal_frame::parse(&raw, registers).ok_or(Errno::EFAULT)?;
        // Beyond this the processor faults in the system instead of in the program.
        if context.registers.rip >= USER_END {
            return Err(Errno::EFAULT);
        }
        if context.registers.segments != 0
            && (self.thread.data32.is_none() || context.registers.rip > u32::MAX.into())
        {
            return Err(Errno::EFAULT);
        }
        if extended == 0 {
            host.set_extended_state(&[])?;
        } else {
            let size = host.extended_state()?.bytes.len();
            let on_stack = self
                .memory
                .accessible(extended, (size as u64).saturating_add(4), false);
            let mut raw = alloc::vec![0; on_stack as usize];
            self.memory.read(host, extended, &mut raw)?;
            let state = signal_frame::unmark(raw, size).ok_or(Errno::EFAULT)?;
            host.set_extended_state(&state)?;
        }
        *registers = context.registers;
        self.signals.set_mask(context.mask);
        // A stack that is no longer valid stays as it is.
        let _ = self.signals.set_alt_stack(registers.rsp, context.alt_stack);
        Ok(())
    }

    pub(crate) fn rt_sigaction(
        &mut self,
        host: &mut impl Host,
        signal: u64,
        new: u64,
        old: u64,
        size: u64,
    ) -> Reply {
        if size != SIGNAL_SET {
            return Err(Errno::EINVAL);
        }
        let new = if new == 0 {
            None
        } else {
            words(&self.get::<32>(host, new)?)
        };
        let before = self.signals.action(int(signal), new)?;
        self.put_optional(host, old, &bytes::<4, 32>(before))?;
        Ok(0)
    }

    pub(crate) fn rt_sigprocmask(
        &mut self,
        host: &mut impl Host,
        how: u64,
        set: u64,
        old: u64,
        size: u64,
    ) -> Reply {
        let before = self.signals.mask();
        if size != SIGNAL_SET {
            return Err(Errno::EINVAL);
        }
        if set != 0 {
            let set = self.signal_set(host, set, size)?;
            self.signals.change_mask(int(how), set)?;
        }
        self.put_optional(host, old, &before.to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn rt_sigpending(&mut self, host: &mut impl Host, set: u64, size: u64) -> Reply {
        if size > SIGNAL_SET {
            return Err(Errno::EINVAL);
        }
        let blocked = self.signals.pending() & self.signals.mask();
        let part = blocked.to_le_bytes();
        self.memory
            .write(host, set, part.get(..size as usize).unwrap_or_default())?;
        Ok(0)
    }

    pub(crate) fn sigaltstack(
        &mut self,
        host: &mut impl Host,
        new: u64,
        old: u64,
        stack: u64,
    ) -> Reply {
        let before = self.signals.alt_stack(stack);
        if new != 0 {
            let new = words(&self.get::<24>(host, new)?).ok_or(Errno::EFAULT)?;
            self.signals.set_alt_stack(stack, new)?;
        }
        self.put_optional(host, old, &bytes::<3, 24>(before))?;
        Ok(0)
    }

    fn signal_set(&self, host: &mut impl Host, addr: u64, size: u64) -> Result<u64, Errno> {
        if size != SIGNAL_SET {
            return Err(Errno::EINVAL);
        }
        Ok(u64::from_le_bytes(self.get(host, addr)?))
    }

    /// Use another mask for the wait that follows. The handler that ends the wait runs with it,
    /// and returns to the old one.
    pub(crate) fn wait_with_mask(
        &mut self,
        host: &mut impl Host,
        set: u64,
        size: u64,
    ) -> Result<(), Errno> {
        let set = self.signal_set(host, set, size)?;
        if core::mem::replace(&mut self.call().masked, true) {
            return Ok(());
        }
        self.signals.own.mask_after = Some(self.signals.mask());
        self.signals.set_mask(set);
        Ok(())
    }

    /// Always ends with a signal.
    pub(crate) fn pause(&mut self, host: &mut impl Host) -> Reply {
        loop {
            self.wait(host, &[], u64::MAX)?;
        }
    }

    pub(crate) fn rt_sigsuspend(&mut self, host: &mut impl Host, set: u64, size: u64) -> Reply {
        self.wait_with_mask(host, set, size)?;
        self.pause(host)
    }

    pub(crate) fn rt_sigtimedwait(
        &mut self,
        host: &mut impl Host,
        set: u64,
        info: u64,
        time: u64,
        size: u64,
    ) -> Reply {
        let set = self.signal_set(host, set, size)?;
        let time = self.duration(host, time)?;
        let deadline = self.deadline(host, time);
        self.collect(host);
        if let Some(found) = self.signals.take(set) {
            self.put_optional(host, info, &signal_frame::info_bytes(&found))?;
            return Ok(found.signal.into());
        }
        self.call().signals = set;
        self.wait(host, &[], deadline)?;
        Err(Errno::EAGAIN)
    }

    fn set_alarm(&mut self, host: &mut impl Host, time: u64, interval: u64) {
        let deadline = match time {
            0 => u64::MAX,
            _ => host.now(Clock::Monotonic).saturating_add(time),
        };
        self.alarm = Alarm { deadline, interval };
        host.interrupt_at(deadline);
    }

    /// Nanoseconds until the timer rings, at least 1; 0 when it is off.
    fn alarm_left(&self, host: &mut impl Host) -> u64 {
        match self.alarm.deadline {
            u64::MAX => 0,
            deadline => deadline.saturating_sub(host.now(Clock::Monotonic)).max(1),
        }
    }

    /// Returns the seconds that were left, rounded, but never 0 for a timer that was on.
    pub(crate) fn set_alarm_seconds(&mut self, host: &mut impl Host, seconds: u64) -> Reply {
        let left = self.alarm_left(host);
        self.set_alarm(host, u64::from(int(seconds)).saturating_mul(NS_PER_SEC), 0);
        let rounded = left.saturating_add(NS_PER_SEC / 2) / NS_PER_SEC;
        Ok(if left == 0 { 0 } else { rounded.max(1) })
    }

    pub(crate) fn getitimer(&mut self, host: &mut impl Host, which: u64, addr: u64) -> Reply {
        match int(which) {
            raw::ITIMER_REAL => {}
            // They count processor time, which is not measured yet.
            raw::ITIMER_VIRTUAL | raw::ITIMER_PROF => return Err(Errno::ENOSYS),
            _ => return Err(Errno::EINVAL),
        }
        let interval = layout::timeval(self.alarm.interval);
        let left = layout::timeval(self.alarm_left(host));
        self.memory.write(host, addr, &[interval, left].concat())?;
        Ok(0)
    }

    pub(crate) fn setitimer(
        &mut self,
        host: &mut impl Host,
        which: u64,
        new: u64,
        old: u64,
    ) -> Reply {
        let new = if new == 0 {
            [0; 32]
        } else {
            self.get::<32>(host, new)?
        };
        let (interval, value) = new.split_at(16);
        let interval = layout::parse_timeval(interval).ok_or(Errno::EINVAL)?;
        let value = layout::parse_timeval(value).ok_or(Errno::EINVAL)?;
        if old != 0 || int(which) != raw::ITIMER_REAL {
            self.getitimer(host, which, old)?;
        }
        self.set_alarm(host, value, interval);
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::file_calls::tests::start;
    use crate::host::testing::{self, TestHost};

    const HERE: u64 = 0x10_0000;
    const NEXT: u64 = HERE + PAGE;
    const EVERYTHING: u64 = (raw::PROT_READ | raw::PROT_WRITE | raw::PROT_EXEC) as u64;

    fn map(p: &mut Process, host: &mut TestHost) -> u64 {
        let flags = raw::MAP_PRIVATE | raw::MAP_ANONYMOUS | raw::MAP_FIXED;
        let mut registers = Registers {
            rax: raw::__NR_mmap.into(),
            rdi: HERE,
            rsi: 2 * PAGE,
            rdx: EVERYTHING,
            r10: flags.into(),
            ..Registers::default()
        };
        assert_eq!(testing::syscall(p, host, &mut registers), Outcome::Continue);
        registers.rax
    }

    #[test]
    fn a_page_is_for_writing_or_for_code() {
        let mut host = TestHost::default();
        let mut p = start(&mut host);
        assert_eq!(map(&mut p, &mut host), HERE);
        let mut fault = |host: &mut TestHost, rip, address, error| {
            let registers = Registers {
                rip,
                ..Registers::default()
            };
            let fault = Fault {
                signal: raw::SIGSEGV,
                code: 2,
                address,
                trap: PAGE_FAULT,
                error,
            };
            let goes_on = p.allows_both(host, &registers, fault);
            let access = [HERE, NEXT].map(|page| host.pages.get(&page).unwrap().prot);
            (goes_on, access)
        };
        let (data, code) = (Protection::ReadWrite, Protection::ReadExecute);

        assert_eq!(fault(&mut host, HERE, HERE, FETCH), (true, [code, data]));
        // Another thread was faster.
        assert_eq!(fault(&mut host, HERE, HERE, FETCH), (true, [code, data]));
        assert_eq!(fault(&mut host, NEXT, HERE, WRITE), (true, [data, data]));
        assert_eq!(fault(&mut host, HERE, HERE, FETCH), (true, [code, data]));
        assert_eq!(
            fault(&mut host, HERE, HERE + 8, WRITE),
            (false, [code, data])
        );

        // The last instruction of a page writes to the next one, which is fine if it ends before.
        let last = NEXT - 4;
        assert_eq!(fault(&mut host, last, NEXT, WRITE), (true, [code, data]));
        assert_eq!(fault(&mut host, last, NEXT, FETCH), (true, [code, code]));
        assert_eq!(fault(&mut host, last, NEXT, WRITE), (false, [code, code]));
        assert_eq!(fault(&mut host, HERE, NEXT, WRITE), (true, [code, data]));
    }

    /// A page of these that nobody touched yet looks missing to the processor, whatever the program may do there.
    #[test]
    fn a_page_that_does_not_allow_it_is_not_taken_for_one_that_was_just_loaded() {
        let mut host = TestHost::default();
        let mut p = start(&mut host);
        assert_eq!(map(&mut p, &mut host), HERE);
        // From now on something is loaded later.
        let mut registers = Registers {
            rax: raw::__NR_mmap.into(),
            rsi: 64 << 20,
            rdx: raw::PROT_READ.into(),
            r10: (raw::MAP_PRIVATE | raw::MAP_ANONYMOUS).into(),
            ..Registers::default()
        };
        assert_eq!(
            testing::syscall(&mut p, &mut host, &mut registers),
            Outcome::Continue
        );
        let mut fault = |host: &mut TestHost, address, error| {
            let mut registers = Registers {
                rip: NEXT,
                ..Registers::default()
            };
            let fault = Fault {
                signal: raw::SIGSEGV,
                code: 2,
                address,
                trap: PAGE_FAULT,
                error,
            };
            let outcome = p.fault(host, 1, &mut registers, fault);
            (outcome, host.pages.get(&HERE).unwrap().prot)
        };
        let user = 1 << 2;
        assert_eq!(
            fault(&mut host, HERE, FETCH | user),
            (Outcome::Continue, Protection::ReadExecute)
        );
        assert_eq!(
            fault(&mut host, HERE, WRITE | user),
            (Outcome::Continue, Protection::ReadWrite)
        );
        assert_eq!(
            fault(&mut host, HERE, user),
            (Outcome::Continue, Protection::ReadWrite)
        );
    }

    #[test]
    fn a_host_that_reports_no_faults_refuses_writable_code() {
        let mut host = TestHost::default();
        let mut p = start(&mut host);
        p.config = Config {
            faults: false,
            ..p.config
        };
        let refused = -13; // EACCES
        assert_eq!(map(&mut p, &mut host) as i64, refused);
    }
}
