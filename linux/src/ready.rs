// SPDX-License-Identifier: MIT OR Apache-2.0

//! Waiting for descriptors: `poll`, `select` and `epoll`.
//!
//! The host counts the changes of everything that can become ready. A wait looks at all descriptors,
//! remembers the counts, and looks again when one of them is not the same any more. The counts also tell
//! what is new since an `epoll` with `EPOLLET` last reported a descriptor.

use crate::calls::{Reply, int};
use crate::files::{Object, Open};
use crate::layout;
use crate::timer_files::are_ready;
use crate::{
    Counter, CounterState, End, Errno, Flow, Host, Listener, ListenerState, OpenFile, Pipe,
    PipeState, Pipes, Process, Seen, Side, Source,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The factor of the FNV-1a hash.
const FNV: u64 = 0x100_0000_01b3;
const PIPE_BUF: usize = raw::PIPE_BUF as usize;
const POLLFD: usize = 8;
const NS_PER_MS: u64 = 1_000_000;
/// `struct epoll_event` has no padding on x86-64.
const EVENT: usize = 12;
/// How many can watch one another in a row, as on Linux.
const MAX_NESTED: usize = 5;
/// More than anybody asks for; Linux allows more.
const MAX_EVENTS: u32 = 1 << 20;

/// There is something to read. `epoll` uses the same numbers as `poll`.
pub(crate) const INPUT: u32 = raw::POLLIN | raw::POLLRDNORM;
pub(crate) const OUTPUT: u32 = raw::POLLOUT | raw::POLLWRNORM;
/// Reported even if the program did not ask.
const ALWAYS: u32 = raw::POLLERR | raw::POLLHUP;
/// Not events, but how `epoll` reports them.
const OPTIONS: u32 = raw::EPOLLET | raw::EPOLLONESHOT | raw::EPOLLWAKEUP | raw::EPOLLEXCLUSIVE;

/// What an `epoll` descriptor watches: by descriptor, and the open file that it stood for then.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Epoll {
    watched: BTreeMap<Watched, Interest>,
    /// The last one that was reported. The others get their turn before it.
    last: Option<Watched>,
}

type Watched = (u32, OpenFile);

#[derive(Clone, Debug, Eq, PartialEq)]
struct Interest {
    events: u32,
    data: [u8; 8],
    /// The counts at the last report, with `EPOLLET`.
    reported: Option<[u64; 2]>,
    /// There was nothing to report, and that is so until one of these is ready.
    quiet: Option<Vec<Source>>,
}

/// Something to report from an `epoll`.
struct Event {
    key: Watched,
    ready: u32,
    data: [u8; 8],
    changes: [u64; 2],
    /// As in [`State`].
    sources: Vec<Source>,
}

/// What [`Process::events`] found.
#[derive(Default)]
struct Found {
    events: Vec<Event>,
    /// For [`Interest::quiet`].
    quiet: Vec<(Watched, Vec<Source>)>,
}

/// What the host said about everything that some descriptors stand for, in one question.
struct Answers {
    ends: BTreeMap<(Pipe, End), PipeState>,
    counters: BTreeMap<Counter, CounterState>,
    listeners: BTreeMap<Listener, ListenerState>,
}

impl Answers {
    fn new<'a>(host: &mut impl Host, opens: impl Iterator<Item = &'a Open>) -> Answers {
        let (mut ends, mut counters, mut listeners) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for open in opens {
            match &open.object {
                Object::Pipe(pipe, end) => drop(ends.insert((*pipe, *end))),
                Object::Socket(socket) => match socket.connection() {
                    Some(c) => ends.extend([(c.receive, End::Read), (c.send, End::Write)]),
                    None => listeners.extend(socket.listener()),
                },
                Object::Counter { counter, .. }
                | Object::Timer { counter, .. }
                | Object::Fence(counter) => {
                    counters.insert(*counter);
                }
                _ => {}
            }
        }
        let ends: Vec<(Pipe, End)> = ends.into_iter().collect();
        let counters: Vec<Counter> = counters.into_iter().collect();
        let listeners: Vec<Listener> = listeners.into_iter().collect();
        let seen = if ends.is_empty() && counters.is_empty() && listeners.is_empty() {
            Seen::default()
        } else {
            host.pipes().look(&ends, &counters, &listeners)
        };
        Answers {
            ends: ends.into_iter().zip(seen.pipes).collect(),
            counters: counters.into_iter().zip(seen.counters).collect(),
            listeners: listeners.into_iter().zip(seen.listeners).collect(),
        }
    }

    fn pipe(&self, host: &mut impl Host, pipe: Pipe, end: End) -> PipeState {
        let seen = self.ends.get(&(pipe, end)).cloned();
        seen.unwrap_or_else(|| host.pipes().state(pipe))
    }

    fn counter(&self, host: &mut impl Host, counter: Counter) -> CounterState {
        let seen = self.counters.get(&counter).cloned();
        seen.unwrap_or_else(|| host.pipes().counter(counter))
    }

    fn listener(&self, host: &mut impl Host, listener: Listener) -> ListenerState {
        let seen = self.listeners.get(&listener).copied();
        seen.unwrap_or_else(|| host.pipes().listener(listener))
    }
}

/// The state of one descriptor.
pub(crate) struct State {
    pub ready: u32,
    /// How often its input and its output changed.
    pub changes: [u64; 2],
    /// Changes with these. Empty for what is always ready.
    pub sources: Vec<Source>,
}

impl State {
    pub fn always(ready: u32) -> State {
        State {
            ready,
            changes: [0; 2],
            sources: Vec::new(),
        }
    }
}

pub(crate) fn when(ready: bool, events: u32) -> u32 {
    if ready { events } else { 0 }
}

impl Process {
    /// `seen` was made for it.
    fn state_of(&self, host: &mut impl Host, open: &Open, seen: &Answers) -> State {
        let input = |host: &mut _, pipe| {
            let state = seen.pipe(host, pipe, End::Read);
            let source = Source::PipeChanged(pipe, End::Read, state.reader_changes);
            (state, source)
        };
        match &open.object {
            Object::Console { input: true, .. } => {
                let ready = host.is_ready(Source::ConsoleInput);
                State {
                    ready: when(ready, INPUT) | when(open.writable(), OUTPUT),
                    changes: [0; 2],
                    // It has no count. A wait for something else must not end with it again and again.
                    sources: if ready {
                        Vec::new()
                    } else {
                        alloc::vec![Source::ConsoleInput]
                    },
                }
            }
            Object::Console { .. } => State::always(OUTPUT),
            Object::Pair(pair, side) => {
                let state = host.pipes().pair(*pair, *side);
                let changes = [state.read_changes, state.write_changes];
                // A program without a screen would get an error at once.
                let failed = state.hung_up && *side == Side::Program;
                let ready = match side {
                    Side::Screen => state.bytes > 0,
                    Side::Program => state.readable,
                };
                State {
                    ready: when(ready, INPUT)
                        | when(state.writable, OUTPUT)
                        | when(state.hung_up, raw::POLLHUP)
                        | when(failed, raw::POLLERR),
                    changes,
                    sources: alloc::vec![Source::PairChanged(*pair, *side, changes)],
                }
            }
            Object::Pipe(pipe, End::Read) => {
                let (state, source) = input(host, *pipe);
                State {
                    ready: when(state.next.is_some(), INPUT) | when(!state.writers, raw::POLLHUP),
                    changes: [state.reader_changes, 0],
                    sources: alloc::vec![source],
                }
            }
            Object::Pipe(pipe, End::Write) => {
                let state = seen.pipe(host, *pipe, End::Write);
                State {
                    ready: when(state.room >= PIPE_BUF, OUTPUT)
                        | when(!state.readers, raw::POLLERR),
                    changes: [0, state.writer_changes],
                    sources: alloc::vec![Source::PipeChanged(
                        *pipe,
                        End::Write,
                        state.writer_changes
                    )],
                }
            }
            Object::Socket(socket) => match (socket.connection(), socket.listener()) {
                (Some(connection), _) => {
                    let (from, source) = input(host, connection.receive);
                    let to = seen.pipe(host, connection.send, End::Write);
                    // Datagrams only end when the program itself says so.
                    let ends = socket.flow != Flow::Datagrams;
                    let no_input = ends && !from.writers || !from.readers;
                    let no_output = !to.writers || ends && !to.readers;
                    State {
                        ready: when(from.next.is_some() || no_input, INPUT)
                            | when(no_input, raw::POLLRDHUP)
                            | when(no_input && no_output, raw::POLLHUP)
                            | when(to.room >= PIPE_BUF || !to.readers || no_output, OUTPUT),
                        changes: [from.reader_changes, to.writer_changes],
                        sources: alloc::vec![
                            source,
                            Source::PipeChanged(connection.send, End::Write, to.writer_changes),
                        ],
                    }
                }
                (None, Some(listener)) => {
                    let state = seen.listener(host, listener);
                    State {
                        ready: if state.listening {
                            when(state.waiting > 0, INPUT)
                        } else {
                            OUTPUT | raw::POLLHUP
                        },
                        changes: [state.news, 0],
                        sources: alloc::vec![Source::ListenerChanged(listener, state.changes)],
                    }
                }
                (None, None) => State::always(OUTPUT | raw::POLLHUP),
            },
            Object::Inet(inet) => inet.poll(host),
            Object::Counter { counter, .. } => {
                let state = seen.counter(host, *counter);
                // The largest value is one below what `read` could not give.
                State {
                    ready: when(state.value > 0, raw::POLLIN)
                        | when(state.value < u64::MAX - 1, raw::POLLOUT),
                    changes: [state.changes; 2],
                    sources: alloc::vec![Source::CounterChanged(*counter, state.changes)],
                }
            }
            Object::Fence(counter) => {
                let state = seen.counter(host, *counter);
                State {
                    ready: when(state.value > 0, raw::POLLIN),
                    changes: [state.changes, 0],
                    sources: alloc::vec![Source::CounterChanged(*counter, state.changes)],
                }
            }
            Object::Timer { counter, .. } => {
                let state = seen.counter(host, *counter);
                let ((rang, changes), sources) = Self::timer_state(host, *counter, state);
                State {
                    ready: when(rang, raw::POLLIN),
                    changes: [changes, 0],
                    sources,
                }
            }
            Object::Watcher(watcher) => {
                let state = host.watching().watcher(*watcher);
                State {
                    ready: when(state.bytes > 0, INPUT),
                    changes: [state.changes, 0],
                    sources: alloc::vec![Source::WatcherChanged(*watcher, state.changes)],
                }
            }
            Object::Epoll(epoll) => {
                let found = self.events(host, epoll, usize::MAX);
                let ready = !found.events.is_empty();
                // Another number when anything in it has changed, for an `epoll` with `EPOLLET` that watches this one.
                let changes = found.events.iter().fold(0u64, |all, event| {
                    let [input, output] = event.changes;
                    [event.key.0.into(), input, output]
                        .iter()
                        .fold(all, |all, n| (all ^ n).wrapping_mul(FNV))
                });
                let ready_ones = found.events.iter().map(|event| &event.sources);
                let now = found.quiet.iter().map(|(_, sources)| sources);
                // Those that were not looked at now, since nothing had changed. What the others waited for is over, and would
                // end every wait at once.
                let looked_at: BTreeSet<&Watched> = (found.quiet.iter().map(|(key, _)| key))
                    .chain(found.events.iter().map(|event| &event.key))
                    .collect();
                let before = epoll.watched.iter();
                let before = before.filter(|(key, _)| !looked_at.contains(key));
                let before = before.filter_map(|(_, interest)| interest.quiet.as_ref());
                State {
                    ready: when(ready, INPUT),
                    changes: [changes, 0],
                    sources: ready_ones
                        .chain(now)
                        .chain(before)
                        .flatten()
                        .copied()
                        .collect(),
                }
            }
            // Events of the card, which it never has.
            Object::Card(_) => State::always(0),
            Object::Device(_) | Object::File(_) | Object::Folder(_) => {
                State::always(INPUT | OUTPUT)
            }
        }
    }

    pub(crate) fn poll_milliseconds(
        &mut self,
        host: &mut impl Host,
        fds: u64,
        count: u64,
        timeout: u64,
    ) -> Reply {
        let deadline = self.deadline(host, milliseconds(timeout));
        self.poll(host, fds, count, deadline)
    }

    pub(crate) fn ppoll(
        &mut self,
        host: &mut impl Host,
        fds: u64,
        count: u64,
        timeout: u64,
        [mask, mask_size]: [u64; 2],
    ) -> Reply {
        let wait = self.duration(host, timeout)?;
        if mask != 0 {
            self.wait_with_mask(host, mask, mask_size)?;
        }
        let deadline = self.deadline(host, wait);
        self.poll(host, fds, count, deadline)
    }

    fn poll(&mut self, host: &mut impl Host, fds: u64, count: u64, deadline: u64) -> Reply {
        if count > self.open_files() as u64 {
            return Err(Errno::EINVAL);
        }
        let mut table = alloc::vec![0; (count as usize).saturating_mul(POLLFD)];
        self.memory.read(host, fds, &mut table)?;
        let number = |[a, b, c, d, ..]: &[u8; POLLFD]| u32::from_le_bytes([*a, *b, *c, *d]).into();
        self.waits_for_epolls(table.as_chunks().0.iter().map(number));
        let ready = loop {
            let mut sources = Vec::new();
            let ready = self.poll_once(host, &mut table, &mut sources);
            if ready != 0 || !self.wait(host, &sources, deadline)? {
                break ready;
            }
        };
        self.memory.write(host, fds, &table)?;
        Ok(ready)
    }

    /// Fill in `revents` and count the entries that have any.
    fn poll_once(&self, host: &mut impl Host, table: &mut [u8], sources: &mut Vec<Source>) -> u64 {
        let mut ready = 0u64;
        let number = |[a, b, c, d, ..]: &[u8; POLLFD]| u32::from_le_bytes([*a, *b, *c, *d]);
        let fds = table.as_chunks().0.iter().map(number);
        let opens = fds.filter_map(|fd| self.files.get(fd.into()).ok());
        let seen = Answers::new(host, opens);
        for entry in table.as_chunks_mut::<POLLFD>().0 {
            let [a, b, c, d, events, events_high, result, result_high] = entry;
            let fd = u32::from_le_bytes([*a, *b, *c, *d]);
            let wanted = u32::from(u16::from_le_bytes([*events, *events_high])) | ALWAYS;
            let revents = match self.files.get(fd.into()) {
                // A negative descriptor is skipped.
                Err(_) if (fd as i32) < 0 => 0,
                Err(_) => raw::POLLNVAL,
                Ok(open) => {
                    let state = self.state_of(host, open, &seen);
                    sources.extend(state.sources);
                    state.ready & wanted
                }
            };
            [*result, *result_high] = (revents as u16).to_le_bytes();
            ready = ready.saturating_add(u64::from(revents != 0));
        }
        ready
    }

    pub(crate) fn select(
        &mut self,
        host: &mut impl Host,
        count: u64,
        sets: [u64; 3],
        timeout: u64,
    ) -> Reply {
        let wait = if timeout == 0 {
            u64::MAX
        } else {
            let [seconds, micros] =
                layout::words(&self.get::<16>(host, timeout)?).unwrap_or_default();
            // More than a second of microseconds is allowed here.
            let time = [
                seconds.saturating_add(micros / 1_000_000),
                (micros % 1_000_000).saturating_mul(1000),
            ];
            if (seconds as i64) < 0 || (micros as i64) < 0 {
                return Err(Errno::EINVAL);
            }
            layout::parse_timespec(&layout::bytes::<2, 16>(time)).ok_or(Errno::EINVAL)?
        };
        let deadline = self.deadline(host, wait);
        let result = self.select_until(host, count, sets, deadline);
        if timeout != 0 && result != Err(Errno::WAIT) {
            let left = deadline.saturating_sub(host.now(crate::Clock::Monotonic));
            // As on Linux, a place that cannot be written does not matter.
            let _ = self.memory.write(host, timeout, &layout::timeval(left));
        }
        result
    }

    pub(crate) fn pselect(
        &mut self,
        host: &mut impl Host,
        count: u64,
        sets: [u64; 3],
        timeout: u64,
        mask: u64,
    ) -> Reply {
        let wait = self.duration(host, timeout)?;
        if mask != 0 {
            let [set, size] = layout::words(&self.get::<16>(host, mask)?).unwrap_or_default();
            if set != 0 {
                self.wait_with_mask(host, set, size)?;
            }
        }
        let deadline = self.deadline(host, wait);
        let result = self.select_until(host, count, sets, deadline);
        if timeout != 0 && result != Err(Errno::WAIT) {
            let left = deadline.saturating_sub(host.now(crate::Clock::Monotonic));
            let _ = self.memory.write(host, timeout, &layout::timespec(left));
        }
        result
    }

    /// `sets` are bit sets of descriptors: to read, to write, and with something exceptional.
    fn select_until(
        &mut self,
        host: &mut impl Host,
        count: u64,
        sets: [u64; 3],
        deadline: u64,
    ) -> Reply {
        let count = u32::try_from(int(count) as i32).map_err(|_| Errno::EINVAL)?;
        // Linux does not look at numbers beyond those that can exist.
        let count = u64::from(count).min(self.open_files() as u64);
        let size = count.div_ceil(64).saturating_mul(8) as usize;
        let events = [
            INPUT | raw::POLLRDBAND | ALWAYS,
            OUTPUT | raw::POLLWRBAND | raw::POLLERR,
            raw::POLLPRI,
        ];
        let mut wanted = [(); 3].map(|()| alloc::vec![0u8; size]);
        for (bits, addr) in wanted.iter_mut().zip(sets) {
            if addr != 0 {
                self.memory.read(host, addr, bits)?;
            }
        }
        self.waits_for_epolls(0..count);
        let (found, results) = loop {
            let mut results = [(); 3].map(|()| alloc::vec![0u8; size]);
            let (mut found, mut sources) = (0u64, Vec::new());
            let has = |bits: &Vec<u8>, fd: u64| {
                let byte = bits.get((fd / 8) as usize);
                byte.is_some_and(|byte| byte & 1 << (fd % 8) != 0)
            };
            let fds = (0..count).filter(|fd| wanted.iter().any(|bits| has(bits, *fd)));
            let opens = fds.map(|fd| Ok((fd, self.files.get(fd)?)));
            let opens: Vec<(u64, &Open)> = opens.collect::<Result<_, Errno>>()?;
            let seen = Answers::new(host, opens.iter().map(|(_, open)| *open));
            for (fd, open) in opens {
                let (place, bit) = ((fd / 8) as usize, 1u8 << (fd % 8));
                let state = self.state_of(host, open, &seen);
                sources.extend(state.sources);
                for ((bits, result), events) in wanted.iter().zip(&mut results).zip(events) {
                    if has(bits, fd) && state.ready & events != 0 {
                        if let Some(byte) = result.get_mut(place) {
                            *byte |= bit;
                        }
                        found = found.saturating_add(1);
                    }
                }
            }
            if found != 0 || !self.wait(host, &sources, deadline)? {
                break (found, results);
            }
        };
        for (bits, addr) in results.iter().zip(sets) {
            self.put_optional(host, addr, bits)?;
        }
        Ok(found)
    }

    pub(crate) fn epoll_create(&mut self, host: &mut impl Host, flags: u64) -> Reply {
        let flags = int(flags);
        if flags & !raw::EPOLL_CLOEXEC != 0 {
            return Err(Errno::EINVAL);
        }
        let limit = self.open_files();
        self.files.check_room(1, limit)?;
        let open = Open::new(host, Object::Epoll(Epoll::default()), raw::O_RDWR);
        self.files.open(open, limit, flags != 0)
    }

    fn epoll_mut(&mut self, fd: u64) -> Result<&mut Epoll, Errno> {
        match &mut self.files.get_mut(fd)?.object {
            Object::Epoll(epoll) => Ok(epoll),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn epoll_ctl(
        &mut self,
        host: &mut impl Host,
        epoll_fd: u64,
        operation: u64,
        fd: u64,
        event: u64,
    ) -> Reply {
        let operation = int(operation);
        let event = if operation == raw::EPOLL_CTL_DEL {
            [0; EVENT]
        } else {
            self.get::<EVENT>(host, event)?
        };
        let epoll = self.files.get(epoll_fd)?.shared;
        let open = self.files.get(fd)?;
        let watched = (int(fd), open.shared);
        let is_epoll = matches!(open.object, Object::Epoll(_));
        match open.object {
            // These are always ready.
            Object::File(_) | Object::Folder(_) | Object::Device(_) => return Err(Errno::EPERM),
            _ => {}
        }
        let [e0, e1, e2, e3, data @ ..] = event;
        let interest = Interest {
            events: u32::from_le_bytes([e0, e1, e2, e3]) | ALWAYS,
            data,
            reported: None,
            quiet: None,
        };
        let exclusive = interest.events & raw::EPOLLEXCLUSIVE != 0;
        self.epoll_mut(epoll_fd)?;
        if is_epoll {
            if watched.1 == epoll || exclusive {
                return Err(Errno::EINVAL);
            }
            if operation == raw::EPOLL_CTL_ADD && !self.can_nest(epoll, watched.1) {
                return Err(Errno::ELOOP);
            }
        }
        let watching = &mut self.epoll_mut(epoll_fd)?.watched;
        match (operation, watching.get(&watched)) {
            (raw::EPOLL_CTL_ADD, None) => watching.insert(watched, interest),
            (raw::EPOLL_CTL_ADD, Some(_)) => return Err(Errno::EEXIST),
            (raw::EPOLL_CTL_MOD, _) if exclusive => return Err(Errno::EINVAL),
            (raw::EPOLL_CTL_MOD, Some(old)) if old.events & raw::EPOLLEXCLUSIVE != 0 => {
                return Err(Errno::EINVAL);
            }
            (raw::EPOLL_CTL_MOD, Some(_)) => watching.insert(watched, interest),
            (raw::EPOLL_CTL_DEL, Some(_)) => watching.remove(&watched),
            (raw::EPOLL_CTL_MOD | raw::EPOLL_CTL_DEL, None) => return Err(Errno::ENOENT),
            _ => return Err(Errno::EINVAL),
        };
        // Another thread can be waiting with what was watched before.
        let above: Vec<OpenFile> = self.rows(epoll, true).into_iter().flatten().collect();
        self.files.look_at(&above);
        self.look_again(&above);
        Ok(0)
    }

    /// `epoll`, then each that watches it or is watched by it (`up`), then those that do that with these, and so on.
    fn rows(&self, epoll: OpenFile, up: bool) -> Vec<BTreeSet<OpenFile>> {
        let epolls = || {
            let opens = self.files.all();
            opens.filter_map(|open| match &open.object {
                Object::Epoll(epoll) => Some((open.shared, epoll)),
                _ => None,
            })
        };
        let mut rows = Vec::new();
        let mut row = BTreeSet::from([epoll]);
        // There is no ring, so this has an end.
        while !row.is_empty() {
            let next = if up {
                let outer = epolls().filter(|(_, outer)| outer.watches(&row));
                outer.map(|(own, _)| own).collect()
            } else {
                let inside = |own| {
                    let mut outer = epolls().filter(|(outer, _)| row.contains(outer));
                    outer.any(|(_, outer)| outer.watches(&BTreeSet::from([own])))
                };
                let inner = epolls().filter(|(own, _)| inside(*own));
                inner.map(|(own, _)| own).collect()
            };
            rows.push(core::mem::replace(&mut row, next));
        }
        rows
    }

    /// Whether `outer` can watch `inner`: not if that makes a ring, or too many in a row.
    fn can_nest(&self, outer: OpenFile, inner: OpenFile) -> bool {
        let (above, below) = (self.rows(outer, true), self.rows(inner, false));
        let is_ring = above.iter().any(|row| row.contains(&inner));
        !is_ring && above.len().saturating_add(below.len()) <= MAX_NESTED
    }

    /// The call waits for what these watch, if they are `epoll` descriptors.
    fn waits_for_epolls(&mut self, fds: impl Iterator<Item = u64>) {
        let opens = fds.filter_map(|fd| self.files.get(fd).ok());
        let epolls = opens.filter(|open| matches!(open.object, Object::Epoll(_)));
        let epolls = epolls.map(|open| open.shared).collect();
        self.call().epolls = epolls;
    }

    /// Up to `count` descriptors to report, with their events, and those that have none now. Those that had none before
    /// are looked at only if something has changed.
    fn events(&self, host: &mut impl Host, epoll: &Epoll, count: usize) -> Found {
        let sources: Vec<Source> = epoll.quiet().collect();
        let mut ready = are_ready(host, &sources).into_iter();
        // Those with something new.
        let news = epoll.wanted().filter(|(_, interest)| {
            let quiet = interest.quiet.as_ref();
            quiet.is_none_or(|sources| {
                let ready = ready.by_ref().take(sources.len());
                ready.fold(false, |any, ready| any | ready)
            })
        });
        let news: Vec<(&Watched, &Interest)> = news.collect();
        // In turn, beginning after the last one.
        let last = epoll.last.unwrap_or_default();
        let after = news.iter().filter(|(key, _)| **key > last);
        let before = news.iter().filter(|(key, _)| **key <= last);
        let opens = after.chain(before).filter_map(|(key, interest)| {
            let open = self.files.with_shared(key.0.into(), key.1)?;
            Some((*key, *interest, open))
        });
        let opens: Vec<(&Watched, &Interest, &Open)> = opens.collect();
        let seen = Answers::new(host, opens.iter().map(|(.., open)| *open));
        let mut found = Found::default();
        for (key, interest, open) in opens {
            if found.events.len() == count {
                break;
            }
            let state = self.state_of(host, open, &seen);
            let ready = state.ready & interest.events;
            // Input from the console is not counted.
            let counted = !matches!(open.object, Object::Console { input: true, .. });
            let old = counted
                && interest.events & raw::EPOLLET != 0
                && interest
                    .reported
                    .is_some_and(|then| !is_news(interest.events, ready, then, state.changes));
            if ready != 0 && !old {
                found.events.push(Event {
                    key: *key,
                    ready,
                    data: interest.data,
                    changes: state.changes,
                    sources: state.sources,
                });
            } else {
                found.quiet.push((*key, state.sources));
            }
        }
        found
    }

    pub(crate) fn epoll_wait(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        events: u64,
        count: u64,
        wait: u64,
    ) -> Reply {
        let count = u32::try_from(int(count) as i32)
            .ok()
            .filter(|count| (1..=MAX_EVENTS).contains(count))
            .ok_or(Errno::EINVAL)?;
        crate::memory::check_user(events, u64::from(count).saturating_mul(EVENT as u64))?;
        let shared = self.files.get(fd)?.shared;
        self.epoll_mut(fd)?;
        // Unlike `poll`, a look without waiting is not interrupted.
        let deadline = match wait {
            0 => 0,
            _ => self.deadline(host, wait),
        };
        self.call().epolls = alloc::vec![shared];
        loop {
            let Object::Epoll(epoll) = &self.files.get(fd)?.object else {
                return Err(Errno::EINVAL);
            };
            let found = self.events(host, epoll, count as usize);
            let epoll = self.epoll_mut(fd)?;
            for (key, sources) in found.quiet {
                if let Some(interest) = epoll.watched.get_mut(&key) {
                    interest.quiet = Some(sources);
                }
            }
            let mut done = 0u64;
            for event in found.events {
                let [r0, r1, r2, r3] = event.ready.to_le_bytes();
                let [d0, d1, d2, d3, d4, d5, d6, d7] = event.data;
                let bytes: [u8; EVENT] = [r0, r1, r2, r3, d0, d1, d2, d3, d4, d5, d6, d7];
                let at = events.saturating_add(done.saturating_mul(EVENT as u64));
                match self.memory.write(host, at, &bytes) {
                    Err(e) if done == 0 => return Err(e),
                    Err(_) => return Ok(done),
                    Ok(()) => {}
                }
                done = done.saturating_add(1);
                let epoll = self.epoll_mut(fd)?;
                epoll.last = Some(event.key);
                if let Some(interest) = epoll.watched.get_mut(&event.key) {
                    interest.reported = Some(event.changes);
                    interest.quiet = None;
                    if interest.events & raw::EPOLLONESHOT != 0 {
                        interest.events &= OPTIONS;
                    }
                }
            }
            if done != 0 {
                return Ok(done);
            }
            let sources: Vec<Source> = self.epoll_mut(fd)?.quiet().collect();
            if !self.wait(host, &sources, deadline)? {
                return Ok(0);
            }
        }
    }

    pub(crate) fn epoll_wait_milliseconds(
        &mut self,
        host: &mut impl Host,
        [fd, events, count, timeout]: [u64; 4],
        [mask, mask_size]: [u64; 2],
    ) -> Reply {
        if mask != 0 {
            self.wait_with_mask(host, mask, mask_size)?;
        }
        self.epoll_wait(host, fd, events, count, milliseconds(timeout))
    }

    pub(crate) fn epoll_wait_time(
        &mut self,
        host: &mut impl Host,
        [fd, events, count, timeout]: [u64; 4],
        [mask, mask_size]: [u64; 2],
    ) -> Reply {
        let wait = self.duration(host, timeout)?;
        if mask != 0 {
            self.wait_with_mask(host, mask, mask_size)?;
        }
        self.epoll_wait(host, fd, events, count, wait)
    }
}

impl Epoll {
    /// Without those that were reported once, and are not wanted again yet.
    fn wanted(&self) -> impl Iterator<Item = (&Watched, &Interest)> {
        let watched = self.watched.iter();
        watched.filter(|(_, interest)| interest.events & !OPTIONS != 0)
    }

    /// What those of them wait for that had nothing to report.
    fn quiet(&self) -> impl Iterator<Item = Source> {
        let quiet = self
            .wanted()
            .filter_map(|(_, interest)| interest.quiet.as_ref());
        quiet.flatten().copied()
    }

    fn watches(&self, any: &BTreeSet<OpenFile>) -> bool {
        self.watched.keys().any(|(_, open)| any.contains(open))
    }

    /// What these stand for has changed in a way that the host does not know of.
    pub fn look_at(&mut self, changed: &[OpenFile]) {
        for ((_, open), interest) in &mut self.watched {
            if changed.contains(open) {
                interest.quiet = None;
            }
        }
    }

    /// The open file is gone.
    pub fn forget(&mut self, shared: OpenFile) {
        self.watched.retain(|(_, open), _| *open != shared);
    }
}

/// If a change is one that the program wants to hear about. More room is not news for a program that only
/// waits for input, but the end or an error always is.
fn is_news(events: u32, ready: u32, then: [u64; 2], now: [u64; 2]) -> bool {
    let always = ready & ALWAYS != 0;
    let [input, output] = [0, 1].map(|side: usize| then.get(side) != now.get(side));
    input && (always || events & (INPUT | raw::POLLRDHUP) != 0)
        || output && (always || events & OUTPUT != 0)
}

/// A time limit as `poll` has it: negative for none.
fn milliseconds(timeout: u64) -> u64 {
    u64::try_from(int(timeout) as i32).map_or(u64::MAX, |ms| ms.saturating_mul(NS_PER_MS))
}
