// SPDX-License-Identifier: MIT OR Apache-2.0

//! One function per system call that needs more than a line. Pointers and sizes come straight from
//! the program; the names follow the Linux manual pages, which are the specification.

use crate::file_calls::fill;
use crate::files::Object;
use crate::layout::{self, bytes, words};
use crate::memory::{Access, CHUNK, Place, SharedFile, Unloaded};
use crate::{Clock, Errno, Files, Host, HostError, Process, Processes, Protection};
use linux_raw_sys::{general as raw, prctl};

pub(crate) type Reply = Result<u64, Errno>;

/// `arch_prctl(2)`; not in `linux-raw-sys`.
const ARCH_SET_GS: u32 = 0x1001;
const ARCH_GET_FS: u32 = 0x1003;
const ARCH_GET_GS: u32 = 0x1004;

/// An `int` or `unsigned int` argument: the upper half of the register does not count.
pub(crate) fn int(arg: u64) -> u32 {
    arg as u32
}

/// `faults` as in [`crate::Config`].
fn protection(prot: u64, faults: bool) -> Result<Access, Errno> {
    let known = u64::from(raw::PROT_READ | raw::PROT_WRITE | raw::PROT_EXEC | raw::PROT_SEM);
    if prot & !known != 0 {
        return Err(Errno::EINVAL);
    }
    let has = |bit: u32| prot & u64::from(bit) != 0;
    let prot = match (has(raw::PROT_WRITE), has(raw::PROT_EXEC)) {
        (true, true) if faults => return Ok(Access::WRITE_AND_EXECUTE),
        // The same answer as from Linux with SELinux's execmem rule.
        (true, true) => return Err(Errno::EACCES),
        (true, false) => Protection::ReadWrite,
        (false, true) => Protection::ReadExecute,
        (false, false) if has(raw::PROT_READ) => Protection::Read,
        (false, false) => Protection::None,
    };
    Ok(prot.into())
}

/// Which host clock serves a Linux clock.
pub(crate) fn clock(id: u64) -> Result<Clock, Errno> {
    match int(id) {
        raw::CLOCK_REALTIME | raw::CLOCK_REALTIME_COARSE => Ok(Clock::Real),
        raw::CLOCK_MONOTONIC
        | raw::CLOCK_MONOTONIC_RAW
        | raw::CLOCK_MONOTONIC_COARSE
        | raw::CLOCK_BOOTTIME => Ok(Clock::Monotonic),
        _ => Err(Errno::EINVAL),
    }
}

/// The part after the last slash, cut to 15 bytes and a zero.
pub(crate) fn short_name(path: &[u8]) -> [u8; 16] {
    let name = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
    core::array::from_fn(|i| {
        if i < 15 {
            name.get(i).copied().unwrap_or(0)
        } else {
            0
        }
    })
}

impl Process {
    /// Copy a structure of `N` bytes from the program.
    pub(crate) fn get<const N: usize>(
        &self,
        host: &mut impl Host,
        addr: u64,
    ) -> Result<[u8; N], Errno> {
        let mut buf = [0; N];
        self.memory.read(host, addr, &mut buf)?;
        Ok(buf)
    }

    /// Copy a structure to the program, unless it passed a null pointer.
    pub(crate) fn put_optional(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        data: &[u8],
    ) -> Result<(), Errno> {
        if addr == 0 {
            Ok(())
        } else {
            self.memory.write(host, addr, data)
        }
    }

    /// Only the thread's name. The other options are about features that are not there.
    pub(crate) fn prctl(&mut self, host: &mut impl Host, option: u64, args: [u64; 4]) -> Reply {
        if let Some(reply) = self.rights_control(int(option), args) {
            return reply;
        }
        if let Some(reply) = self.filter_control(host, int(option), args) {
            return reply;
        }
        let [arg, ..] = args;
        match int(option) {
            prctl::PR_SET_NAME => {
                let name = self.memory.read_text(host, arg, 16)?;
                self.thread.name = short_name(&name);
                if self.thread.number == self.config.pid {
                    self.introduce(host);
                }
            }
            prctl::PR_SET_PDEATHSIG => {
                let signal = u32::try_from(arg).map_err(|_| Errno::EINVAL)?;
                if signal > raw::_NSIG {
                    return Err(Errno::EINVAL);
                }
                host.processes().end_with_parent(signal);
            }
            prctl::PR_SET_PTRACER => self.let_in(host, arg)?,
            prctl::PR_GET_NAME => self.memory.write(host, arg, &self.thread.name)?,
            _ => return Err(Errno::EINVAL),
        }
        Ok(0)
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
        if !matches!(
            flags & raw::MAP_TYPE,
            raw::MAP_PRIVATE | raw::MAP_SHARED | raw::MAP_SHARED_VALIDATE
        ) || !offset.is_multiple_of(crate::memory::PAGE)
            || flags & raw::MAP_HUGETLB != 0
        {
            return Err(Errno::EINVAL);
        }
        let access = protection(prot, self.config.faults)?;
        let place = if flags & raw::MAP_FIXED_NOREPLACE != 0 {
            Place::Free(addr)
        } else if flags & raw::MAP_FIXED != 0 {
            Place::Replace(addr)
        } else {
            Place::Any(addr)
        };
        let shared = flags & raw::MAP_TYPE != raw::MAP_PRIVATE;
        if flags & raw::MAP_ANONYMOUS == 0
            && let Object::Card(card) = self.files.get(fd)?.object
        {
            return match access.only() {
                Some(prot) if shared && prot != Protection::ReadExecute => {
                    self.map_card(host, card, place, [len, offset], prot)
                }
                _ => Err(Errno::EINVAL),
            };
        }
        let file = if flags & raw::MAP_ANONYMOUS != 0 {
            None
        } else {
            Some(self.mapped_file(fd)?)
        };
        let Some((node, writable)) = file else {
            if shared {
                return self.map_shared_memory(host, place, len, access);
            }
            return self.memory.map(host, place, len, access);
        };
        if shared {
            if access.writable() && !writable {
                return Err(Errno::EACCES);
            }
            let seals = host.files().seals(node).unwrap_or(0);
            let writable = writable && seals & (raw::F_SEAL_WRITE | raw::F_SEAL_FUTURE_WRITE) == 0;
            if access.writable() && !writable {
                return Err(Errno::EPERM);
            }
            let file = SharedFile {
                node,
                offset,
                writable,
            };
            let shared = match access.only() {
                Some(prot) if prot != Protection::ReadExecute => {
                    self.memory.map_file(host, place, len, prot, file)
                }
                _ => Err(Errno::ENOSYS),
            };
            match shared {
                // A copy is as good for a program that only reads a file that nobody changes.
                Err(Errno::ENOSYS) if !access.writable() => {}
                Err(Errno::ENOSYS) => return Err(Errno::ENODEV),
                result => return result,
            }
        }
        if let Some(prot) = access.only() {
            let file = Unloaded {
                node,
                offset,
                zeros_from: None,
            };
            if let Some(start) = self.memory.map_later(host, place, len, prot, file)? {
                return Ok(start);
            }
        }
        let start = self.memory.map_to_fill(host, place, len)?;
        let filled = fill(host, node, offset, start, len).map_err(Errno::from);
        let done = filled.and_then(|()| self.memory.protect(host, start, len, access));
        if let Err(e) = done {
            self.memory.unmap(host, start, len)?;
            return Err(e);
        }
        Ok(start)
    }

    /// Memory that the children of this program will share: a file that nobody can open.
    fn map_shared_memory(
        &mut self,
        host: &mut impl Host,
        place: Place,
        len: u64,
        access: Access,
    ) -> Reply {
        let prot = access.only().filter(|p| *p != Protection::ReadExecute);
        let now = host.now(Clock::Real);
        let made = prot.map(|prot| Ok((prot, host.files().create_memory(0, 0, now)?)));
        let (prot, node) = match made {
            // No program can write to code, so a copy for each is as good. Where the host cannot do it they get
            // one too.
            None | Some(Err(HostError::NotSupported)) => {
                return self.memory.map(host, place, len, access);
            }
            Some(made) => made?,
        };
        let file = SharedFile {
            node,
            offset: 0,
            writable: true,
        };
        let mapped = self.memory.map_file(host, place, len, prot, file);
        // From here on the mapping holds it.
        host.files().release(node);
        mapped
    }

    pub(crate) fn mprotect(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        prot: u64,
    ) -> Reply {
        self.memory
            .protect(host, addr, len, protection(prot, self.config.faults)?)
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

    pub(crate) fn msync(&mut self, host: &mut impl Host, addr: u64, len: u64, flags: u64) -> Reply {
        let flags = int(flags);
        let both = raw::MS_ASYNC | raw::MS_SYNC;
        if flags & !(both | raw::MS_INVALIDATE) != 0
            || flags & both == both
            || !addr.is_multiple_of(crate::memory::PAGE)
        {
            return Err(Errno::EINVAL);
        }
        let (whole, file) = self.memory.shares_file(addr, len)?;
        // For `MS_ASYNC` Linux does nothing either.
        if file && flags & raw::MS_SYNC != 0 {
            host.files().sync()?;
        }
        if whole { Ok(0) } else { Err(Errno::ENOMEM) }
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

    pub(crate) fn clock_gettime(&mut self, host: &mut impl Host, id: u64, addr: u64) -> Reply {
        let ns = match int(id) {
            // CPU time is not measured per program yet. Time since the start is its upper bound.
            raw::CLOCK_PROCESS_CPUTIME_ID | raw::CLOCK_THREAD_CPUTIME_ID => {
                host.now(Clock::Monotonic).saturating_sub(self.started)
            }
            _ => match clock(id)? {
                Clock::Real => self.real_time(host),
                clock => host.now(clock),
            },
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
        let now = self.real_time(host);
        self.put_optional(host, time, &layout::timeval(now))?;
        // The kernel's time zone: always UTC, programs use their own database.
        self.put_optional(host, zone, &[0; 8])?;
        Ok(0)
    }

    pub(crate) fn time(&mut self, host: &mut impl Host, addr: u64) -> Reply {
        let [seconds, _] = words(&layout::timespec(self.real_time(host))).unwrap_or_default();
        self.put_optional(host, addr, &seconds.to_le_bytes())?;
        Ok(seconds)
    }

    /// The `struct timespec` at `addr` in nanoseconds; no limit for a null pointer.
    pub(crate) fn duration(&self, host: &mut impl Host, addr: u64) -> Reply {
        if addr == 0 {
            return Ok(u64::MAX);
        }
        layout::parse_timespec(&self.get::<16>(host, addr)?).ok_or(Errno::EINVAL)
    }

    /// `time` on `clock` as a monotonic time.
    pub(crate) fn monotonic(host: &mut impl Host, clock: Clock, time: u64) -> u64 {
        if clock == Clock::Monotonic || time == u64::MAX {
            return time;
        }
        let left = time.saturating_sub(host.now(clock));
        host.now(Clock::Monotonic).saturating_add(left)
    }

    /// Also `nanosleep`. `left` is where the remaining time goes when a signal ends the sleep.
    pub(crate) fn clock_nanosleep(
        &mut self,
        host: &mut impl Host,
        id: u64,
        flags: u64,
        time: u64,
        left: u64,
    ) -> Reply {
        let clock = clock(id)?;
        if time == 0 {
            return Err(Errno::EFAULT);
        }
        let time = self.duration(host, time)?;
        let deadline = if int(flags) & raw::TIMER_ABSTIME != 0 {
            Self::monotonic(host, clock, time)
        } else {
            self.deadline(host, time)
        };
        let slept = self.wait(host, &[], deadline);
        if slept == Err(Errno::EINTR) && int(flags) & raw::TIMER_ABSTIME == 0 {
            let rest = deadline.saturating_sub(host.now(Clock::Monotonic));
            self.put_optional(host, left, &layout::timespec(rest))?;
        }
        slept.map(|_| 0)
    }

    pub(crate) fn is_self(&self, pid: u64) -> Result<(), Errno> {
        let pid = self.meant(int(pid));
        if pid == 0 || self.has_thread(pid) || pid == self.config.pid {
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
        self.memory
            .write(host, addr, &self.processors().to_le_bytes())?;
        Ok(8)
    }

    /// A bit for each processor that the program knows of.
    fn processors(&self) -> u64 {
        u64::MAX >> 64u32.saturating_sub(self.config.cpus.clamp(1, 64))
    }

    /// Nothing is chosen: the host decides on which processor a thread runs. A choice without any that the program knows of is refused.
    pub(crate) fn sched_setaffinity(
        &mut self,
        host: &mut impl Host,
        pid: u64,
        size: u64,
        addr: u64,
    ) -> Reply {
        let mut wanted = [0; 8];
        let size = (int(size) as usize).min(wanted.len());
        if let Some(wanted) = wanted.get_mut(..size) {
            self.memory.read(host, addr, wanted)?;
        }
        if self.is_self(pid).is_err() {
            // Whether another program has such a thread.
            self.tkill(host, pid, 0).map_err(|_| Errno::ESRCH)?;
        }
        match u64::from_le_bytes(wanted) & self.processors() {
            0 => Err(Errno::EINVAL),
            _ => Ok(0),
        }
    }

    pub(crate) fn arch_prctl(&mut self, host: &mut impl Host, code: u64, addr: u64) -> Reply {
        let mut bases = self.thread.bases;
        match int(code) {
            raw::ARCH_SET_FS => bases.fs = addr,
            ARCH_SET_GS => bases.gs = addr,
            ARCH_GET_FS => {
                return self
                    .memory
                    .write(host, addr, &bases.fs.to_le_bytes())
                    .map(|()| 0);
            }
            ARCH_GET_GS => {
                return self
                    .memory
                    .write(host, addr, &bases.gs.to_le_bytes())
                    .map(|()| 0);
            }
            _ => return Err(Errno::EINVAL),
        }
        if addr >= self.config.space.end {
            return Err(Errno::EPERM);
        }
        host.set_bases(bases)?;
        self.thread.bases = bases;
        Ok(0)
    }

    /// A segment for FS in 32-bit code. Wine asks for it for each thread of a 32-bit Windows program, with a
    /// system call of 32-bit Linux, since 64-bit Linux does not have it (`Process::exception`). The program
    /// then jumps between 32-bit and 64-bit code by itself. Linux has room for three of them; here there is
    /// one, the first, and only of the kind that such a program has: data that can be written, up to 4 GiB.
    pub(crate) fn set_thread_area(&mut self, host: &mut impl Host, addr: u64) -> Reply {
        const FIRST: u32 = 12;
        /// Bits of the flags (`struct user_desc`): 32-bit, the kind, read-only and not present. The rest does
        /// not matter to such a segment.
        const KIND: u32 = 0b10_1111;
        const DATA: u32 = 0b00_0001;
        /// The limit counts bytes or pages, and this is its largest value.
        const LIMIT: u32 = 0xF_FFFF;
        let [entry_and_base, limit_and_flags] =
            words(&self.get::<16>(host, addr)?).ok_or(Errno::EFAULT)?;
        let halves = |word: u64| [word as u32, (word >> 32) as u32];
        let ([entry, base], [limit, flags]) = (halves(entry_and_base), halves(limit_and_flags));
        match entry {
            FIRST => {}
            u32::MAX if self.thread.data32.is_none() => {}
            u32::MAX => return Err(Errno::ESRCH),
            _ => return Err(Errno::EINVAL),
        }
        if flags & KIND != DATA || limit < LIMIT {
            return Err(Errno::EINVAL);
        }
        host.set_data32(base)?;
        self.thread.data32 = Some(base);
        if entry != FIRST {
            self.memory.write(host, addr, &FIRST.to_le_bytes())?;
        }
        Ok(0)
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
            // Also in the apps' `/etc/hosts`.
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
