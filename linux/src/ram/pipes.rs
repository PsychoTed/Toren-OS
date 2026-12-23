// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pipes in memory.

use super::PairTable;
use crate::{
    Address, Connect, Connection, Counter, CounterState, End, HostError, Listener, ListenerState,
    PairChange, PairNumber, PairState, Passed, Peer, Pipe, PipeState, Pipes, Received, Side,
    Source, Timer,
};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::ops::Range;

const CAPACITY: usize = 65536;
/// Writes of up to this many bytes are not split.
const WHOLE: usize = 4096;

#[derive(Default)]
struct Contents {
    data: VecDeque<u8>,
    /// How many bytes were read before those.
    read: u64,
    /// Open files, and the bytes that they came with.
    passed: VecDeque<(Range<u64>, Vec<Passed>)>,
    readers: u32,
    writers: u32,
    /// Ends that nobody can use any more.
    shut_read: bool,
    shut_write: bool,
    reader_changes: u64,
    writer_changes: u64,
}

struct Value {
    value: u64,
    changes: u64,
    holders: u32,
    timer: Timer,
}

struct Door {
    address: Address,
    /// Who listens, and how many may wait.
    open: Option<(Peer, usize)>,
    waiting: VecDeque<Connection>,
    news: u64,
    changes: u64,
    holders: u32,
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
                state.bytes > 0 || !state.writers
            }
            Source::PipeWritable(pipe) => {
                let state = self.state(pipe);
                state.room >= WHOLE || !state.readers
            }
            Source::PipeChanged(pipe, end, seen) => {
                let state = self.state(pipe);
                let changes = match end {
                    End::Read => state.reader_changes,
                    End::Write => state.writer_changes,
                };
                changes != seen
            }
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

    /// Whether some program still has a pipe.
    pub fn is_empty(&self) -> bool {
        self.pipes.is_empty()
            && self.counters.is_empty()
            && self.doors.is_empty()
            && self.pairs.is_empty()
    }
}

impl Pipes for PipeTable {
    fn create(&mut self) -> Result<Pipe, HostError> {
        self.next += 1;
        let contents = Contents {
            readers: 1,
            writers: 1,
            ..Contents::default()
        };
        self.pipes.insert(self.next, contents);
        Ok(self.next)
    }

    fn state(&mut self, pipe: Pipe) -> PipeState {
        let pipe = self.pipe(pipe);
        PipeState {
            bytes: pipe.data.len(),
            room: CAPACITY - pipe.data.len(),
            readers: pipe.readers > 0 && !pipe.shut_read,
            writers: pipe.writers > 0 && !pipe.shut_write,
            reader_changes: pipe.reader_changes,
            writer_changes: pipe.writer_changes,
        }
    }

    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Result<Option<Received>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.readers > 0);
        if pipe.data.is_empty() && pipe.writers > 0 && !pipe.shut_write && !pipe.shut_read {
            return Ok(None);
        }
        let mut n = pipe.data.len().min(buf.len());
        let mut received = Received::default();
        if let Some((bytes, passed)) = pipe
            .passed
            .pop_front_if(|(bytes, _)| bytes.start < pipe.read + n as u64)
        {
            let left = (bytes.end - pipe.read) as usize;
            n = n.min(left);
            received.rest = left - n;
            received.passed = passed;
        }
        received.bytes = n;
        pipe.read += n as u64;
        for (to, from) in buf.iter_mut().zip(pipe.data.drain(..n)) {
            *to = from;
        }
        pipe.writer_changes += 1;
        Ok(Some(received))
    }

    fn write(
        &mut self,
        pipe: Pipe,
        data: &[u8],
        passed: &mut Vec<Passed>,
    ) -> Result<Option<usize>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.writers > 0 && !data.is_empty());
        if pipe.readers == 0 || pipe.shut_read || pipe.shut_write {
            return Err(HostError::Broken);
        }
        let n = data.len().min(CAPACITY - pipe.data.len());
        if n == 0 || (n < data.len() && data.len() <= WHOLE) {
            return Ok(None);
        }
        if !passed.is_empty() {
            let start = pipe.read + pipe.data.len() as u64;
            let bytes = start..start + n as u64;
            pipe.passed.push_back((bytes, core::mem::take(passed)));
        }
        pipe.data.extend(&data[..n]);
        pipe.reader_changes += 1;
        Ok(Some(n))
    }

    fn hold(&mut self, pipe: Pipe, end: End) {
        *self.count(pipe, end) += 1;
    }

    fn release(&mut self, pipe: Pipe, end: End) {
        let count = self.count(pipe, end);
        *count = count.checked_sub(1).expect("an end that is held");
        let contents = self.pipe(pipe);
        match end {
            End::Read if contents.readers == 0 => contents.writer_changes += 1,
            End::Write if contents.writers == 0 => contents.reader_changes += 1,
            _ => {}
        }
        let lost = if contents.readers == 0 {
            core::mem::take(&mut contents.passed)
        } else {
            VecDeque::new()
        };
        if contents.readers + contents.writers == 0 {
            self.pipes.remove(&pipe);
        }
        self.lost
            .extend(lost.into_iter().flat_map(|(_, passed)| passed));
    }

    fn lost(&mut self) -> Vec<Passed> {
        core::mem::take(&mut self.lost)
    }

    fn peek(&mut self, pipe: Pipe, buf: &mut [u8]) -> usize {
        let data = &self.pipe(pipe).data;
        buf.iter_mut()
            .zip(data)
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
        pipe.reader_changes += 1;
        pipe.writer_changes += 1;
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

    fn bind(&mut self, address: Address) -> Result<Listener, HostError> {
        if self.doors.values().any(|door| door.address == address) {
            return Err(HostError::Exists);
        }
        self.next += 1;
        let door = Door {
            address,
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

    fn connect(&mut self, address: &Address, from: Peer) -> Result<Connect, HostError> {
        let mut doors = self.doors.iter();
        let found = doors.find(|(_, door)| door.address == *address);
        let (listener, door) = found.ok_or(HostError::NotFound)?;
        let (peer, room) = door.open.clone().ok_or(HostError::NotFound)?;
        let listener = *listener;
        if door.waiting.len() >= room {
            return Ok(Connect::Full(listener, door.changes));
        }
        let (there, back) = (self.create()?, self.create()?);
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
