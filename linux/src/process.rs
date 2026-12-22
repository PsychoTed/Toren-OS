// SPDX-License-Identifier: MIT OR Apache-2.0

//! A Linux program: loading it, and answering its system calls.

use crate::elf::PHDR_SIZE;
use crate::files::Files;
use crate::layout::{bytes, words};
use crate::memory::{PAGE, Place, align_up};
use crate::signals::{Delivery, Signals};
use crate::stack;
use crate::{AddressSpace, Clock, ElfError, Errno, Host, HostError, Image, Protection, Range};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use linux_raw_sys::{auxvec as aux, general as nr};

/// Unmapped space below the stack, so that an overflow faults (Linux: 256 pages).
const STACK_GUARD: u64 = 256 * PAGE;
/// The program break starts up to this many pages after the program, at random (as on Linux).
const BRK_RANDOM_PAGES: u64 = 0x2000;
/// Arguments and environment may take at most a quarter of the stack, as on Linux.
const ARGUMENT_SHARE: u64 = 4;
/// Clock ticks per second as programs see them. Always 100 on x86-64 Linux.
const CLOCK_TICKS: u64 = 100;
/// `struct rlimit` value for "no limit".
const UNLIMITED: u64 = u64::MAX;
const OPEN_FILES: u64 = 1024;

/// Everything about the process that the host decides.
#[derive(Clone, Debug)]
pub struct Config {
    /// Addresses the program may use. The host randomizes the end; the stack and the mappings
    /// are placed down from it.
    pub space: Range,
    /// Ranges inside `space` that belong to the library itself.
    pub reserved: Vec<Range>,
    /// Where a position-independent program goes. Random, chosen by the host.
    pub base: u64,
    pub stack_size: u64,
    pub pid: u32,
    /// Both the user and the group. It names nobody and gives no rights.
    pub user: u32,
    /// CPUs the program sees, 1 to 64.
    pub cpus: u32,
    /// CPUID leaf 1, `edx` (`AT_HWCAP`).
    pub hwcap: u32,
    /// The kernel release `uname` reports.
    pub release: &'static str,
}

/// The program to start.
#[derive(Clone, Copy, Debug)]
pub struct Program<'a> {
    pub file: &'a [u8],
    /// Its path as the program sees it.
    pub name: &'a str,
    pub args: &'a [&'a str],
    pub env: &'a [&'a str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadError {
    Elf(ElfError),
    /// The program does not fit in the address space.
    NoSpace,
    /// Arguments and environment are too long or contain a zero byte.
    Arguments,
    Host(HostError),
}

impl From<ElfError> for LoadError {
    fn from(e: ElfError) -> Self {
        LoadError::Elf(e)
    }
}

impl From<HostError> for LoadError {
    fn from(e: HostError) -> Self {
        LoadError::Host(e)
    }
}

/// Registers at the program's first instruction. All others are 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Start {
    pub entry: u64,
    pub stack: u64,
}

/// What the host does after a system call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Put this in `rax` and continue the program.
    Return(u64),
    /// The program ended with this status.
    Exit(u8),
    /// The program was ended by this signal.
    Killed(u32),
}

#[derive(Debug)]
pub struct Process {
    pub(crate) config: Config,
    pub(crate) memory: AddressSpace,
    pub(crate) files: Files,
    pub(crate) signals: Signals,
    /// Soft and hard limit per resource.
    pub(crate) limits: [[u64; 2]; nr::RLIM_NLIMITS as usize],
    pub(crate) fs_base: u64,
    pub(crate) started: u64,
    unsupported: BTreeSet<u32>,
}

impl Process {
    /// Load `program` into the empty address space `config.space`.
    pub fn load(
        host: &mut impl Host,
        config: Config,
        program: Program,
    ) -> Result<(Process, Start), LoadError> {
        let image = Image::parse(program.file)?;
        let base = if image.relocatable { config.base } else { 0 };
        let at = |addr: u64| base.checked_add(addr).ok_or(LoadError::NoSpace);
        let mut memory = AddressSpace::new(config.space.clone(), &config.reserved);

        for s in &image.segments {
            let (start, len) = (at(s.start)?, s.end.saturating_sub(s.start));
            memory
                .map(host, Place::Free(start), len, Protection::ReadWrite)
                .map_err(map_error)?;
            // The range was checked when the file was parsed.
            host.write_memory(
                at(s.data_at)?,
                program.file.get(s.file.clone()).unwrap_or_default(),
            )?;
            memory
                .protect(host, start, len, s.prot)
                .map_err(map_error)?;
        }

        let mut random = [0; 24];
        host.random(&mut random)?;
        let [canary_low, canary_high, gap] = words(&random).unwrap_or_default();
        let brk_gap = (gap % BRK_RANDOM_PAGES).saturating_mul(PAGE);
        memory.set_brk_start(at(image.end())?.saturating_add(brk_gap));

        let stack_size = align_up(config.stack_size).ok_or(LoadError::NoSpace)?;
        let bottom = memory
            .map(host, Place::Any(0), stack_size, Protection::ReadWrite)
            .map_err(map_error)?;
        memory.reserve(bottom.saturating_sub(STACK_GUARD)..bottom);

        let entry = at(image.entry)?;
        let phdrs = image.phdrs.map(at).transpose()?.unwrap_or(0);
        let user = u64::from(config.user);
        let vector = |p: stack::Pointers| {
            alloc::vec![
                (aux::AT_HWCAP, u64::from(config.hwcap)),
                (aux::AT_PAGESZ, PAGE),
                (aux::AT_CLKTCK, CLOCK_TICKS),
                (aux::AT_PHDR, phdrs),
                (aux::AT_PHENT, PHDR_SIZE),
                (aux::AT_PHNUM, u64::from(image.phdr_count)),
                (aux::AT_BASE, 0),
                (aux::AT_FLAGS, 0),
                (aux::AT_ENTRY, entry),
                (aux::AT_UID, user),
                (aux::AT_EUID, user),
                (aux::AT_GID, user),
                (aux::AT_EGID, user),
                (aux::AT_SECURE, 0),
                (aux::AT_RANDOM, p.random),
                (aux::AT_EXECFN, p.exec_name),
                (aux::AT_PLATFORM, p.platform),
            ]
        };
        let initial = stack::build(
            bottom.saturating_add(stack_size),
            stack_size / ARGUMENT_SHARE,
            program.name,
            program.args,
            program.env,
            bytes([canary_low, canary_high]),
            vector,
        )
        .ok_or(LoadError::Arguments)?;
        host.write_memory(initial.pointer, &initial.bytes)?;

        let mut limits = [[UNLIMITED; 2]; nr::RLIM_NLIMITS as usize];
        for (resource, limit) in [
            (nr::RLIMIT_STACK, stack_size),
            (nr::RLIMIT_NOFILE, OPEN_FILES),
            (nr::RLIMIT_CORE, 0),
        ] {
            if let Some(slot) = limits.get_mut(resource as usize) {
                *slot = [limit; 2];
            }
        }
        let process = Process {
            memory,
            files: Files::new(),
            signals: Signals::new(),
            limits,
            fs_base: 0,
            started: host.now(Clock::Monotonic),
            unsupported: BTreeSet::new(),
            config,
        };
        Ok((
            process,
            Start {
                entry,
                stack: initial.pointer,
            },
        ))
    }

    /// System calls the program made that the library does not have. It got `ENOSYS`.
    pub fn unsupported(&self) -> impl Iterator<Item = u32> {
        self.unsupported.iter().copied()
    }

    /// Answer system call `number` with the arguments from `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`.
    pub fn syscall(&mut self, host: &mut impl Host, number: u64, args: [u64; 6]) -> Outcome {
        // Linux looks at the lower half of the register only.
        let number = number as u32;
        let [a, b, c, d, e, f] = args;
        let result = match number {
            nr::__NR_exit | nr::__NR_exit_group => return Outcome::Exit(a as u8),
            nr::__NR_kill | nr::__NR_tkill => return self.deliver(a, b),
            nr::__NR_tgkill if a as u32 != self.config.pid => Err(Errno::ESRCH),
            nr::__NR_tgkill => return self.deliver(b, c),
            nr::__NR_rt_sigprocmask => match self.rt_sigprocmask(host, a, b, c, d) {
                Ok(_) => return self.deliver_pending(),
                e => e,
            },

            nr::__NR_read => self.read(host, a, b, c),
            nr::__NR_write => self.write(host, a, b, c),
            nr::__NR_readv => self.vectored(host, a, b, c, Self::read),
            nr::__NR_writev => self.vectored(host, a, b, c, Self::write),
            nr::__NR_pread64 | nr::__NR_pwrite64 | nr::__NR_lseek => {
                self.files.get(a).and(Err(Errno::ESPIPE))
            }
            nr::__NR_close => self.files.close(a).map(|()| 0),
            nr::__NR_dup => self.files.duplicate(a, 0, self.open_files(), false),
            nr::__NR_dup2 => self.dup2(a, b),
            nr::__NR_dup3 => self.dup3(a, b, c),
            nr::__NR_fcntl => self.fcntl(a, b, c),
            nr::__NR_ioctl => self.ioctl(host, a, b, c),
            nr::__NR_fstat => self.fstat(host, a, b),
            nr::__NR_poll => self.poll_milliseconds(host, a, b, c),
            nr::__NR_ppoll => self.ppoll(host, a, b, c),

            nr::__NR_mmap => self.mmap(host, a, b, c, d, e, f),
            nr::__NR_munmap => self.memory.unmap(host, a, b).map(|()| 0),
            nr::__NR_mprotect => self.mprotect(host, a, b, c),
            nr::__NR_mremap => self.mremap(host, a, b, c, d),
            nr::__NR_madvise => self.madvise(host, a, b, c),
            nr::__NR_brk => Ok(self.memory.set_brk(host, a)),

            nr::__NR_rt_sigaction => self.rt_sigaction(host, a, b, c, d),
            nr::__NR_rt_sigpending => self.rt_sigpending(host, a, b),
            nr::__NR_sigaltstack => self.sigaltstack(host, a, b),

            nr::__NR_clock_gettime => self.clock_gettime(host, a, b),
            nr::__NR_clock_getres => self.clock_getres(host, a, b),
            nr::__NR_gettimeofday => self.gettimeofday(host, a, b),
            nr::__NR_time => self.time(host, a),
            nr::__NR_nanosleep => self.clock_nanosleep(host, u64::from(nr::CLOCK_MONOTONIC), 0, a),
            nr::__NR_clock_nanosleep => self.clock_nanosleep(host, a, b, c),

            nr::__NR_futex => self.futex(host, a, b, c, d, f),
            nr::__NR_sched_yield => {
                host.yield_now();
                Ok(0)
            }
            nr::__NR_sched_getaffinity => self.sched_getaffinity(host, a, b, c),
            nr::__NR_getpid | nr::__NR_gettid | nr::__NR_set_tid_address | nr::__NR_getpgrp => {
                Ok(u64::from(self.config.pid))
            }
            nr::__NR_getppid => Ok(0),
            nr::__NR_getuid | nr::__NR_geteuid | nr::__NR_getgid | nr::__NR_getegid => {
                Ok(u64::from(self.config.user))
            }
            nr::__NR_arch_prctl => self.arch_prctl(host, a, b),
            nr::__NR_prlimit64 => self.prlimit(host, a, b, c, d),
            nr::__NR_getrlimit => self.prlimit(host, 0, a, 0, b),
            nr::__NR_setrlimit => self.prlimit(host, 0, a, b, 0),
            nr::__NR_uname => self.uname(host, a),
            nr::__NR_getrandom => self.getrandom(host, a, b, c),
            // The list is read when a thread dies holding a lock another process waits for.
            // There is no such process, so remembering it changes nothing.
            nr::__NR_set_robust_list => {
                if b == ROBUST_LIST_SIZE {
                    Ok(0)
                } else {
                    Err(Errno::EINVAL)
                }
            }
            _ => {
                self.unsupported.insert(number);
                Err(Errno::ENOSYS)
            }
        };
        Outcome::Return(result.unwrap_or_else(Errno::to_register))
    }

    /// `kill`, `tkill` and `tgkill` to the program itself. No other process can be named.
    fn deliver(&mut self, target: u64, signal: u64) -> Outcome {
        let target = target as u32;
        let signal = signal as u32;
        let result = if target != self.config.pid && target != 0 {
            Err(Errno::ESRCH)
        } else if signal == 0 {
            Ok(Delivery::Ignored)
        } else {
            self.signals.raise(signal)
        };
        match result {
            Ok(Delivery::Kill(signal)) => Outcome::Killed(signal),
            Ok(_) => Outcome::Return(0),
            Err(e) => Outcome::Return(e.to_register()),
        }
    }

    fn deliver_pending(&mut self) -> Outcome {
        while let Some(signal) = self.signals.next() {
            match self.signals.raise(signal) {
                Ok(Delivery::Kill(signal)) => return Outcome::Killed(signal),
                Ok(_) => {}
                Err(e) => return Outcome::Return(e.to_register()),
            }
        }
        Outcome::Return(0)
    }

    pub(crate) fn open_files(&self) -> usize {
        let limit = self
            .limits
            .get(nr::RLIMIT_NOFILE as usize)
            .map_or(0, |l| l[0]);
        limit.min(OPEN_FILES) as usize
    }
}

/// `sizeof(struct robust_list_head)`.
const ROBUST_LIST_SIZE: u64 = 24;

/// Loading maps memory only; its errors are about space.
fn map_error(e: Errno) -> LoadError {
    match e {
        Errno::EACCES => LoadError::Host(HostError::Denied),
        Errno::ENOSYS => LoadError::Host(HostError::NotSupported),
        _ => LoadError::NoSpace,
    }
}
