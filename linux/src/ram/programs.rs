// SPDX-License-Identifier: MIT OR Apache-2.0

//! The programs that know of each other.

use crate::{About, Children, Detail, HostError, Info, Known, News, Session, Status, Target};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// Namespaces for numbers in each other (`MAX_PID_NS_LEVEL`).
const MAX_DEPTH: usize = 32;
/// A program with more numbers for threads than this loses the lowest ones: nobody can send those threads signals.
/// The library never comes close.
const MAX_THREADS: usize = 4096;

struct Program {
    parent: u32,
    /// The first program of each namespace that it is in, with its own namespace at the end. Not the one in which
    /// all are.
    firsts: Vec<u32>,
    group: u32,
    /// The namespaces of the program that began the group.
    group_firsts: Vec<u32>,
    session: u32,
    /// Its other threads, and numbers for new ones.
    threads: BTreeSet<u32>,
    /// Each for one thread or for the program.
    signals: VecDeque<(Option<u32>, Info)>,
    /// What it gets when its parent ends, 0 for none.
    orphan_signal: u32,
    ended: Option<Status>,
    stopped: bool,
    /// It was stopped or continued, and the parent has not asked.
    news: Option<News>,
    about: About,
}

impl Program {
    /// Whether this one can name `other`: that is in the same namespace, or in one that was made there.
    fn sees(&self, other: &Program) -> bool {
        other.firsts.starts_with(&self.firsts)
    }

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
        table.add(Program {
            parent: 0,
            firsts: Vec::new(),
            group: first,
            group_firsts: Vec::new(),
            session: first,
            threads: BTreeSet::new(),
            signals: VecDeque::new(),
            orphan_signal: 0,
            ended: None,
            stopped: false,
            news: None,
            about: About::default(),
        });
        table
    }

    fn add(&mut self, program: Program) -> u32 {
        let pid = self.new_number();
        self.programs.insert(pid, program);
        pid
    }

    /// A number that no program and no thread has, for a thread.
    pub fn new_number(&mut self) -> u32 {
        self.new_numbers(1)
    }

    /// The first of `count` such numbers in a row.
    fn new_numbers(&mut self, count: u32) -> u32 {
        self.next += count;
        self.next - count
    }

    /// The first of `count` numbers in a row for threads of this program. From now on they can get signals: a
    /// number that no thread has yet is one that nobody knows.
    pub fn new_threads(&mut self, pid: u32, count: u32) -> u32 {
        let first = self.new_numbers(count);
        let threads = &mut self.get(pid).threads;
        threads.extend(first..first + count);
        while threads.len() > MAX_THREADS {
            threads.pop_first();
        }
        first
    }

    pub fn threads_ended(&mut self, pid: u32, numbers: &[u32]) {
        let threads = &mut self.get(pid).threads;
        for number in numbers {
            threads.remove(number);
        }
    }

    /// A new child. If it is the `first` of a new namespace, it and its children cannot name those outside, and end
    /// with it.
    ///
    /// # Errors
    ///
    /// `NoSpace` when there are too many namespaces in each other, and `NoMemory` when the first program of its own has ended.
    pub fn fork(&mut self, pid: u32, first: bool) -> Result<u32, HostError> {
        let program = self.get(pid);
        let mut firsts = program.firsts.clone();
        let (group, session) = (program.group, program.session);
        let group_firsts = program.group_firsts.clone();
        // Until it says otherwise: somebody can look at once.
        let about = program.about.clone();
        if first && firsts.len() >= MAX_DEPTH {
            return Err(HostError::NoSpace);
        }
        if firsts.last().is_some_and(|first| !self.runs(*first)) {
            return Err(HostError::NoMemory);
        }
        if first {
            firsts.push(self.next);
        }
        Ok(self.add(Program {
            parent: pid,
            firsts,
            group,
            group_firsts,
            session,
            threads: BTreeSet::new(),
            signals: VecDeque::new(),
            orphan_signal: 0,
            ended: None,
            stopped: false,
            news: None,
            about,
        }))
    }

    /// The program of [`Target::Thread`]. Its first thread has the same number.
    fn with_thread(&self, program: u32, thread: u32) -> Option<u32> {
        let has = |(pid, p): &(&u32, &Program)| **pid == thread || p.threads.contains(&thread);
        let mut programs = self.programs.iter();
        let found = match program {
            0 => programs.find(has),
            pid => self.programs.get_key_value(&pid).filter(has),
        };
        found.map(|(pid, _)| *pid)
    }

    /// Whether the program `pid` can name `other`.
    fn sees(&self, pid: u32, other: u32) -> bool {
        let [own, other] = [pid, other].map(|pid| self.programs.get(&pid));
        own.zip(other).is_some_and(|(own, other)| own.sees(other))
    }

    /// The same for a group, whose number is that of the program that began it. A program can always name its own.
    fn sees_group(&self, pid: u32, group: u32) -> bool {
        let Some(own) = self.programs.get(&pid) else {
            return false;
        };
        let sees = |p: &Program| p.group == group && p.group_firsts.starts_with(&own.firsts);
        own.group == group || self.programs.values().any(sees)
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

    pub fn group(&self, pid: u32, of: u32) -> Result<u32, HostError> {
        let program = self.programs.get(&of).filter(|_| self.sees(pid, of));
        program.map(|p| p.group).ok_or(HostError::NotFound)
    }

    pub fn set_group(&mut self, pid: u32, of: u32, group: u32) -> Result<(), HostError> {
        let own = self.get(pid).session;
        let mut programs = self.programs.values();
        let member = programs.find(|p| p.group == group && p.session == own);
        let member = member.filter(|_| self.sees_group(pid, group));
        let before = member.map(|member| member.group_firsts.clone());
        let program = self.programs.get_mut(&of);
        let program = program.filter(|p| of == pid || p.parent == pid);
        let program = program.ok_or(HostError::NotFound)?;
        let other_session = program.session != own || program.session == of;
        if other_session || (of != group && before.is_none()) {
            return Err(HostError::Denied);
        }
        program.group_firsts = match before {
            Some(firsts) if of != group => firsts,
            _ => program.firsts.clone(),
        };
        program.group = group;
        Ok(())
    }

    pub fn session(&self, pid: u32, of: Target) -> Result<Session, HostError> {
        let found = match of {
            Target::Process(of) => self.programs.get(&of).filter(|_| self.sees(pid, of)),
            Target::Group(group) if !self.sees_group(pid, group) => None,
            Target::Group(group) => self.programs.values().find(|p| p.group == group),
            Target::Thread { .. } | Target::Others => None,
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

    pub fn end_with_parent(&mut self, pid: u32, signal: u32) {
        self.get(pid).orphan_signal = signal;
    }

    pub fn new_session(&mut self, pid: u32) -> Result<(), HostError> {
        if self.programs.values().any(|p| p.group == pid) {
            return Err(HostError::Denied);
        }
        let program = self.get(pid);
        (program.group, program.session) = (pid, pid);
        program.group_firsts = program.firsts.clone();
        Ok(())
    }

    /// For the program itself. Those that it cannot name do not exist for it.
    pub fn send(&mut self, pid: u32, target: Target, info: Info) -> Result<(), HostError> {
        let sees = match target {
            Target::Process(of) => self.sees(pid, of),
            Target::Thread { program, thread } => {
                let of = self.with_thread(program, thread);
                // It knows its own threads better.
                of.is_some_and(|of| self.sees(pid, of) && (of != pid || thread == pid))
            }
            // Also those outside, if that is the program's own group.
            Target::Group(group) => self.sees_group(pid, group),
            Target::Others => true,
        };
        if !sees {
            return Err(HostError::NotFound);
        }
        self.raise(pid, target, info)
    }

    /// The same without asking whether `pid` can name them, for signals that it only is the reason for.
    pub fn raise(&mut self, pid: u32, target: Target, info: Info) -> Result<(), HostError> {
        let own = self.programs.get(&pid);
        let first = own.and_then(|own| own.firsts.last());
        // `SIGKILL` and `SIGSTOP` are for the whole program in any case, and `SIGCONT` continues it.
        let one = |thread| (![raw::SIGKILL, raw::SIGSTOP].contains(&info.signal)).then_some(thread);
        let (program_of, thread) = match target {
            Target::Thread { program, thread } => (self.with_thread(program, thread), one(thread)),
            _ => (None, None),
        };
        let wanted = |(to, program): &(&u32, &Program)| match target {
            Target::Process(target) => **to == target,
            Target::Thread { .. } => Some(**to) == program_of,
            Target::Group(group) => program.group == group,
            Target::Others => {
                let sees = own.is_some_and(|own| own.sees(program));
                **to != pid && Some(*to) != first && sees
            }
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
            self.deliver(pid, to, thread, info);
        }
        Ok(())
    }

    fn deliver(&mut self, from: u32, to: u32, thread: Option<u32>, info: Info) {
        // 0 is only a question.
        if info.signal == 0 || !self.runs(to) {
            return;
        }
        // Nobody in its namespace can end or stop the first program there.
        let is_first = self.get(to).firsts.last() == Some(&to);
        let inside = self.sees(to, from);
        if is_first && inside && [raw::SIGKILL, raw::SIGSTOP].contains(&info.signal) {
            return;
        }
        let program = self.get(to);
        program.signals.push_back((thread, info));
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
        let continued = program
            .signals
            .iter()
            .any(|(_, i)| i.signal == raw::SIGCONT);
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
        self.deliver(pid, parent, None, info);
    }

    /// The programs that got a signal from another one since the last call. They may be running, so the
    /// host has to interrupt them. A number can be there twice, or belong to a program that has ended.
    pub fn signalled(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.signalled)
    }

    /// There is something for the program to do, so the host interrupts it as for a signal.
    pub fn notice(&mut self, pid: u32) {
        self.signalled.push(pid);
    }

    /// The program that `pid` means with this number, which can be that of a thread. `None` if it does not run.
    pub fn named(&self, pid: u32, number: u32) -> Option<u32> {
        let of = self.with_thread(0, number)?;
        (self.runs(of) && self.sees(pid, of)).then_some(of)
    }

    /// With the thread that it is for, if it is not for the program.
    pub fn next_signal(&mut self, pid: u32) -> Option<(Option<u32>, Info)> {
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

    /// The `first` program of a namespace has ended, and everybody there ends with it.
    fn end_namespace(&mut self, first: u32) {
        let kill = Info {
            signal: raw::SIGKILL,
            code: raw::SI_KERNEL as i32,
            detail: Detail::None,
        };
        let inside = |(_, program): &(&u32, &Program)| program.firsts.contains(&first);
        let programs = self.programs.iter().filter(inside);
        for pid in programs.map(|(pid, _)| *pid).collect::<Vec<_>>() {
            if self.runs(pid) {
                self.get(pid).signals.push_back((None, kill));
                self.signalled.push(pid);
            }
        }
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
        program.threads.clear();
        let parent = program.parent;
        let first = program.firsts.last().copied();
        // The first program of a namespace takes care of the orphans there.
        let heir = first.filter(|first| self.runs(*first)).unwrap_or(0);
        let mut inherited = Vec::new();
        let mut told = Vec::new();
        self.programs.retain(|child, program| {
            let orphan = program.parent == pid;
            if orphan {
                program.parent = heir;
                told.push((*child, program.orphan_signal));
                inherited.extend(program.ended.map(|status| (*child, status)));
            }
            !orphan || heir != 0 || program.ended.is_none()
        });
        if heir != 0 {
            for (child, status) in inherited {
                self.tell_parent(child, News::Ended(status));
            }
        }
        if first == Some(pid) {
            self.end_namespace(pid);
        }
        for (child, signal) in told {
            let info = Info {
                signal,
                code: raw::SI_KERNEL as i32,
                detail: Detail::None,
            };
            // Those that have ended, or that asked for no signal, get none.
            self.deliver(pid, child, None, info);
        }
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
                let _ = self.raise(pid, Target::Group(group), info);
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
        let (a, thread, b) = (
            t.fork(10, false).unwrap(),
            t.new_number(),
            t.fork(10, false).unwrap(),
        );
        assert_eq!((a, thread, b), (11, 12, 13));
        assert_eq!((t.parent(10), t.parent(b)), (0, 10));
        assert_eq!(
            (t.group(10, a), t.group(10, thread)),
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
            (Some((None, KILL)), Some((None, KILL)))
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
    fn signals_for_threads() {
        let signal = |signal| Info { signal, ..KILL };
        let hello = signal(raw::SIGUSR1);
        let mut t = ProgramTable::new(10, 1000);
        let a = t.fork(10, false).unwrap();
        let [one, two] = [a, a].map(|pid| t.new_threads(pid, 1));
        let own = t.new_threads(10, 2);
        let to = |program, thread| Target::Thread { program, thread };
        for program in [0, a] {
            assert_eq!(t.send(10, to(program, two), hello), Ok(()));
            assert_eq!(
                (t.signalled(), t.next_signal(a)),
                (vec![a], Some((Some(two), hello)))
            );
        }
        // The first thread has the number of the program.
        assert_eq!(t.send(10, to(a, a), hello), Ok(()));
        assert_eq!(t.next_signal(a), Some((Some(a), hello)));
        // These are for all threads.
        assert_eq!(t.send(10, to(a, one), KILL), Ok(()));
        assert_eq!(t.next_signal(a), Some((None, KILL)));

        let nobody = Err(HostError::NotFound);
        for target in [
            to(10, one),
            to(a, own),
            to(99, one),
            to(0, 99),
            to(0, own),
            to(10, own),
        ] {
            assert_eq!(t.send(10, target, hello), nobody, "{target:?}");
        }
        t.threads_ended(a, &[two, own]);
        assert_eq!(t.send(10, to(0, two), hello), nobody);
        assert_eq!(t.send(a, to(0, own), hello), Ok(()));
        t.end(a, Status::Exit(0));
        assert_eq!(t.send(10, to(0, one), hello), nobody);

        // Nobody can name threads outside a namespace, and nobody can fill the memory with numbers.
        let first = t.fork(10, true).unwrap();
        let inside = t.new_threads(first, 1);
        assert_eq!(t.send(first, to(0, own), hello), nobody);
        assert_eq!(t.send(10, to(0, inside), hello), Ok(()));
        for _ in 0..MAX_THREADS {
            t.new_threads(first, 16);
        }
        assert_eq!(t.get(first).threads.len(), MAX_THREADS);
    }

    #[test]
    fn ends() {
        let mut t = ProgramTable::new(1, 1000);
        let a = t.fork(1, false).unwrap();
        let [b, c] = [t.fork(a, false).unwrap(), t.fork(a, false).unwrap()];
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
        assert_eq!(t.next_signal(a).map(|(_, info)| info.detail), Some(detail));
        // It stays until its parent asks or ends.
        assert!(!t.runs(b) && t.send(a, Target::Process(b), KILL).is_ok());
        t.end(a, Status::Killed(9));
        assert_eq!((t.group(10, b), t.parent(c)), (Err(HostError::NotFound), 0));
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
    fn namespaces_for_numbers() {
        let signal = |signal| Info { signal, ..KILL };
        let mut t = ProgramTable::new(10, 1000);
        let outside = t.fork(10, false).unwrap();
        let first = t.fork(10, true).unwrap();
        let [a, b] = [first; 2].map(|pid| t.fork(pid, false).unwrap());
        let deeper = t.fork(a, true).unwrap();
        // From before and after, both outside.
        let later = t.fork(10, false).unwrap();
        for other in [10, outside, later] {
            assert_eq!(
                t.send(a, Target::Process(other), KILL),
                Err(HostError::NotFound)
            );
            assert_eq!(t.group(a, other), Err(HostError::NotFound));
            assert!(t.session(a, Target::Process(other)).is_err());
            if other != 10 {
                assert_eq!(t.set_group(other, other, other), Ok(()));
            }
            t.get(a).group = first;
            assert_eq!(
                t.send(a, Target::Group(other), KILL),
                Err(HostError::NotFound)
            );
            assert!(t.session(a, Target::Group(other)).is_err());
            // Its parent, but the group is not there for it.
            assert_eq!(t.set_group(a, deeper, other), Err(HostError::Denied));
        }
        assert_eq!(
            t.send(deeper, Target::Process(a), KILL),
            Err(HostError::NotFound)
        );
        assert!(
            t.programs
                .values()
                .all(|program| program.signals.is_empty())
        );
        assert_eq!(t.group(a, a), Ok(first));

        // To all: neither the first nor those outside.
        assert_eq!(t.send(a, Target::Others, signal(raw::SIGTERM)), Ok(()));
        assert_eq!(t.signalled(), [b, deeper]);
        assert_eq!(
            t.send(deeper, Target::Others, KILL),
            Err(HostError::NotFound)
        );
        // The first can only be ended from outside.
        for sender in [a, first, deeper] {
            let _ = t.send(sender, Target::Process(first), KILL);
            let _ = t.send(sender, Target::Process(first), signal(raw::SIGSTOP));
        }
        assert_eq!(t.next_signal(first), None);
        assert_eq!(t.send(10, Target::Process(first), KILL), Ok(()));
        assert_eq!(t.next_signal(first), Some((None, KILL)));

        // It gets the orphans, also those that have ended.
        let ended = t.fork(b, false).unwrap();
        let running = t.fork(b, false).unwrap();
        t.end(ended, Status::Exit(5));
        t.end(b, Status::Exit(0));
        assert_eq!([running, a].map(|pid| t.parent(pid)), [first; 2]);
        let news = t.reap(first, Children::Process(ended), raw::WEXITED);
        assert_eq!(news, Ok(Some((ended, News::Ended(Status::Exit(5))))));
        assert_eq!(t.next_signal(first).unwrap().1.signal, raw::SIGCHLD);

        // All end with it, and no others come.
        t.signalled();
        t.end(first, Status::Exit(0));
        assert_eq!(t.signalled(), [a, deeper, running, 10]);
        for pid in [a, deeper, running] {
            while t.next_signal(pid).unwrap().1.signal != raw::SIGKILL {}
        }
        assert_eq!(t.fork(a, false), Err(HostError::NoMemory));
        assert_eq!(t.parent(a), 0);
        assert!(t.fork(10, true).is_ok());
    }

    #[test]
    fn namespaces_in_each_other() {
        let mut t = ProgramTable::new(1, 1000);
        let mut pid = 1;
        for _ in 0..MAX_DEPTH {
            pid = t.fork(pid, true).unwrap();
        }
        assert_eq!(t.fork(pid, true), Err(HostError::NoSpace));
        assert!(t.fork(pid, false).is_ok());
    }

    #[test]
    fn stops() {
        const EVENTS: u32 = raw::WSTOPPED | raw::WCONTINUED;
        let signal = |signal| Info { signal, ..KILL };
        let mut t = ProgramTable::new(1, 1000);
        // Nobody else could continue it.
        assert!(!t.stop(1, raw::SIGSTOP) && !t.stop(1, raw::SIGTSTP));
        let a = t.fork(1, false).unwrap();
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
        let b = t.fork(a, false).unwrap();
        t.set_group(a, b, b).unwrap();
        assert!(t.stop(b, raw::SIGTTIN));
        t.end(a, Status::Exit(0));
        let heard = [t.next_signal(b), t.next_signal(b)];
        assert_eq!(
            heard.map(|info| info.unwrap().1.signal),
            [raw::SIGHUP, raw::SIGCONT]
        );
        assert!(!t.known(b).unwrap().stopped);
    }
}
