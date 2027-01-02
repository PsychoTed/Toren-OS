// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pipes in memory.

use super::PairTable;
use crate::shared::Left;
use crate::{
    Address, Connect, Connection, Counter, CounterState, End, Flow, HostError, Listener,
    ListenerState, MAX_MESSAGE, PairChange, PairNumber, PairState, Passed, Peer, Pipe, PipeState,
    Pipes, Received, Side, Source, Timer,
};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::ops::Range;

pub const CAPACITY: usize = 65536;
/// The same for messages, and what each counts beside its bytes.
const MESSAGES_CAPACITY: usize = 212_992;
const MESSAGE_COST: usize = 256;
/// Writes of up to this many bytes are not split.
const WHOLE: usize = 4096;
/// After so many writes a pipe is busy ([`PipeTable::is_busy`]).
const FIRST: u32 = 32;
/// So many bytes through the memory of two processes are worth the work of giving it to them.
const WORTH_IT: u64 = 4 << 10;

struct Message {
    data: Vec<u8>,
    passed: Vec<Passed>,
    from: Option<u32>,
}

/// What came with some bytes.
struct Beside {
    bytes: Range<u64>,
    passed: Vec<Passed>,
    from: Option<u32>,
}

#[derive(Default)]
struct Contents {
    flow: Flow,
    /// Those that wait, if they are kept apart.
    messages: VecDeque<Message>,
    data: VecDeque<u8>,
    /// How many bytes were read before those.
    read: u64,
    /// So many of `data`, from the front, a reader has already, and says later that it took them. They need no room.
    early: usize,
    beside: VecDeque<Beside>,
    /// The reader wants to know who wrote.
    named: bool,
    readers: u32,
    writers: u32,
    /// Ends that nobody can use any more.
    shut_read: bool,
    shut_write: bool,
    reader_changes: u64,
    writer_changes: u64,
    /// Writes since it was last asked whether it is worth to be [direct](crate::shared), and how often it was.
    writes: u32,
    asked: u32,
}

struct Value {
    value: u64,
    changes: u64,
    holders: u32,
    timer: Timer,
}

struct Door {
    address: Address,
    flow: Flow,
    /// Who listens, and how many may wait.
    open: Option<(Peer, usize)>,
    waiting: VecDeque<Connection>,
    news: u64,
    changes: u64,
    holders: u32,
}

/// One more change. A process that has the pipe in memory can have written any number there.
fn changed(changes: &mut u64) {
    *changes = changes.wrapping_add(1);
}

impl Contents {
    /// How many more bytes fit.
    fn room(&self) -> usize {
        CAPACITY.saturating_sub(self.data.len().saturating_sub(self.early))
    }

    /// The longest message that fits now.
    fn message_room(&self) -> usize {
        let used = self.messages.iter().map(|m| m.data.len() + MESSAGE_COST);
        let left = MESSAGES_CAPACITY.saturating_sub(used.sum::<usize>());
        left.saturating_sub(MESSAGE_COST).min(MAX_MESSAGE)
    }

    fn read_message(&mut self, buf: &mut [u8]) -> Option<Received> {
        let Some(message) = self.messages.pop_front() else {
            let end = self.writers == 0 || self.shut_write || self.shut_read;
            return end.then(|| Received {
                end,
                named: self.named,
                ..Received::default()
            });
        };
        let n = message.data.len().min(buf.len());
        buf[..n].copy_from_slice(&message.data[..n]);
        changed(&mut self.writer_changes);
        Some(Received {
            bytes: n,
            passed: message.passed,
            from: message.from.filter(|_| self.named),
            rest: message.data.len() - n,
            end: false,
            named: self.named,
        })
    }

    fn write_message(
        &mut self,
        data: &[u8],
        passed: &mut Vec<Passed>,
        from: u32,
    ) -> Result<Option<usize>, HostError> {
        assert!(data.len() <= MAX_MESSAGE);
        if self.shut_read || self.shut_write {
            return Err(HostError::Broken);
        }
        if self.readers == 0 {
            return Err(HostError::NotFound);
        }
        // An empty one needs room too.
        if self.message_room() < data.len().max(1) {
            return Ok(None);
        }
        self.messages.push_back(Message {
            data: data.into(),
            passed: core::mem::take(passed),
            from: self.named.then_some(from),
        });
        changed(&mut self.reader_changes);
        Ok(Some(data.len()))
    }
}

#[derive(Default)]
pub struct PipeTable {
    pipes: BTreeMap<Pipe, Contents>,
    counters: BTreeMap<Counter, Value>,
    doors: BTreeMap<Listener, Door>,
    pub pairs: PairTable,
    lost: Vec<Passed>,
    next: Pipe,
}

impl PipeTable {
    fn pipe(&mut self, pipe: Pipe) -> &mut Contents {
        self.pipes.get_mut(&pipe).expect("a pipe that exists")
    }

    fn count(&mut self, pipe: Pipe, end: End) -> &mut u32 {
        let pipe = self.pipe(pipe);
        match end {
            End::Read => &mut pipe.readers,
            End::Write => &mut pipe.writers,
        }
    }

    /// Whether a wait for this ends.
    pub fn is_ready(&mut self, source: Source) -> bool {
        match source {
            Source::PipeReadable(pipe) => {
                let state = self.state(pipe);
                // Without readers this end was shut.
                state.next.is_some() || !state.writers || !state.readers
            }
            Source::PipeWritable(pipe) => {
                let state = self.state(pipe);
                state.room >= WHOLE || !state.readers
            }
            Source::PipeChanged(pipe, end, seen) => self.state(pipe).changes(end) != seen,
            Source::CounterChanged(counter, seen) => self.counter(counter).changes != seen,
            Source::ListenerChanged(listener, seen) => self.listener(listener).changes != seen,
            source => self.pairs.is_ready(source),
        }
    }

    fn door(&mut self, listener: Listener) -> &mut Door {
        self.doors
            .get_mut(&listener)
            .expect("a listener that is held")
    }

    /// Whether the pipe keeps messages apart.
    pub fn has_messages(&mut self, pipe: Pipe) -> bool {
        self.pipe(pipe).flow != Flow::Bytes
    }

    /// Whether nobody can read but those who hold the end for it `held` times together.
    pub fn is_read_only_by(&mut self, pipe: Pipe, held: u32) -> bool {
        self.pipe(pipe).readers == held
    }

    /// As [`PipeTable::is_read_only_by`], for writing.
    pub fn is_written_only_by(&mut self, pipe: Pipe, held: u32) -> bool {
        self.pipe(pipe).writers == held
    }

    /// Whether the read end is held only so many times, and the write end.
    pub fn is_held_only(&mut self, pipe: Pipe, held: [u32; 2]) -> bool {
        let pipe = self.pipe(pipe);
        [pipe.readers, pipe.writers] == held
    }

    /// The bytes that wait first in the pipe, at most so many, up to where something came with them. The reader gets them now, so a
    /// writer finds room as if it had read them.
    pub fn send_ahead(&mut self, pipe: Pipe, most: usize) -> Option<Vec<u8>> {
        let pipe = self.pipe(pipe);
        if pipe.flow != Flow::Bytes || pipe.named || pipe.shut_read {
            return None;
        }
        let beside = pipe.beside.front().map_or(u64::MAX, |b| b.bytes.start);
        let plain = usize::try_from(beside.saturating_sub(pipe.read)).unwrap_or(usize::MAX);
        let n = pipe.data.len().min(plain).min(most);
        if n == 0 {
            return None;
        }
        pipe.early = pipe.early.max(n);
        Some(pipe.data.iter().take(n).copied().collect())
    }

    /// [`Pipes::write`], by the program `from`.
    pub fn write_as(
        &mut self,
        from: u32,
        pipe: Pipe,
        data: &[u8],
        passed: &mut Vec<Passed>,
    ) -> Result<Option<usize>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.writers > 0);
        if pipe.flow != Flow::Bytes {
            return pipe.write_message(data, passed, from);
        }
        assert!(!data.is_empty());
        if pipe.readers == 0 || pipe.shut_read || pipe.shut_write {
            return Err(HostError::Broken);
        }
        let n = data.len().min(pipe.room());
        if n == 0 || (n < data.len() && data.len() <= WHOLE) {
            return Ok(None);
        }
        let start = pipe.read + pipe.data.len() as u64;
        let bytes = start..start + n as u64;
        let from = pipe.named.then_some(from);
        let last = pipe.beside.back_mut();
        if let Some(last) = last.filter(|last| {
            passed.is_empty() && from.is_some() && last.from == from && last.bytes.end == start
        }) {
            last.bytes.end = bytes.end;
        } else if !passed.is_empty() || from.is_some() {
            pipe.beside.push_back(Beside {
                bytes,
                passed: core::mem::take(passed),
                from,
            });
        }
        pipe.data.extend(&data[..n]);
        changed(&mut pipe.reader_changes);
        pipe.writes = pipe.writes.saturating_add(1);
        Ok(Some(n))
    }

    /// Whether so much was written that the two processes should have the pipe in memory of their own. It takes longer each
    /// time until this says so again: with some pipes that does not last. If it was worth it, it starts over
    /// ([`PipeTable::take_back`]).
    pub fn is_busy(&mut self, pipe: Pipe) -> bool {
        const LAST_SHIFT: u32 = 12;
        let pipe = self.pipe(pipe);
        let is_busy = pipe.writes >= FIRST << (2 * pipe.asked).min(LAST_SHIFT);
        if is_busy {
            pipe.writes = 0;
            pipe.asked = pipe.asked.saturating_add(1);
        }
        is_busy
    }

    #[cfg(test)]
    pub fn never_busy(&mut self, pipe: Pipe) {
        self.pipe(pipe).asked = 9;
    }

    #[cfg(test)]
    pub fn make_busy(&mut self, pipe: Pipe) {
        let pipe = self.pipe(pipe);
        (pipe.writes, pipe.asked) = (FIRST, 0);
    }

    /// Whether it is only bytes that nobody has to be told the writer of, up to `most` of them, and both ends are open.
    pub fn is_plain(&mut self, pipe: Pipe, most: usize) -> bool {
        let pipe = self.pipe(pipe);
        pipe.flow == Flow::Bytes
            && pipe.beside.is_empty()
            && !(pipe.named || pipe.shut_read || pipe.shut_write)
            && pipe.data.len() <= most
    }

    /// The bytes are somewhere else from now on, until [`PipeTable::take_back`]. Returns them, and the counts of changes.
    pub fn lend(&mut self, pipe: Pipe) -> (Vec<u8>, u64, u64) {
        let pipe = self.pipe(pipe);
        let data = core::mem::take(&mut pipe.data).into();
        pipe.early = 0;
        (data, pipe.reader_changes, pipe.writer_changes)
    }

    pub fn take_back(&mut self, pipe: Pipe, left: Left) {
        let pipe = self.pipe(pipe);
        pipe.data = left.data.into();
        // One message with an open file in it ends it, and Firefox sends one of those among a hundred others.
        if left.reader_changes.wrapping_sub(pipe.reader_changes) >= WORTH_IT {
            pipe.asked = 0;
        }
        (pipe.reader_changes, pipe.writer_changes) = (left.reader_changes, left.writer_changes);
    }

    /// Whether some program still has a pipe.
    pub fn is_empty(&self) -> bool {
        self.pipes.is_empty()
            && self.counters.is_empty()
            && self.doors.is_empty()
            && self.pairs.is_empty()
    }
}

impl Pipes for PipeTable {
    fn create(&mut self, flow: Flow) -> Result<Pipe, HostError> {
        self.next += 1;
        let contents = Contents {
            flow,
            readers: 1,
            writers: 1,
            ..Contents::default()
        };
        self.pipes.insert(self.next, contents);
        Ok(self.next)
    }

    fn state(&mut self, pipe: Pipe) -> PipeState {
        let pipe = self.pipe(pipe);
        let next = pipe.messages.front().map(|message| message.data.len());
        let (bytes, next, room) = match pipe.flow {
            Flow::Bytes => {
                let bytes = pipe.data.len();
                (bytes, (bytes > 0).then_some(bytes), pipe.room())
            }
            Flow::Messages => {
                let bytes = pipe.messages.iter().map(|message| message.data.len());
                (bytes.sum(), next, pipe.message_room())
            }
            Flow::Datagrams => (next.unwrap_or(0), next, pipe.message_room()),
        };
        PipeState {
            bytes,
            next,
            room,
            readers: pipe.readers > 0 && !pipe.shut_read,
            writers: pipe.writers > 0 && !pipe.shut_write,
            reader_changes: pipe.reader_changes,
            writer_changes: pipe.writer_changes,
            named: pipe.named,
        }
    }

    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Result<Option<Received>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.readers > 0);
        if pipe.flow != Flow::Bytes {
            return Ok(pipe.read_message(buf));
        }
        if pipe.data.is_empty() && pipe.writers > 0 && !pipe.shut_write && !pipe.shut_read {
            return Ok(None);
        }
        let mut n = pipe.data.len().min(buf.len());
        let mut received = Received {
            named: pipe.named,
            ..Received::default()
        };
        if let Some(mut beside) = pipe
            .beside
            .pop_front_if(|beside| beside.bytes.start < pipe.read + n as u64)
        {
            let left = (beside.bytes.end - pipe.read) as usize;
            n = n.min(left);
            received.rest = left - n;
            received.passed = core::mem::take(&mut beside.passed);
            received.from = beside.from.filter(|_| pipe.named);
            if received.rest > 0 && beside.from.is_some() {
                beside.bytes.start = pipe.read + n as u64;
                pipe.beside.push_front(beside);
            }
        }
        received.bytes = n;
        received.end = pipe.data.is_empty();
        pipe.read += n as u64;
        pipe.early = pipe.early.saturating_sub(n);
        for (to, from) in buf.iter_mut().zip(pipe.data.drain(..n)) {
            *to = from;
        }
        changed(&mut pipe.writer_changes);
        Ok(Some(received))
    }

    fn write(
        &mut self,
        pipe: Pipe,
        data: &[u8],
        passed: &mut Vec<Passed>,
    ) -> Result<Option<usize>, HostError> {
        self.write_as(0, pipe, data, passed)
    }

    fn name_writers(&mut self, pipe: Pipe, named: bool) {
        self.pipe(pipe).named = named;
    }

    fn hold(&mut self, pipe: Pipe, end: End) {
        *self.count(pipe, end) += 1;
    }

    fn release(&mut self, pipe: Pipe, end: End) {
        let count = self.count(pipe, end);
        *count = count.checked_sub(1).expect("an end that is held");
        let contents = self.pipes.get_mut(&pipe).expect("a pipe that exists");
        match end {
            End::Read if contents.readers == 0 => changed(&mut contents.writer_changes),
            End::Write if contents.writers == 0 => changed(&mut contents.reader_changes),
            _ => {}
        }
        if contents.readers == 0 {
            let passed = contents.beside.drain(..).map(|beside| beside.passed);
            let messages = contents.messages.drain(..).map(|message| message.passed);
            self.lost.extend(passed.chain(messages).flatten());
        }
        if contents.readers + contents.writers == 0 {
            self.pipes.remove(&pipe);
        }
    }

    fn lost(&mut self) -> Vec<Passed> {
        core::mem::take(&mut self.lost)
    }

    fn peek(&mut self, pipe: Pipe, buf: &mut [u8]) -> usize {
        let pipe = self.pipe(pipe);
        let message = pipe.messages.front().map(|message| &message.data);
        buf.iter_mut()
            .zip(pipe.data.iter().chain(message.into_iter().flatten()))
            .map(|(to, from)| *to = *from)
            .count()
    }

    fn shut(&mut self, pipe: Pipe, end: End) {
        let pipe = self.pipe(pipe);
        match end {
            End::Read => pipe.shut_read = true,
            End::Write => pipe.shut_write = true,
        }
        // Both sides can be waiting.
        changed(&mut pipe.reader_changes);
        changed(&mut pipe.writer_changes);
    }

    fn create_counter(&mut self, value: u64) -> Result<Counter, HostError> {
        self.next += 1;
        let value = Value {
            value,
            changes: 0,
            holders: 1,
            timer: Timer::default(),
        };
        self.counters.insert(self.next, value);
        Ok(self.next)
    }

    fn counter(&mut self, counter: Counter) -> CounterState {
        let counter = &self.counters[&counter];
        CounterState {
            value: counter.value,
            changes: counter.changes,
            timer: counter.timer,
        }
    }

    fn add(&mut self, counter: Counter, value: u64) -> bool {
        let counter = self.counters.get_mut(&counter).expect("a counter");
        let sum = counter.value.checked_add(value);
        let Some(sum) = sum.filter(|sum| *sum != u64::MAX) else {
            return false;
        };
        counter.value = sum;
        counter.changes = counter.changes.wrapping_add(1);
        true
    }

    fn take(&mut self, counter: Counter, one: bool) -> Option<u64> {
        let counter = self.counters.get_mut(&counter).expect("a counter");
        if counter.value == 0 {
            return None;
        }
        let taken = if one { 1 } else { counter.value };
        counter.value -= taken;
        counter.changes = counter.changes.wrapping_add(1);
        Some(taken)
    }

    fn set_timer(&mut self, counter: Counter, timer: Timer) -> Timer {
        let counter = self.counters.get_mut(&counter).expect("a counter");
        counter.changes = counter.changes.wrapping_add(1);
        core::mem::replace(&mut counter.timer, timer)
    }

    fn take_rings(&mut self, counter: Counter, now: u64) -> u64 {
        let counter = self.counters.get_mut(&counter).expect("a counter");
        let (rings, timer) = counter.timer.at(now);
        if rings != 0 {
            // Each of them was a change already.
            counter.changes = counter.changes.wrapping_add(rings);
            counter.timer = timer;
        }
        rings
    }

    fn hold_counter(&mut self, counter: Counter) {
        self.counters.get_mut(&counter).expect("a counter").holders += 1;
    }

    fn release_counter(&mut self, counter: Counter) {
        let value = self.counters.get_mut(&counter).expect("a counter");
        value.holders -= 1;
        if value.holders == 0 {
            self.counters.remove(&counter);
        }
    }

    fn bind(&mut self, address: Address, flow: Flow) -> Result<Listener, HostError> {
        let is_name = matches!(address, Address::Name(_));
        let mut doors = self.doors.values();
        if doors.any(|door| door.address == address && (door.flow == flow || !is_name)) {
            return Err(HostError::Exists);
        }
        self.next += 1;
        let door = Door {
            address,
            flow,
            open: None,
            waiting: VecDeque::new(),
            news: 0,
            changes: 0,
            holders: 1,
        };
        self.doors.insert(self.next, door);
        Ok(self.next)
    }

    fn listen(&mut self, listener: Listener, backlog: u32, peer: Peer) {
        let door = self.door(listener);
        door.open = Some((peer, backlog as usize + 1));
        door.changes += 1;
    }

    fn stop_listening(&mut self, listener: Listener) {
        let door = self.door(listener);
        door.open = None;
        door.news += 1;
        door.changes += 1;
        for lost in core::mem::take(&mut door.waiting) {
            self.release(lost.receive, End::Read);
            self.release(lost.send, End::Write);
        }
    }

    fn listener(&mut self, listener: Listener) -> ListenerState {
        match self.doors.get(&listener) {
            Some(door) => ListenerState {
                listening: door.open.is_some(),
                waiting: door.waiting.len(),
                news: door.news,
                changes: door.changes,
            },
            None => ListenerState {
                listening: false,
                waiting: 0,
                news: u64::MAX,
                changes: u64::MAX,
            },
        }
    }

    fn connect(&mut self, address: &Address, flow: Flow, from: Peer) -> Result<Connect, HostError> {
        let is_name = matches!(address, Address::Name(_));
        let mut doors = self.doors.iter();
        let found =
            doors.find(|(_, door)| door.address == *address && (door.flow == flow || !is_name));
        let (listener, door) = found.ok_or(HostError::NotFound)?;
        if door.flow != flow {
            return Err(HostError::NotSupported);
        }
        let (peer, room) = door.open.clone().ok_or(HostError::NotFound)?;
        let listener = *listener;
        if door.waiting.len() >= room {
            return Ok(Connect::Full(listener, door.changes));
        }
        let (there, back) = (self.create(flow)?, self.create(flow)?);
        let door = self.door(listener);
        door.news += 1;
        door.changes += 1;
        door.waiting.push_back(Connection {
            receive: there,
            send: back,
            peer: from,
        });
        Ok(Connect::Done(Connection {
            receive: back,
            send: there,
            peer,
        }))
    }

    fn accept(&mut self, listener: Listener) -> Option<Connection> {
        let door = self.door(listener);
        let connection = door.waiting.pop_front()?;
        door.changes += 1;
        Some(connection)
    }

    fn hold_listener(&mut self, listener: Listener) {
        self.door(listener).holders += 1;
    }

    fn release_listener(&mut self, listener: Listener) {
        let door = self.door(listener);
        door.holders -= 1;
        if door.holders == 0 {
            self.stop_listening(listener);
            self.doors.remove(&listener);
        }
    }

    fn create_pair(&mut self) -> Result<PairNumber, HostError> {
        Ok(self.pairs.create())
    }

    fn open_pair(&mut self, pair: PairNumber, unlock: bool) -> Result<(), HostError> {
        self.pairs.open(pair, unlock)
    }

    fn has_pair(&mut self, pair: PairNumber) -> bool {
        self.pairs.has(pair)
    }

    fn hold_pair(&mut self, pair: PairNumber, side: Side) {
        self.pairs.hold(pair, side);
    }

    fn release_pair(&mut self, pair: PairNumber, side: Side) {
        self.pairs.release(pair, side);
    }

    fn pair(&mut self, pair: PairNumber, side: Side) -> PairState {
        self.pairs.state(pair, side)
    }

    fn pair_of(&mut self, session: u32) -> Option<PairNumber> {
        self.pairs.of_session(session)
    }

    fn read_pair(
        &mut self,
        pair: PairNumber,
        side: Side,
        buf: &mut [u8],
    ) -> Result<Option<usize>, HostError> {
        self.pairs.read(pair, side, buf)
    }

    fn write_pair(
        &mut self,
        pair: PairNumber,
        side: Side,
        data: &[u8],
    ) -> Result<Option<usize>, HostError> {
        self.pairs.write(pair, side, data)
    }

    fn change_pair(&mut self, pair: PairNumber, change: PairChange) {
        self.pairs.change(pair, change);
    }
}
