// SPDX-License-Identifier: MIT OR Apache-2.0
//! Steps of system calls that the program's other threads need not wait for: reading, writing and saving files, and receiving
//! and sending over the network.
//!
//! The library has one lock for all threads. A thread that asks a service with it makes all others wait for the answer. So here
//! a step goes in three parts: it is prepared with the lock, asked without it ([`Running::run`]), and its result is used with the
//! lock, by the thread's repeated call ([`Host::later`]). Without the lock a job touches nothing but itself.
//!
//! What it asks through, a capability of this process, stays: the thread's call holds its descriptor, and whoever takes
//! capabilities away from the whole process waits first ([`Jobs::wait_for_all`]).
//!
//! [`Host::later`]: toren_linux::Host::later

use super::host::{Direct, FileService};
use super::network::{self, Way};
use crate::files::SHARED_FROM;
use crate::files::told::{AHEAD, Since};
use crate::protocol::{APPEND, SHARED_BYTES};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::OwnedHandle;
use toren_linux::{HostError, NetError, NetSocket, NetWork, Node, Remote, Spot, Work};

/// How many jobs are run now.
static RUNNING: AtomicU32 = AtomicU32::new(0);

/// What a job uses, so that no other one does the same meanwhile.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    File(Node, Spot),
    /// Everything on the disk.
    Disk,
    Receive(NetSocket),
    Send(NetSocket),
}

impl Place {
    /// Whether two threads there have to take turns: what the second one does depends on what the first one did.
    fn is_same(self, other: Place) -> bool {
        match (self, other) {
            // A position moves along. Other reads and writes say where.
            (Place::File(_, Spot::Next(one)), Place::File(_, Spot::Next(other))) => one == other,
            (Place::File(..) | Place::Disk, _) => false,
            _ => self == other,
        }
    }
}

enum Ask {
    /// Small reads, as messages, into `data`.
    Read(Direct, u64),
    /// The service answers with memory.
    ReadShared(Direct, u64, usize),
    Write(Direct, u64),
    /// The bytes are in the memory.
    WriteShared(Direct, u64, usize, OwnedHandle),
    Sync(FileService),
    Receive(Way),
    Send(Way, Option<Remote>),
}

enum Answer {
    File(Result<usize, HostError>),
    /// Memory with so many bytes, and whether they may be kept.
    Memory(OwnedHandle, usize, bool),
    Network(Result<(usize, Remote), NetError>),
    /// It has to be done in the usual way, and nothing has happened.
    Nothing,
}

pub struct Job {
    ask: Ask,
    data: Vec<u8>,
    answer: Answer,
    /// How many bytes at a position that others have too, which has moved on already: they are for this thread alone.
    taken: Option<usize>,
    /// It reads [`AHEAD`] bytes, to keep what is there.
    ahead: Option<Since>,
}

/// What was read or written.
pub struct Done {
    pub at: u64,
    pub taken: Option<usize>,
    /// `None`: it has to be done in the usual way.
    pub result: Option<Result<usize, HostError>>,
    /// To keep: what is in the file from `at`, and since when.
    pub ahead: Option<(Since, Vec<u8>)>,
}

impl Job {
    fn new(ask: Ask, data: Vec<u8>) -> Box<Job> {
        Box::new(Job {
            ask,
            data,
            answer: Answer::Nothing,
            taken: None,
            ahead: None,
        })
    }

    /// Without the lock. Uses no heap: a copy of the process that is made meanwhile would find it locked.
    fn run(&mut self) {
        let data = &mut self.data;
        self.answer = match &self.ask {
            Ask::Read(file, at) => Answer::File(file.read(*at, data)),
            Ask::ReadShared(file, at, len) => match file.service.read_lent(file.node, *at, *len) {
                Some((memory, len, can_be_kept)) => Answer::Memory(memory, len, can_be_kept),
                None => Answer::Nothing,
            },
            Ask::Write(file, at) => Answer::File(file.write(*at, data)),
            Ask::WriteShared(file, at, len, memory) => {
                match file.service.write_lent(file.node, *at, *len, memory) {
                    // Of bytes that did not all fit there can be fewer.
                    Some(Ok((_, written @ 1..))) => Answer::File(Ok(written)),
                    // Then messages tell how much there was room for.
                    _ => Answer::Nothing,
                }
            }
            Ask::Sync(service) => Answer::File(service.sync().map(|()| 0)),
            Ask::Receive(way) => Answer::Network(way.receive(data, false)),
            Ask::Send(way, to) => {
                Answer::Network(way.send(*to, data).map(|n| (n, Remote::default())))
            }
        };
    }
}

impl Job {
    /// In a copy of the process: the capabilities are numbers in the other process, and must not be closed here. All else is
    /// wiped with the heap that it gives back.
    fn abandon(self) {
        if let Ask::WriteShared(.., memory) = self.ask {
            core::mem::forget(memory);
        }
        if let Answer::Memory(memory, ..) = self.answer {
            core::mem::forget(memory);
        }
    }
}

/// A job that its thread runs. [`Jobs`] has the same pointer, so that a copy of the process can wipe the job.
pub struct Running(NonNull<Job>);

impl Running {
    /// Without the lock.
    pub fn run(&mut self) {
        // SAFETY: from `Box::leak` in `Jobs::take`, which hands it out once. The entry does not touch it before
        // `Jobs::done`, and in a copy of the process this thread does not go on.
        unsafe { self.0.as_mut() }.run();
        RUNNING.fetch_sub(1, Ordering::Release);
    }
}

struct Entry {
    /// The place of its thread.
    thread: usize,
    place: Place,
    state: State,
}

enum State {
    New(Box<Job>),
    Running(NonNull<Job>),
    Done(Box<Job>),
    /// The thread's call goes on at this position. A call that needs several steps is one read or one write for the others.
    Held,
}

/// What the library's step comes to.
pub enum Step<T> {
    Now,
    /// Another thread is busy at the same place.
    Busy,
    /// Prepare one.
    New,
    Done(T),
}

#[derive(Default)]
pub struct Jobs {
    entries: Vec<Entry>,
    /// The thread that has the lock was told to try again because another one is busy.
    pub is_busy: bool,
}

/// At most [`SHARED_BYTES`]. With `ahead`, more is read than the thread asks for.
fn read(file: Direct, at: u64, len: usize, ahead: Option<Since>) -> Box<Job> {
    if ahead.is_some() {
        let mut job = Job::new(Ask::ReadShared(file, at, AHEAD), Vec::new());
        job.ahead = ahead;
        return job;
    }
    match len >= SHARED_FROM {
        true => Job::new(Ask::ReadShared(file, at, len), Vec::new()),
        false => Job::new(Ask::Read(file, at), alloc::vec![0; len]),
    }
}

impl Jobs {
    /// A job for `thread` that is to be run. Give it back with [`Jobs::done`].
    pub fn take(&mut self, thread: usize) -> Option<Running> {
        let of = |entry: &&mut Entry| entry.thread == thread;
        let entry = self.entries.iter_mut().find(of)?;
        match core::mem::replace(&mut entry.state, State::Held) {
            State::New(job) => {
                let job = NonNull::from(Box::leak(job));
                entry.state = State::Running(job);
                RUNNING.fetch_add(1, Ordering::Relaxed);
                Some(Running(job))
            }
            other => {
                entry.state = other;
                None
            }
        }
    }

    /// The job of `thread` was run.
    pub fn done(&mut self, thread: usize, job: Running) {
        // SAFETY: from `Box::leak` in `take`, and whoever ran it has given it back.
        let job = unsafe { Box::from_raw(job.0.as_ptr()) };
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.thread == thread) {
            entry.state = State::Done(job);
        }
    }

    /// The call of `thread` is over, or the thread.
    pub fn forget(&mut self, thread: usize) {
        self.entries.retain(|entry| entry.thread != thread);
    }

    /// Until no job runs. None begins meanwhile, as the caller has the lock.
    pub fn wait_for_all(&self) {
        while RUNNING.load(Ordering::Acquire) != 0 {
            let _ = libtoren::yield_now();
        }
    }

    /// In a copy of the process, which has no other thread.
    pub fn became(&mut self) {
        for entry in core::mem::take(&mut self.entries) {
            match entry.state {
                State::New(job) | State::Done(job) => job.abandon(),
                // SAFETY: from `Box::leak` in `take`, and the thread that runs it is not in the copy.
                State::Running(job) => unsafe { Box::from_raw(job.as_ptr()) }.abandon(),
                State::Held => {}
            }
        }
        self.is_busy = false;
        RUNNING.store(0, Ordering::Relaxed);
    }

    fn step(&mut self, thread: usize, place: Place) -> Step<Box<Job>> {
        if let Some(at) = self.entries.iter().position(|entry| entry.thread == thread) {
            let entry = self.entries.swap_remove(at);
            if let Place::File(_, Spot::Next(_)) = entry.place {
                self.add(thread, entry.place, State::Held);
            }
            match entry.state {
                State::Done(job) if entry.place == place => return Step::Done(job),
                State::Held if entry.place == place => return Step::New,
                // The program changed what it asks for while it asked.
                _ => return Step::Now,
            }
        }
        if self.entries.iter().any(|entry| entry.place.is_same(place)) {
            self.is_busy = true;
            return Step::Busy;
        }
        Step::New
    }

    fn add(&mut self, thread: usize, place: Place, state: State) {
        self.forget(thread);
        self.entries.push(Entry {
            thread,
            place,
            state,
        });
    }

    /// As [`Jobs::file`], for [`Work::Sync`].
    pub fn sync(&mut self, thread: usize) -> Step<Result<usize, HostError>> {
        match self.step(thread, Place::Disk) {
            Step::Now => Step::Now,
            Step::Busy => Step::Busy,
            Step::New => Step::New,
            Step::Done(job) => match job.answer {
                Answer::File(done) => Step::Done(done),
                _ => Step::Now,
            },
        }
    }

    pub fn add_sync(&mut self, thread: usize, service: FileService) {
        let job = Job::new(Ask::Sync(service), Vec::new());
        self.add(thread, Place::Disk, State::New(job));
    }

    /// Where the library is with `work` of `thread`. What was read is in the buffer.
    pub fn file(&mut self, thread: usize, work: &mut Work<'_>) -> Step<Done> {
        let (Work::Read(file, spot, _) | Work::Write(file, spot, _)) = work else {
            return Step::Now;
        };
        let job = match self.step(thread, Place::File(*file, *spot)) {
            Step::Now => return Step::Now,
            Step::Busy => return Step::Busy,
            Step::New => return Step::New,
            Step::Done(job) => job,
        };
        let (Ask::Read(_, at)
        | Ask::ReadShared(_, at, _)
        | Ask::Write(_, at)
        | Ask::WriteShared(_, at, ..)) = &job.ask
        else {
            return Step::Now;
        };
        let mut ahead = None;
        let done = match (work, &job.ask, &job.answer) {
            (Work::Read(_, _, buf), Ask::Read(..), Answer::File(Ok(n))) => {
                let n = (*n).min(buf.len());
                buf[..n].copy_from_slice(&job.data[..n]);
                Some(Ok(n))
            }
            (
                Work::Read(_, _, buf),
                Ask::ReadShared(..),
                Answer::Memory(memory, len, can_be_kept),
            ) if let Some(since) = job.ahead => {
                let mut value = alloc::vec![0; *len];
                FileService::copy_lent(memory, &mut value).map(|()| {
                    // Of what was taken from others, no more than that.
                    let most = job.taken.unwrap_or(buf.len());
                    let n = value.len().min(buf.len()).min(most);
                    buf[..n].copy_from_slice(&value[..n]);
                    ahead = can_be_kept.then_some((since, value));
                    Ok(n)
                })
            }
            (Work::Read(_, _, buf), Ask::ReadShared(..), Answer::Memory(memory, len, _)) => {
                let len = (*len).min(buf.len());
                // `None`: the service needed its memory for somebody else.
                FileService::copy_lent(memory, &mut buf[..len]).map(|()| Ok(len))
            }
            (
                Work::Write(_, _, data),
                Ask::Write(..) | Ask::WriteShared(..),
                Answer::File(done),
            ) => Some(done.map(|n| n.min(data.len()))),
            (Work::Read(..), Ask::Read(..), Answer::File(Err(e))) => Some(Err(*e)),
            _ => None,
        };
        Step::Done(Done {
            at: *at,
            taken: job.taken,
            result: done,
            ahead,
        })
    }

    /// Read `len` bytes from `at`, which nobody else gets: [`Done::taken`].
    pub fn add_taken(
        &mut self,
        thread: usize,
        place: (Node, Spot),
        file: Direct,
        at: u64,
        len: usize,
        ahead: Option<Since>,
    ) {
        let mut job = read(file, at, len, ahead);
        job.taken = Some(len);
        self.add(thread, Place::File(place.0, place.1), State::New(job));
    }

    /// `at`: what the spot means now. `ahead` is for reading.
    pub fn add_file(
        &mut self,
        thread: usize,
        work: &Work<'_>,
        file: Direct,
        at: u64,
        ahead: Option<Since>,
    ) -> bool {
        let (place, job) = match work {
            Work::Read(node, spot, buf) => {
                let len = buf.len().min(SHARED_BYTES);
                (Place::File(*node, *spot), read(file, at, len, ahead))
            }
            Work::Write(..) if at == APPEND => return false,
            Work::Write(node, spot, data) => {
                let data = &data[..data.len().min(SHARED_BYTES)];
                let lent = match file.shares_writes && data.len() >= SHARED_FROM {
                    true => FileService::lend(data),
                    false => None,
                };
                let job = match lent {
                    Some(memory) => {
                        Job::new(Ask::WriteShared(file, at, data.len(), memory), Vec::new())
                    }
                    None => {
                        let data = &data[..data.len().min(SHARED_FROM)];
                        Job::new(Ask::Write(file, at), data.into())
                    }
                };
                (Place::File(*node, *spot), job)
            }
            Work::Sync => return false,
        };
        self.add(thread, place, State::New(job));
        true
    }

    pub fn network(
        &mut self,
        thread: usize,
        work: &mut NetWork<'_>,
    ) -> Step<Result<(usize, Remote), NetError>> {
        let place = match work {
            NetWork::Receive(socket, _) => Place::Receive(*socket),
            NetWork::Send(socket, ..) => Place::Send(*socket),
        };
        let job = match self.step(thread, place) {
            Step::Now => return Step::Now,
            Step::Busy => return Step::Busy,
            Step::New => return Step::New,
            Step::Done(job) => job,
        };
        let Answer::Network(answer) = job.answer else {
            return Step::Now;
        };
        Step::Done(match (work, answer) {
            (NetWork::Receive(_, buf), Ok((n, from))) => {
                let n = n.min(buf.len());
                buf[..n].copy_from_slice(&job.data[..n]);
                Ok((n, from))
            }
            (NetWork::Send(_, _, data), Ok((n, to))) => Ok((n.min(data.len()), to)),
            (_, Err(e)) => Err(e),
        })
    }

    pub fn add_network(&mut self, thread: usize, work: &NetWork<'_>, way: Way) {
        let (place, job) = match work {
            NetWork::Receive(socket, buf) => {
                let data = alloc::vec![0; buf.len().min(network::MOST)];
                (Place::Receive(*socket), Job::new(Ask::Receive(way), data))
            }
            NetWork::Send(socket, to, data) => {
                let most = match to {
                    // A datagram goes whole or not at all.
                    Some(_) => data.len(),
                    None => data.len().min(network::MOST),
                };
                let job = Job::new(Ask::Send(way, *to), data[..most].into());
                (Place::Send(*socket), job)
            }
        };
        self.add(thread, place, State::New(job));
    }
}
