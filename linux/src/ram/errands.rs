// SPDX-License-Identifier: MIT OR Apache-2.0

//! What programs want with each other's memory. The program that has the memory does it itself, because only it
//! knows what is there: here is what it has not done yet, and the answers that nobody has fetched.

use super::ProgramTable;
use crate::{ANYONE, Carried, Errand, ErrandId, HostError};
use alloc::collections::BTreeMap;

/// The most for one program at a time: one for each of its threads that waits.
const MOST: usize = 64;
/// The most bytes in one.
pub const MAX_ERRAND: usize = 1 << 15;

struct Asked {
    /// The program that asked, and its thread.
    by: (u32, u32),
    /// The program that has the memory.
    of: u32,
    state: State,
}

enum State {
    New(Errand),
    /// The program is told, and does no more than this many bytes.
    Told {
        len: u64,
        writes: bool,
    },
    Done(Result<Carried, HostError>),
}

/// All that wait, by their numbers.
#[derive(Default)]
pub struct Errands {
    asked: BTreeMap<ErrandId, Asked>,
    last: ErrandId,
    /// Whom programs let at their memory (`PR_SET_PTRACER`).
    let_in: BTreeMap<u32, u32>,
}

impl Errands {
    pub fn is_empty(&self) -> bool {
        self.asked.is_empty() && self.let_in.is_empty()
    }

    /// `who` and all that it starts may do this, not only those that have started `pid`: [`ANYONE`], or 0 for nobody.
    pub fn let_in(&mut self, pid: u32, who: u32) {
        match who {
            0 => drop(self.let_in.remove(&pid)),
            who => drop(self.let_in.insert(pid, who)),
        }
    }

    /// As Linux with Yama, which most distributions have: a program can be looked into by those that have started it, and by
    /// one that it names itself.
    fn may(&self, programs: &ProgramTable, pid: u32, of: u32) -> bool {
        let is_named = |who: &u32| *who == ANYONE || programs.descends(pid, *who);
        programs.descends(of, pid) || self.let_in.get(&of).is_some_and(is_named)
    }

    /// `thread` of the program `pid` wants this of the program with the thread `of`. What it wanted before counts no more.
    ///
    /// # Errors
    ///
    /// `NotFound` when it cannot name such a program, and `Denied` when it may not do that.
    pub fn ask(
        &mut self,
        programs: &mut ProgramTable,
        (pid, thread): (u32, u32),
        of: u32,
        errand: Errand,
    ) -> Result<ErrandId, HostError> {
        let of = programs.named(pid, of).ok_or(HostError::NotFound)?;
        if !self.may(programs, pid, of) {
            return Err(HostError::Denied);
        }
        self.asked.retain(|_, asked| asked.by != (pid, thread));
        let own = self.asked.values().filter(|asked| asked.by.0 == pid);
        if own.count() >= MOST || errand.len() > MAX_ERRAND as u64 {
            return Err(HostError::NoMemory);
        }
        self.last += 1;
        let asked = Asked {
            by: (pid, thread),
            of,
            state: State::New(errand),
        };
        self.asked.insert(self.last, asked);
        programs.notice(of);
        Ok(self.last)
    }

    /// The next one that `pid` has to do.
    pub fn next(&mut self, pid: u32) -> Option<(ErrandId, Errand)> {
        let mut own = self.asked.iter_mut().filter(|(_, asked)| asked.of == pid);
        own.find_map(|(id, asked)| {
            let State::New(errand) = &asked.state else {
                return None;
            };
            let told = State::Told {
                len: errand.len(),
                writes: matches!(errand, Errand::Write { .. }),
            };
            match core::mem::replace(&mut asked.state, told) {
                State::New(errand) => Some((*id, errand)),
                _ => None,
            }
        })
    }

    /// What `pid` says that it did. Nothing happens if it was not told to, or nobody waits any more.
    pub fn answer(&mut self, pid: u32, id: ErrandId, result: Result<Carried, HostError>) {
        let Some(asked) = self.asked.get_mut(&id).filter(|asked| asked.of == pid) else {
            return;
        };
        if let State::Told { len, writes } = asked.state {
            let fits = |moved: &Carried| match writes {
                true => moved.data.is_empty() && moved.len <= len,
                false => moved.data.len() as u64 == moved.len && moved.len <= len,
            };
            asked.state = State::Done(match result {
                Ok(moved) if !fits(&moved) => Err(HostError::Fault),
                result => result,
            });
        }
    }

    /// Whether [`Errands::take`] has an answer for `pid`, which it has once and for all.
    pub fn is_done(&self, pid: u32, id: ErrandId) -> bool {
        let asked = self.asked.get(&id).filter(|asked| asked.by.0 == pid);
        asked.is_none_or(|asked| matches!(asked.state, State::Done(_)))
    }

    /// The answer, once. `None` if there is none yet, and `NotFound` for one that `pid` does not wait for.
    pub fn take(&mut self, pid: u32, id: ErrandId) -> Option<Result<Carried, HostError>> {
        if !self.is_done(pid, id) {
            return None;
        }
        let is_own = self.asked.get(&id).is_some_and(|asked| asked.by.0 == pid);
        let asked = is_own.then(|| self.asked.remove(&id)).flatten();
        Some(match asked.map(|asked| asked.state) {
            Some(State::Done(result)) => result,
            _ => Err(HostError::NotFound),
        })
    }

    pub fn threads_ended(&mut self, pid: u32, numbers: &[u32]) {
        self.asked
            .retain(|_, asked| asked.by.0 != pid || !numbers.contains(&asked.by.1));
    }

    /// Nobody waits for an answer from it, and it does not wait.
    pub fn ended(&mut self, pid: u32) {
        self.let_in.remove(&pid);
        self.asked.retain(|_, asked| asked.by.0 != pid);
        let own = self.asked.values_mut().filter(|asked| asked.of == pid);
        for asked in own.filter(|asked| !matches!(asked.state, State::Done(_))) {
            asked.state = State::Done(Err(HostError::NotFound));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: Errand = Errand::Read { at: 0x1000, len: 4 };

    fn moved(data: &[u8]) -> Result<Carried, HostError> {
        Ok(Carried {
            len: data.len() as u64,
            data: data.into(),
        })
    }

    #[test]
    fn who_may() {
        let mut programs = ProgramTable::new(10, 1000);
        let [a, b] = [(); 2].map(|()| programs.fork(10, false).unwrap());
        let own = programs.fork(a, false).unwrap();
        let inside = programs.fork(b, true).unwrap();
        let mut errands = Errands::default();
        let mut ask = |errands: &mut Errands, by, of| {
            let asked = errands.ask(&mut programs, (by, by), of, READ);
            asked.map(|_| ()).err()
        };
        // Those that it has started, and what they have started.
        assert_eq!(ask(&mut errands, 10, own), None);
        assert_eq!(ask(&mut errands, a, own), None);
        for (by, of) in [(own, a), (a, b), (b, own), (a, 10)] {
            assert_eq!(ask(&mut errands, by, of), Some(HostError::Denied));
        }
        assert_eq!(ask(&mut errands, a, 99), Some(HostError::NotFound));
        // It names one, which counts for what that one starts too.
        errands.let_in(b, a);
        assert_eq!(ask(&mut errands, a, b), None);
        assert_eq!(ask(&mut errands, own, b), None);
        assert_eq!(ask(&mut errands, a, inside), Some(HostError::Denied));
        errands.let_in(b, 0);
        assert_eq!(ask(&mut errands, a, b), Some(HostError::Denied));
        errands.let_in(b, ANYONE);
        assert_eq!(ask(&mut errands, own, b), None);
        // A program that cannot name another does not reach it, whatever that one says.
        assert_eq!(ask(&mut errands, inside, b), Some(HostError::NotFound));
        for pid in [10, a, b, own, inside] {
            errands.ended(pid);
        }
        assert!(errands.is_empty());
    }

    #[test]
    fn answers() {
        let mut programs = ProgramTable::new(10, 1000);
        let child = programs.fork(10, false).unwrap();
        let mut errands = Errands::default();
        let mut ask = |errands: &mut Errands, thread, errand| {
            errands.ask(&mut programs, (10, thread), child, errand)
        };
        let id = ask(&mut errands, 10, READ).unwrap();
        // Not before it was told, not by another, and only once.
        errands.answer(child, id, moved(b"early"));
        assert_eq!(errands.next(10), None);
        assert_eq!(errands.next(child), Some((id, READ)));
        assert_eq!(errands.next(child), None);
        errands.answer(10, id, moved(b"mine"));
        assert_eq!(
            (errands.is_done(10, id), errands.take(10, id)),
            (false, None)
        );
        errands.answer(child, id, moved(b"abcd"));
        errands.answer(child, id, moved(b"more"));
        assert_eq!(errands.take(child, id), Some(Err(HostError::NotFound)));
        assert_eq!(errands.take(10, id), Some(moved(b"abcd")));
        assert_eq!(errands.take(10, id), Some(Err(HostError::NotFound)));

        // More than was asked for, and bytes for one who wrote.
        let write = Errand::Write {
            at: 0,
            data: b"ab".into(),
        };
        for (errand, answer) in [(READ, moved(b"abcde")), (write, moved(b"ab"))] {
            let id = ask(&mut errands, 10, errand).unwrap();
            errands.next(child).unwrap();
            errands.answer(child, id, answer);
            assert_eq!(errands.take(10, id), Some(Err(HostError::Fault)));
        }

        // A thread asks again instead, and the late answer is for nobody.
        let first = ask(&mut errands, 10, READ).unwrap();
        errands.next(child).unwrap();
        let second = ask(&mut errands, 10, READ).unwrap();
        errands.answer(child, first, moved(b"late"));
        assert!(errands.is_done(10, first) && !errands.is_done(10, second));
        // The other program ends, told or not.
        errands.ended(child);
        assert_eq!(errands.take(10, second), Some(Err(HostError::NotFound)));

        for thread in 0..MOST as u32 {
            ask(&mut errands, thread, READ).unwrap();
        }
        assert_eq!(ask(&mut errands, 99, READ), Err(HostError::NoMemory));
        errands.threads_ended(10, &[3]);
        assert!(ask(&mut errands, 99, READ).is_ok());
        errands.ended(10);
        assert!(errands.is_empty());
        let large = Errand::Write {
            at: 0,
            data: alloc::vec![0; MAX_ERRAND + 1],
        };
        assert_eq!(ask(&mut errands, 10, large), Err(HostError::NoMemory));
    }
}
