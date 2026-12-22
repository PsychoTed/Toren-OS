// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pipes in memory, for the test hosts.

use std::collections::{BTreeMap, VecDeque};
use toren_linux::{End, HostError, Pipe, PipeState, Pipes, Source};

const CAPACITY: usize = 65536;
/// Writes of up to this many bytes are not split.
const WHOLE: usize = 4096;

#[derive(Default)]
struct Contents {
    data: VecDeque<u8>,
    readers: u32,
    writers: u32,
}

#[derive(Default)]
pub struct PipeTable {
    pipes: BTreeMap<Pipe, Contents>,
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
            Source::ConsoleInput => unreachable!("not a pipe"),
        }
    }

    /// Whether some program still has a pipe.
    #[allow(dead_code, reason = "not used by every test")]
    pub fn is_empty(&self) -> bool {
        self.pipes.is_empty()
    }
}

impl Pipes for PipeTable {
    fn create(&mut self) -> Result<Pipe, HostError> {
        self.next += 1;
        let contents = Contents {
            data: VecDeque::new(),
            readers: 1,
            writers: 1,
        };
        self.pipes.insert(self.next, contents);
        Ok(self.next)
    }

    fn state(&mut self, pipe: Pipe) -> PipeState {
        let pipe = self.pipe(pipe);
        PipeState {
            bytes: pipe.data.len(),
            room: CAPACITY - pipe.data.len(),
            readers: pipe.readers > 0,
            writers: pipe.writers > 0,
        }
    }

    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Result<Option<usize>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.readers > 0);
        if pipe.data.is_empty() && pipe.writers > 0 {
            return Ok(None);
        }
        let n = pipe.data.len().min(buf.len());
        for (to, from) in buf.iter_mut().zip(pipe.data.drain(..n)) {
            *to = from;
        }
        Ok(Some(n))
    }

    fn write(&mut self, pipe: Pipe, data: &[u8]) -> Result<Option<usize>, HostError> {
        let pipe = self.pipe(pipe);
        assert!(pipe.writers > 0 && !data.is_empty());
        if pipe.readers == 0 {
            return Err(HostError::Broken);
        }
        let n = data.len().min(CAPACITY - pipe.data.len());
        if n == 0 || (n < data.len() && data.len() <= WHOLE) {
            return Ok(None);
        }
        pipe.data.extend(&data[..n]);
        Ok(Some(n))
    }

    fn hold(&mut self, pipe: Pipe, end: End) {
        *self.count(pipe, end) += 1;
    }

    fn release(&mut self, pipe: Pipe, end: End) {
        let count = self.count(pipe, end);
        *count = count.checked_sub(1).expect("an end that is held");
        let Contents {
            readers, writers, ..
        } = self.pipe(pipe);
        if *readers + *writers == 0 {
            self.pipes.remove(&pipe);
        }
    }
}
