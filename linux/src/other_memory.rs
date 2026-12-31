// SPDX-License-Identifier: MIT OR Apache-2.0

//! `process_vm_readv` and `process_vm_writev`: the memory of another program, for debuggers, crash reporters and Wine,
//! where Windows programs do this with each other.
//!
//! No program gets at another's memory here. It asks, and the library in the other one does it between two of that
//! program's own instructions, as it takes a signal, but the program does not notice.

use crate::calls::{Reply, int};
use crate::memory::check_user;
use crate::ram::MAX_ERRAND;
use crate::timer_files::are_ready;
use crate::{
    ANYONE, Carried, Errand, ErrandId, Errno, Host, HostError, Process, Processes, Source,
};
use alloc::vec;

/// The next piece of a transfer of which `done` bytes are done: where it is on both sides, and how long it is at most.
fn piece(near: &[[u64; 2]], far: &[[u64; 2]], done: u64) -> Option<[u64; 3]> {
    let find = |table: &[[u64; 2]]| {
        let mut before = 0u64;
        table.iter().find_map(|[addr, len]| {
            let within = done.saturating_sub(before);
            before = before.saturating_add(*len);
            // The table's addresses are the program's, and can be any.
            (within < *len).then(|| [addr.saturating_add(within), len.saturating_sub(within)])
        })
    };
    let ([near, room], [far, len]) = (find(near)?, find(far)?);
    Some([near, far, room.min(len).min(MAX_ERRAND as u64)])
}

impl Process {
    /// `PR_SET_PTRACER`: a program that may do this to the memory of this one, and all that it starts.
    pub(crate) fn let_in(&mut self, host: &mut impl Host, who: u64) -> Result<(), Errno> {
        let who = match who {
            0 => 0,
            u64::MAX => ANYONE,
            who => match self.meant(int(who)) {
                0 | ANYONE => return Err(Errno::EINVAL),
                who => who,
            },
        };
        let named = host.processes().let_in(who);
        named.map_err(|_| Errno::EINVAL)
    }

    /// Do what another program wants with the memory of this one, as far as this one could do it itself.
    pub(crate) fn run_errand(
        &mut self,
        host: &mut impl Host,
        errand: &Errand,
    ) -> Result<Carried, HostError> {
        let (at, writes) = match errand {
            Errand::Read { at, .. } => (*at, false),
            Errand::Write { at, .. } => (*at, true),
        };
        let wanted = errand.len().min(MAX_ERRAND as u64);
        check_user(at, wanted).map_err(|_| HostError::Fault)?;
        let len = self.memory.accessible(at, wanted, writes);
        if len == 0 {
            return Err(HostError::Fault);
        }
        let mut read = vec![];
        let done = match errand {
            Errand::Read { .. } => {
                read = vec![0; len as usize];
                self.memory.read(host, at, &mut read)
            }
            Errand::Write { data, .. } => {
                let data = data.get(..len as usize).unwrap_or_default();
                self.memory.write(host, at, data)
            }
        };
        done.map_err(|_| HostError::Fault)?;
        Ok(Carried { len, data: read })
    }

    /// `process_vm_readv`, and `process_vm_writev` if it `writes`.
    pub(crate) fn other_memory(
        &mut self,
        host: &mut impl Host,
        [of, near, nears, far, fars, flags]: [u64; 6],
        writes: bool,
    ) -> Reply {
        if flags != 0 {
            return Err(Errno::EINVAL);
        }
        let near = self.vectors(host, near, nears)?;
        if near.iter().all(|[_, len]| *len == 0) {
            return Ok(0);
        }
        let far = self.vectors(host, far, fars)?;
        let of = self.meant(int(of));
        loop {
            let done = self.call().done;
            let Some([here, there, len]) = piece(&near, &far, done) else {
                return Ok(done);
            };
            match self.move_piece(host, of, here, there, len, writes) {
                Ok(moved) => {
                    let call = self.call();
                    call.done = call.done.saturating_add(moved);
                    if moved < len {
                        return Ok(call.done);
                    }
                }
                Err(e @ (Errno::WAIT | Errno::EINTR)) => return Err(e),
                Err(e) if done == 0 => return Err(e),
                Err(_) => return Ok(done),
            }
        }
    }

    /// Returns how much of it was there on both sides.
    fn move_piece(
        &mut self,
        host: &mut impl Host,
        of: u32,
        here: u64,
        there: u64,
        len: u64,
        writes: bool,
    ) -> Reply {
        let len = self.memory.accessible(here, len, !writes);
        if len == 0 {
            return Err(Errno::EFAULT);
        }
        let errand = if writes {
            let mut data = vec![0; len as usize];
            self.memory.read(host, here, &mut data)?;
            Errand::Write { at: there, data }
        } else {
            Errand::Read { at: there, len }
        };
        let moved = if of == self.config.pid || self.has_thread(of) {
            self.run_errand(host, &errand)
        } else {
            let id = match self.call().errand {
                Some(id) => id,
                None => {
                    let thread = self.thread.number;
                    let id = host
                        .processes()
                        .send_errand(thread, of, errand)
                        .map_err(refused)?;
                    self.call().errand = Some(id);
                    id
                }
            };
            self.wait_for_answer(host, id)?;
            self.call().errand = None;
            // It is there now.
            let answer = host.processes().take_answer(id);
            answer.unwrap_or(Err(HostError::Fault))
        };
        let Carried { len: moved, data } = moved.map_err(refused)?;
        if !writes {
            self.memory.write(host, here, &data)?;
        }
        Ok(moved)
    }

    /// Only `SIGKILL` ends this earlier. The other program can want something of this one meanwhile.
    fn wait_for_answer(&mut self, host: &mut impl Host, id: ErrandId) -> Result<(), Errno> {
        self.collect(host);
        if self.signals.is_killed(&self.signals.own) {
            return Err(Errno::EINTR);
        }
        let source = Source::Answered(id);
        if are_ready(host, &[source]) == [true] {
            return Ok(());
        }
        let call = self.call();
        call.sources = vec![source];
        call.again = false;
        call.deadline = Some(u64::MAX);
        Err(Errno::WAIT)
    }
}

fn refused(e: HostError) -> Errno {
    match e {
        HostError::NotFound => Errno::ESRCH,
        HostError::Denied => Errno::EPERM,
        e => e.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces() {
        let near = [[100, 3], [200, 0], [300, 5]];
        let far = [[1000, 4], [2000, 2], [u64::MAX, 9]];
        let all: Vec<_> = [0, 3, 4, 6, 8].map(|done| piece(&near, &far, done)).into();
        let expected = [
            Some([100, 1000, 3]),
            Some([300, 1003, 1]),
            Some([301, 2000, 2]),
            Some([303, u64::MAX, 2]),
            None,
        ];
        assert_eq!(all, expected);
        let large = [[0, 1 << 20]];
        assert_eq!(piece(&large, &large, 5), Some([5, 5, MAX_ERRAND as u64]));
        assert_eq!(piece(&large, &[], 0), None);
    }
}
