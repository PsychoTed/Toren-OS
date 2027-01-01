// SPDX-License-Identifier: MIT OR Apache-2.0

//! The group's part of pipes that two processes have in memory of their own, or one that has both ends ([`super::ring`]).
//!
//! The group offers it for a pipe that is used much. When all of them have the memory, what waits moves there. Every
//! call about such a pipe, from whomever, and everything that happens to one of its ends, brings it back first. So the
//! rest of the group knows nothing of this.

use super::group::{Group, HasOpenFiles, Touched};
use super::memory::Memory;
use super::ring::{ROOM, Ring, Words};
use super::wire::Call;
use crate::files::Hold;
use crate::{End, HostError, Pipe, Source};
use alloc::vec::Vec;

/// A group has so many at most, for hosts with little memory or few addresses.
pub const MAX_DIRECT: usize = 384;

pub(super) struct DirectPipe<R> {
    ring: R,
    /// The processes that read and write there, and whether each has the memory. One can do both, such as a program with a
    /// thread that waits for others. The reader can have the end that writes too, and then it writes through the group.
    sides: [(u32, bool); 2],
    /// The counts of changes without what is counted in the memory, once that is the pipe.
    bases: Option<[u64; 2]>,
}

/// The pipes that the call is about, but for all of a process, and whether others can have their ends after it.
fn pipes_of(call: &Call<'_>) -> Vec<(Pipe, bool)> {
    fn ends(holds: &[Hold]) -> impl Iterator<Item = (Pipe, bool)> {
        holds.iter().filter_map(|hold| match hold {
            Hold::End(pipe, _) => Some((*pipe, true)),
            _ => None,
        })
    }
    match call {
        Call::Hold(hold) | Call::Release(hold) => ends(&[*hold]).collect(),
        Call::Fork { holds, .. } | Call::MoveOut { holds } => ends(holds).collect(),
        Call::PipeState { pipe }
        | Call::ReadPipe { pipe, .. }
        | Call::Took { pipe, .. }
        | Call::Peek { pipe, .. } => [(*pipe, false)].into(),
        Call::Shut { pipe, .. } | Call::NameWriters { pipe, .. } => [(*pipe, true)].into(),
        Call::WritePipe { pipe, passed, .. } => {
            let holds: Vec<Hold> = passed.iter().flat_map(|passed| passed.0.holds()).collect();
            ends(&holds).chain([(*pipe, false)]).collect()
        }
        Call::Look(looked, ..) => looked.iter().map(|(pipe, _)| (*pipe, false)).collect(),
        Call::AreReady { sources } => {
            let pipes = sources.iter().filter_map(Source::pipe);
            pipes.map(|(pipe, _)| (pipe, false)).collect()
        }
        _ => Vec::new(),
    }
}

impl<F: HasOpenFiles, M: Memory> Group<F, M> {
    /// Before a call is answered.
    pub(super) fn close_direct_of(&mut self, process: u32, call: &Call<'_>) {
        if self.direct.is_empty() {
            return;
        }
        for (pipe, changes_ends) in pipes_of(call) {
            // One that both do not have yet stays as it is while its ends do.
            let is_there = self.direct.get(&pipe).is_some_and(|d| d.bases.is_some());
            if is_there || changes_ends {
                self.close_direct(pipe);
            }
        }
        if let Call::Confine { .. } = call {
            let of_it = |d: &DirectPipe<M::Ring>| d.sides.iter().any(|(who, _)| *who == process);
            let pipes = self.direct.iter().filter(|(_, d)| of_it(d));
            for pipe in pipes.map(|(pipe, _)| *pipe).collect::<Vec<_>>() {
                self.close_direct(pipe);
            }
        }
    }

    /// The group has the pipe itself again.
    pub(super) fn close_direct(&mut self, pipe: Pipe) {
        let Some(direct) = self.direct.remove(&pipe) else {
            return;
        };
        let [reader, writer] = direct.bases.unwrap_or_default();
        let left = Ring(direct.ring.words()).close(reader, writer);
        if let (Some(_), Some(left)) = (direct.bases, left) {
            self.pipes.take_back(pipe, left);
            self.touched.push(Touched::Pipe(pipe));
        }
        self.wake_sides(&direct.sides);
    }

    /// Whoever sleeps there has to look at the pipe in another way.
    fn wake_sides(&mut self, sides: &[(u32, bool); 2]) {
        for (process, _) in sides {
            if let Some(process) = self.processes.get_mut(process) {
                process.has_news = true;
            }
        }
    }

    /// `process` has written to the pipe. Offer it to both if that is worth it, and possible: one process reads, no third one has
    /// an end, and the two trust each other as much as programs of one user do. One that is confined only gets what it has to itself.
    ///
    /// The reader may have kept the other end, as programs do that send it to a server and wait for its answers. If it writes
    /// too, that comes here and ends the memory, as with everything else that is not reading and writing by these two.
    pub(super) fn offer_direct(&mut self, pipe: Pipe, process: u32) {
        let own = self.processes.get(&process);
        // Otherwise it was refused.
        let writes = own.is_some_and(|own| own.has(Hold::End(pipe, End::Write)).is_ok());
        if !writes
            || !self.pipes.is_busy(pipe)
            || self.direct.contains_key(&pipe)
            || self.direct.len() >= MAX_DIRECT
        {
            return;
        }
        let holds = |end| {
            self.processes.iter().filter_map(move |(number, process)| {
                let count = process.holds.get(&Hold::End(pipe, end))?;
                Some((*number, *count, process.confined.is_some()))
            })
        };
        let mut readers = holds(End::Read);
        let (Some(reader), None) = (readers.next(), readers.next()) else {
            return;
        };
        let (mut writes, mut confined) = (0u32, reader.2);
        let mut is_alone = reader.0 == process;
        for writer in holds(End::Write) {
            if writer.0 != process && writer.0 != reader.0 {
                return;
            }
            writes = writes.saturating_add(writer.1);
            confined |= writer.2;
            is_alone &= writer.0 == process;
        }
        // Or an end is on its way to somebody.
        if confined && !is_alone || !self.pipes.is_held_only(pipe, [reader.1, writes]) {
            return;
        }
        let Some(ring) = M::new_ring() else {
            return;
        };
        let sides = [(reader.0, false), (process, false)];
        let direct = DirectPipe {
            ring,
            sides,
            bases: None,
        };
        self.direct.insert(pipe, direct);
        // Once, also if it has both.
        let other = (reader.0 != process).then_some(reader.0);
        for (process, writes) in [(Some(process), true), (other, false)] {
            let process = process.and_then(|process| self.processes.get_mut(&process));
            if let Some(process) = process {
                process.offered.push((pipe, writes));
            }
        }
    }

    /// `process` takes what an answer offered. Returns the memory, and the process at the other end if that is
    /// another one. Once both have come, it is the pipe.
    pub fn join(
        &mut self,
        process: u32,
        pipe: Pipe,
    ) -> Result<(&mut M::Ring, Option<u32>), HostError> {
        let is_plain = self.direct.contains_key(&pipe) && self.pipes.is_plain(pipe, ROOM);
        let direct = self.direct.get_mut(&pipe).ok_or(HostError::NotFound)?;
        let [(reader, _), (writer, _)] = direct.sides;
        let other = if process == reader { writer } else { reader };
        if process != reader && process != writer {
            return Err(HostError::NotFound);
        }
        let own = direct.sides.iter_mut().filter(|(who, _)| *who == process);
        own.for_each(|(_, has)| *has = true);
        let is_complete = direct.sides.iter().all(|(_, has)| *has);
        if is_complete && direct.bases.is_none() {
            if !is_plain {
                self.close_direct(pipe);
                return Err(HostError::NotFound);
            }
            let (data, reader_changes, writer_changes) = self.pipes.lend(pipe);
            let reader_base = reader_changes.wrapping_sub(data.len() as u64);
            direct.bases = Some([reader_base, writer_changes]);
            Ring(direct.ring.words()).start(&data, reader_base, writer_changes);
            let sides = direct.sides;
            for (process, _) in sides {
                if let Some(process) = self.processes.get_mut(&process) {
                    process.forget_pipe(pipe);
                }
            }
            self.wake_sides(&sides);
        }
        let direct = self.direct.get_mut(&pipe).ok_or(HostError::NotFound)?;
        Ok((&mut direct.ring, (other != process).then_some(other)))
    }

    #[cfg(test)]
    pub fn make_busy(&mut self, pipe: Pipe) {
        self.pipes.make_busy(pipe);
    }

    #[cfg(test)]
    pub fn never_busy(&mut self, pipe: Pipe) {
        self.pipes.never_busy(pipe);
    }

    #[cfg(test)]
    pub fn state(&mut self, pipe: Pipe) -> crate::PipeState {
        crate::Pipes::state(&mut self.pipes, pipe)
    }

    #[cfg(test)]
    pub fn is_direct(&self, pipe: Pipe) -> bool {
        self.direct.get(&pipe).is_some_and(|d| d.bases.is_some())
    }

    #[cfg(test)]
    pub fn direct_is_empty(&self) -> bool {
        self.direct.is_empty()
    }
}
