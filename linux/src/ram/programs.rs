// SPDX-License-Identifier: MIT OR Apache-2.0

//! The programs that know of each other.

use crate::{About, Children, Detail, HostError, Info, Known, News, Session, Status, Target};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

struct Program {
    parent: u32,
    group: u32,
    session: u32,
    signals: VecDeque<Info>,
    ended: Option<Status>,
    stopped: bool,
    /// It was stopped or continued, and the parent has not asked.
    news: Option<News>,
    about: About,
}

impl Program {
    /// What a parent that waits for `events` hears about it.
    fn wanted(&self, events: u32) -> Option<News> {
        let has = |event| events & event != 0;
        match (self.ended, self.news) {
            (Some(status), _) => has(raw::WEXITED).then_some(News::Ended(status)),
            (None, Some(News::Continued)) => has(raw::WCONTINUED).then_some(News::Continued),
            (None, news) => news.filter(|_| has(raw::WSTOPPED)),
        }
    }
}

/// What a host needs for [`Processes`](crate::Processes) when it has several programs. The first number is
/// always that of the program that asks. It panics if that one does not exist.
pub struct ProgramTable {
    programs: BTreeMap<u32, Program>,
    /// Whose session has the console.
    first: u32,
    next: u32,
    user: u32,
    signalled: Vec<u32>,
}

impl ProgramTable {
    /// One program with this number, in a group of its own and without a parent. All are the same user's.
    pub fn new(first: u32, user: u32) -> ProgramTable {
        let mut table = ProgramTable {
            programs: BTreeMap::new(),
            first,
            next: first,
            user,
            signalled: Vec::new(),
        };
        table.add(0, first, first);
        table
    }

    fn add(&mut self, parent: u32, group: u32, session: u32) -> u32 {
        let pid = self.new_number();
        let program = Program {
            parent,
            group,
            session,
            signals: VecDeque::new(),
            ended: None,
            stopped: false,
            news: None,
            about: About::default(),
        };
        self.programs.insert(pid, program);
        pid
    }

    /// A number that no program and no thread has, for a thread.
    pub fn new_number(&mut self) -> u32 {
        self.new_numbers(1)
    }

    /// The first of `count` such numbers in a row.
    pub fn new_numbers(&mut self, count: u32) -> u32 {
        self.next += count;
        self.next - count
    }

    /// A new child.
    pub fn fork(&mut self, pid: u32) -> u32 {
        let Program { group, session, .. } = *self.get(pid);
        self.add(pid, group, session)
    }

    /// Whether there is a program with this number, also one that has ended and waits for its parent.
    pub fn exists(&self, pid: u32) -> bool {
        self.programs.contains_key(&pid)
    }

    /// Whether the console belongs to its session.
    pub fn has_console(&self, pid: u32) -> bool {
        let program = self.programs.get(&pid);
        program.is_some_and(|program| program.session == self.first)
    }

    pub fn numbers(&self) -> impl Iterator<Item = u32> {
        self.programs.keys().copied()
    }

    pub fn introduce(&mut self, pid: u32, about: About) {
        self.get(pid).about = about;
    }

    /// `None` when it does not run.
    pub fn about(&self, pid: u32) -> Option<&About> {
        let program = self.programs.get(&pid);
        program.filter(|p| p.ended.is_none()).map(|p| &p.about)
    }

    /// All but its terminal.
    pub fn known(&self, pid: u32) -> Option<Known> {
        self.programs.get(&pid).map(|program| Known {
            parent: program.parent,
            group: program.group,
            session: program.session,
            terminal: 0,
            ended: program.ended.is_some(),
            stopped: program.stopped,
            about: program.about.clone(),
        })
    }

    /// The child was never started. Nobody is told.
    pub fn forget(&mut self, child: u32) {
        self.programs.remove(&child);
    }

    fn get(&mut self, pid: u32) -> &mut Program {
        self.programs.get_mut(&pid).expect("a program that exists")
    }

    /// Whether it runs.
    pub fn runs(&self, pid: u32) -> bool {
        self.programs.get(&pid).is_some_and(|p| p.ended.is_none())
    }

    pub fn parent(&mut self, pid: u32) -> u32 {
        self.get(pid).parent
    }

    /// Whether `pid` is `from`, or was started by it or by one that it started, as far as those still run.
    pub fn descends(&self, pid: u32, from: u32) -> bool {
        let parent = |pid: &u32| self.programs.get(pid).map(|program| program.parent);
        let mut line = core::iter::successors(Some(pid), parent);
        // Never longer than all programs and what is above them.
        let most = self.programs.len().saturating_add(1);
        line.by_ref().take(most).any(|above| above == from)
    }

    pub fn group(&self, of: u32) -> Result<u32, HostError> {
        self.programs
            .get(&of)
            .map(|p| p.group)
            .ok_or(HostError::NotFound)
    }

    pub fn set_group(&mut self, pid: u32, of: u32, group: u32) -> Result<(), HostError> {
        let own = self.get(pid).session;
        let mut programs = self.programs.values();
        let exists = programs.any(|p| p.group == group && p.session == own);
        let program = self.programs.get_mut(&of);
        let program = program.filter(|p| of == pid || p.parent == pid);
        let program = program.ok_or(HostError::NotFound)?;
        let other_session = program.session != own || program.session == of;
        if other_session || (of != group && !exists) {
            return Err(HostError::Denied);
        }
        program.group = group;
        Ok(())
    }

    pub fn session(&self, of: Target) -> Result<Session, HostError> {
        let found = match of {
            Target::Process(pid) => self.programs.get(&pid),
            Target::Group(group) => self.programs.values().find(|p| p.group == group),
            Target::Others => None,
        };
        let Program { session, group, .. } = found.ok_or(HostError::NotFound)?;
        Ok(Session {
            number: *session,
            console: *session == self.first,
            alone: self.is_alone(*group),
        })
    }

    /// [`Session::alone`] for this group.
    fn is_alone(&self, group: u32) -> bool {
        let mut members = self.programs.values().filter(|p| p.group == group);
        !members.any(|member| {
            let parent = self.programs.get(&member.parent);
            let watches = |p: &Program| p.group != group && p.session == member.session;
            member.ended.is_none() && parent.is_some_and(watches)
        })
    }

    pub fn new_session(&mut self, pid: u32) -> Result<(), HostError> {
        if self.programs.values().any(|p| p.group == pid) {
            return Err(HostError::Denied);
        }
        let program = self.get(pid);
        (program.group, program.session) = (pid, pid);
        Ok(())
    }

    pub fn send(&mut self, pid: u32, target: Target, info: Info) -> Result<(), HostError> {
        let wanted = |(to, program): &(&u32, &Program)| match target {
            Target::Process(target) => **to == target,
            Target::Group(group) => program.group == group,
            Target::Others => **to != pid,
        };
        let found: Vec<u32> = self
            .programs
            .iter()
            .filter(wanted)
            .map(|(to, _)| *to)
            .collect();
        if found.is_empty() {
            return Err(HostError::NotFound);
        }
        for to in found {
            self.deliver(pid, to, info);
        }
        Ok(())
    }

    fn deliver(&mut self, from: u32, to: u32, info: Info) {
        // 0 is only a question.
        if info.signal == 0 || !self.runs(to) {
            return;
        }
        let program = self.get(to);
        program.signals.push_back(info);
        let continues = info.signal == raw::SIGCONT && program.stopped;
        if from != to {
            self.signalled.push(to);
        }
        if continues {
            self.get(to).stopped = false;
            self.tell_parent(to, News::Continued);
        }
    }

    /// See [`Processes::stop`](crate::Processes::stop).
    pub fn stop(&mut self, pid: u32, signal: u32) -> bool {
        let program = self.get(pid);
        let group = program.group;
        // The program took all signals that were there before it asked.
        let continued = program.signals.iter().any(|i| i.signal == raw::SIGCONT);
        let nobody = if signal == raw::SIGSTOP {
            !self.numbers().any(|other| other != pid && self.runs(other))
        } else {
            self.is_alone(group)
        };
        if continued || nobody {
            return false;
        }
        self.get(pid).stopped = true;
        self.tell_parent(pid, News::Stopped(signal));
        true
    }

    /// Keep the news for the parent, if there is one, and send `SIGCHLD`.
    fn tell_parent(&mut self, pid: u32, news: News) {
        let program = self.get(pid);
        let parent = program.parent;
        let (code, status) = match news {
            News::Ended(Status::Exit(status)) => (raw::CLD_EXITED, status.into()),
            News::Ended(Status::Killed(signal)) => (raw::CLD_KILLED, signal),
            News::Stopped(signal) => (raw::CLD_STOPPED, signal),
            News::Continued => (raw::CLD_CONTINUED, raw::SIGCONT),
        };
        program.news = Some(news);
        if !self.programs.contains_key(&parent) {
            return;
        }
        let detail = Detail::Child {
            pid,
            user: self.user,
            status: status as i32,
        };
        let info = Info {
            signal: raw::SIGCHLD,
            code: code as i32,
            detail,
        };
        self.deliver(pid, parent, info);
    }

    /// The programs that got a signal from another one since the last call. They may be running, so the
    /// host has to interrupt them. A number can be there twice, or belong to a program that has ended.
    pub fn signalled(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.signalled)
    }

    pub fn next_signal(&mut self, pid: u32) -> Option<Info> {
        self.get(pid).signals.pop_front()
    }

    fn children(&self, pid: u32, which: Children) -> impl Iterator<Item = (u32, &Program)> {
        self.programs.iter().filter_map(move |(child, program)| {
            let wanted = match which {
                Children::Any => true,
                Children::Process(pid) => *child == pid,
                Children::Group(group) => program.group == group,
            };
            (program.parent == pid && wanted).then_some((*child, program))
        })
    }

    /// Whether [`ProgramTable::reap`] has an answer ([`Source::Child`](crate::Source::Child)).
    pub fn can_reap(&self, pid: u32, which: Children, events: u32) -> bool {
        let mut children = self.children(pid, which).peekable();
        children.peek().is_none() || children.any(|(_, child)| child.wanted(events).is_some())
    }

    pub fn reap(
        &mut self,
        pid: u32,
        which: Children,
        events: u32,
    ) -> Result<Option<(u32, News)>, HostError> {
        let mut children = self.children(pid, which).peekable();
        children.peek().ok_or(HostError::NotFound)?;
        let found = children.find_map(|(child, program)| Some((child, program.wanted(events)?)));
        drop(children);
        if let Some((child, news)) = found
            && events & raw::WNOWAIT == 0
        {
            match news {
                News::Ended(_) => drop(self.programs.remove(&child)),
                _ => self.get(child).news = None,
            }
        }
        Ok(found)
    }

    /// The program has ended. The parent is told, and has to [`ProgramTable::reap`] it.
    pub fn end(&mut self, pid: u32, status: Status) {
        let stopped = self.programs.values().filter(|p| p.stopped);
        let mut watched: Vec<u32> = stopped.map(|p| p.group).collect();
        watched.sort_unstable();
        watched.dedup();
        watched.retain(|group| !self.is_alone(*group));

        let program = self.get(pid);
        (program.ended, program.stopped) = (Some(status), false);
        let parent = program.parent;
        self.programs.retain(|_, program| {
            let orphan = program.parent == pid;
            if orphan {
                program.parent = 0;
            }
            !orphan || program.ended.is_none()
        });
        if self.programs.contains_key(&parent) {
            self.tell_parent(pid, News::Ended(status));
        } else {
            self.programs.remove(&pid);
        }
        // Nobody can continue the programs that have stopped there any more.
        watched.retain(|group| self.is_alone(*group));
        for group in watched {
            for signal in [raw::SIGHUP, raw::SIGCONT] {
                let info = Info {
                    signal,
                    code: raw::SI_KERNEL as i32,
                    detail: Detail::None,
                };
                // Perhaps it was the last one there.
                let _ = self.send(pid, Target::Group(group), info);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KILL: Info = Info {
        signal: raw::SIGKILL,
        code: 0,
        detail: Detail::None,
    };

    #[test]
    fn groups_and_signals() {
        let mut t = ProgramTable::new(10, 1000);
        let (a, thread, b) = (t.fork(10), t.new_number(), t.fork(10));
        assert_eq!((a, thread, b), (11, 12, 13));
        assert_eq!((t.parent(10), t.parent(b)), (0, 10));
        assert_eq!(
            (t.group(a), t.group(thread)),
            (Ok(10), Err(HostError::NotFound))
        );

        // Only its own and its children's, and a new group has the number of its first program.
        assert_eq!(t.set_group(a, b, b), Err(HostError::NotFound));
        assert_eq!(t.set_group(10, a, 99), Err(HostError::Denied));
        assert_eq!(t.set_group(10, a, a), Ok(()));
        assert_eq!(t.set_group(b, b, a), Ok(()));

        assert_eq!(t.send(a, Target::Group(a), KILL), Ok(()));
        // Not itself: it looks at the end of its call.
        assert_eq!(t.signalled(), [b]);
        assert_eq!(
            (t.next_signal(a), t.next_signal(b)),
            (Some(KILL), Some(KILL))
        );
        assert_eq!(
            t.send(a, Target::Others, Info { signal: 0, ..KILL }),
            Ok(())
        );
        assert_eq!((t.next_signal(10), t.signalled()), (None, Vec::new()));
        assert_eq!(
            t.send(a, Target::Process(thread), KILL),
            Err(HostError::NotFound)
        );
    }

    #[test]
    fn ends() {
        let mut t = ProgramTable::new(1, 1000);
        let a = t.fork(1);
        let [b, c] = [t.fork(a), t.fork(a)];
        assert!(
            !t.can_reap(a, Children::Any, raw::WEXITED)
                && t.can_reap(b, Children::Any, raw::WEXITED)
        );
        assert_eq!(t.reap(a, Children::Any, raw::WEXITED), Ok(None));
        t.end(b, Status::Exit(3));
        assert!(
            t.can_reap(a, Children::Process(b), raw::WEXITED)
                && !t.can_reap(a, Children::Process(c), raw::WEXITED)
        );
        assert_eq!(t.signalled(), [a]);
        let detail = Detail::Child {
            pid: b,
            user: 1000,
            status: 3,
        };
        assert_eq!(t.next_signal(a).map(|info| info.detail), Some(detail));
        // It stays until its parent asks or ends.
        assert!(!t.runs(b) && t.send(a, Target::Process(b), KILL).is_ok());
        t.end(a, Status::Killed(9));
        assert_eq!((t.group(b), t.parent(c)), (Err(HostError::NotFound), 0));
        assert_eq!(
            t.reap(1, Children::Any, raw::WEXITED),
            Ok(Some((a, News::Ended(Status::Killed(9)))))
        );
        assert_eq!(
            t.reap(1, Children::Any, raw::WEXITED),
            Err(HostError::NotFound)
        );
        // Nobody asks for these.
        t.end(c, Status::Exit(0));
        t.end(1, Status::Exit(0));
        assert!(t.programs.is_empty());
    }
    #[test]
    fn stops() {
        const EVENTS: u32 = raw::WSTOPPED | raw::WCONTINUED;
        let signal = |signal| Info { signal, ..KILL };
        let mut t = ProgramTable::new(1, 1000);
        // Nobody else could continue it.
        assert!(!t.stop(1, raw::SIGSTOP) && !t.stop(1, raw::SIGTSTP));
        let a = t.fork(1);
        // The parent is in the same group, so it does not watch.
        assert!(!t.stop(a, raw::SIGTSTP) && t.stop(1, raw::SIGSTOP));
        t.set_group(1, a, a).unwrap();
        assert!(t.stop(a, raw::SIGTSTP));
        assert!(!t.can_reap(1, Children::Any, raw::WEXITED));
        assert_eq!(
            t.reap(1, Children::Any, EVENTS),
            Ok(Some((a, News::Stopped(raw::SIGTSTP))))
        );
        assert_eq!(t.reap(1, Children::Any, EVENTS), Ok(None));

        t.send(1, Target::Process(a), signal(raw::SIGCONT)).unwrap();
        assert_eq!(
            t.reap(1, Children::Any, EVENTS),
            Ok(Some((a, News::Continued)))
        );
        // The program has not heard that yet, and tells about a signal from before.
        assert!(!t.stop(a, raw::SIGTSTP));
        t.next_signal(a).unwrap();

        // Its parent ends, and nobody watches any more.
        let b = t.fork(a);
        t.set_group(a, b, b).unwrap();
        assert!(t.stop(b, raw::SIGTTIN));
        t.end(a, Status::Exit(0));
        let heard = [t.next_signal(b), t.next_signal(b)];
        assert_eq!(
            heard.map(|info| info.unwrap().signal),
            [raw::SIGHUP, raw::SIGCONT]
        );
        assert!(!t.known(b).unwrap().stopped);
    }
}
