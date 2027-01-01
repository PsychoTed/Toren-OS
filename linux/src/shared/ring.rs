// SPDX-License-Identifier: MIT OR Apache-2.0

//! A pipe between two processes in memory that both have, or inside one, so that what they say does not go through the group (ADR-0069).
//!
//! One process writes and one reads, which can be the same. The group starts it and can close it at any time: then nothing moves any more, and it
//! takes back what is left. Nobody trusts what the others wrote here.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering, fence};

/// How long the memory is.
pub const WORDS: usize = 2048;
const HEADER: usize = 32;
const BYTES: u64 = 8;
/// So much waits in it at most.
pub const ROOM: usize = (WORDS - HEADER) * BYTES as usize;

/// In [`TAIL`] and [`HEAD`]: whoever moves them cannot any more.
const CLOSED: u64 = 1 << 63;
/// Not 0 once the group has started it.
const ACTIVE: usize = 0;
/// What [`PipeState::reader_changes`](crate::PipeState::reader_changes) and `writer_changes` are, less the next two.
const READER_BASE: usize = 1;
const WRITER_BASE: usize = 2;
/// How many bytes were written.
const TAIL: usize = 8;
const READER_SLEEPS: usize = 9;
/// How many bytes were read.
const HEAD: usize = 16;
const WRITER_SLEEPS: usize = 17;

/// [`WORDS`] words, all 0 at first, in several processes at the same time.
pub trait Words {
    fn words(&self) -> &[AtomicU64; WORDS];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Moved {
    /// So many bytes. The other side sleeps until it is woken.
    Done { bytes: usize, wake: bool },
    /// There is nothing to read, or not enough room.
    Not,
    /// Ask the group.
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// The group has not started it.
    Early,
    Active(Filled),
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Filled {
    pub bytes: usize,
    pub reader_changes: u64,
    pub writer_changes: u64,
}

/// What the group takes back.
#[derive(Debug)]
pub struct Left {
    pub data: Vec<u8>,
    pub reader_changes: u64,
    pub writer_changes: u64,
}

pub struct Ring<'a>(pub &'a [AtomicU64; WORDS]);

impl Ring<'_> {
    fn load(&self, at: usize) -> u64 {
        self.0
            .get(at)
            .map_or(CLOSED, |word| word.load(Ordering::SeqCst))
    }

    fn store(&self, at: usize, value: u64) {
        if let Some(word) = self.0.get(at) {
            word.store(value, Ordering::SeqCst);
        }
    }

    fn data(&self, at: u64) -> Option<&AtomicU64> {
        let word = (at.checked_rem(ROOM as u64)? / BYTES) as usize;
        self.0.get(HEADER.saturating_add(word))
    }

    fn copy_in(&self, mut at: u64, mut data: &[u8]) {
        while !data.is_empty() {
            let skip = (at % BYTES) as usize;
            let n = data.len().min((BYTES as usize).saturating_sub(skip));
            let Some((now, rest)) = data.split_at_checked(n) else {
                return;
            };
            if let Some(word) = self.data(at) {
                // Only the writer changes it. What is before may still be read, and stays as it is.
                let mut bytes = word.load(Ordering::Relaxed).to_ne_bytes();
                let to = bytes.iter_mut().skip(skip);
                to.zip(now).for_each(|(to, from)| *to = *from);
                word.store(u64::from_ne_bytes(bytes), Ordering::Relaxed);
            }
            (at, data) = (at.wrapping_add(n as u64), rest);
        }
    }

    fn copy_out(&self, mut at: u64, buf: &mut [u8]) {
        let mut buf = buf;
        while !buf.is_empty() {
            let skip = (at % BYTES) as usize;
            let n = buf.len().min((BYTES as usize).saturating_sub(skip));
            let Some((now, rest)) = buf.split_at_mut_checked(n) else {
                return;
            };
            let word = self.data(at).map_or(0, |word| word.load(Ordering::Relaxed));
            let bytes = word.to_ne_bytes();
            now.iter_mut()
                .zip(bytes.iter().skip(skip))
                .for_each(|(to, from)| *to = *from);
            (at, buf) = (at.wrapping_add(n as u64), rest);
        }
    }

    /// Where the reader and the writer are, and how much is between. `None` when it is closed, or if that cannot be.
    fn places(&self) -> Option<(u64, u64, usize)> {
        let (head, tail) = (self.load(HEAD), self.load(TAIL));
        let bytes = tail.checked_sub(head)?;
        let is_open = self.load(ACTIVE) != 0 && (head | tail) & CLOSED == 0;
        (is_open && bytes <= ROOM as u64).then_some((head, tail, bytes as usize))
    }

    pub fn phase(&self) -> Phase {
        if (self.load(HEAD) | self.load(TAIL)) & CLOSED != 0 {
            return Phase::Closed;
        }
        if self.load(ACTIVE) == 0 {
            return Phase::Early;
        }
        self.places().map_or(Phase::Closed, |(head, tail, bytes)| {
            Phase::Active(Filled {
                bytes,
                reader_changes: self.load(READER_BASE).wrapping_add(tail),
                writer_changes: self.load(WRITER_BASE).wrapping_add(head),
            })
        })
    }

    fn step(&self, which: usize, from: u64, bytes: usize) -> bool {
        let to = from.wrapping_add(bytes as u64);
        self.0.get(which).is_some_and(|word| {
            word.compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        })
    }

    /// Whether this side sleeps, and nobody has woken it. The caller does.
    fn take_sleeper(&self, which: usize) -> bool {
        self.load(which) != 0
            && self
                .0
                .get(which)
                .is_some_and(|word| word.swap(0, Ordering::SeqCst) != 0)
    }

    /// All of `data`, or nothing. Only the process that writes calls it, or the group while that one waits for an answer.
    pub fn write(&self, data: &[u8]) -> Moved {
        let Some((_, tail, used)) = self.places() else {
            return Moved::Closed;
        };
        if data.len() > ROOM.saturating_sub(used) {
            return Moved::Not;
        }
        self.copy_in(tail, data);
        if !self.step(TAIL, tail, data.len()) {
            return Moved::Closed;
        }
        Moved::Done {
            bytes: data.len(),
            wake: self.take_sleeper(READER_SLEEPS),
        }
    }

    /// As [`Ring::write`], for the process that reads.
    pub fn read(&self, buf: &mut [u8]) -> Moved {
        let Some((head, _, used)) = self.places() else {
            return Moved::Closed;
        };
        let n = used.min(buf.len());
        if n == 0 {
            return Moved::Not;
        }
        self.copy_out(head, buf.get_mut(..n).unwrap_or_default());
        if !self.step(HEAD, head, n) {
            return Moved::Closed;
        }
        Moved::Done {
            bytes: n,
            wake: self.take_sleeper(WRITER_SLEEPS),
        }
    }

    /// Copy what waits, and leave it there. `None` when it is closed.
    pub fn peek(&self, buf: &mut [u8]) -> Option<usize> {
        let (head, _, used) = self.places()?;
        let n = used.min(buf.len());
        self.copy_out(head, buf.get_mut(..n).unwrap_or_default());
        Some(n)
    }

    /// This side wants to be woken by the next change. It looks once more after that, and sleeps only then.
    pub fn sleeps(&self, end: crate::End) {
        let which = match end {
            crate::End::Read => READER_SLEEPS,
            crate::End::Write => WRITER_SLEEPS,
        };
        // Usually it still says so.
        if self.load(which) == 0 {
            self.store(which, 1);
        }
        fence(Ordering::SeqCst);
    }

    /// For the group: from now on it is the pipe, with `data` in it, at most [`ROOM`]. The counts of changes are the bytes that
    /// were written, and read, added to these.
    pub fn start(&self, data: &[u8], reader_base: u64, writer_base: u64) {
        let len = data.len() as u64;
        self.store(READER_BASE, reader_base);
        self.store(WRITER_BASE, writer_base);
        self.copy_in(0, data);
        self.store(TAIL, len);
        self.store(ACTIVE, 1);
    }

    /// For the group: nothing moves any more. What was in it, if it was ever the pipe.
    pub fn close(&self, reader_base: u64, writer_base: u64) -> Option<Left> {
        let close = |which: usize| {
            let word = self.0.get(which);
            word.map_or(0, |word| word.fetch_or(CLOSED, Ordering::SeqCst)) & !CLOSED
        };
        let (tail, head) = (close(TAIL), close(HEAD));
        if self.load(ACTIVE) == 0 {
            return None;
        }
        // If a process wrote nonsense there, its pipe has nonsense in it.
        let waiting = tail.saturating_sub(head).min(ROOM as u64) as usize;
        let mut data = alloc::vec![0; waiting];
        self.copy_out(head, &mut data);
        Some(Left {
            data,
            reader_changes: reader_base.wrapping_add(tail),
            writer_changes: writer_base.wrapping_add(head),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::End;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread;
    use std::time::Duration;

    fn new() -> Arc<[AtomicU64; WORDS]> {
        Arc::new([const { AtomicU64::new(0) }; WORDS])
    }

    #[test]
    fn full_and_empty() {
        let words = new();
        let ring = Ring(&words);
        assert_eq!(
            (ring.phase(), ring.write(b"x")),
            (Phase::Early, Moved::Closed)
        );
        ring.start(b"abc", 7, 5);
        let filled = |bytes, reader_changes, writer_changes| {
            Phase::Active(Filled {
                bytes,
                reader_changes,
                writer_changes,
            })
        };
        assert_eq!(ring.phase(), filled(3, 10, 5));
        let data: Vec<u8> = (0..ROOM).map(|i| i as u8).collect();
        assert_eq!(ring.write(&data), Moved::Not);
        ring.sleeps(End::Read);
        let done = |bytes, wake| Moved::Done { bytes, wake };
        assert_eq!(ring.write(&data[3..]), done(ROOM - 3, true));
        assert_eq!(ring.write(b"x"), Moved::Not);
        let mut buf = alloc::vec![0; ROOM + 9];
        assert_eq!(ring.peek(&mut buf[..2]), Some(2));
        assert_eq!(ring.read(&mut buf[..5]), done(5, false));
        assert_eq!(&buf[..5], b"abc\x03\x04");
        // Over the end, and not at the start of a word.
        assert_eq!(ring.write(b"12345"), done(5, false));
        ring.sleeps(End::Write);
        assert_eq!(ring.read(&mut buf), done(ROOM, true));
        assert_eq!(
            &buf[ROOM - 7..ROOM],
            &[data[ROOM - 2], data[ROOM - 1], 49, 50, 51, 52, 53]
        );
        assert_eq!(ring.read(&mut buf), Moved::Not);
        ring.write(b"rest");
        let left = ring.close(7, 5).unwrap();
        assert_eq!(left.data, b"rest");
        assert_eq!(left.reader_changes, 7 + ROOM as u64 + 9);
        assert_eq!(left.writer_changes, 5 + ROOM as u64 + 5);
        assert_eq!(
            (ring.phase(), ring.write(b"x")),
            (Phase::Closed, Moved::Closed)
        );
        assert_eq!(
            (ring.read(&mut buf), ring.peek(&mut buf)),
            (Moved::Closed, None)
        );
    }

    /// What a sleeping thread waits for.
    #[derive(Default)]
    struct Bell(Mutex<bool>, Condvar);

    impl Bell {
        fn ring(&self) {
            *self.0.lock().unwrap() = true;
            self.1.notify_one();
        }

        fn wait(&self) {
            let rung = self.0.lock().unwrap();
            let long = Duration::from_secs(20);
            let (mut rung, waited) = self.1.wait_timeout_while(rung, long, |r| !*r).unwrap();
            assert!(!waited.timed_out(), "nobody wakes this thread");
            *rung = false;
        }
    }

    /// Move something with `turn` until the ring is closed. If it cannot, sleep until the other side has done something.
    fn use_it(
        ring: &Ring<'_>,
        end: End,
        own: &Bell,
        other: &Bell,
        mut turn: impl FnMut() -> Moved,
    ) {
        let mut listens = false;
        loop {
            match turn() {
                Moved::Done { wake, .. } => {
                    if wake {
                        other.ring();
                    }
                    listens = false;
                }
                Moved::Not if listens => {
                    own.wait();
                    listens = false;
                }
                Moved::Not => {
                    ring.sleeps(end);
                    listens = true;
                }
                Moved::Closed => return,
            }
        }
    }

    /// Two threads use it, and a third one closes it. Everything that was written is read or left, once.
    #[test]
    fn closed_while_in_use() {
        let byte = |i: usize| (i % 251) as u8;
        let mut moved = 0;
        for round in 0usize.. {
            // On a busy computer the threads get less done in the time that they have.
            if round >= 200 && moved > 1 << 20 {
                break;
            }
            let words = new();
            let ring = Ring(&words);
            ring.start(&[], 0, 0);
            let bells = [Bell::default(), Bell::default()];
            let (mut written, mut read) = (0, Vec::new());
            let left = thread::scope(|scope| {
                scope.spawn(|| {
                    use_it(&ring, End::Write, &bells[1], &bells[0], || {
                        let len =
                            1 + (written * 7 + round) % if round % 2 == 0 { 90 } else { 9000 };
                        let data: Vec<u8> = (written..written + len).map(byte).collect();
                        let moved = ring.write(&data);
                        if let Moved::Done { bytes, .. } = moved {
                            written += bytes;
                        }
                        moved
                    });
                });
                scope.spawn(|| {
                    use_it(&ring, End::Read, &bells[0], &bells[1], || {
                        let mut buf = alloc::vec![0; 1 + (read.len() * 5 + round) % 4000];
                        let moved = ring.read(&mut buf);
                        if let Moved::Done { bytes, .. } = moved {
                            read.extend_from_slice(&buf[..bytes]);
                        }
                        moved
                    });
                });
                thread::sleep(Duration::from_micros(round as u64 * 20));
                let left = ring.close(0, 0).unwrap();
                bells.iter().for_each(Bell::ring);
                left
            });
            assert_eq!(left.writer_changes, read.len() as u64);
            read.extend(left.data);
            assert_eq!((read.len(), left.reader_changes), (written, written as u64));
            assert!(read.iter().enumerate().all(|(i, b)| *b == byte(i)));
            moved += written;
        }
    }
}
