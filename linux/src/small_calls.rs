// SPDX-License-Identifier: MIT OR Apache-2.0

//! Calls about things that Toren does not have: other users, privileges, priorities, and memory on
//! a disk. Common programs make them, and stop when they do not exist.

use crate::calls::{Reply, int};
use crate::fork::RUSAGE;
use crate::layout::{self, bytes};
use crate::memory::PAGE;
use crate::namespaces::{ALL, Capabilities};
use crate::{Clock, Errno, Host, Process};
use alloc::vec;
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// Linux counts `times` in hundredths of a second (`USER_HZ`).
const NANOSECONDS_PER_TICK: u64 = 10_000_000;

/// The nice value 0 as `getpriority` returns it: 20 minus the value, so that no answer looks like
/// an error.
const NORMAL_PRIORITY: u64 = 20;

// From `getrusage(2)`, `getpriority(2)` and `capget(2)`; not in `linux-raw-sys`.
const RUSAGE_CHILDREN: i32 = -1;
const RUSAGE_SELF: i32 = 0;
const RUSAGE_THREAD: i32 = 1;
const PRIO_PROCESS: u32 = 0;
const PRIO_PGRP: u32 = 1;
const PRIO_USER: u32 = 2;
const CAPABILITY_VERSIONS: [u32; 3] = [0x1998_0330, 0x2007_1026, 0x2008_0522];

/// What `getrusage` tells about `who`, which has used `time`. `None` for nobody that there is.
pub(crate) fn usage(who: i32, time: u64) -> Option<[u8; RUSAGE]> {
    let time = match who {
        RUSAGE_SELF | RUSAGE_THREAD => time,
        RUSAGE_CHILDREN => 0,
        _ => return None,
    };
    let mut usage = [0; RUSAGE];
    for (to, from) in usage.iter_mut().zip(layout::timeval(time)) {
        *to = from;
    }
    Some(usage)
}

impl Process {
    /// `setreuid` and the calls like it. There is one user, and no way to become another.
    pub(crate) fn set_users(&self, users: &[u64]) -> Reply {
        let keep = |user: &u64| matches!(int(*user), u32::MAX) || int(*user) == self.config.user;
        if users.iter().all(keep) {
            Ok(0)
        } else {
            Err(Errno::EPERM)
        }
    }

    pub(crate) fn capget(&mut self, host: &mut impl Host, header: u64, data: u64) -> Reply {
        let size = match self.capabilities(host, header)? {
            Some(size) => size,
            // Asking which version there is.
            None if data == 0 => return Ok(0),
            None => return Err(Errno::EINVAL),
        };
        let Capabilities {
            effective,
            permitted,
            inheritable,
        } = self.rights.capabilities;
        // The lower halves of all three, and then the upper ones.
        let mut answer = Vec::new();
        for half in [0, 32] {
            for set in [effective, permitted, inheritable] {
                answer.extend_from_slice(&((set >> half) as u32).to_le_bytes());
            }
        }
        answer.truncate(size);
        self.put_optional(host, data, &answer)?;
        Ok(0)
    }

    pub(crate) fn capset(&mut self, host: &mut impl Host, header: u64, data: u64) -> Reply {
        let size = self.capabilities(host, header)?.ok_or(Errno::EINVAL)?;
        let mut wanted = [0; 24];
        let given = wanted.get_mut(..size).ok_or(Errno::EINVAL)?;
        self.memory.read(host, data, given)?;
        let (halves, _) = wanted.as_chunks();
        let half = |i: usize| {
            halves
                .get(i)
                .map_or(0, |half| u32::from_le_bytes(*half).into())
        };
        let set = |i: usize| half(i) | half(i.saturating_add(3)) << 32;
        self.rights.set_capabilities(Capabilities {
            effective: set(0) & ALL,
            permitted: set(1) & ALL,
            inheritable: set(2) & ALL,
        })?;
        Ok(0)
    }

    /// Check the header, and return the size of the data. For an unknown version write the newest one there.
    fn capabilities(&mut self, host: &mut impl Host, header: u64) -> Result<Option<usize>, Errno> {
        let version = u32::from_le_bytes(self.get(host, header)?);
        let [first, _, newest] = CAPABILITY_VERSIONS;
        if !CAPABILITY_VERSIONS.contains(&version) {
            self.memory.write(host, header, &newest.to_le_bytes())?;
            return Ok(None);
        }
        let pid = i32::from_le_bytes(self.get(host, header.wrapping_add(4))?);
        if pid < 0 {
            return Err(Errno::EINVAL);
        }
        self.is_self(pid as u64)?;
        Ok(Some(if version == first { 12 } else { 24 }))
    }

    /// Nanoseconds of processor time. Not measured per program yet: the time since the start is its upper
    /// bound, as for `clock_gettime`.
    fn processor_time(&self, host: &mut impl Host) -> u64 {
        host.now(Clock::Monotonic).saturating_sub(self.started)
    }

    pub(crate) fn getrusage(&mut self, host: &mut impl Host, who: u64, addr: u64) -> Reply {
        let usage = usage(int(who) as i32, self.processor_time(host)).ok_or(Errno::EINVAL)?;
        self.memory.write(host, addr, &usage)?;
        Ok(0)
    }

    pub(crate) fn times(&mut self, host: &mut impl Host, addr: u64) -> Reply {
        let time = self.processor_time(host) / NANOSECONDS_PER_TICK;
        self.put_optional(host, addr, &bytes::<4, 32>([time, 0, 0, 0]))?;
        Ok(host.now(Clock::Monotonic) / NANOSECONDS_PER_TICK)
    }

    /// Whether `which` and `who` are about this program or its group.
    fn has_priority(&self, which: u64, who: u64) -> Result<(), Errno> {
        match int(which) {
            PRIO_PROCESS => self.is_self(who),
            PRIO_PGRP | PRIO_USER => Ok(()),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn getpriority(&self, which: u64, who: u64) -> Reply {
        self.has_priority(which, who).map(|()| NORMAL_PRIORITY)
    }

    /// All programs have the same priority.
    pub(crate) fn setpriority(&self, which: u64, who: u64, nice: u64) -> Reply {
        self.has_priority(which, who)?;
        if int(nice) == 0 {
            Ok(0)
        } else {
            Err(Errno::EACCES)
        }
    }

    pub(crate) fn sched_getscheduler(&self, pid: u64) -> Reply {
        self.scheduled(pid).map(|()| raw::SCHED_NORMAL.into())
    }

    pub(crate) fn sched_getparam(&mut self, host: &mut impl Host, pid: u64, addr: u64) -> Reply {
        if addr == 0 {
            return Err(Errno::EINVAL);
        }
        self.scheduled(pid)?;
        self.memory.write(host, addr, &[0; 4])?;
        Ok(0)
    }

    /// With `policy` `None` it stays as it is (`sched_setparam`).
    pub(crate) fn sched_setscheduler(
        &self,
        host: &mut impl Host,
        pid: u64,
        policy: Option<u64>,
        addr: u64,
    ) -> Reply {
        if addr == 0 || policy.is_some_and(|policy| (int(policy) as i32) < 0) {
            return Err(Errno::EINVAL);
        }
        let priority = u32::from_le_bytes(self.get(host, addr)?);
        self.scheduled(pid)?;
        let policy = policy.map_or(raw::SCHED_NORMAL, int);
        let [least, most] = priorities(policy)?;
        if !(least..=most).contains(&priority) {
            return Err(Errno::EINVAL);
        }
        if policy == raw::SCHED_NORMAL {
            Ok(0)
        } else {
            Err(Errno::EPERM)
        }
    }

    fn scheduled(&self, pid: u64) -> Result<(), Errno> {
        if (int(pid) as i32) < 0 {
            return Err(Errno::EINVAL);
        }
        self.is_self(pid)
    }

    /// `mlock` and `munlock`: keep memory from being written to a disk. Toren never does that.
    pub(crate) fn mlock(&self, addr: u64, len: u64) -> Reply {
        let start = addr & !(PAGE - 1);
        // As on Linux, a length that is too large for a number becomes 0.
        let len = addr
            .wrapping_sub(start)
            .wrapping_add(len)
            .checked_next_multiple_of(PAGE)
            .unwrap_or(0);
        if start.checked_add(len).is_none() {
            return Err(Errno::EINVAL);
        }
        if len != 0 {
            self.is_whole(start, len)?;
        }
        Ok(0)
    }

    pub(crate) fn mlock2(&self, addr: u64, len: u64, flags: u64) -> Reply {
        if int(flags) & !raw::MLOCK_ONFAULT != 0 {
            return Err(Errno::EINVAL);
        }
        self.mlock(addr, len)
    }

    pub(crate) fn mlockall(&self, flags: u64) -> Reply {
        let flags = int(flags);
        let known = raw::MCL_CURRENT | raw::MCL_FUTURE | raw::MCL_ONFAULT;
        if flags & !known != 0 || flags & (raw::MCL_CURRENT | raw::MCL_FUTURE) == 0 {
            return Err(Errno::EINVAL);
        }
        Ok(0)
    }

    /// Programs use it to ask whether something is mapped. All that is counts as in memory.
    pub(crate) fn mincore(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        pages: u64,
    ) -> Reply {
        if !addr.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        let len = len.checked_next_multiple_of(PAGE).ok_or(Errno::ENOMEM)?;
        self.is_whole(addr, len)?;
        const PART: u64 = 4096;
        let count = len / PAGE;
        for at in (0..count).step_by(PART as usize) {
            let part = vec![1; count.saturating_sub(at).min(PART) as usize];
            self.memory.write(host, pages.wrapping_add(at), &part)?;
        }
        Ok(0)
    }

    /// Whether all of it is mapped.
    fn is_whole(&self, addr: u64, len: u64) -> Result<(), Errno> {
        match self.memory.shares_file(addr, len)? {
            (true, _) => Ok(()),
            (false, _) => Err(Errno::ENOMEM),
        }
    }

    pub(crate) fn getcpu(&mut self, host: &mut impl Host, cpu: u64, node: u64) -> Reply {
        // Which one it is changes at any time, so any answer is as good.
        self.put_optional(host, cpu, &[0; 4])?;
        self.put_optional(host, node, &[0; 4])?;
        Ok(0)
    }
}

/// The least and the greatest priority of a scheduling policy.
pub(crate) fn priorities(policy: u32) -> Result<[u32; 2], Errno> {
    match policy {
        raw::SCHED_FIFO | raw::SCHED_RR => Ok([1, 99]),
        raw::SCHED_NORMAL | raw::SCHED_BATCH | raw::SCHED_IDLE | raw::SCHED_DEADLINE => Ok([0, 0]),
        _ => Err(Errno::EINVAL),
    }
}
