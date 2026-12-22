// SPDX-License-Identifier: MIT OR Apache-2.0

//! One function per system call that needs more than a line. Pointers and sizes come straight from
//! the program; the names follow the Linux manual pages, which are the specification.

use crate::files::File;
use crate::layout::{self, Stat, bytes, words};
use crate::memory::{CHUNK, Place, check_user};
use crate::{Clock, Errno, Host, Process, Protection};
use alloc::vec::Vec;
use linux_raw_sys::{general as raw, ioctl};

type Reply = Result<u64, Errno>;

/// The most one `read` or `write` transfers (Linux: `MAX_RW_COUNT`).
const MAX_TRANSFER: u64 = 0x7FFF_F000;
const MAX_VECTORS: u64 = 1024;
/// `sigsetsize`: the kernel's signal sets have 64 bits.
const SIGNAL_SET: u64 = 8;
const POLLFD: usize = 8;
const NS_PER_MS: u64 = 1_000_000;
/// `arch_prctl(2)`; not in `linux-raw-sys`.
const ARCH_GET_FS: u32 = 0x1003;

/// An `int` or `unsigned int` argument: the upper half of the register does not count.
fn int(arg: u64) -> u32 {
    arg as u32
}

fn protection(prot: u64) -> Result<Protection, Errno> {
    let known = u64::from(raw::PROT_READ | raw::PROT_WRITE | raw::PROT_EXEC | raw::PROT_SEM);
    if prot & !known != 0 {
        return Err(Errno::EINVAL);
    }
    let has = |bit: u32| prot & u64::from(bit) != 0;
    match (has(raw::PROT_WRITE), has(raw::PROT_EXEC)) {
        // W^X (ADR-0015). The same answer as from Linux with SELinux's execmem rule.
        (true, true) => Err(Errno::EACCES),
        (true, false) => Ok(Protection::ReadWrite),
        (false, true) => Ok(Protection::ReadExecute),
        (false, false) if has(raw::PROT_READ) => Ok(Protection::Read),
        (false, false) => Ok(Protection::None),
    }
}

/// Which host clock serves a Linux clock.
fn clock(id: u64) -> Result<Clock, Errno> {
    match int(id) {
        raw::CLOCK_REALTIME | raw::CLOCK_REALTIME_COARSE => Ok(Clock::Real),
        raw::CLOCK_MONOTONIC
        | raw::CLOCK_MONOTONIC_RAW
        | raw::CLOCK_MONOTONIC_COARSE
        | raw::CLOCK_BOOTTIME => Ok(Clock::Monotonic),
        _ => Err(Errno::EINVAL),
    }
}

impl Process {
    /// Copy a structure of `N` bytes from the program.
    fn get<const N: usize>(&self, host: &mut impl Host, addr: u64) -> Result<[u8; N], Errno> {
        let mut buf = [0; N];
        self.memory.read(host, addr, &mut buf)?;
        Ok(buf)
    }

    /// Copy a structure to the program, unless it passed a null pointer.
    fn put_optional(&self, host: &mut impl Host, addr: u64, data: &[u8]) -> Result<(), Errno> {
        if addr == 0 {
            Ok(())
        } else {
            self.memory.write(host, addr, data)
        }
    }

    pub(crate) fn read(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        if self.files.get(fd)? != File::Input {
            return Err(Errno::EBADF);
        }
        check_user(addr, len)?;
        let room = self.memory.accessible(addr, len.min(CHUNK), true);
        if len == 0 {
            return Ok(0);
        }
        if room == 0 {
            return Err(Errno::EFAULT);
        }
        // A short read is always allowed, so one chunk is enough.
        let mut buf = alloc::vec![0; room as usize];
        let n = host.read_console(&mut buf)?.min(buf.len());
        self.memory
            .write(host, addr, buf.get(..n).unwrap_or_default())?;
        Ok(n as u64)
    }

    pub(crate) fn write(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        let File::Output(stream) = self.files.get(fd)? else {
            return Err(Errno::EBADF);
        };
        check_user(addr, len)?;
        let len = len.min(MAX_TRANSFER);
        let mut buf = Vec::new();
        let mut done = 0u64;
        while done < len {
            let at = addr.saturating_add(done);
            let part = self
                .memory
                .accessible(at, len.saturating_sub(done).min(CHUNK), false);
            let step = if part == 0 {
                Err(Errno::EFAULT)
            } else {
                buf.resize(part as usize, 0);
                self.memory
                    .read(host, at, &mut buf)
                    .and_then(|()| host.write_console(stream, &buf).map_err(Errno::from))
            };
            match step {
                Ok(0) => break,
                Ok(n) => done = done.saturating_add(n as u64),
                // What was written before the error counts; the next call reports the error.
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
            }
        }
        Ok(done)
    }

    /// `readv` and `writev`: `one` for each buffer until one is not filled.
    pub(crate) fn vectored<H: Host>(
        &mut self,
        host: &mut H,
        fd: u64,
        vectors: u64,
        count: u64,
        one: impl Fn(&mut Self, &mut H, u64, u64, u64) -> Reply,
    ) -> Reply {
        self.files.get(fd)?;
        if count > MAX_VECTORS {
            return Err(Errno::EINVAL);
        }
        let mut table = alloc::vec![0; count.saturating_mul(16) as usize];
        self.memory.read(host, vectors, &mut table)?;
        let table: Vec<[u64; 2]> = table
            .as_chunks::<16>()
            .0
            .iter()
            .filter_map(|entry| words(entry))
            .collect();
        let total = table
            .iter()
            .try_fold(0u64, |sum, [_, len]| sum.checked_add(*len));
        if total.is_none_or(|t| i64::try_from(t).is_err()) {
            return Err(Errno::EINVAL);
        }
        let mut done = 0u64;
        for [addr, len] in table.into_iter().filter(|[_, len]| *len != 0) {
            match one(self, host, fd, addr, len) {
                Ok(n) => {
                    done = done.saturating_add(n);
                    if n < len {
                        break;
                    }
                }
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
            }
        }
        Ok(done)
    }

    pub(crate) fn dup2(&mut self, old: u64, new: u64) -> Reply {
        if int(old) == int(new) {
            return self.files.get(old).map(|_| u64::from(int(new)));
        }
        self.files.duplicate_to(old, new, self.open_files(), false)
    }

    pub(crate) fn dup3(&mut self, old: u64, new: u64, flags: u64) -> Reply {
        if int(old) == int(new) || int(flags) & !raw::O_CLOEXEC != 0 {
            return Err(Errno::EINVAL);
        }
        self.files
            .duplicate_to(old, new, self.open_files(), int(flags) != 0)
    }

    pub(crate) fn fcntl(&mut self, fd: u64, command: u64, arg: u64) -> Reply {
        let file = self.files.get(fd)?;
        match int(command) {
            command @ (raw::F_DUPFD | raw::F_DUPFD_CLOEXEC) => {
                let limit = self.open_files();
                let lowest = usize::try_from(int(arg))
                    .ok()
                    .filter(|n| *n < limit)
                    .ok_or(Errno::EINVAL)?;
                self.files
                    .duplicate(fd, lowest, limit, command == raw::F_DUPFD_CLOEXEC)
            }
            raw::F_GETFD => Ok(u64::from(self.files.close_on_exec(fd)?)),
            raw::F_SETFD => {
                self.files
                    .set_close_on_exec(fd, arg & u64::from(raw::FD_CLOEXEC) != 0)?;
                Ok(0)
            }
            raw::F_GETFL if file == File::Input => Ok(u64::from(raw::O_RDONLY)),
            raw::F_GETFL => Ok(u64::from(raw::O_WRONLY)),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn ioctl(&mut self, host: &mut impl Host, fd: u64, request: u64, arg: u64) -> Reply {
        self.files.get(fd)?;
        let (columns, rows) = host.console_size().ok_or(Errno::ENOTTY)?;
        match int(request) {
            ioctl::TIOCGWINSZ => {
                let [[a, b], [c, d]] = [rows.to_le_bytes(), columns.to_le_bytes()];
                self.memory.write(host, arg, &[a, b, c, d, 0, 0, 0, 0])?;
                Ok(0)
            }
            _ => Err(Errno::ENOTTY),
        }
    }

    pub(crate) fn fstat(&mut self, host: &mut impl Host, fd: u64, addr: u64) -> Reply {
        self.files.get(fd)?;
        // A terminal is a character device; anything else that carries bytes looks like a pipe.
        let mode = if host.console_size().is_some() {
            raw::S_IFCHR | 0o620
        } else {
            raw::S_IFIFO | 0o600
        };
        let user = self.config.user;
        let stat = Stat {
            nlink: 1,
            mode,
            uid: user,
            gid: user,
            ..Stat::default()
        };
        self.memory.write(host, addr, &stat.to_bytes())?;
        Ok(0)
    }

    pub(crate) fn poll_milliseconds(
        &mut self,
        host: &mut impl Host,
        fds: u64,
        count: u64,
        timeout: u64,
    ) -> Reply {
        let wait =
            u64::try_from(int(timeout) as i32).map_or(u64::MAX, |ms| ms.saturating_mul(NS_PER_MS));
        let deadline = host.now(Clock::Monotonic).saturating_add(wait);
        self.poll(host, fds, count, deadline)
    }

    /// The signal mask argument matters only when a signal can interrupt the call.
    pub(crate) fn ppoll(
        &mut self,
        host: &mut impl Host,
        fds: u64,
        count: u64,
        timeout: u64,
    ) -> Reply {
        let wait = self.duration(host, timeout)?;
        let deadline = host.now(Clock::Monotonic).saturating_add(wait);
        self.poll(host, fds, count, deadline)
    }

    fn poll(&mut self, host: &mut impl Host, fds: u64, count: u64, deadline: u64) -> Reply {
        if count > self.open_files() as u64 {
            return Err(Errno::EINVAL);
        }
        let mut table = alloc::vec![0; (count as usize).saturating_mul(POLLFD)];
        self.memory.read(host, fds, &mut table)?;
        let mut ready = self.poll_once(host, &mut table, 0);
        if ready == 0 {
            let waits_for_input = table
                .as_chunks::<POLLFD>()
                .0
                .iter()
                .any(|entry| self.wants_input(entry));
            if waits_for_input {
                host.wait_console(deadline);
            } else {
                host.sleep_until(deadline);
            }
            ready = self.poll_once(host, &mut table, 0);
        }
        self.memory.write(host, fds, &table)?;
        Ok(ready)
    }

    fn wants_input(&self, entry: &[u8; POLLFD]) -> bool {
        let [a, b, c, d, events, ..] = *entry;
        let fd = u32::from_le_bytes([a, b, c, d]);
        u32::from(events) & raw::POLLIN != 0 && self.files.get(u64::from(fd)) == Ok(File::Input)
    }

    /// Fill in `revents` and count the entries that have any.
    fn poll_once(&self, host: &mut impl Host, table: &mut [u8], deadline: u64) -> u64 {
        let mut ready = 0u64;
        for entry in table.as_chunks_mut::<POLLFD>().0 {
            let wants_input = self.wants_input(entry);
            let [a, b, c, d, events, _, result, result_high] = entry;
            let fd = u32::from_le_bytes([*a, *b, *c, *d]);
            let revents = match self.files.get(u64::from(fd)) {
                // A negative descriptor is skipped.
                _ if fd as i32 >= 0 && self.files.get(u64::from(fd)).is_err() => raw::POLLNVAL,
                Ok(File::Output(_)) => u32::from(*events) & raw::POLLOUT,
                Ok(File::Input) if wants_input && host.wait_console(deadline) => raw::POLLIN,
                _ => 0,
            };
            [*result, *result_high] = (revents as u16).to_le_bytes();
            ready = ready.saturating_add(u64::from(revents != 0));
        }
        ready
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the system call has six arguments"
    )]
    pub(crate) fn mmap(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        prot: u64,
        flags: u64,
        fd: u64,
        offset: u64,
    ) -> Reply {
        let flags = int(flags);
        // Private and shared are the same as long as no other process shares the memory.
        if !matches!(
            flags & raw::MAP_TYPE,
            raw::MAP_PRIVATE | raw::MAP_SHARED | raw::MAP_SHARED_VALIDATE
        ) || !offset.is_multiple_of(crate::memory::PAGE)
            || flags & raw::MAP_HUGETLB != 0
        {
            return Err(Errno::EINVAL);
        }
        let prot = protection(prot)?;
        if flags & raw::MAP_ANONYMOUS == 0 {
            // Input and output cannot be mapped.
            self.files.get(fd)?;
            return Err(Errno::ENODEV);
        }
        let place = if flags & raw::MAP_FIXED_NOREPLACE != 0 {
            Place::Free(addr)
        } else if flags & raw::MAP_FIXED != 0 {
            Place::Replace(addr)
        } else {
            Place::Any(addr)
        };
        self.memory.map(host, place, len, prot)
    }

    pub(crate) fn mprotect(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        prot: u64,
    ) -> Reply {
        self.memory
            .protect(host, addr, len, protection(prot)?)
            .map(|()| 0)
    }

    pub(crate) fn mremap(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        old: u64,
        new: u64,
        flags: u64,
    ) -> Reply {
        match int(flags) {
            0 => self.memory.remap(host, addr, old, new, false),
            raw::MREMAP_MAYMOVE => self.memory.remap(host, addr, old, new, true),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn madvise(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        advice: u64,
    ) -> Reply {
        if !addr.is_multiple_of(crate::memory::PAGE) {
            return Err(Errno::EINVAL);
        }
        match int(advice) {
            raw::MADV_DONTNEED => self.memory.discard(host, addr, len).map(|()| 0),
            // Hints. Doing nothing is a correct answer.
            raw::MADV_NORMAL
            | raw::MADV_RANDOM
            | raw::MADV_SEQUENTIAL
            | raw::MADV_WILLNEED
            | raw::MADV_FREE
            | raw::MADV_HUGEPAGE
            | raw::MADV_NOHUGEPAGE
            | raw::MADV_DONTDUMP
            | raw::MADV_DODUMP => Ok(0),
            _ => Err(Errno::EINVAL),
        }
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
        if size != SIGNAL_SET {
            return Err(Errno::EINVAL);
        }
        let before = self.signals.mask();
        if set != 0 {
            let set = u64::from_le_bytes(self.get(host, set)?);
            self.signals.change_mask(int(how), set)?;
        }
        self.put_optional(host, old, &before.to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn rt_sigpending(&mut self, host: &mut impl Host, set: u64, size: u64) -> Reply {
        if size != SIGNAL_SET {
            return Err(Errno::EINVAL);
        }
        self.memory
            .write(host, set, &self.signals.pending().to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn sigaltstack(&mut self, host: &mut impl Host, new: u64, old: u64) -> Reply {
        let before = self.signals.alt_stack;
        if new != 0 {
            let stack = words(&self.get::<24>(host, new)?).ok_or(Errno::EFAULT)?;
            self.signals.set_alt_stack(stack)?;
        }
        self.put_optional(host, old, &bytes::<3, 24>(before))?;
        Ok(0)
    }

    pub(crate) fn clock_gettime(&mut self, host: &mut impl Host, id: u64, addr: u64) -> Reply {
        let ns = match int(id) {
            // CPU time is not measured per program yet. Time since the start is its upper bound.
            raw::CLOCK_PROCESS_CPUTIME_ID | raw::CLOCK_THREAD_CPUTIME_ID => {
                host.now(Clock::Monotonic).saturating_sub(self.started)
            }
            _ => host.now(clock(id)?),
        };
        self.memory.write(host, addr, &layout::timespec(ns))?;
        Ok(0)
    }

    pub(crate) fn clock_getres(&mut self, host: &mut impl Host, id: u64, addr: u64) -> Reply {
        if !matches!(
            int(id),
            raw::CLOCK_PROCESS_CPUTIME_ID | raw::CLOCK_THREAD_CPUTIME_ID
        ) {
            clock(id)?;
        }
        self.put_optional(host, addr, &layout::timespec(1))?;
        Ok(0)
    }

    pub(crate) fn gettimeofday(&mut self, host: &mut impl Host, time: u64, zone: u64) -> Reply {
        let now = host.now(Clock::Real);
        self.put_optional(host, time, &layout::timeval(now))?;
        // The kernel's time zone: always UTC, programs use their own database.
        self.put_optional(host, zone, &[0; 8])?;
        Ok(0)
    }

    pub(crate) fn time(&mut self, host: &mut impl Host, addr: u64) -> Reply {
        let [seconds, _] = words(&layout::timespec(host.now(Clock::Real))).unwrap_or_default();
        self.put_optional(host, addr, &seconds.to_le_bytes())?;
        Ok(seconds)
    }

    /// The `struct timespec` at `addr` in nanoseconds; no limit for a null pointer.
    fn duration(&self, host: &mut impl Host, addr: u64) -> Reply {
        if addr == 0 {
            return Ok(u64::MAX);
        }
        layout::parse_timespec(&self.get::<16>(host, addr)?).ok_or(Errno::EINVAL)
    }

    /// `time` on `clock` as a monotonic time.
    fn monotonic(host: &mut impl Host, clock: Clock, time: u64) -> u64 {
        if clock == Clock::Monotonic || time == u64::MAX {
            return time;
        }
        let left = time.saturating_sub(host.now(clock));
        host.now(Clock::Monotonic).saturating_add(left)
    }

    /// Also `nanosleep`. Nothing interrupts a sleep, so the remaining time is never written.
    pub(crate) fn clock_nanosleep(
        &mut self,
        host: &mut impl Host,
        id: u64,
        flags: u64,
        time: u64,
    ) -> Reply {
        let clock = clock(id)?;
        if time == 0 {
            return Err(Errno::EFAULT);
        }
        let time = self.duration(host, time)?;
        let deadline = if int(flags) & raw::TIMER_ABSTIME != 0 {
            Self::monotonic(host, clock, time)
        } else {
            host.now(Clock::Monotonic).saturating_add(time)
        };
        host.sleep_until(deadline);
        Ok(0)
    }

    /// With one thread nobody else can wake a waiter: a wait ends by its timeout or not at all,
    /// exactly as on Linux.
    pub(crate) fn futex(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        op: u64,
        value: u64,
        time: u64,
        bits: u64,
    ) -> Reply {
        let op = int(op);
        let command = op & !(raw::FUTEX_PRIVATE_FLAG | raw::FUTEX_CLOCK_REALTIME);
        if !addr.is_multiple_of(4) {
            return Err(Errno::EINVAL);
        }
        match command {
            raw::FUTEX_WAKE => Ok(0),
            raw::FUTEX_WAKE_BITSET | raw::FUTEX_WAIT_BITSET if int(bits) == 0 => Err(Errno::EINVAL),
            raw::FUTEX_WAKE_BITSET => Ok(0),
            raw::FUTEX_WAIT | raw::FUTEX_WAIT_BITSET => {
                let time = self.duration(host, time)?;
                if u32::from_le_bytes(self.get(host, addr)?) != int(value) {
                    return Err(Errno::EAGAIN);
                }
                // Relative for the first, absolute for the second.
                let clock = if op & raw::FUTEX_CLOCK_REALTIME != 0 {
                    Clock::Real
                } else {
                    Clock::Monotonic
                };
                let deadline = if command == raw::FUTEX_WAIT {
                    host.now(Clock::Monotonic).saturating_add(time)
                } else {
                    Self::monotonic(host, clock, time)
                };
                host.sleep_until(deadline);
                Err(Errno::ETIMEDOUT)
            }
            _ => Err(Errno::ENOSYS),
        }
    }

    fn is_self(&self, pid: u64) -> Result<(), Errno> {
        if int(pid) == 0 || int(pid) == self.config.pid {
            Ok(())
        } else {
            Err(Errno::ESRCH)
        }
    }

    pub(crate) fn sched_getaffinity(
        &mut self,
        host: &mut impl Host,
        pid: u64,
        size: u64,
        addr: u64,
    ) -> Reply {
        let size = int(size);
        if size < 8 || !size.is_multiple_of(8) {
            return Err(Errno::EINVAL);
        }
        self.is_self(pid)?;
        let unused = 64u32.saturating_sub(self.config.cpus.clamp(1, 64));
        self.memory
            .write(host, addr, &(u64::MAX >> unused).to_le_bytes())?;
        Ok(8)
    }

    pub(crate) fn arch_prctl(&mut self, host: &mut impl Host, code: u64, addr: u64) -> Reply {
        match int(code) {
            raw::ARCH_SET_FS if addr >= self.config.space.end => Err(Errno::EPERM),
            raw::ARCH_SET_FS => {
                host.set_fs_base(addr)?;
                self.fs_base = addr;
                Ok(0)
            }
            ARCH_GET_FS => {
                self.memory.write(host, addr, &self.fs_base.to_le_bytes())?;
                Ok(0)
            }
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn prlimit(
        &mut self,
        host: &mut impl Host,
        pid: u64,
        resource: u64,
        new: u64,
        old: u64,
    ) -> Reply {
        let index = int(resource) as usize;
        let before = *self.limits.get(index).ok_or(Errno::EINVAL)?;
        self.is_self(pid)?;
        if new != 0 {
            let [soft, hard] = words(&self.get::<16>(host, new)?).ok_or(Errno::EFAULT)?;
            if soft > hard {
                return Err(Errno::EINVAL);
            }
            if hard > before[1] {
                return Err(Errno::EPERM);
            }
            if let Some(slot) = self.limits.get_mut(index) {
                *slot = [soft, hard];
            }
        }
        self.put_optional(host, old, &bytes::<2, 16>(before))?;
        Ok(0)
    }

    pub(crate) fn uname(&mut self, host: &mut impl Host, addr: u64) -> Reply {
        let names = [
            "Linux",
            "toren",
            self.config.release,
            "#1 Toren OS",
            "x86_64",
            "(none)",
        ];
        self.memory.write(host, addr, &layout::utsname(names))?;
        Ok(0)
    }

    pub(crate) fn getrandom(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        flags: u64,
    ) -> Reply {
        let (random, insecure) = (raw::GRND_RANDOM, raw::GRND_INSECURE);
        let flags = int(flags);
        if flags & !(raw::GRND_NONBLOCK | random | insecure) != 0
            || flags & (random | insecure) == random | insecure
        {
            return Err(Errno::EINVAL);
        }
        // One chunk per call: a program must accept fewer bytes than it asked for above 256.
        let room = self.memory.accessible(addr, len.min(CHUNK), true);
        if room == 0 && len != 0 {
            return Err(Errno::EFAULT);
        }
        let mut buf = alloc::vec![0; room as usize];
        host.random(&mut buf)?;
        self.memory.write(host, addr, &buf)?;
        Ok(room)
    }
}
