// SPDX-License-Identifier: MIT OR Apache-2.0

//! `seccomp(2)`: filters that a program puts on its own system calls, as browsers do before they show a page.
//!
//! **A filter here protects nothing by itself.** The library that runs it is in the program's own process, so whoever
//! takes the program over can go around it. So [`Process::add_filter`] only accepts one when what it promises is made true by
//! somebody else: a filter that never lets the program open a file by its name takes all files away from the process for
//! good, and with them the keyboard, the terminal, the names of sockets and all other programs ([`Host::confine`]), and one
//! that lets it make no connections takes the network. A filter that leaves files open gets `EINVAL`, as from a Linux
//! that was built without filters: the program must not believe that it is locked in when it is not (ADR-0063).
//!
//! The filter runs all the same, because programs need its answers. Browsers have the calls that it stops made by another
//! process, which they learn of by `SIGSYS`.

use crate::bpf::{Filter, INSTRUCTION, MAX_LENGTH, X86_64, any_call, call};
use crate::calls::{Reply, int};
use crate::files::Object;
use crate::signals::{Detail, Info};
use crate::system_files::NOWHERE;
use crate::{Errno, Host, Outcome, Process, Registers};
use alloc::sync::Arc;
use alloc::vec::Vec;
use linux_raw_sys::{general as nr, prctl, ptrace as raw};

/// All filters of a thread together, where each counts for this many more than it has.
const MAX_TOTAL: usize = 32768;
const EXTRA: usize = 4;
/// `seccomp` returns no thread that does not fit (`SECCOMP_FILTER_FLAG_TSYNC`).
const FLAGS: u32 = raw::SECCOMP_FILTER_FLAG_TSYNC
    | raw::SECCOMP_FILTER_FLAG_LOG
    | raw::SECCOMP_FILTER_FLAG_SPEC_ALLOW;

/// The calls that open, run, make or change something by its name. Those that only look are not here: a program that may
/// still make them finds nothing.
const NAMES: [u32; 32] = [
    nr::__NR_open,
    nr::__NR_openat,
    nr::__NR_openat2,
    nr::__NR_creat,
    nr::__NR_open_by_handle_at,
    nr::__NR_execve,
    nr::__NR_execveat,
    nr::__NR_truncate,
    nr::__NR_rename,
    nr::__NR_renameat,
    nr::__NR_renameat2,
    nr::__NR_mkdir,
    nr::__NR_mkdirat,
    nr::__NR_mknod,
    nr::__NR_mknodat,
    nr::__NR_rmdir,
    nr::__NR_unlink,
    nr::__NR_unlinkat,
    nr::__NR_link,
    nr::__NR_linkat,
    nr::__NR_symlink,
    nr::__NR_symlinkat,
    nr::__NR_chmod,
    nr::__NR_fchmodat,
    nr::__NR_chown,
    nr::__NR_lchown,
    nr::__NR_fchownat,
    nr::__NR_utime,
    nr::__NR_utimes,
    nr::__NR_futimesat,
    nr::__NR_utimensat,
    nr::__NR_setxattr,
];

/// The filters of a thread, the oldest first. Nothing takes one away.
#[derive(Clone, Debug, Default)]
pub(crate) struct Filters(Vec<Arc<Filter>>);

impl Filters {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The strongest answer, of the newest filter that gives it.
    fn run(&self, call: &crate::bpf::Call) -> u32 {
        let answers = self.0.iter().rev().map(|filter| filter.run(call));
        // Of the same ones `min_by_key` takes the first.
        answers
            .min_by_key(|answer| (answer & raw::SECCOMP_RET_ACTION_FULL) as i32)
            .unwrap_or(raw::SECCOMP_RET_ALLOW)
    }

    /// Whether they can let such a call pass.
    fn may_allow(&self, number: u32) -> bool {
        let call = any_call(number, X86_64);
        self.0.iter().all(|filter| filter.may_allow(&call))
    }

    /// Whether these are what `others` began with.
    fn begin(&self, others: &Filters) -> bool {
        self.0.len() <= others.0.len()
            && self.0.iter().zip(&others.0).all(|(a, b)| Arc::ptr_eq(a, b))
    }

    /// With one more, if there is room.
    pub fn with(&self, filter: Filter) -> Result<Filters, Errno> {
        let sizes = self.0.iter().map(|filter| filter.len());
        let sizes = sizes.chain([filter.len()]);
        let total = sizes.fold(0, |total: usize, size| {
            total.saturating_add(size).saturating_add(EXTRA)
        });
        if total > MAX_TOTAL.saturating_add(EXTRA) {
            return Err(Errno::ENOMEM);
        }
        let mut filters = self.clone();
        filters.0.push(Arc::new(filter));
        Ok(filters)
    }
}

impl Process {
    /// What the current thread's filters say about the call that it makes, before anything else looks at it. `None` if it
    /// can go on.
    pub(crate) fn filter(
        &mut self,
        host: &mut impl Host,
        architecture: u32,
        registers: &mut Registers,
    ) -> Option<Outcome> {
        // It was asked when the call began.
        let waits = self.thread.call.as_ref().is_some_and(|call| call.waits);
        if self.thread.filters.is_empty() || waits {
            return None;
        }
        let Registers {
            rdi, rsi, rdx, r10, ..
        } = *registers;
        let number = registers.rax as u32;
        let arguments = match architecture {
            X86_64 => [rdi, rsi, rdx, r10, registers.r8, registers.r9],
            _ => [registers.rbx, registers.rcx, rdx, rsi, rdi, registers.rbp]
                .map(|long| long & 0xFFFF_FFFF),
        };
        let known = call(number, architecture, registers.rip, arguments);
        let answer = self.thread.filters.run(&known);
        let data = answer & raw::SECCOMP_RET_DATA;
        // A number that no call has: it is not made again after a signal.
        let answered = u32::MAX;
        Some(match answer & raw::SECCOMP_RET_ACTION_FULL {
            raw::SECCOMP_RET_ALLOW | raw::SECCOMP_RET_LOG => return None,
            raw::SECCOMP_RET_ERRNO => {
                let result = Errno::from_filter(data).map_or(Ok(0), Err);
                self.finish(host, registers, answered, result)
            }
            // The handler finds the number of the call still in `rax`, and puts the answer there.
            raw::SECCOMP_RET_TRAP => {
                let info = Info {
                    signal: nr::SIGSYS,
                    code: nr::SYS_SECCOMP as i32,
                    detail: Detail::Call {
                        address: registers.rip,
                        number,
                        architecture,
                        data,
                    },
                };
                self.force(host, registers, info)
            }
            // Nobody traces it, or listens.
            raw::SECCOMP_RET_TRACE | raw::SECCOMP_RET_USER_NOTIF => {
                self.finish(host, registers, answered, Err(Errno::ENOSYS))
            }
            raw::SECCOMP_RET_KILL_THREAD if !self.threads.is_empty() => self.exit_thread(host, 0),
            _ => Outcome::Killed(nr::SIGSYS),
        })
    }

    pub(crate) fn seccomp(
        &mut self,
        host: &mut impl Host,
        operation: u64,
        flags: u64,
        address: u64,
    ) -> Reply {
        match (int(operation), int(flags)) {
            (raw::SECCOMP_SET_MODE_FILTER, flags) => self.add_filter(host, flags, address),
            (raw::SECCOMP_GET_ACTION_AVAIL, 0) => {
                let known = [
                    raw::SECCOMP_RET_KILL_PROCESS,
                    raw::SECCOMP_RET_KILL_THREAD,
                    raw::SECCOMP_RET_TRAP,
                    raw::SECCOMP_RET_ERRNO,
                    raw::SECCOMP_RET_TRACE,
                    raw::SECCOMP_RET_LOG,
                    raw::SECCOMP_RET_ALLOW,
                ];
                let asked = u32::from_le_bytes(self.get(host, address)?);
                if known.contains(&asked) {
                    Ok(0)
                } else {
                    Err(Errno::EOPNOTSUPP)
                }
            }
            // The mode without a filter, which leaves four calls, and what belongs to a listener.
            _ => Err(Errno::EINVAL),
        }
    }

    /// `prctl` about filters. `None` if `option` is about something else.
    pub(crate) fn filter_control(
        &mut self,
        host: &mut impl Host,
        option: u32,
        [mode, address, ..]: [u64; 4],
    ) -> Option<Reply> {
        Some(match option {
            prctl::PR_GET_SECCOMP if self.thread.filters.is_empty() => {
                Ok(raw::SECCOMP_MODE_DISABLED.into())
            }
            prctl::PR_GET_SECCOMP => Ok(raw::SECCOMP_MODE_FILTER.into()),
            prctl::PR_SET_SECCOMP if mode == u64::from(raw::SECCOMP_MODE_FILTER) => {
                self.add_filter(host, 0, address)
            }
            prctl::PR_SET_SECCOMP => Err(Errno::EINVAL),
            _ => return None,
        })
    }

    fn add_filter(&mut self, host: &mut impl Host, flags: u32, address: u64) -> Reply {
        if self.no_filters || flags & !FLAGS != 0 {
            return Err(Errno::EINVAL);
        }
        // `struct sock_fprog`
        let [size, at] = crate::layout::words(&self.get::<16>(host, address)?).unwrap_or_default();
        let count = usize::from(size as u16);
        if count == 0 || count > MAX_LENGTH {
            return Err(Errno::EINVAL);
        }
        if !self.rights.may_filter() {
            return Err(Errno::EACCES);
        }
        let mut code = alloc::vec![0; count.saturating_mul(INSTRUCTION)];
        self.memory.read(host, at, &mut code)?;
        let filter = Filter::new(&code).ok_or(Errno::EINVAL)?;
        let filters = self.thread.filters.with(filter)?;

        let for_all = flags & raw::SECCOMP_FILTER_FLAG_TSYNC != 0;
        if for_all {
            let mut others = self.threads.values();
            let other = others.find(|other| !other.filters.begin(&self.thread.filters));
            if let Some(other) = other {
                return Ok(self.shown(other.number).into());
            }
        }
        self.make_true(host, &filters, for_all)?;
        if for_all {
            for other in self.threads.values_mut() {
                other.filters = filters.clone();
            }
        }
        self.thread.filters = filters;
        Ok(0)
    }

    /// Take from the process for good what these filters never let it use. An error if that would be less than they
    /// promise, and then nothing has changed.
    fn make_true(
        &mut self,
        host: &mut impl Host,
        filters: &Filters,
        for_all: bool,
    ) -> Result<(), Errno> {
        let is_locked = self.root == NOWHERE;
        let connects = [nr::__NR_socket, nr::__NR_connect]
            .into_iter()
            .any(|number| filters.may_allow(number));
        let is_inet = |object: &Object| matches!(object, Object::Inet(_));
        let has_inet = self.files.all().any(|open| is_inet(&open.object));
        // The network goes as a whole.
        let leaves = !connects && host.network().is_some();
        if leaves && has_inet {
            return Err(Errno::EINVAL);
        }
        // What is taken is taken from all that run in this process.
        let is_whole = (for_all || self.threads.is_empty()) && self.parent.is_none();
        if (leaves || !is_locked) && !is_whole {
            return Err(Errno::EINVAL);
        }
        if !is_locked {
            if NAMES.into_iter().any(|number| filters.may_allow(number)) {
                return Err(Errno::EINVAL);
            }
            self.lock_in(host).map_err(|_| Errno::EINVAL)?;
        }
        if leaves {
            host.leave_network();
        }
        Ok(())
    }
}
