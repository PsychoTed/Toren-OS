// SPDX-License-Identifier: MIT OR Apache-2.0

use super::group::{MAX_PIECE, NUMBERS, moved_on, only_looks};
use super::memory::is_in_memory;
use super::ring::{Filled, Moved, Phase, Ring, Words};
use super::told::Told;
use super::wire::{AnswerEnd, Call, FileAccess, Wire};
use crate::files::Hold;
use crate::ram::CAPACITY;
use crate::{
    About, Address, Card, Cards, Carried, Children, Connect, Connection, Counter, CounterState,
    End, Entry, Errand, ErrandId, FileEvent, Files, Flow, HostError, Info, Kind, Known, Letter,
    Listener, ListenerState, Lock, LockOwner, Metadata, Namespaces, News, Node, OpenFile,
    OpenState, Opened, PairChange, PairNumber, PairState, Passed, Peer, Pipe, PipeState, Pipes,
    Processes, Reader, Received, Seen, SentSocket, Session, Side, Source, Status, Target, Terminal,
    Timer, Watcher, WatcherState, Watching,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::ops::Range;

/// Calls without an answer wait until there are this many bytes of them.
const MAX_WAITING: usize = 2048;

/// So many answers that nobody waits for any more are kept: the group looks at them after every change.
const MAX_OLD: usize = 64;
/// For so many open files it is kept what somebody wants to hear of them.
const MAX_WANTED: usize = 4096;
/// For [`Member::watched`]: no answer has this number, so the next one tells.
const UNKNOWN: u64 = u64::MAX;

/// So many sources are in one question at most.
const MAX_SOURCES: usize = 1000;

/// The way to [`Group::call`](super::Group::call) for one process.
pub trait Channel {
    /// Send a request and put the answer in `answer`, which is empty. Does not return without one: a program
    /// without its group cannot go on.
    fn call(&mut self, request: &[u8], answer: &mut Vec<u8>);

    /// A question on its way, for a thread to ask while others use the [`Member`].
    type Asking;
    /// The same as [`Channel::call`] in two halves. Nothing else is asked before [`Channel::finish`].
    fn start(&mut self, request: Vec<u8>, answer: Vec<u8>) -> Self::Asking;
    /// Wait until it was asked. Returns the vectors, the second one with the answer.
    fn finish(&mut self) -> (Vec<u8>, Vec<u8>);

    /// The memory of a pipe that the group has offered, from [`Group::join`](super::Group::join).
    type Direct: Direct;
    fn join(&mut self, pipe: Pipe) -> Option<Self::Direct>;
}

/// One process's access to the memory of a pipe.
pub trait Direct: Words {
    /// The process at the other end sleeps, and has something to do now. If that is this one, its host finds out by itself: it
    /// looks at the threads that sleep after every call.
    fn wake(&self);
    /// The process does not use it any more. Dropping it is for copies of the process, which do not have the memory.
    fn leave(self);
}

/// One process's access to its [`Group`](super::Group), for [`Host::files`](crate::Host::files) and the
/// others.
///
/// Calls that have no answer are sent with the next one that has. The host calls [`Member::flush`] before
/// the program goes on, or waits, so that the others see them.
///
/// An open file that only this process has keeps its position here, so that reading and writing need no
/// calls to the group. The group is told when another process gets the open file: by [`Member::fork`],
/// [`Member::move_out`], or in a message.
///
/// What the group said about something to wait for is kept until something changes, because the threads that wait
/// are looked at after every call that another one makes.
pub struct Member<C: Channel> {
    channel: C,
    pid: u32,
    /// The programs that wait while a child has their memory.
    lenders: Vec<(u32, Range<u32>)>,
    /// The open files that no other process has, as far as this one knows, and how often it holds them.
    own: BTreeMap<OpenFile, (OpenState, usize)>,
    /// For new threads.
    numbers: Range<u32>,
    /// A program here has connected to one of the host's servers, which can answer at any time.
    servers: bool,
    /// A pseudoterminal may have sent a signal to the program itself.
    typed: bool,
    /// [`AnswerEnd::watched`] of the last answer. 0 while no program watches files.
    watched: u64,
    /// Since then: what somebody wants to hear of these open files.
    wanted: BTreeMap<OpenFile, u32>,
    /// The group says in its answers what is different from `known`, and wakes this process when something is ready.
    listens: bool,
    /// While `listens`: what is ready, and what is not.
    known: Told,
    /// So many answers can be in `known` that no thread sleeps for.
    most_old: usize,
    /// How often [`Member::look`] was called since `known` had more.
    looks: usize,
    /// What the last one was about, and [`Told::version`] then: as long as both are the same there is nothing to ask.
    looked: u64,
    looked_at: Vec<Source>,
    /// The flags of open files that other processes have too. `known` says whether they are still the same.
    flags: BTreeMap<OpenFile, u32>,
    /// Pipes as a reader finds them, from the group's last answer. Of earlier ones only those with nothing to read: when
    /// that is over, their count changes, and `known` says so. As a writer finds them only while no other process writes
    /// there: then every change but this process's own is in the count.
    states: BTreeMap<(Pipe, End), PipeState>,
    /// What waits in some of those, for the next reads: everything, or the first bytes of it.
    ahead: BTreeMap<Pipe, Vec<u8>>,
    /// Pipes in memory that this process shares with one other, or has for itself. While one of them is active, nothing else here counts for
    /// it, and the group is not asked about it. With whether this is the one that writes there.
    direct: BTreeMap<Pipe, (C::Direct, bool)>,
    /// What the group said of these last. `known` says whether they are still the same.
    counters: BTreeMap<Counter, CounterState>,
    listeners: BTreeMap<Listener, ListenerState>,
    /// The group woke this process, and nothing was asked since.
    woken: bool,
    /// A call in `request` can change that. The answer says whether it did.
    does_something: bool,
    /// Something is different in `known` since the last [`Member::look`].
    news: bool,
    request: Vec<u8>,
    answer: Vec<u8>,
    /// From [`Member::start`]: a question whose answer was not used yet.
    away: Option<Away>,
    /// The number of the last one.
    turn: u64,
    /// [`Member::only_known`].
    only_known: bool,
}

/// What was asked. Until the answer is here, nothing counts that the group said before.
struct Away {
    /// What [`Call::AreReady`] is about, if that is the last call.
    sources: Vec<Source>,
    /// [`Member::set_watched`] meanwhile, which the answer may not know of.
    watched: bool,
}

impl<C: Channel> Member<C> {
    /// For the program `pid`.
    pub fn new(channel: C, pid: u32) -> Member<C> {
        Member {
            channel,
            pid,
            lenders: Vec::new(),
            own: BTreeMap::new(),
            numbers: 0..0,
            servers: false,
            typed: false,
            // Until an answer says that nobody does.
            watched: UNKNOWN,
            wanted: BTreeMap::new(),
            listens: false,
            known: Told::new(),
            most_old: MAX_OLD,
            looks: 0,
            looked: 0,
            looked_at: Vec::new(),
            flags: BTreeMap::new(),
            states: BTreeMap::new(),
            ahead: BTreeMap::new(),
            direct: BTreeMap::new(),
            counters: BTreeMap::new(),
            listeners: BTreeMap::new(),
            woken: false,
            does_something: false,
            news: false,
            request: Vec::new(),
            answer: Vec::new(),
            away: None,
            turn: 0,
            only_known: false,
        }
    }

    /// Whether one of the host's servers may do something that the programs here wait for.
    pub fn has_servers(&self) -> bool {
        self.servers
    }

    /// Whether this program did something since the last call that can make a terminal send it a signal.
    pub fn may_signal_itself(&mut self) -> bool {
        core::mem::take(&mut self.typed)
    }

    pub fn channel(&self) -> &C {
        &self.channel
    }

    /// After what is being asked now.
    pub fn channel_mut(&mut self) -> &mut C {
        self.settle();
        &mut self.channel
    }

    /// A program watches more files now. Until then this one does not tell what it does with them.
    pub fn set_watched(&mut self) {
        self.watched = UNKNOWN;
        self.wanted.clear();
        if let Some(away) = &mut self.away {
            away.watched = true;
        }
    }

    /// The program that runs in this process now.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Send what waits.
    pub fn flush(&mut self) {
        if !self.request.is_empty() {
            self.settle();
            self.answer.clear();
            self.channel.call(&self.request, &mut self.answer);
            self.request.clear();
            (self.does_something, self.woken) = (false, false);
            self.take_end();
        }
    }

    /// What [`Member::look`] with `sources` and [`Member::flush_visible`] would ask, for a thread to ask while others go on. With
    /// `all` also what can wait. Returns what to ask with, and the number for [`Member::settle_turn`]; `None`: there is nothing to
    /// ask.
    ///
    /// Until [`Member::settle`] only what needs no answer goes without waiting for this one.
    pub fn start(&mut self, sources: &[Source], all: bool) -> Option<(C::Asking, u64)> {
        self.settle();
        let missing = self.missing(sources);
        if !missing.is_empty() {
            self.listen();
            let sources = missing.clone();
            self.put(&Call::AreReady { sources });
        } else if !self.has_to_tell() && !self.woken && (!all || self.request.is_empty()) {
            return None;
        } else if self.request.is_empty() {
            self.put(&Call::News);
        }
        // What happens from now on is not in the answer.
        (self.does_something, self.woken) = (false, false);
        self.away = Some(Away {
            sources: missing,
            watched: false,
        });
        self.turn = self.turn.wrapping_add(1);
        self.answer.clear();
        let request = core::mem::take(&mut self.request);
        let answer = core::mem::take(&mut self.answer);
        Some((self.channel.start(request, answer), self.turn))
    }

    /// The answer of [`Member::start`], unless it was used before.
    pub fn settle_turn(&mut self, turn: u64) {
        if self.turn == turn {
            self.settle();
        }
    }

    /// Wait for what [`Member::start`] asked, and use the answer. Everything does so that asks, or that changes what the group
    /// said before: in what the answer says that has not happened yet.
    pub fn settle(&mut self) {
        let Some(away) = self.away.take() else {
            return;
        };
        let (mut request, answer) = self.channel.finish();
        if self.request.is_empty() {
            // Its memory is used again.
            request.clear();
            self.request = request;
        }
        self.answer = answer;
        self.take_end();
        if !away.sources.is_empty() {
            let ready =
                Vec::take(&mut self.answer.as_slice()).expect("the answer to this question");
            self.known.extend(away.sources.into_iter().zip(ready));
        }
        if away.watched {
            self.set_watched();
        }
    }

    /// A question of [`Member::start`] is on its way.
    pub fn is_away(&self) -> bool {
        self.away.is_some()
    }

    /// Others can notice what waits here, or it is much.
    pub fn has_to_tell(&self) -> bool {
        self.does_something || self.request.len() > MAX_WAITING
    }

    /// From now on [`Member::are_ready`] asks nothing and waits for nothing. What it does not know is not ready. For a host that
    /// looks again when the question that is on its way is answered.
    pub fn only_known(&mut self, only: bool) {
        self.only_known = only;
    }

    /// Whether what the group said last still counts.
    fn counts(&self) -> bool {
        self.listens && !self.woken && !self.does_something && self.away.is_none()
    }

    /// The group woke this process, and was not asked why.
    pub fn has_news_to_ask(&self) -> bool {
        self.woken
    }

    /// Use the end of an answer, which says what is new.
    fn take_end(&mut self) {
        let end = AnswerEnd::take(&mut self.answer).expect("the end of the answer");
        if self.watched != end.watched || self.wanted.len() > MAX_WANTED {
            self.watched = end.watched;
            self.wanted.clear();
        }
        self.wanted.extend(end.wanted);
        if self.states.len() > MAX_OLD {
            self.states.clear();
            self.ahead.clear();
        }
        if self.flags.len() > MAX_OLD {
            self.flags.clear();
        }
        if self.counters.len().saturating_add(self.listeners.len()) > MAX_OLD {
            self.counters.clear();
            self.listeners.clear();
        }
        let ahead = &self.ahead;
        self.states.retain(|(pipe, end), state| {
            *end == End::Write || state.next.is_none() || ahead.contains_key(pipe)
        });
        match end.changed {
            Some(changed) => {
                self.listens = true;
                self.news |= !changed.is_empty();
                self.known.extend(changed);
                for ((pipe, end), state) in end.states {
                    let source = Source::PipeChanged(pipe, end, state.changes(end));
                    self.known.insert(source, false);
                    self.states.insert((pipe, end), state);
                    if end == End::Read {
                        self.ahead.remove(&pipe);
                    }
                }
                self.ahead.extend(end.ahead);
                for pipe in self.direct.keys() {
                    forget_states(&mut self.states, *pipe);
                    self.ahead.remove(pipe);
                }
            }
            None => self.forget(),
        }
        for (pipe, writes) in end.direct {
            self.leave(pipe);
            if let Some(direct) = self.channel.join(pipe) {
                self.direct.insert(pipe, (direct, writes));
            }
        }
    }

    /// The memory of a pipe, if that is the pipe now.
    fn direct(&mut self, pipe: Pipe) -> Option<(&C::Direct, Filled)> {
        match Ring(self.direct.get(&pipe)?.0.words()).phase() {
            Phase::Early => return None,
            Phase::Active(filled) => return Some((&self.direct.get(&pipe)?.0, filled)),
            Phase::Closed => {}
        }
        // The group has it again.
        self.settle();
        self.leave(pipe);
        None
    }

    /// Do without the memory of this pipe, and what was known of it before.
    fn leave(&mut self, pipe: Pipe) {
        if let Some((direct, _)) = self.direct.remove(&pipe) {
            direct.leave();
        }
        let is_other = |source: &Source| source.pipe().is_none_or(|(of, _)| of != pipe);
        self.known.retain(|source, _| is_other(source));
        forget_states(&mut self.states, pipe);
        self.ahead.remove(&pipe);
    }

    /// As [`Member::leave`]: something happens to the end of a pipe that only the group can do. What this process does after
    /// that must not come before it.
    fn give_back(&mut self, pipe: Pipe) {
        if self.direct.contains_key(&pipe) {
            self.settle();
            self.leave(pipe);
        }
    }

    fn give_back_all(&mut self) {
        self.settle();
        while let Some((&pipe, _)) = self.direct.first_key_value() {
            self.leave(pipe);
        }
    }

    /// If it is about a pipe in memory: whether it is ready.
    fn is_direct_ready(&mut self, source: Source) -> Option<bool> {
        let (pipe, end) = source.pipe()?;
        let (_, filled) = self.direct(pipe)?;
        Some(match source {
            Source::PipeChanged(_, _, seen) => state_of(filled).changes(end) != seen,
            Source::PipeReadable(_) => filled.bytes > 0,
            // What does not fit there does in the group's.
            _ => true,
        })
    }

    /// The process at the other end wakes this one with the next thing that it does there.
    fn listen_directly(&mut self, sources: &[Source]) {
        if self.direct.is_empty() {
            return;
        }
        for (pipe, end) in sources.iter().filter_map(Source::pipe) {
            if let Some((direct, _)) = self.direct(pipe) {
                Ring(direct.words()).sleeps(end);
            }
        }
    }

    /// What the group said does not count any more.
    fn forget(&mut self) {
        self.known.clear();
        self.states.clear();
        self.ahead.clear();
        self.flags.clear();
        (self.listens, self.news) = (false, true);
    }

    /// The state of the pipe for this end, if nothing has to be asked for that.
    fn seen(&mut self, pipe: Pipe, end: End) -> Option<PipeState> {
        if let Some((_, filled)) = self.direct(pipe) {
            return Some(state_of(filled));
        }
        if self.does_something {
            return None;
        }
        self.still(pipe, end)
    }

    /// Whether the group said that `source` has not changed yet, and that still counts.
    fn is_quiet(&self, source: Source) -> bool {
        self.counts() && self.known.get(&source) == Some(false)
    }

    /// The state of the pipe that the group said last, if it can still be so: a change would have woken this process.
    fn still(&self, pipe: Pipe, end: End) -> Option<PipeState> {
        if !self.listens || self.woken || self.away.is_some() {
            return None;
        }
        let state = self.states.get(&(pipe, end))?;
        let source = Source::PipeChanged(pipe, end, state.changes(end));
        (self.known.get(&source) == Some(false)).then_some(*state)
    }

    /// Whether a read finds nothing yet, as far as this process knows without asking.
    fn is_known_empty(&mut self, pipe: Pipe) -> bool {
        if self.does_something {
            return false;
        }
        let is_empty = |state: PipeState| state.next.is_none() && state.writers && state.readers;
        self.still(pipe, End::Read).is_some_and(is_empty)
            || self.known_now(&[Source::PipeReadable(pipe)]) == Some([false].into())
    }

    /// Read what the group sent ahead.
    fn read_ahead(&mut self, pipe: Pipe, buf: &mut [u8]) -> Option<usize> {
        let waiting = self.still(pipe, End::Read)?.bytes;
        let data = self.ahead.get_mut(&pipe)?;
        let has_all = data.len() >= waiting;
        if !has_all && buf.len() > data.len() {
            // A read that gives less than it was asked for says that there is no more, for whoever waits with `EPOLLET`.
            self.ahead.remove(&pipe);
            return None;
        }
        let n = copy(data, buf);
        if n == 0 {
            return None;
        }
        data.drain(..n);
        let is_all = data.is_empty();
        if is_all {
            self.ahead.remove(&pipe);
        }
        if let Some(state) = self.states.get_mut(&(pipe, End::Read)) {
            state.bytes = state.bytes.saturating_sub(n);
            state.next = (state.bytes > 0).then_some(state.bytes);
            // The group counts no room for what came ahead, so there is no more now.
            state.writer_changes = state.writer_changes.wrapping_add(1);
        }
        if is_all && has_all {
            // The group finds this too when it hears of it, and has not said it yet.
            self.known.remove(&Source::PipeReadable(pipe));
        }
        let len = n as u64;
        self.pid.put(&mut self.request);
        Call::Took { pipe, len }.put(&mut self.request);
        Some(n)
    }

    /// Before the program goes on: send what others can notice. What this process has read already can wait for the
    /// next question, or for [`Member::flush`] before it sleeps.
    pub fn flush_visible(&mut self) {
        if self.has_to_tell() {
            self.flush();
        }
    }

    /// Others can read what this process reads from now on, or it can write there itself.
    fn share_pipes(&mut self) {
        self.ahead.clear();
        self.states
            .retain(|(_, end), state| *end == End::Read && state.next.is_none());
    }

    /// The next answer comes from a group that wakes this process.
    fn listen(&mut self) {
        if !self.listens {
            self.known.clear();
            self.tell(&Call::WakeMe);
        }
    }

    /// The last answer said that nothing has changed `source` yet.
    fn is_not_ready(&mut self, source: Source) {
        if self.listens {
            self.known.insert(source, false);
        }
    }

    fn put(&mut self, call: &Call<'_>) {
        self.does_something |= !only_looks(call);
        self.pid.put(&mut self.request);
        call.put(&mut self.request);
    }

    fn tell(&mut self, call: &Call<'_>) {
        self.put(call);
        if self.request.len() > MAX_WAITING {
            self.flush();
        }
    }

    fn ask<'a, T: Wire<'a>>(&'a mut self, call: &Call<'_>) -> T {
        self.settle();
        self.put(call);
        self.flush();
        T::take(&mut self.answer.as_slice()).expect("the answer to this question")
    }

    /// For a file of `size` bytes that this process reads itself, at most `len` of them, with a position that others have too.
    /// Returns where to read, and how much there is, which nobody else reads now.
    pub fn move_on(&mut self, open: OpenFile, len: usize, size: u64) -> (u64, usize) {
        let len = len as u64;
        let at = self.ask_to_move_on(open, len, size);
        (at, size.saturating_sub(at).min(len) as usize)
    }

    /// As [`Files::take_position`].
    pub fn take(&mut self, open: OpenFile, len: u64, size: u64) -> Option<(u64, u64)> {
        if len <= MAX_PIECE as u64 || self.own_position(open).is_some() {
            return None;
        }
        let at = self.ask_to_move_on(open, len, size);
        Some((at, moved_on(at, len, size)))
    }

    /// Returns where it was.
    fn ask_to_move_on(&mut self, open: OpenFile, len: u64, size: u64) -> u64 {
        let (state, alone): (OpenState, u32) = self.ask(&Call::MoveOn { open, len, size });
        let position = moved_on(state.position, len, size);
        self.take_back(open, OpenState { position, ..state }, alone);
        state.position
    }

    /// The service said that this process holds `open` so often, and nobody else does (0: somebody does). Firefox, for example,
    /// gets the file where it keeps a film from another process, which closes it then.
    fn take_back(&mut self, open: OpenFile, state: OpenState, alone: u32) {
        if alone != 0 {
            self.flags.remove(&open);
            self.own.insert(open, (state, alone as usize));
        }
    }

    /// The position of an open file that only this process has. After reading or writing there, add to it.
    pub fn own_position(&mut self, open: OpenFile) -> Option<&mut u64> {
        self.own
            .get_mut(&open)
            .map(|(state, _)| &mut state.position)
    }

    /// Another process gets this open file.
    fn share(&mut self, open: OpenFile) {
        if let Some((state, _)) = self.own.remove(&open) {
            self.tell(&Call::SetOpenState { open, state });
        }
    }

    fn share_all(&mut self) {
        while let Some((&open, _)) = self.own.first_key_value() {
            self.share(open);
        }
    }

    /// For [`Host::hold_sent`](crate::Host::hold_sent), and for the opposite.
    pub fn hold_sent(&mut self, sent: SentSocket, more: bool) {
        let hold = Hold::Sent(sent);
        self.tell(&if more {
            Call::Hold(hold)
        } else {
            Call::Release(hold)
        });
    }

    /// A child in a process of its own, which gets these of what this one holds. Returns the numbers of the
    /// program and of the process. `new` from
    /// [`Process::new_namespaces`](crate::Process::new_namespaces). After an error in starting it, call
    /// [`Member::undo_fork`].
    ///
    /// `folder` from [`Process::shares_folder`](crate::Process::shares_folder).
    pub fn fork(
        &mut self,
        holds: Vec<Hold>,
        new: Namespaces,
        folder: bool,
    ) -> Result<(u32, u32), HostError> {
        self.give_back_all();
        self.share_all();
        self.share_pipes();
        let (first, network) = (new.numbers, new.network);
        self.ask(&Call::Fork {
            holds,
            first,
            network,
            folder,
        })
    }

    /// The child from [`Member::fork`] does not come to be.
    pub fn undo_fork(&mut self, child: u32) {
        self.tell(&Call::UndoFork { child });
    }

    /// The program that borrowed this process gets one of its own, and these holds. Returns the number of the
    /// process. After [`Processes::give_back`] this one acts for the lender again.
    pub fn move_out(&mut self, holds: Vec<Hold>) -> Result<u32, HostError> {
        self.give_back_all();
        self.share_all();
        self.share_pipes();
        self.ask(&Call::MoveOut { holds })
    }

    /// The service takes away from this process and those that it will start what [`Host::confine`](crate::Host::confine)
    /// says. Nothing of what was said before stays in memory here.
    pub fn confine(&mut self, files: Vec<FileAccess>) {
        self.give_back_all();
        self.tell(&Call::Confine { files });
        self.flush();
        self.ahead.clear();
        (self.request, self.answer) = Default::default();
    }

    /// The program has ended, and with it this process.
    pub fn end(&mut self, status: Status) {
        self.tell(&Call::End { status });
        self.flush();
    }

    /// A number for a new thread.
    pub fn new_number(&mut self) -> u32 {
        if let Some(number) = self.numbers.next() {
            return number;
        }
        let first: u32 = self.ask(&Call::NewNumbers);
        self.numbers = first.saturating_add(1)..first.saturating_add(NUMBERS);
        first
    }

    /// Whether each of these is ready. For all sources that the group knows about.
    pub fn are_ready(&mut self, sources: &[Source]) -> Vec<bool> {
        if let Some(known) = self.known_now(sources) {
            return known;
        }
        if self.only_known {
            let counts = self.counts();
            let mut ready = |source: &Source| {
                let direct = self.is_direct_ready(*source);
                let known = || self.known.get(source).filter(|_| counts);
                direct.or_else(known).unwrap_or(false)
            };
            return sources.iter().map(&mut ready).collect();
        }
        self.ask_about(sources);
        // One is not there only if everything changes all the time. Then there is news, and the host looks again.
        let mut known = |source: &Source| {
            let direct = self.is_direct_ready(*source);
            direct.or_else(|| self.known.get(source)).unwrap_or(false)
        };
        sources.iter().map(&mut known).collect()
    }

    pub fn is_ready(&mut self, source: Source) -> bool {
        self.are_ready(&[source]) == [true]
    }

    /// If nothing has to be asked.
    fn known_now(&mut self, sources: &[Source]) -> Option<Vec<bool>> {
        let counts = self.counts();
        let known = sources.iter().map(|source| {
            let direct = self.is_direct_ready(*source);
            direct.or_else(|| self.known.get(source).filter(|_| counts))
        });
        known.collect()
    }

    /// Before the host asks [`Member::are_ready`] about `sources`: one question for all of them. When it is
    /// done, [`Member::has_news`] says whether it has to look again. If not, the group wakes this process at the next
    /// change.
    pub fn look(&mut self, sources: &[Source]) {
        self.settle();
        self.looks = self.looks.saturating_add(1);
        let most = sources
            .len()
            .saturating_mul(2)
            .saturating_add(self.most_old);
        if self.known.len() > most {
            self.known.retain(|s, ready| !ready || !s.stays_ready());
            // Some that are not ready are of no use any more either. The group looks at all of them.
            if self.known.len() > most {
                // Unless they are back at once. Then the program waits for so many, though no thread sleeps now.
                self.most_old = match self.looks < MAX_OLD {
                    true => self.most_old.saturating_mul(2),
                    false => MAX_OLD.max(self.most_old / 2),
                };
                self.looks = 0;
                self.forget();
            }
        }
        self.listen_directly(sources);
        self.news = false;
        if self.counts() && self.looked == self.known.version() && self.looked_at == sources {
            return;
        }
        let done = self.ask_about(sources);
        self.news = !done;
        if done {
            self.looked = self.known.version();
            self.looked_at.clear();
            self.looked_at.extend_from_slice(sources);
        }
    }

    /// The states of these now, as [`Pipes::look`] wants them.
    fn ask_to_look(
        &mut self,
        ends: &[(Pipe, End)],
        counters: &[Counter],
        listeners: &[Listener],
    ) -> Seen {
        let mut seen = Seen::default();
        let mut ends = ends.chunks(MAX_SOURCES);
        let mut counters = counters.chunks(MAX_SOURCES);
        let mut listeners = listeners.chunks(MAX_SOURCES);
        loop {
            let some = (ends.next(), counters.next(), listeners.next());
            if some == (None, None, None) {
                return seen;
            }
            self.listen();
            let ends = some.0.unwrap_or_default();
            let counters = some.1.unwrap_or_default();
            let listeners = some.2.unwrap_or_default();
            let call = Call::Look(ends.into(), counters.into(), listeners.into());
            let more: Seen = self.ask(&call);
            for (&(pipe, end), state) in ends.iter().zip(&more.pipes) {
                self.is_not_ready(Source::PipeChanged(pipe, end, state.changes(end)));
            }
            for (&counter, state) in counters.iter().zip(&more.counters) {
                self.is_not_ready(Source::CounterChanged(counter, state.changes));
                self.counters.insert(counter, *state);
            }
            for (&listener, state) in listeners.iter().zip(&more.listeners) {
                self.is_not_ready(Source::ListenerChanged(listener, state.changes));
                self.listeners.insert(listener, *state);
            }
            seen.pipes.extend(more.pipes);
            seen.counters.extend(more.counters);
            seen.listeners.extend(more.listeners);
        }
    }

    /// Whether something may have changed since the last [`Member::look`]. Sends what waits, as
    /// [`Member::flush_visible`].
    pub fn has_news(&mut self) -> bool {
        self.flush_visible();
        self.news
    }

    /// The host was woken because something has changed. The next answer says what.
    pub fn woken(&mut self) {
        (self.woken, self.news) = (true, true);
    }

    /// Ask for the answers that [`Member::are_ready`] will give about `sources`, together. Returns whether all are
    /// there, and nothing has changed since the first.
    fn ask_about(&mut self, sources: &[Source]) -> bool {
        // An answer can say that something has changed, and then the earlier ones do not count.
        for _ in 0..sources.len().div_ceil(MAX_SOURCES).saturating_add(2) {
            self.settle();
            let sources = self.missing(sources);
            if sources.is_empty() {
                if !self.does_something && !self.woken {
                    return true;
                }
                if self.request.is_empty() {
                    self.put(&Call::News);
                }
                self.flush();
                continue;
            }
            self.listen();
            let call = Call::AreReady { sources };
            let ready: Vec<bool> = self.ask(&call);
            if let Call::AreReady { sources } = call {
                self.known.extend(sources.into_iter().zip(ready));
            }
        }
        false
    }

    /// Those that nothing is known of, as many as fit in a question.
    fn missing(&mut self, sources: &[Source]) -> Vec<Source> {
        // That is no news: the host would look again and again if its threads wait for nothing that the group has.
        if !self.listens {
            self.known.clear();
        }
        let mut missing = BTreeSet::new();
        for source in sources {
            if self.known.get(source).is_none() && self.is_direct_ready(*source).is_none() {
                missing.insert(*source);
                if missing.len() == MAX_SOURCES {
                    break;
                }
            }
        }
        missing.into_iter().collect()
    }

    pub fn terminal(&mut self) -> Terminal {
        self.ask(&Call::Terminal)
    }

    pub fn set_terminal(&mut self, terminal: Terminal) {
        self.tell(&Call::SetTerminal { terminal });
    }

    /// Write in pieces with `write`, which returns how much it wrote. The error comes only if nothing was written.
    fn pieces(
        &mut self,
        data: &[u8],
        mut write: impl FnMut(&mut Self, usize, &[u8]) -> Result<usize, HostError>,
    ) -> Result<usize, HostError> {
        let mut done = 0;
        for piece in data.chunks(MAX_PIECE) {
            match write(self, done, piece) {
                Ok(n) => {
                    done = done.saturating_add(n);
                    if n < piece.len() {
                        break;
                    }
                }
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }

    fn read_pieces(
        &mut self,
        buf: &mut [u8],
        call: impl Fn(usize, u64) -> Call<'static>,
    ) -> Result<usize, HostError> {
        let mut done = 0;
        for piece in buf.chunks_mut(MAX_PIECE) {
            let len = piece.len() as u64;
            match self.ask::<Result<&[u8], HostError>>(&call(done, len)) {
                Ok(data) => {
                    let n = copy(data, piece);
                    done = done.saturating_add(n);
                    if n < piece.len() {
                        break;
                    }
                }
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }
}

/// Those of `all` that nothing is known of.
fn missing<T: Copy, S>(all: &[T], known: &[Option<S>]) -> Vec<T> {
    let all = all.iter().zip(known);
    all.filter(|(_, known)| known.is_none())
        .map(|(one, _)| *one)
        .collect()
}

/// `known`, with the next of `more` wherever there is none.
fn fill<S>(known: Vec<Option<S>>, more: Vec<S>) -> Vec<S> {
    let mut more = more.into_iter();
    let known = known.into_iter();
    known
        .filter_map(|one| one.or_else(|| more.next()))
        .collect()
}

/// As the group would say it.
/// Of both ends.
fn forget_states(states: &mut BTreeMap<(Pipe, End), PipeState>, pipe: Pipe) {
    states.remove(&(pipe, End::Read));
    states.remove(&(pipe, End::Write));
}

fn state_of(filled: Filled) -> PipeState {
    PipeState {
        bytes: filled.bytes,
        next: (filled.bytes > 0).then_some(filled.bytes),
        room: CAPACITY.saturating_sub(filled.bytes),
        readers: true,
        writers: true,
        reader_changes: filled.reader_changes,
        writer_changes: filled.writer_changes,
        named: false,
    }
}

fn copy(from: &[u8], to: &mut [u8]) -> usize {
    to.iter_mut()
        .zip(from)
        .map(|(to, from)| *to = *from)
        .count()
}

impl<C: Channel> Files for Member<C> {
    fn root(&mut self) -> Node {
        self.ask(&Call::Root)
    }

    fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError> {
        self.ask(&Call::Lookup { folder, name })
    }

    fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        self.ask(&Call::Metadata { node })
    }

    fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        self.ask(&Call::List { folder })
    }

    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        self.read_pieces(buf, |done, len| Call::ReadFile {
            file,
            offset: offset.saturating_add(done as u64),
            len,
        })
    }

    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        self.pieces(data, |member, done, data| {
            let offset = offset.saturating_add(done as u64);
            member.ask(&Call::WriteFile { file, offset, data })
        })
    }

    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        self.ask(&Call::SetSize { file, size })
    }

    fn read_link(&mut self, link: Node) -> Result<Vec<u8>, HostError> {
        self.ask(&Call::ReadLink { link })
    }

    fn create(
        &mut self,
        folder: Node,
        name: &[u8],
        kind: Kind,
        permissions: u16,
    ) -> Result<Node, HostError> {
        self.ask(&Call::Create {
            folder,
            name,
            kind,
            permissions,
        })
    }

    fn create_link(&mut self, folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError> {
        self.ask(&Call::CreateLink {
            folder,
            name,
            target,
        })
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.ask(&Call::AddName { file, folder, name })
    }

    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.ask(&Call::Remove { folder, name })
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        self.ask(&Call::Rename {
            folder,
            name,
            to,
            new,
        })
    }

    fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError> {
        self.ask(&Call::SetPermissions { node, permissions })
    }

    fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError> {
        self.ask(&Call::SetModified { node, time })
    }

    fn hold(&mut self, node: Node) {
        self.tell(&Call::Hold(Hold::Node(node)));
    }

    fn release(&mut self, node: Node) {
        self.tell(&Call::Release(Hold::Node(node)));
    }

    fn open(&mut self, flags: u32, file: Option<Opened>) -> OpenFile {
        let open = self.ask(&Call::Open { flags, file });
        let state = OpenState { position: 0, flags };
        self.own.insert(open, (state, 1));
        open
    }

    fn open_state(&mut self, open: OpenFile) -> OpenState {
        match self.own.get(&open) {
            Some((state, _)) => *state,
            None => {
                let (state, alone): (OpenState, u32) = self.ask(&Call::OpenState { open });
                self.is_not_ready(Source::FlagsChanged(open, state.flags));
                self.flags.insert(open, state.flags);
                self.take_back(open, state, alone);
                state
            }
        }
    }

    fn open_flags(&mut self, open: OpenFile) -> u32 {
        // Whoever changes them makes this known.
        let known = self.flags.get(&open).copied().filter(|flags| {
            let changed = Source::FlagsChanged(open, *flags);
            let counts = self.listens && !self.woken && self.away.is_none();
            counts && self.known.get(&changed) == Some(false)
        });
        known.unwrap_or_else(|| {
            if !self.own.contains_key(&open) {
                self.listen();
            }
            self.open_state(open).flags
        })
    }

    fn set_open_state(&mut self, open: OpenFile, state: OpenState) {
        match self.own.get_mut(&open) {
            Some((own, _)) => *own = state,
            None => {
                self.settle();
                self.flags.remove(&open);
                self.tell(&Call::SetOpenState { open, state });
            }
        }
    }

    fn hold_open(&mut self, open: OpenFile) {
        if let Some((_, holds)) = self.own.get_mut(&open) {
            *holds = holds.saturating_add(1);
        }
        self.tell(&Call::Hold(Hold::Open(open)));
    }

    fn release_open(&mut self, open: OpenFile) {
        if let Some((_, holds)) = self.own.get_mut(&open) {
            *holds = holds.saturating_sub(1);
            if *holds == 0 {
                self.own.remove(&open);
            }
        }
        if self.flags.contains_key(&open) || self.watched != 0 {
            self.settle();
        }
        self.flags.remove(&open);
        self.wanted.remove(&open);
        self.tell(&Call::Release(Hold::Open(open)));
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        let Some(&mut position) = self.own_position(open) else {
            return self.read_pieces(buf, |_, len| Call::ReadNext { open, file, len });
        };
        let n = self.read_file(file, position, buf)?;
        if let Some(position) = self.own_position(open) {
            *position = position.saturating_add(n as u64);
        }
        Ok(n)
    }

    fn take_position(
        &mut self,
        open: OpenFile,
        file: Node,
        len: u64,
        how: End,
    ) -> Result<Option<(u64, u64)>, HostError> {
        if len <= MAX_PIECE as u64 || self.own_position(open).is_some() {
            return Ok(None);
        }
        let size = match how {
            End::Read => self.metadata(file)?.size,
            End::Write => u64::MAX,
        };
        Ok(self.take(open, len, size))
    }

    fn give_back_position(&mut self, open: OpenFile, from: u64, to: u64) {
        match self.own_position(open) {
            // The others have closed it meanwhile.
            Some(position) if *position == from => *position = to,
            Some(_) => {}
            None => self.tell(&Call::MoveBack { open, from, to }),
        }
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        let Some(&mut position) = self.own_position(open) else {
            return self.pieces(data, |member, _, data| {
                member.ask(&Call::WriteNext { open, file, data })
            });
        };
        let n = self.write_file(file, position, data)?;
        if let Some(position) = self.own_position(open) {
            *position = position.saturating_add(n as u64);
        }
        Ok(n)
    }

    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError> {
        let mut end = 0;
        let n = self.pieces(data, |member, _, data| {
            let n;
            (n, end) = member.ask::<Result<_, _>>(&Call::Append { file, data })?;
            Ok(n)
        })?;
        Ok((n, end))
    }

    fn lock(&mut self, file: Node, lock: Lock) -> Result<bool, HostError> {
        Ok(self.ask(&Call::Lock { file, lock }))
    }

    fn unlock(
        &mut self,
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    ) -> Result<(), HostError> {
        self.tell(&Call::Unlock {
            file,
            owner,
            start,
            end,
        });
        Ok(())
    }

    fn find_lock(&mut self, file: Node, lock: Lock) -> Option<(Lock, u32)> {
        self.ask(&Call::FindLock { file, lock })
    }

    fn create_memory(&mut self, permissions: u16, seals: u32, now: u64) -> Result<Node, HostError> {
        self.ask(&Call::CreateMemory {
            permissions,
            seals,
            now,
        })
    }

    fn seals(&mut self, file: Node) -> Result<u32, HostError> {
        if !is_in_memory(file) {
            return Err(HostError::NotSupported);
        }
        self.ask(&Call::Seals { file })
    }

    fn add_seals(&mut self, file: Node, seals: u32) -> Result<(), HostError> {
        if !is_in_memory(file) {
            return Err(HostError::NotSupported);
        }
        self.ask(&Call::AddSeals { file, seals })
    }

    fn sync(&mut self) -> Result<(), HostError> {
        self.ask(&Call::Sync)
    }

    fn space(&mut self) -> (u64, u64) {
        self.ask(&Call::Space)
    }
}

impl<C: Channel> Cards for Member<C> {
    fn open_card(&mut self) -> Result<Card, HostError> {
        self.ask(&Call::OpenCard)
    }

    fn hold_card(&mut self, card: Card) {
        self.tell(&Call::Hold(Hold::Card(card)));
    }

    fn release_card(&mut self, card: Card) {
        self.tell(&Call::Release(Hold::Card(card)));
    }

    fn capset(&mut self, card: Card) -> Result<Vec<u8>, HostError> {
        self.ask::<Result<&[u8], HostError>>(&Call::Capset { card })
            .map(Vec::from)
    }

    fn create_blob(&mut self, card: Card, size: u64, reader: Reader) -> Result<u32, HostError> {
        self.ask(&Call::CreateBlob { card, size, reader })
    }

    fn import_blob(&mut self, card: Card, file: Node) -> Result<u32, HostError> {
        self.ask(&Call::ImportBlob { card, file })
    }

    fn blob(&mut self, card: Card, blob: u32) -> Result<(Node, u32, u64), HostError> {
        self.ask(&Call::Blob { card, blob })
    }

    fn close_blob(&mut self, card: Card, blob: u32) -> Result<(), HostError> {
        self.ask(&Call::CloseBlob { card, blob })
    }

    fn submit(
        &mut self,
        card: Card,
        timeline: u32,
        commands: &[u8],
        fence: bool,
    ) -> Result<Option<Counter>, HostError> {
        self.ask(&Call::Submit {
            card,
            timeline,
            commands,
            fence,
        })
    }
}

impl<C: Channel> Watching for Member<C> {
    fn happened(&mut self, event: FileEvent<'_>) {
        // What names there are matters also to those who watch later.
        let names = matches!(event, FileEvent::Removed { .. } | FileEvent::Moved { .. });
        let wanted = self.watched != 0
            && match event {
                FileEvent::Open { open, events } => {
                    let wanted = self.wanted.get(&open);
                    wanted.is_none_or(|wanted| wanted & events != 0)
                }
                _ => true,
            };
        if wanted || names {
            self.tell(&Call::Happened(event));
        }
    }

    fn create_watcher(&mut self) -> Result<Watcher, HostError> {
        self.ask(&Call::CreateWatcher)
    }

    fn watch(&mut self, watcher: Watcher, node: Node, events: u32) -> Result<i32, HostError> {
        self.ask(&Call::Watch {
            watcher,
            node,
            events,
        })
    }

    fn unwatch(&mut self, watcher: Watcher, watch: i32) -> Result<(), HostError> {
        self.ask(&Call::Unwatch { watcher, watch })
    }

    fn watcher(&mut self, watcher: Watcher) -> WatcherState {
        self.ask(&Call::Watcher { watcher })
    }

    fn read_events(&mut self, watcher: Watcher, room: usize) -> Vec<u8> {
        let len = room as u64;
        self.ask::<&[u8]>(&Call::ReadEvents { watcher, len }).into()
    }

    fn hold_watcher(&mut self, watcher: Watcher) {
        self.tell(&Call::Hold(Hold::Watcher(watcher)));
    }

    fn release_watcher(&mut self, watcher: Watcher) {
        self.tell(&Call::Release(Hold::Watcher(watcher)));
    }
}

impl<C: Channel> Pipes for Member<C> {
    fn create_pair(&mut self) -> Result<PairNumber, HostError> {
        self.ask(&Call::CreatePair)
    }

    fn open_pair(&mut self, pair: PairNumber, unlock: bool) -> Result<(), HostError> {
        self.ask(&Call::OpenPair { pair, unlock })
    }

    fn has_pair(&mut self, pair: PairNumber) -> bool {
        self.ask(&Call::HasPair { pair })
    }

    fn hold_pair(&mut self, pair: PairNumber, side: Side) {
        self.tell(&Call::Hold(Hold::Pair(pair, side)));
    }

    fn release_pair(&mut self, pair: PairNumber, side: Side) {
        self.typed = true;
        self.tell(&Call::Release(Hold::Pair(pair, side)));
    }

    fn pair(&mut self, pair: PairNumber, side: Side) -> PairState {
        self.ask(&Call::Pair { pair, side })
    }

    fn pair_of(&mut self, session: u32) -> Option<PairNumber> {
        self.ask(&Call::PairOf { session })
    }

    fn read_pair(
        &mut self,
        pair: PairNumber,
        side: Side,
        buf: &mut [u8],
    ) -> Result<Option<usize>, HostError> {
        let len = buf.len() as u64;
        let read: Result<Option<&[u8]>, _> = self.ask(&Call::ReadPair { pair, side, len });
        Ok(read?.map(|data| copy(data, buf)))
    }

    fn write_pair(
        &mut self,
        pair: PairNumber,
        side: Side,
        data: &[u8],
    ) -> Result<Option<usize>, HostError> {
        let data = data.get(..MAX_PIECE).unwrap_or(data);
        self.typed = true;
        self.ask(&Call::WritePair { pair, side, data })
    }

    fn change_pair(&mut self, pair: PairNumber, change: PairChange) {
        self.typed = true;
        self.tell(&Call::ChangePair { pair, change });
    }

    fn create(&mut self, flow: Flow) -> Result<Pipe, HostError> {
        self.ask(&Call::CreatePipe { flow })
    }

    fn state(&mut self, pipe: Pipe) -> PipeState {
        if let Some((_, filled)) = self.direct(pipe) {
            return state_of(filled);
        }
        self.ask(&Call::PipeState { pipe })
    }

    fn look(&mut self, ends: &[(Pipe, End)], counters: &[Counter], listeners: &[Listener]) -> Seen {
        let pipes: Vec<_> = ends
            .iter()
            .map(|(pipe, end)| self.seen(*pipe, *end))
            .collect();
        let state = |counter| {
            let state: CounterState = self.counters.get(counter).copied()?;
            let changed = Source::CounterChanged(*counter, state.changes);
            self.is_quiet(changed).then_some(state)
        };
        let known_counters: Vec<_> = counters.iter().map(state).collect();
        let state = |listener| {
            let state: ListenerState = self.listeners.get(listener).copied()?;
            let changed = Source::ListenerChanged(*listener, state.changes);
            self.is_quiet(changed).then_some(state)
        };
        let known_listeners: Vec<_> = listeners.iter().map(state).collect();
        let more = self.ask_to_look(
            &missing(ends, &pipes),
            &missing(counters, &known_counters),
            &missing(listeners, &known_listeners),
        );
        Seen {
            pipes: fill(pipes, more.pipes),
            counters: fill(known_counters, more.counters),
            listeners: fill(known_listeners, more.listeners),
        }
    }

    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Result<Option<Received>, HostError> {
        type Answer<'a> =
            Result<Option<(&'a [u8], Vec<Passed>, (Option<u32>, usize), (bool, bool))>, HostError>;
        if !buf.is_empty()
            && let Some((direct, _)) = self.direct(pipe)
        {
            match Ring(direct.words()).read(buf) {
                Moved::Done { bytes, wake } => {
                    if wake {
                        direct.wake();
                    }
                    return Ok(Some(Received {
                        bytes,
                        ..Received::default()
                    }));
                }
                Moved::Not => return Ok(None),
                Moved::Closed => {}
            }
        }
        self.settle();
        if let Some(bytes) = self.read_ahead(pipe, buf) {
            return Ok(Some(Received {
                bytes,
                ..Received::default()
            }));
        }
        if self.is_known_empty(pipe) {
            return Ok(None);
        }
        // What it does not read now is not all that is there any more.
        self.ahead.remove(&pipe);
        let len = buf.len() as u64;
        self.listen();
        let received = self.ask::<Answer<'_>>(&Call::ReadPipe { pipe, len })?;
        if received.is_none() {
            // Whoever waits for it now needs not ask.
            self.is_not_ready(Source::PipeReadable(pipe));
            return Ok(None);
        }
        let received = received.map(|(data, passed, (from, rest), (end, named))| Received {
            bytes: copy(data, buf),
            passed,
            from,
            rest,
            end,
            named,
        });
        if received.as_ref().is_some_and(|r| !r.passed.is_empty()) {
            self.share_pipes();
        }
        Ok(received)
    }

    fn write(
        &mut self,
        pipe: Pipe,
        data: &[u8],
        passed: &mut Vec<Passed>,
    ) -> Result<Option<usize>, HostError> {
        if passed.is_empty()
            && !data.is_empty()
            // If not, another process does, and only one can.
            && self.direct.get(&pipe).is_some_and(|(_, writes)| *writes)
            && let Some((direct, _)) = self.direct(pipe)
            && let Moved::Done { bytes, wake } = Ring(direct.words()).write(data)
        {
            if wake {
                direct.wake();
            }
            return Ok(Some(bytes));
        }
        self.settle();
        for passed in passed.iter() {
            self.share(passed.0.shared);
            for hold in passed.0.holds() {
                if let Hold::End(pipe, _) = hold {
                    self.give_back(pipe);
                }
            }
        }
        if !passed.is_empty() {
            self.share_pipes();
        }
        // The answer has the new state, unless others write there too.
        self.states.remove(&(pipe, End::Write));
        let call = Call::WritePipe {
            pipe,
            // More than that is not promised to stay together.
            data: data.get(..MAX_PIECE).unwrap_or(data),
            passed: passed.clone(),
        };
        let written = self.ask::<Result<Option<usize>, _>>(&call)?;
        if written.is_some() {
            passed.clear();
        }
        Ok(written)
    }

    fn name_writers(&mut self, pipe: Pipe, named: bool) {
        self.settle();
        self.give_back(pipe);
        self.ahead.remove(&pipe);
        forget_states(&mut self.states, pipe);
        self.tell(&Call::NameWriters { pipe, named });
    }

    fn lost(&mut self) -> Vec<Passed> {
        self.ask(&Call::Lost)
    }

    fn hold(&mut self, pipe: Pipe, end: End) {
        self.settle();
        if end == End::Write {
            self.share_pipes();
        }
        self.give_back(pipe);
        self.tell(&Call::Hold(Hold::End(pipe, end)));
    }

    fn release(&mut self, pipe: Pipe, end: End) {
        self.settle();
        forget_states(&mut self.states, pipe);
        self.ahead.remove(&pipe);
        self.give_back(pipe);
        self.tell(&Call::Release(Hold::End(pipe, end)));
    }

    fn peek(&mut self, pipe: Pipe, buf: &mut [u8]) -> usize {
        if let Some((direct, _)) = self.direct(pipe)
            && let Some(n) = Ring(direct.words()).peek(buf)
        {
            return n;
        }
        let len = buf.len() as u64;
        copy(self.ask(&Call::Peek { pipe, len }), buf)
    }

    fn shut(&mut self, pipe: Pipe, end: End) {
        self.settle();
        forget_states(&mut self.states, pipe);
        self.ahead.remove(&pipe);
        self.known.remove(&Source::PipeReadable(pipe));
        self.give_back(pipe);
        self.tell(&Call::Shut { pipe, end });
    }

    fn create_counter(&mut self, value: u64) -> Result<Counter, HostError> {
        self.ask(&Call::CreateCounter { value })
    }

    fn counter(&mut self, counter: Counter) -> CounterState {
        self.ask(&Call::Counter { counter })
    }

    fn add(&mut self, counter: Counter, value: u64) -> bool {
        self.ask(&Call::Add { counter, value })
    }

    fn take(&mut self, counter: Counter, one: bool) -> Option<u64> {
        self.ask(&Call::Take { counter, one })
    }

    fn set_timer(&mut self, counter: Counter, timer: Timer) -> Timer {
        self.ask(&Call::SetTimer { counter, timer })
    }

    fn take_rings(&mut self, counter: Counter, now: u64) -> u64 {
        self.ask(&Call::TakeRings { counter, now })
    }

    fn hold_counter(&mut self, counter: Counter) {
        self.tell(&Call::Hold(Hold::Counter(counter)));
    }

    fn release_counter(&mut self, counter: Counter) {
        self.tell(&Call::Release(Hold::Counter(counter)));
    }

    fn bind(&mut self, address: Address, flow: Flow) -> Result<Listener, HostError> {
        self.ask(&Call::Bind { address, flow })
    }

    fn listen(&mut self, listener: Listener, backlog: u32, peer: Peer) {
        self.tell(&Call::Listen {
            listener,
            backlog,
            peer,
        });
    }

    fn stop_listening(&mut self, listener: Listener) {
        self.tell(&Call::StopListening { listener });
    }

    fn listener(&mut self, listener: Listener) -> ListenerState {
        self.ask(&Call::Listener { listener })
    }

    fn connect(&mut self, address: &Address, flow: Flow, from: Peer) -> Result<Connect, HostError> {
        self.servers |= matches!(address, Address::Server(_));
        let address = address.clone();
        self.ask(&Call::Connect {
            address,
            flow,
            from,
        })
    }

    fn accept(&mut self, listener: Listener) -> Option<Connection> {
        self.ask(&Call::Accept { listener })
    }

    fn hold_listener(&mut self, listener: Listener) {
        self.tell(&Call::Hold(Hold::Listener(listener)));
    }

    fn release_listener(&mut self, listener: Listener) {
        self.tell(&Call::Release(Hold::Listener(listener)));
    }
}

impl<C: Channel> Processes for Member<C> {
    fn introduce(&mut self, about: &About) {
        let about = about.clone();
        self.tell(&Call::Introduce { about });
    }

    fn known(&mut self, pid: u32) -> Option<Known> {
        self.ask(&Call::Known { pid })
    }

    fn session(&mut self, of: Target) -> Result<Session, HostError> {
        self.ask(&Call::Session { of })
    }

    fn new_session(&mut self) -> Result<(), HostError> {
        self.ask(&Call::NewSession)
    }

    fn sharers_are_confined(&mut self) -> bool {
        self.ask(&Call::SharersAreConfined)
    }

    fn end_with_parent(&mut self, signal: u32) {
        self.tell(&Call::EndWithParent { signal });
    }

    fn parent(&mut self) -> u32 {
        self.ask(&Call::Parent)
    }

    fn group(&mut self, pid: u32) -> Result<u32, HostError> {
        self.ask(&Call::Group { pid })
    }

    fn set_group(&mut self, pid: u32, group: u32) -> Result<(), HostError> {
        self.ask(&Call::SetGroup { pid, group })
    }

    fn send(&mut self, target: Target, info: Info) -> Result<(), HostError> {
        self.ask(&Call::Send { target, info })
    }

    fn next_letter(&mut self) -> Option<Letter> {
        self.ask(&Call::NextLetter)
    }

    fn let_in(&mut self, who: u32) -> Result<(), HostError> {
        self.ask(&Call::LetIn { who })
    }

    fn send_errand(&mut self, thread: u32, of: u32, errand: Errand) -> Result<ErrandId, HostError> {
        self.ask(&Call::Ask { thread, of, errand })
    }

    fn take_answer(&mut self, id: ErrandId) -> Option<Result<Carried, HostError>> {
        self.ask(&Call::TakeAnswer { id })
    }

    fn answer(&mut self, id: ErrandId, result: Result<Carried, HostError>) {
        self.tell(&Call::Answer { id, result });
    }

    fn threads_ended(&mut self, numbers: &[u32]) {
        self.tell(&Call::ThreadsEnded {
            numbers: numbers.to_vec(),
        });
    }

    fn borrow(&mut self, first: bool) -> Result<u32, HostError> {
        let child: Result<u32, HostError> = self.ask(&Call::Borrow { first });
        let child = child?;
        // The numbers belong to the lender.
        let numbers = core::mem::replace(&mut self.numbers, 0..0);
        let lender = core::mem::replace(&mut self.pid, child);
        self.lenders.push((lender, numbers));
        self.forget();
        Ok(child)
    }

    fn give_back(&mut self, ended: Option<Status>) {
        self.settle();
        // Without a status it has moved out.
        if let Some(status) = ended {
            self.tell(&Call::End { status });
        }
        (self.pid, self.numbers) = self.lenders.pop().expect("a program that lent its memory");
        // The children are others.
        self.forget();
    }

    /// Whether there can be another process is up to the host.
    fn prepare(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    fn stop(&mut self, signal: u32) -> bool {
        self.ask(&Call::Stop { signal })
    }

    fn reap(&mut self, which: Children, events: u32) -> Result<Option<(u32, News)>, HostError> {
        self.ask(&Call::Reap { which, events })
    }
}
