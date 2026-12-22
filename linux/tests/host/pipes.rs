// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pipes in memory, for the test hosts.

use std::collections::{BTreeMap, VecDeque};
use toren_linux::{Counter, CounterState, End, HostError, Pipe, PipeState, Pipes, Source};

const CAPACITY: usize = 65536;
/// Writes of up to this many bytes are not split.
const WHOLE: usize = 4096;

#[derive(Default)]
struct Contents {
    data: VecDeque<u8>,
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
}

#[derive(Default)]
pub struct PipeTable {
    pipes: BTreeMap<Pipe, Contents>,
    counters: BTreeMap<Counter, Value>,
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
            _ => unreachable!("not a pipe"),
        }
    }

    /// Whether some program still has a pipe.
    pub fn is_empty(&self) -> bool {
        self.pipes.is_empty() && self.counters.is_empty()
    }
}

impl Pipes for PipeTable {
    fn create(&mut self) -> Result<Pipe, HostError> {
        self.next += 1;
        let contents = Contents {
            data: VecDeque::new(),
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

    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Result<Option<usize>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.readers > 0);
        if pipe.data.is_empty() && pipe.writers > 0 && !pipe.shut_write && !pipe.shut_read {
            return Ok(None);
        }
        let n = pipe.data.len().min(buf.len());
        for (to, from) in buf.iter_mut().zip(pipe.data.drain(..n)) {
            *to = from;
        }
        pipe.writer_changes += 1;
        Ok(Some(n))
    }

    fn write(&mut self, pipe: Pipe, data: &[u8]) -> Result<Option<usize>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.writers > 0 && !data.is_empty());
        if pipe.readers == 0 || pipe.shut_read || pipe.shut_write {
            return Err(HostError::Broken);
        }
        let n = data.len().min(CAPACITY - pipe.data.len());
        if n == 0 || (n < data.len() && data.len() <= WHOLE) {
            return Ok(None);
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
        if contents.readers + contents.writers == 0 {
            self.pipes.remove(&pipe);
        }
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
        };
        self.counters.insert(self.next, value);
        Ok(self.next)
    }

    fn counter(&mut self, counter: Counter) -> CounterState {
        let Value { value, changes, .. } = self.counters[&counter];
        CounterState { value, changes }
    }

    fn add(&mut self, counter: Counter, value: u64) -> bool {
        let counter = self.counters.get_mut(&counter).expect("a counter");
        let sum = counter.value.checked_add(value);
        let Some(sum) = sum.filter(|sum| *sum != u64::MAX) else {
            return false;
        };
        counter.value = sum;
        counter.changes += 1;
        true
    }

    fn take(&mut self, counter: Counter, one: bool) -> Option<u64> {
        let counter = self.counters.get_mut(&counter).expect("a counter");
        if counter.value == 0 {
            return None;
        }
        let taken = if one { 1 } else { counter.value };
        counter.value -= taken;
        counter.changes += 1;
        Some(taken)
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
}
