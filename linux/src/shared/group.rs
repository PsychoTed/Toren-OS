// SPDX-License-Identifier: MIT OR Apache-2.0

use super::cards::AllCards;
use super::confined;
use super::direct::DirectPipe;
use super::folders::{self, Folders, Tree};
use super::memory::{Memories, Memory, is_in_memory};
use super::servers::Servers;
use super::wire::{AnswerEnd, Call, Wire};
use crate::files::Hold;
use crate::pair_calls;
use crate::ram::{Errands, OpenFiles, PipeTable, ProgramTable};
use crate::system_files::{self, MAX_ARGUMENTS, is_system};
use crate::{
    ANYONE, Address, Connect, Connection, Counter, End, FileEvent, Files, HostError, Letter,
    LockOwner, MAX_MESSAGE, Node, OpenFile, PairNumber, Passed, Pipe, PipeState, Pipes, SentSocket,
    Side, Source, Status, Terminal, Watching,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use linux_raw_sys::general::SIGKILL;

/// The most processes in a group, as `RLIMIT_NPROC` would limit them. Steam has about 40 before a game starts, and a web browser one
/// for each site. The host can have capabilities for fewer.
const MAX_PROCESSES: usize = 1024;
/// How many capabilities the host has for a process, and for each piece of a file in memory.
const CAPABILITIES: usize = 2;
/// The most sockets of the network that are on their way to another program. The host has a capability for each.
pub const MAX_SENT: usize = 64;
/// Files in memory leave this many for new processes.
const FOR_PROCESSES: usize = 16;
/// Of what a program tells about itself, for hosts with little memory.
const MAX_NAME: usize = 15;
const MAX_PATH: usize = 4096;
/// The longest name of a socket: `sun_path` in `struct sockaddr_un`.
const MAX_ADDRESS: usize = 108;
/// What is kept of what a process waits for. A program that waits for more is woken by everything.
const MAX_ANSWERS: usize = 1 << 14;

/// So many times a process is told the state of a pipe after it has asked once.
const UNASKED: u8 = 16;
/// The most bytes in [`AnswerEnd::ahead`] of pipes that the process does not read just now, so that the answer is still one message.
const MAX_AHEAD: usize = 1024;
/// The most of those that it does read. Many programs read 4 KiB at a time, and this is as many questions less. Each time that more comes
/// they are sent once more.
const MAX_READ_AHEAD: usize = 32 << 10;
/// With more than this the answer does not fit in the memory for long ones.
const MAX_LONG: usize = 68 << 10;
/// The device number of `/dev/console`.
const CONSOLE_DEVICE: u32 = 0x501;
/// The most bytes of one answer. The program asks again for the rest.
pub(super) const MAX_PIECE: usize = 1 << 16;
/// How many numbers for threads a process gets at once.
pub(super) const NUMBERS: u32 = 16;

/// Files whose open files and locks are in this table.
pub trait HasOpenFiles: Files {
    fn open_files(&mut self) -> &mut OpenFiles;
}

/// The program asked for something that the library never asks for, such as another program's pipe. Its
/// process has to end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BadRequest;

/// What the programs share that know of each other.
///
/// The host gives each process a number (see [`Group::call`]), and has to know for sure which one is asking.
/// There can be several programs in a process, after `vfork`: only one of them runs.
pub struct Group<F, M: Memory> {
    pub(super) files: F,
    /// Files that are not among the host's.
    pub(super) memories: Memories<M>,
    pub(super) folders: Folders,
    pub(super) pipes: PipeTable,
    pub(super) cards: AllCards<M>,
    pub(super) programs: ProgramTable,
    errands: Errands,
    terminal: Terminal,
    /// The process of each program that runs.
    places: BTreeMap<u32, u32>,
    pub(super) processes: BTreeMap<u32, Process>,
    next_process: u32,
    /// How many capabilities the host has for all of this.
    capabilities: usize,
    /// What happened since [`Group::find_news`].
    pub(super) touched: Vec<Touched>,
    pub(super) servers: Servers,
    /// Sockets of the network on their way to another program.
    sent: Sent,
    /// Those that are not only in `pipes`.
    pub(super) direct: BTreeMap<Pipe, DirectPipe<M::Ring>>,
}

/// Sockets that are on their way, and how often each is held.
#[derive(Default)]
struct Sent {
    holds: BTreeMap<SentSocket, u32>,
    last: SentSocket,
    /// For [`Group::sent_gone`].
    gone: Vec<SentSocket>,
}

impl Sent {
    /// `None` if there are too many.
    fn add(&mut self) -> Option<SentSocket> {
        if self.holds.len() >= MAX_SENT {
            return None;
        }
        self.last = self.last.checked_add(1)?;
        self.holds.insert(self.last, 1);
        Some(self.last)
    }

    fn hold(&mut self, sent: SentSocket) {
        if let Some(count) = self.holds.get_mut(&sent) {
            *count = count.saturating_add(1);
        }
    }

    fn release(&mut self, sent: SentSocket) {
        if let Some(count) = self.holds.get_mut(&sent) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.holds.remove(&sent);
                self.gone.push(sent);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Process {
    /// The process that it was started from.
    maker: Option<u32>,
    /// If it is confined (ADR-0063): what it may do with its files. Never `None` again.
    pub(super) confined: Option<confined::Files>,
    /// The process that was the first in its namespace for the network, 0 if that is the one in which all are.
    network: u32,
    /// The first of those that have the same root folder, also when one of them changes it. `None` if it shares
    /// its own with nobody. 0 is the process of the first program.
    folder: Option<u32>,
    /// How often it holds each thing.
    pub(super) holds: BTreeMap<Hold, u32>,
    /// It wants to be woken when one of these is different, unless it hears that in an answer.
    asked: Option<Asked>,
    /// One was, and it has not been woken yet.
    pub(super) has_news: bool,
    /// For [`AnswerEnd::direct`].
    pub(super) offered: Vec<(Pipe, bool)>,
}

/// What a process was told since [`Call::WakeMe`].
struct Asked {
    /// The program that asked. Another one in the same process has other children and locks.
    pid: u32,
    /// As they are now.
    answers: BTreeMap<Source, bool>,
    /// Those that are not what it was told. It hears them with its next answer.
    changed: BTreeSet<Source>,
    /// One of them is ready now, so it was woken, or will be.
    woken: bool,
    /// The ends of pipes that it looked at, and how many more times it is told their state without asking. One that it
    /// does not wait for any more must not wake it for ever.
    looked: BTreeMap<(Pipe, End), u8>,
}

/// Where a call can have changed whether something is ready.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Touched {
    Pipe(Pipe),
    Counter(Counter),
    Flags(OpenFile),
    /// Locks, and those who watch files.
    Files,
    Anything,
}

impl Touched {
    /// Those of `answers` that it is about.
    fn among(self, answers: &BTreeMap<Source, bool>) -> impl Iterator<Item = (&Source, &bool)> {
        let ranges = match self {
            Touched::Pipe(pipe) => [
                Some(Source::PipeReadable(pipe)..=Source::PipeReadable(pipe)),
                Some(Source::PipeWritable(pipe)..=Source::PipeWritable(pipe)),
                Some(
                    Source::PipeChanged(pipe, End::Read, 0)
                        ..=Source::PipeChanged(pipe, End::Write, u64::MAX),
                ),
            ],
            Touched::Counter(counter) => {
                let all =
                    Source::CounterChanged(counter, 0)..=Source::CounterChanged(counter, u64::MAX);
                [Some(all), None, None]
            }
            Touched::Flags(open) => {
                let all = Source::FlagsChanged(open, 0)..=Source::FlagsChanged(open, u32::MAX);
                [Some(all), None, None]
            }
            Touched::Files => {
                let all = Source::WatcherChanged(0, 0)..=Source::NetChanged(0, 0, 0);
                [Some(all), None, None]
            }
            Touched::Anything => [None, None, None],
        };
        let all = (self == Touched::Anything).then_some(answers);
        let some = ranges.into_iter().flatten();
        all.into_iter()
            .flatten()
            .chain(some.flat_map(|range| answers.range(range)))
    }
}

/// The position after `len` bytes from `at` were read, of a file of `size` bytes. Beyond the end it stays where it is.
pub(super) fn moved_on(at: u64, len: u64, size: u64) -> u64 {
    at.saturating_add(len).min(size).max(at)
}

impl Process {
    pub(super) fn has(&self, hold: Hold) -> Result<(), BadRequest> {
        self.holds
            .contains_key(&hold)
            .then_some(())
            .ok_or(BadRequest)
    }

    /// How often it holds this open file if nobody else does, and 0 if somebody does. Nobody else can get it then, unless this
    /// process gives it away, so it may keep the position itself ([`Member::own_position`](super::Member::own_position)).
    fn alone(&self, open: OpenFile, opens: &OpenFiles) -> u32 {
        let own = self.holds.get(&Hold::Open(open)).copied().unwrap_or(0);
        if opens.held(open) == own { own } else { 0 }
    }

    /// Either end.
    fn has_pipe(&self, pipe: Pipe) -> Result<(), BadRequest> {
        let read = self.has(Hold::End(pipe, End::Read));
        read.or(self.has(Hold::End(pipe, End::Write)))
    }

    /// Either side.
    fn has_pair(&self, pair: PairNumber) -> Result<(), BadRequest> {
        let screen = self.has(Hold::Pair(pair, Side::Screen));
        screen.or(self.has(Hold::Pair(pair, Side::Program)))
    }

    fn has_file_of(&self, owner: LockOwner) -> Result<(), BadRequest> {
        match owner {
            LockOwner::Program => Ok(()),
            LockOwner::Open(open) | LockOwner::Whole(open) => self.has(Hold::Open(open)),
        }
    }

    fn add(&mut self, hold: Hold) {
        let count = self.holds.entry(hold).or_default();
        *count = count.saturating_add(1);
    }

    fn add_all(&mut self, passed: &[Passed]) {
        let holds = passed.iter().flat_map(|passed| passed.0.holds());
        holds.for_each(|hold| self.add(hold));
        self.confined
            .iter_mut()
            .for_each(|files| files.received(passed));
    }

    fn forget_files(&mut self) {
        if let Some(files) = &mut self.confined {
            files.keep_held(&self.holds);
        }
    }

    fn add_connection(&mut self, connection: &Connection) {
        self.add(Hold::End(connection.receive, End::Read));
        self.add(Hold::End(connection.send, End::Write));
    }

    fn remove(&mut self, hold: Hold) -> Result<(), BadRequest> {
        let count = self.holds.get_mut(&hold).ok_or(BadRequest)?;
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.holds.remove(&hold);
        }
        Ok(())
    }

    /// What it was told of the pipe counts no more, and the group does not tell it more.
    pub(super) fn forget_pipe(&mut self, pipe: Pipe) {
        if let Some(asked) = &mut self.asked {
            let told = Touched::Pipe(pipe).among(&asked.answers);
            for source in told.map(|(source, _)| *source).collect::<Vec<_>>() {
                asked.answers.remove(&source);
                asked.changed.remove(&source);
            }
            asked.looked.retain(|(looked, _), _| *looked != pipe);
        }
    }

    /// A process that let go of an open file asks again if it gets it back ([`Member::release_open`]).
    fn forget_flags(&mut self, released: Hold) {
        if let (Hold::Open(open), Some(asked)) = (released, &mut self.asked) {
            let told = Touched::Flags(open).among(&asked.answers);
            let told: Vec<Source> = told.map(|(source, _)| *source).collect();
            for source in told {
                asked.answers.remove(&source);
            }
        }
    }

    /// All or nothing.
    fn remove_all(&mut self, holds: &[Hold]) -> Result<(), BadRequest> {
        for (done, hold) in holds.iter().enumerate() {
            if let Err(e) = self.remove(*hold) {
                holds.iter().take(done).for_each(|hold| self.add(*hold));
                return Err(e);
            }
        }
        Ok(())
    }

    /// Abstract names are different ones in each namespace for the network.
    fn address(&self, address: Address) -> Result<Address, BadRequest> {
        let Address::Name(mut name) = address else {
            return Ok(address);
        };
        if name.len() > MAX_ADDRESS {
            return Err(BadRequest);
        }
        if self.network != 0 {
            // Longer than any that a program can choose.
            name.resize(MAX_ADDRESS, 0);
            name.extend_from_slice(&self.network.to_le_bytes());
        }
        Ok(Address::Name(name))
    }

    /// Its program knows from an answer whether `source` is ready.
    fn told(&mut self, source: Source, ready: bool) {
        if let Some(asked) = &mut self.asked {
            asked.changed.remove(&source);
            if ready && source.stays_ready() {
                // Nothing about it can be new any more. There is another one for each change of a pipe, and kept they
                // would all be looked at with each change.
                asked.answers.remove(&source);
            } else {
                asked.answers.insert(source, ready);
            }
        }
    }

    fn may_ask(&self, source: Source) -> Result<(), BadRequest> {
        match source {
            Source::ListenerChanged(listener, _) if self.confined.is_some() => {
                self.has(Hold::Listener(listener))
            }
            Source::Unlocked(file, lock) if self.confined.is_some() => {
                self.has(Hold::Node(file))?;
                self.has_file_of(lock.owner)
            }
            Source::PipeReadable(pipe)
            | Source::PipeWritable(pipe)
            | Source::PipeChanged(pipe, ..) => self.has_pipe(pipe),
            Source::FlagsChanged(open, _) => self.has(Hold::Open(open)),
            Source::CounterChanged(counter, _) => self.has(Hold::Counter(counter)),
            Source::WatcherChanged(watcher, _) => self.has(Hold::Watcher(watcher)),
            Source::Unlocked(_, lock) => self.has_file_of(lock.owner),
            Source::PairReadable(pair, side)
            | Source::PairWritable(pair, side)
            | Source::PairChanged(pair, side, _) => self.has(Hold::Pair(pair, side)),
            // For another's errand it hears only that it has none.
            Source::ListenerChanged(..) | Source::Child(..) | Source::Answered(_) => Ok(()),
            Source::ConsoleInput | Source::NetChanged(..) | Source::Time(_) => Err(BadRequest),
        }
    }
}

/// What is different after the call, for those who wait. `None` if nothing is.
fn touches(call: &Call<'_>) -> Option<Touched> {
    match call {
        call if only_looks(call) => None,
        // What a program can wait for is not in these.
        Call::Open { .. }
        | Call::WriteFile { .. }
        | Call::SetSize { .. }
        | Call::Create { .. }
        | Call::CreateLink { .. }
        | Call::AddName { .. }
        | Call::Remove { .. }
        | Call::Rename { .. }
        | Call::SetPermissions { .. }
        | Call::SetModified { .. }
        | Call::ReadNext { .. }
        | Call::WriteNext { .. }
        | Call::MoveOn { .. }
        | Call::MoveBack { .. }
        | Call::Append { .. }
        | Call::Sync
        | Call::CreateMemory { .. }
        | Call::AddSeals { .. }
        | Call::SetTerminal { .. }
        | Call::Introduce { .. }
        | Call::NextLetter
        // Nobody can have asked about what is new, and one who holds more waits for the same.
        | Call::CreatePipe { .. }
        | Call::CreateCounter { .. }
        | Call::CreateWatcher
        | Call::OpenCard
        | Call::CreateBlob { .. }
        | Call::ImportBlob { .. }
        | Call::CloseBlob { .. }
        // Its fence is new, and what the card has done is noted when the host says so.
        | Call::Submit { .. }
        | Call::Hold(_)
        | Call::Release(Hold::Node(_)) => None,
        Call::SetOpenState { open, .. } => Some(Touched::Flags(*open)),
        Call::ReadPipe { pipe, .. } | Call::Took { pipe, .. } => Some(Touched::Pipe(*pipe)),
        // Who sends files does not hold them any more.
        Call::WritePipe { pipe, passed, .. } if passed.is_empty() => Some(Touched::Pipe(*pipe)),
        Call::Add { counter, .. }
        | Call::Take { counter, .. }
        | Call::SetTimer { counter, .. }
        | Call::TakeRings { counter, .. }
        | Call::Release(Hold::Counter(counter)) => Some(Touched::Counter(*counter)),
        // Files that were on their way in it are released by a program, one after the other.
        Call::Release(Hold::End(pipe, _)) => Some(Touched::Pipe(*pipe)),
        // Also a lock that lets go of a part.
        Call::Release(Hold::Open(_)) | Call::Lock { .. } | Call::Unlock { .. } => {
            Some(Touched::Files)
        }
        // Those that make an event for a watcher count after they have.
        _ => Some(Touched::Anything),
    }
}

/// Whether `source`, which the group knows about, is ready for the program `pid`.
fn is_ready(
    files: &mut impl HasOpenFiles,
    pipes: &mut PipeTable,
    (programs, errands): (&ProgramTable, &Errands),
    pid: u32,
    source: Source,
) -> bool {
    match source {
        Source::Child(which, events) => programs.can_reap(pid, which, events),
        Source::Unlocked(file, lock) => files.open_files().locks.find(pid, file, lock).is_none(),
        Source::Answered(id) => errands.is_done(pid, id),
        Source::WatcherChanged(watcher, seen) => {
            files.open_files().watcher(watcher).changes != seen
        }
        Source::FlagsChanged(open, seen) => files.open_files().state(open).flags != seen,
        source => pipes.is_ready(source),
    }
}

/// Whether nothing that a program can wait for is different after the call, for the program itself either.
pub(super) fn only_looks(call: &Call<'_>) -> bool {
    matches!(
        call,
        Call::Root
            | Call::Lookup { .. }
            | Call::Metadata { .. }
            | Call::List { .. }
            | Call::ReadFile { .. }
            | Call::ReadLink { .. }
            | Call::OpenState { .. }
            | Call::FindLock { .. }
            | Call::Space
            | Call::PipeState { .. }
            | Call::Look(..)
            | Call::Peek { .. }
            | Call::Counter { .. }
            | Call::Listener { .. }
            | Call::Pair { .. }
            | Call::PairOf { .. }
            | Call::HasPair { .. }
            | Call::Watcher { .. }
            | Call::Session { .. }
            | Call::Parent
            | Call::Group { .. }
            | Call::Known { .. }
            | Call::NewNumbers
            | Call::ThreadsEnded { .. }
            | Call::Seals { .. }
            | Call::Terminal
            | Call::Capset { .. }
            | Call::Blob { .. }
            | Call::AreReady { .. }
            | Call::WakeMe
            | Call::News
    )
}

/// How much to read for a program that wants `len` bytes.
fn piece(len: u64) -> Vec<u8> {
    alloc::vec![0; len.min(MAX_PIECE as u64) as usize]
}

/// The bytes that were read.
fn put_read(read: Result<usize, HostError>, buf: &[u8], out: &mut Vec<u8>) {
    read.map(|n| buf.get(..n).unwrap_or_default()).put(out);
}

impl<F: HasOpenFiles, M: Memory> Group<F, M> {
    /// With one program, `pid`, in the process 0. All programs are `user`'s.
    pub fn new(files: F, pid: u32, user: u32) -> Group<F, M> {
        Group {
            files,
            memories: Memories::default(),
            folders: Folders::new(user),
            pipes: PipeTable::default(),
            cards: AllCards::default(),
            sent: Sent::default(),
            programs: ProgramTable::new(pid, user),
            errands: Errands::default(),
            terminal: Terminal::default(),
            places: [(pid, 0)].into(),
            processes: [(0, Process::default())].into(),
            next_process: 1,
            capabilities: usize::MAX,
            touched: Vec::new(),
            servers: Servers::default(),
            direct: BTreeMap::new(),
        }
    }

    /// How many capabilities the host can have for processes and files in memory. Programs that want more are refused.
    /// Without this there is no limit.
    pub fn set_capabilities(&mut self, most: usize) {
        self.capabilities = most;
    }

    /// What gives the time for changes in folders in memory, in nanoseconds since 1970.
    pub fn set_clock(&mut self, clock: fn() -> u64) {
        self.folders.set_clock(clock);
    }

    /// A link in `/run` that programs find there from the start, to something in the host's files.
    pub fn link_from_run(&mut self, name: &[u8], target: &[u8]) {
        self.folders.link_from_run(name, target);
    }

    /// A folder that programs find in one in `/run` from the start.
    pub fn folder_in_run(&mut self, outer: &[u8], name: &[u8]) {
        self.folders.folder_in_run(outer, name);
    }

    /// The files in memory, which know how much room there is.
    pub(super) fn memories(&mut self) -> &mut Memories<M> {
        let taken = self.processes.len().saturating_mul(CAPABILITIES);
        let left = self.capabilities.saturating_sub(taken);
        let left = left.saturating_sub(FOR_PROCESSES);
        self.memories.set_most(left / CAPABILITIES);
        &mut self.memories
    }

    fn has_room_for_process(&self) -> bool {
        let processes = self.processes.len();
        let taken = processes.saturating_add(self.memories.pieces());
        processes < MAX_PROCESSES && taken < self.capabilities / CAPABILITIES
    }

    pub fn files(&mut self) -> &mut F {
        &mut self.files
    }

    /// Answer the calls that a [`Member`](super::Member) in `process` sent together.
    pub fn call(&mut self, process: u32, request: &[u8]) -> Result<Vec<u8>, BadRequest> {
        let mut rest = request;
        let mut answer = Vec::new();
        // The ends that it used, or looks at now.
        let mut used = Vec::new();
        // The open files that it told something of.
        let mut told = Vec::new();
        // The pipes that it reads now, and those of which it had read what it got ahead.
        let (mut reads, mut took) = (BTreeSet::new(), BTreeSet::new());
        while !rest.is_empty() {
            let pid = u32::take(&mut rest).ok_or(BadRequest)?;
            let call = Call::take(&mut rest).ok_or(BadRequest)?;
            if self.places.get(&pid) != Some(&process) {
                return Err(BadRequest);
            }
            // Another program has the process now, and what the last one was told is not for it.
            let of_another = |asked: &mut Asked| asked.pid != pid;
            self.process(process).asked.take_if(of_another);
            self.touched.extend(touches(&call));
            self.close_direct_of(process, &call);
            let mut written = None;
            match call {
                Call::ReadPipe { pipe, .. } => {
                    reads.insert((pipe, End::Read));
                }
                Call::Took { pipe, .. } => {
                    took.insert((pipe, End::Read));
                }
                Call::WritePipe { pipe, .. } => {
                    used.push((pipe, End::Write));
                    written = Some(pipe);
                }
                Call::Happened(FileEvent::Open { open, .. }) => told.push(open),
                // It looks at these again and again, and they seldom change.
                Call::Look(ref ends, ..) => {
                    used.extend(ends.iter().filter(|(_, end)| *end == End::Write));
                }
                _ => {}
            }
            self.answer(process, pid, call, &mut answer)?;
            if let Some(pipe) = written {
                self.offer_direct(pipe, process);
            }
            self.deliver_signals(pid);
            if self.files.open_files().watches.take_news() {
                self.touched.push(Touched::Anything);
            }
        }
        self.find_news();
        // What is different from what the process was told since it asked to be woken, and for
        // [`Member::set_watched`](super::Member::set_watched).
        let watched = self.watched();
        let opens = self.files.open_files();
        let wanted = told.iter().map(|open| (*open, opens.wanted_of(*open)));
        let wanted = match watched {
            0 => Vec::new(),
            _ => wanted.collect(),
        };
        let news = self.processes.get_mut(&process).and_then(|process| {
            process.has_news = false;
            process
                .asked
                .take_if(|asked| asked.answers.len() > MAX_ANSWERS);
            let asked = process.asked.as_mut()?;
            asked.woken = false;
            let changed = core::mem::take(&mut asked.changed).into_iter();
            let changed = changed.filter_map(|source| {
                let ready = *asked.answers.get(&source)?;
                if ready && source.stays_ready() {
                    // Nothing about it can be new any more.
                    asked.answers.remove(&source);
                }
                Some((source, ready))
            });
            Some(changed.collect::<Vec<_>>())
        });
        let changed = news
            .iter()
            .flatten()
            .filter_map(|(source, _)| match source {
                Source::PipeChanged(pipe, end, _) => Some((*pipe, *end)),
                _ => None,
            });
        // It waited to read these.
        let arrived = news.iter().flatten().filter_map(|told| match told {
            (Source::PipeReadable(pipe), true) => Some((*pipe, End::Read)),
            _ => None,
        });
        // And the next bytes of these.
        reads.extend(arrived);
        let mut states = self.states(process, changed.chain(used).collect(), &reads);
        reads.append(&mut took);
        let most = MAX_LONG.saturating_sub(answer.len()).min(MAX_READ_AHEAD);
        let ahead = self.ahead(process, &mut states, &reads, most);
        let own = self.processes.get_mut(&process);
        let direct = own.map_or_else(Vec::new, |own| core::mem::take(&mut own.offered));
        let news = AnswerEnd {
            changed: news,
            states,
            ahead,
            direct,
            watched,
            wanted,
        };
        news.put(&mut answer);
        Ok(answer)
    }

    /// For [`AnswerEnd::states`]: those of `ends` that the process looked at, and those that it reads next.
    fn states(
        &mut self,
        process: u32,
        ends: BTreeSet<(Pipe, End)>,
        reads: &BTreeSet<(Pipe, End)>,
    ) -> Vec<((Pipe, End), PipeState)> {
        let Some(own) = self.processes.get_mut(&process) else {
            return Vec::new();
        };
        let mut states = Vec::new();
        for (pipe, end) in ends.union(reads).copied() {
            let held = own.holds.get(&Hold::End(pipe, end)).copied();
            let Some(asked) = own.asked.as_mut() else {
                break;
            };
            match asked.looked.get_mut(&(pipe, end)) {
                _ if held.is_some() && reads.contains(&(pipe, end)) => {}
                Some(left) if *left > 0 && held.is_some() => *left = left.saturating_sub(1),
                Some(_) => {
                    asked.looked.remove(&(pipe, end));
                    continue;
                }
                None => continue,
            }
            let state = self.pipes.state(pipe);
            // Another process could do the same with it, and that is no change for this end.
            let held = held.unwrap_or(0);
            let is_shared = match end {
                End::Read => state.next.is_some() && !self.pipes.is_read_only_by(pipe, held),
                End::Write => !self.pipes.is_written_only_by(pipe, held),
            };
            if is_shared {
                continue;
            }
            own.told(Source::PipeChanged(pipe, end, state.changes(end)), false);
            states.push(((pipe, end), state));
        }
        states
    }

    /// For [`AnswerEnd::ahead`]: a process that waits for a pipe reads it next. The bytes need no room in the pipe any more,
    /// so no writer can tell that the process says only later what it took. Only itself could, if it writes there too:
    /// `epoll` tells of every change.
    ///
    /// Of the pipes in `reads`, which it reads now, it gets the first bytes, `most` in all. Of others either everything or nothing.
    fn ahead(
        &mut self,
        process: u32,
        states: &mut [((Pipe, End), PipeState)],
        reads: &BTreeSet<(Pipe, End)>,
        most: usize,
    ) -> Vec<(Pipe, Vec<u8>)> {
        let own = self.processes.get(&process);
        let (mut room, mut read_room) = (MAX_AHEAD, most);
        let mut ahead = Vec::new();
        let to_read = states.iter_mut().filter(|((_, end), _)| *end == End::Read);
        for ((pipe, _), state) in to_read {
            // No other process reads those.
            let writes = own.is_none_or(|own| own.has(Hold::End(*pipe, End::Write)).is_ok());
            let room = match reads.contains(&(*pipe, End::Read)) {
                true => &mut read_room,
                false if state.bytes <= room => &mut room,
                false => continue,
            };
            if writes {
                continue;
            }
            if let Some(data) = self.pipes.send_ahead(*pipe, *room) {
                *room = room.saturating_sub(data.len());
                state.room = self.pipes.state(*pipe).room;
                // Who waits for room in it has some now.
                self.touched.push(Touched::Pipe(*pipe));
                ahead.push((*pipe, data));
            }
        }
        ahead
    }

    /// Look again at what the processes were told, as far as it was touched.
    fn find_news(&mut self) {
        let touched = core::mem::take(&mut self.touched);
        self.compare(touched);
        // Otherwise a program can sleep for ever.
        debug_assert_eq!(
            self.compare([Touched::Anything].into()),
            0,
            "`touches` forgot something"
        );
    }

    /// Returns how much is new.
    fn compare(&mut self, mut touched: Vec<Touched>) -> usize {
        let mut found = 0usize;
        if touched.contains(&Touched::Anything) {
            touched = [Touched::Anything].into();
        }
        for process in self.processes.values_mut() {
            let Some(asked) = &process.asked else {
                continue;
            };
            let told = touched.iter().flat_map(|t| t.among(&asked.answers));
            let (files, pipes) = (&mut self.files, &mut self.pipes);
            let known = (&self.programs, &self.errands);
            let different = told.filter_map(|(source, told)| {
                if let Err(e) = process.may_ask(*source) {
                    return Some(Err(e));
                }
                let ready = is_ready(files, pipes, known, asked.pid, *source);
                (ready != *told).then_some(Ok((*source, ready)))
            });
            let different: Result<Vec<_>, _> = different.collect();
            let (Ok(different), Some(asked)) = (different, &mut process.asked) else {
                // What it does not hold any more can be gone. It has to ask for everything again.
                process.asked = None;
                process.has_news = true;
                found = found.saturating_add(1);
                continue;
            };
            found = found.saturating_add(different.len());
            for (source, ready) in different {
                asked.answers.insert(source, ready);
                asked.changed.insert(source);
                // Nobody sleeps until something is not ready any more.
                if ready && !asked.woken {
                    (asked.woken, process.has_news) = (true, true);
                }
            }
        }
        found
    }

    /// The processes that slept until now, because something that they wait for has changed since they looked.
    pub fn woken(&mut self) -> Vec<u32> {
        self.find_news();
        let processes = self.processes.iter_mut();
        processes
            .filter_map(|(number, process)| {
                core::mem::take(&mut process.has_news).then_some(*number)
            })
            .collect()
    }

    /// Whether this process waits to be woken.
    pub fn sleeps(&self, process: u32) -> bool {
        let process = self.processes.get(&process);
        let asked = process.and_then(|process| process.asked.as_ref());
        asked.is_some_and(|asked| !asked.woken)
    }

    /// Another number when programs can want to hear more of files than before, and 0 while none watches any. A process
    /// that has asked nothing since then does not know it, and needs
    /// [`Member::set_watched`](super::Member::set_watched).
    pub fn watched(&mut self) -> u64 {
        self.files.open_files().watches.wanted()
    }

    /// The processes with a program that got a signal from another one since the last call. They may be
    /// running, so the host has to interrupt them. A process can be there twice.
    pub fn signalled(&mut self) -> Vec<u32> {
        let programs = self.programs.signalled().into_iter();
        programs
            .filter_map(|pid| self.places.get(&pid).copied())
            .collect()
    }

    /// How much the group looks at for `process` when everything is touched.
    #[cfg(test)]
    pub fn told_to(&self, process: u32) -> usize {
        let process = self.processes.get(&process);
        let asked = process.and_then(|process| process.asked.as_ref());
        asked.map_or(0, |asked| asked.answers.len())
    }

    /// How many programs run.
    #[cfg(test)]
    pub fn places(&self) -> usize {
        self.places.len()
    }

    #[cfg(test)]
    pub fn pipes_are_empty(&self) -> bool {
        self.pipes.is_empty()
    }

    #[cfg(test)]
    pub fn errands_are_empty(&self) -> bool {
        self.errands.is_empty()
    }

    #[cfg(test)]
    pub fn memories_are_empty(&mut self) -> bool {
        let (folders, memories) = (&mut self.folders, &mut self.memories);
        Tree { folders, memories }.is_new()
    }

    /// Whether `maker` made the process `new`, which may not have started: [`Call::Fork`] and [`Call::MoveOut`]
    /// make the number first. Only `maker` may get the way for `new` to ask, or it could ask as another's child.
    pub fn has_made(&self, maker: u32, new: u32) -> bool {
        let new = self.processes.get(&new);
        new.is_some_and(|new| new.maker == Some(maker))
    }

    /// A new number for a socket of the network that `process` puts on its way to another program, held once. The host keeps
    /// it until it is received or [`Group::sent_gone`] tells the number. `None` if there are too many, or for a confined
    /// process: whoever gets it could not know that it leads to the network.
    pub fn new_sent(&mut self, process: u32) -> Option<SentSocket> {
        let own = self.processes.get_mut(&process)?;
        if own.confined.is_some() {
            return None;
        }
        let sent = self.sent.add()?;
        own.add(Hold::Sent(sent));
        Some(sent)
    }

    /// Whether `process` may have it: it holds one that came to it. Not if it is confined or in another namespace for the
    /// network: it could have sent the socket itself before it gave the network up.
    pub fn has_sent(&self, process: u32, sent: SentSocket) -> bool {
        self.processes.get(&process).is_some_and(|own| {
            own.confined.is_none() && own.network == 0 && own.has(Hold::Sent(sent)).is_ok()
        })
    }

    /// Those that nobody holds any more, since the last call.
    pub fn sent_gone(&mut self) -> Vec<SentSocket> {
        core::mem::take(&mut self.sent.gone)
    }

    /// How many different things the process holds.
    pub fn holds(&self, process: u32) -> usize {
        let process = self.processes.get(&process);
        process.map_or(0, |process| process.holds.len())
    }

    /// Memory of `file`, which is a file in memory that `process` holds, for pages that the program maps:
    /// `len` bytes from `at`. Returns where in the file that memory starts, how long it is, and the memory. If
    /// it ends too early, ask for the rest.
    pub fn map_memory(
        &mut self,
        process: u32,
        file: Node,
        at: u64,
        len: u64,
        writable: bool,
    ) -> Result<(u64, u64, &mut M), HostError> {
        let own = self.processes.get(&process);
        let own = own.filter(|own| own.has(Hold::Node(file)).is_ok());
        let confined = &own.ok_or(HostError::NotFound)?.confined;
        if confined
            .as_ref()
            .is_some_and(|files| !files.may_map(file, writable))
        {
            return Err(HostError::Denied);
        }
        self.memories().map(file, at, len, writable)
    }

    /// Answer a call about a file or folder in memory. Returns all others.
    fn answer_memory<'a>(
        &mut self,
        process: u32,
        call: Call<'a>,
        out: &mut Vec<u8>,
    ) -> Result<Option<Call<'a>>, BadRequest> {
        self.memories();
        let own = self.processes.entry(process).or_default();
        let root = self.files.root();
        let positions = self.files.open_files();
        let (folders, memories) = (&mut self.folders, &mut self.memories);
        let mut tree = Tree { folders, memories };
        match call {
            Call::CreateMemory {
                permissions,
                seals,
                now,
            } => {
                let node = tree.memories.create(Some(process), permissions, seals, now);
                own.add(Hold::Node(node));
                own.confined.iter_mut().for_each(|files| files.made(node));
                Ok::<_, HostError>(node).put(out);
            }
            Call::Seals { file } => tree.memories.seals(file).put(out),
            Call::AddSeals { file, seals } => tree.memories.add_seals(file, seals).put(out),
            Call::Hold(hold @ Hold::Node(node)) if is_in_memory(node) => {
                tree.hold(node);
                own.add(hold);
            }
            Call::Metadata { node } if is_in_memory(node) => tree.metadata(node).put(out),
            Call::ReadFile { file, offset, len } if is_in_memory(file) => {
                let mut buf = piece(len);
                put_read(tree.read(file, offset, &mut buf), &buf, out);
            }
            Call::WriteFile { file, offset, data } if is_in_memory(file) => {
                tree.write(file, offset, data).put(out);
            }
            Call::SetSize { file, size } if is_in_memory(file) => {
                tree.set_size(file, size).put(out);
            }
            Call::SetPermissions { node, permissions } if is_in_memory(node) => {
                tree.set_permissions(node, permissions).put(out);
            }
            Call::SetModified { node, time } if is_in_memory(node) => {
                tree.set_modified(node, time).put(out);
            }
            Call::ReadNext { open, file, len } if is_in_memory(file) => {
                own.has(Hold::Open(open))?;
                let mut buf = piece(len);
                let position = &mut positions.state(open).position;
                let read = tree.read(file, *position, &mut buf);
                *position = position.saturating_add(read.unwrap_or(0) as u64);
                put_read(read, &buf, out);
            }
            Call::WriteNext { open, file, data } if is_in_memory(file) => {
                own.has(Hold::Open(open))?;
                let position = &mut positions.state(open).position;
                let written = tree.write(file, *position, data);
                *position = position.saturating_add(written.unwrap_or(0) as u64);
                written.put(out);
            }
            Call::Append { file, data } if is_in_memory(file) => {
                let end = tree.memories.metadata(file).map(|metadata| metadata.size);
                let written = end.and_then(|end| {
                    let n = tree.write(file, end, data)?;
                    Ok((n, end.saturating_add(n as u64)))
                });
                written.put(out);
            }
            Call::Lookup { folder, name } => {
                let found = match folders::enter(root, folder, name) {
                    Some(node) if tree.folders.has(node) => {
                        tree.metadata(node).map(|metadata| (node, metadata))
                    }
                    _ if is_in_memory(folder) => tree.lookup(folder, name),
                    _ => return Ok(Some(call)),
                };
                found.put(out);
            }
            Call::List { folder } if is_in_memory(folder) => tree.list(folder).put(out),
            Call::ReadLink { link } if is_in_memory(link) => tree.read_link(link).put(out),
            Call::Create {
                folder,
                name,
                kind,
                permissions,
            } if is_in_memory(folder) => {
                let made = tree.create(process, folder, name, kind, permissions);
                made.put(out);
            }
            Call::CreateLink {
                folder,
                name,
                target,
            } if is_in_memory(folder) => tree.create_link(folder, name, target).put(out),
            Call::Remove { folder, name } if is_in_memory(folder) => {
                tree.remove(folder, name).put(out);
            }
            Call::AddName { file, folder, name } if is_in_memory(file) && is_in_memory(folder) => {
                tree.add_name(file, folder, name).put(out);
            }
            Call::Rename {
                folder,
                name,
                to,
                new,
            } if is_in_memory(folder) && is_in_memory(to) => {
                tree.rename(folder, name, to, new).put(out);
            }
            // From memory to a disk, or the other way.
            Call::AddName {
                file: from,
                folder: to,
                ..
            }
            | Call::Rename {
                folder: from, to, ..
            } if is_in_memory(from) || is_in_memory(to) => {
                Err::<(), _>(HostError::OtherPlace).put(out);
            }
            call => return Ok(Some(call)),
        }
        Ok(None)
    }

    /// Answer a call about `/proc`. Returns all others.
    fn answer_system<'a>(
        &mut self,
        process: u32,
        pid: u32,
        call: Call<'a>,
        out: &mut Vec<u8>,
    ) -> Result<Option<Call<'a>>, BadRequest> {
        let programs = &self.programs;
        match call {
            Call::Lookup { folder, name } => {
                let found = if is_system(folder) {
                    system_files::lookup(programs, pid, folder, name)
                } else if let Some(node) = system_files::enter(self.files.root(), folder, name) {
                    Ok(node)
                } else {
                    return Ok(Some(call));
                };
                found
                    .and_then(|node| Ok((node, system_files::metadata(programs, node)?)))
                    .put(out);
            }
            Call::List { folder } if is_system(folder) => {
                system_files::list(programs, folder).put(out);
            }
            Call::List { folder } if folder == self.files.root() => {
                let mut list = self.files.list(folder);
                if let Ok(entries) = &mut list {
                    super::add_entries(folder, folder, entries);
                }
                list.put(out);
            }
            Call::Metadata { node } if is_system(node) => {
                system_files::metadata(programs, node).put(out);
            }
            Call::ReadLink { link } if is_system(link) => {
                system_files::read_link(programs, pid, link).put(out);
            }
            Call::Hold(hold @ Hold::Node(node)) if is_system(node) => {
                self.process(process).add(hold);
            }
            // The library of the program that reads knows what is in them.
            Call::ReadFile { file: node, .. }
            | Call::ReadNext { file: node, .. }
            | Call::WriteFile { file: node, .. }
            | Call::WriteNext { file: node, .. }
            | Call::Append { file: node, .. }
            | Call::SetSize { file: node, .. }
            | Call::SetPermissions { node, .. }
            | Call::SetModified { node, .. }
            | Call::Create { folder: node, .. }
            | Call::CreateLink { folder: node, .. }
            | Call::Remove { folder: node, .. }
            | Call::AddName { file: node, .. }
            | Call::AddName { folder: node, .. }
            | Call::Rename { folder: node, .. }
            | Call::Rename { to: node, .. }
                if is_system(node) =>
            {
                Err::<(), _>(HostError::Denied).put(out);
            }
            call => return Ok(Some(call)),
        }
        Ok(None)
    }

    fn process(&mut self, process: u32) -> &mut Process {
        self.processes.entry(process).or_default()
    }

    fn answer(
        &mut self,
        process: u32,
        pid: u32,
        call: Call<'_>,
        out: &mut Vec<u8>,
    ) -> Result<(), BadRequest> {
        // First, so that nothing is answered before it is allowed.
        let Some(call) = self.answer_confined(process, pid, call, out)? else {
            return Ok(());
        };
        let Some(call) = self.answer_memory(process, call, out)? else {
            return Ok(());
        };
        let Some(call) = self.answer_system(process, pid, call, out)? else {
            return Ok(());
        };
        let own = self.processes.entry(process).or_default();
        let files = &mut self.files;
        let pipes = &mut self.pipes;
        match call {
            // Answered above.
            Call::CreateMemory { .. } | Call::Seals { .. } | Call::AddSeals { .. } => {}
            Call::Root => files.root().put(out),
            Call::Lookup { folder, name } => files.lookup(folder, name).put(out),
            Call::Metadata { node } => files.metadata(node).put(out),
            Call::List { folder } => files.list(folder).put(out),
            Call::ReadFile { file, offset, len } => {
                let mut buf = piece(len);
                put_read(files.read_file(file, offset, &mut buf), &buf, out);
            }
            Call::WriteFile { file, offset, data } => {
                files.write_file(file, offset, data).put(out);
            }
            Call::SetSize { file, size } => files.set_size(file, size).put(out),
            Call::ReadLink { link } => files.read_link(link).put(out),
            Call::Create {
                folder,
                name,
                kind,
                permissions,
            } => files.create(folder, name, kind, permissions).put(out),
            Call::CreateLink {
                folder,
                name,
                target,
            } => files.create_link(folder, name, target).put(out),
            Call::AddName { file, folder, name } => files.add_name(file, folder, name).put(out),
            Call::Remove { folder, name } => files.remove(folder, name).put(out),
            Call::Rename {
                folder,
                name,
                to,
                new,
            } => files.rename(folder, name, to, new).put(out),
            Call::SetPermissions { node, permissions } => {
                files.set_permissions(node, permissions).put(out);
            }
            Call::SetModified { node, time } => files.set_modified(node, time).put(out),
            Call::Hold(hold) => {
                // Any file may be held, and only what the program has already of the others. On Linux it can open the other
                // end of a pipe by the number of its descriptor.
                match hold {
                    Hold::Node(_) => {}
                    Hold::End(pipe, _) if own.confined.is_none() => own.has_pipe(pipe)?,
                    _ => own.has(hold)?,
                }
                match hold {
                    Hold::Node(node) => files.hold(node),
                    Hold::Open(open) => files.hold_open(open),
                    Hold::End(pipe, end) => pipes.hold(pipe, end),
                    Hold::Listener(listener) => pipes.hold_listener(listener),
                    Hold::Counter(counter) => pipes.hold_counter(counter),
                    Hold::Pair(pair, side) => pipes.hold_pair(pair, side),
                    Hold::Watcher(watcher) => files.open_files().hold_watcher(watcher),
                    Hold::Card(card) => self.cards.hold(card),
                    Hold::Sent(sent) => self.sent.hold(sent),
                }
                own.add(hold);
            }
            Call::Release(hold) => {
                own.remove(hold)?;
                own.forget_flags(hold);
                own.forget_files();
                self.release(hold);
            }
            Call::Open { flags, file } => {
                let open = files.open(flags, file);
                own.add(Hold::Open(open));
                open.put(out);
            }
            Call::OpenState { open } => {
                own.has(Hold::Open(open))?;
                let state = files.open_state(open);
                let alone = own.alone(open, files.open_files());
                (state, alone).put(out);
                own.told(Source::FlagsChanged(open, state.flags), false);
            }
            Call::SetOpenState { open, state } => {
                own.has(Hold::Open(open))?;
                files.set_open_state(open, state);
            }
            Call::MoveOn { open, len, size } => {
                own.has(Hold::Open(open))?;
                let mut state = files.open_state(open);
                let alone = own.alone(open, files.open_files());
                (state, alone).put(out);
                state.position = moved_on(state.position, len, size);
                files.set_open_state(open, state);
            }
            Call::MoveBack { open, from, to } => {
                own.has(Hold::Open(open))?;
                let mut state = files.open_state(open);
                if state.position == from {
                    state.position = to;
                    files.set_open_state(open, state);
                }
            }
            Call::ReadNext { open, file, len } => {
                own.has(Hold::Open(open))?;
                let mut buf = piece(len);
                put_read(files.read_next(open, file, &mut buf), &buf, out);
            }
            Call::WriteNext { open, file, data } => {
                own.has(Hold::Open(open))?;
                files.write_next(open, file, data).put(out);
            }
            Call::Append { file, data } => files.append(file, data).put(out),
            Call::Lock { file, lock } => {
                own.has_file_of(lock.owner)?;
                files.open_files().locks.lock(pid, file, lock).put(out);
            }
            Call::Unlock {
                file,
                owner,
                start,
                end,
            } => files
                .open_files()
                .locks
                .unlock(pid, file, owner, start, end),
            Call::FindLock { file, lock } => {
                files.open_files().locks.find(pid, file, lock).put(out);
            }
            Call::Sync => files.sync().put(out),
            Call::Space => files.space().put(out),

            Call::CreatePipe { flow } => {
                let pipe = pipes.create(flow);
                if let Ok(pipe) = pipe {
                    own.add(Hold::End(pipe, End::Read));
                    own.add(Hold::End(pipe, End::Write));
                }
                pipe.put(out);
            }
            Call::PipeState { pipe } => {
                own.has_pipe(pipe)?;
                pipes.state(pipe).put(out);
            }
            Call::Look(ends, counters, listeners) => {
                // Whoever sees a count knows that it is still the same.
                ends.len().put(out);
                for (pipe, end) in ends {
                    own.has_pipe(pipe)?;
                    let state = pipes.state(pipe);
                    state.put(out);
                    own.told(Source::PipeChanged(pipe, end, state.changes(end)), false);
                    if let Some(asked) = &mut own.asked {
                        asked.looked.insert((pipe, end), UNASKED);
                    }
                }
                counters.len().put(out);
                for counter in counters {
                    own.has(Hold::Counter(counter))?;
                    let state = pipes.counter(counter);
                    state.put(out);
                    own.told(Source::CounterChanged(counter, state.changes), false);
                }
                listeners.len().put(out);
                for listener in listeners {
                    let state = pipes.listener(listener);
                    let source = Source::ListenerChanged(listener, state.changes);
                    own.may_ask(source)?;
                    state.put(out);
                    own.told(source, false);
                }
            }
            Call::ReadPipe { pipe, len } => {
                own.has(Hold::End(pipe, End::Read))?;
                let mut buf = piece(len);
                let received = pipes.read(pipe, &mut buf);
                if matches!(received, Ok(None)) {
                    own.told(Source::PipeReadable(pipe), false);
                }
                let received = received.map(|received| {
                    let received = received?;
                    own.add_all(&received.passed);
                    let data = buf.get(..received.bytes).unwrap_or_default();
                    let rest = (received.from, received.rest);
                    Some((data, received.passed, rest, (received.end, received.named)))
                });
                received.put(out);
            }
            Call::Took { pipe, len } => {
                own.has(Hold::End(pipe, End::Read))?;
                if pipes.has_messages(pipe) {
                    return Err(BadRequest);
                }
                let mut buf = piece(len.min(MAX_READ_AHEAD as u64));
                // No runtime says this when there is something else than bytes.
                if let Ok(Some(received)) = pipes.read(pipe, &mut buf) {
                    own.add_all(&received.passed);
                }
            }
            Call::WritePipe {
                pipe,
                data,
                mut passed,
            } => {
                own.has(Hold::End(pipe, End::Write))?;
                let allowed = if pipes.has_messages(pipe) {
                    0..=MAX_MESSAGE
                } else {
                    1..=usize::MAX
                };
                if !allowed.contains(&data.len()) {
                    return Err(BadRequest);
                }
                let holds: Vec<Hold> = passed.iter().flat_map(|passed| passed.0.holds()).collect();
                // The files belong to the pipe from now on.
                own.remove_all(&holds)?;
                let written = pipes.write_as(pid, pipe, data, &mut passed);
                if !matches!(written, Ok(Some(_))) {
                    holds.into_iter().for_each(|hold| own.add(hold));
                }
                own.forget_files();
                written.put(out);
            }
            Call::Peek { pipe, len } => {
                own.has_pipe(pipe)?;
                let mut buf = piece(len);
                let n = pipes.peek(pipe, &mut buf);
                buf.get(..n).unwrap_or_default().put(out);
            }
            Call::Shut { pipe, end } => {
                own.has_pipe(pipe)?;
                pipes.shut(pipe, end);
            }
            Call::NameWriters { pipe, named } => {
                own.has(Hold::End(pipe, End::Read))?;
                pipes.name_writers(pipe, named);
            }
            Call::Lost => {
                let lost = pipes.lost();
                own.add_all(&lost);
                lost.put(out);
            }
            Call::CreateCounter { value } => {
                let counter = pipes.create_counter(value);
                counter.iter().for_each(|c| own.add(Hold::Counter(*c)));
                counter.put(out);
            }
            Call::Counter { counter } => {
                own.has(Hold::Counter(counter))?;
                pipes.counter(counter).put(out);
            }
            Call::Add { counter, value } => {
                own.has(Hold::Counter(counter))?;
                pipes.add(counter, value).put(out);
            }
            Call::Take { counter, one } => {
                own.has(Hold::Counter(counter))?;
                pipes.take(counter, one).put(out);
            }
            Call::SetTimer { counter, timer } => {
                own.has(Hold::Counter(counter))?;
                pipes.set_timer(counter, timer).put(out);
            }
            Call::TakeRings { counter, now } => {
                own.has(Hold::Counter(counter))?;
                pipes.take_rings(counter, now).put(out);
            }
            Call::OpenCard => {
                let card = self.cards.create();
                card.iter().for_each(|card| own.add(Hold::Card(*card)));
                card.put(out);
            }
            Call::Capset { card } => {
                own.has(Hold::Card(card))?;
                let capset = self.cards.capset(card);
                capset.as_deref().map_err(|e| *e).put(out);
            }
            Call::CreateBlob { card, size, reader } => {
                own.has(Hold::Card(card))?;
                let memories = &mut self.memories;
                let made = self
                    .cards
                    .create_blob(card, size, reader, process, memories);
                made.put(out);
            }
            Call::ImportBlob { card, file } => {
                own.has(Hold::Card(card))?;
                own.has(Hold::Node(file))?;
                let taken = self.cards.import_blob(card, file, &mut self.memories);
                taken.put(out);
            }
            Call::Blob { card, blob } => {
                own.has(Hold::Card(card))?;
                self.cards.blob(card, blob).put(out);
            }
            Call::CloseBlob { card, blob } => {
                own.has(Hold::Card(card))?;
                let closed = self.cards.close_blob(card, blob);
                closed.map(|node| self.release(Hold::Node(node))).put(out);
            }
            Call::Submit {
                card,
                timeline,
                commands,
                fence,
            } => {
                own.has(Hold::Card(card))?;
                let sent = self.cards.submit(card, timeline, commands, fence, pipes);
                if let Ok(Some(counter)) = sent {
                    own.add(Hold::Counter(counter));
                }
                sent.put(out);
                // It can have been done at once.
                self.look_at_cards();
            }
            Call::Bind { address, flow } => {
                if matches!(address, Address::Server(_)) {
                    return Err(BadRequest);
                }
                let listener = pipes.bind(own.address(address)?, flow);
                listener.iter().for_each(|l| own.add(Hold::Listener(*l)));
                listener.put(out);
            }
            Call::Listen {
                listener,
                backlog,
                peer,
            } => {
                own.has(Hold::Listener(listener))?;
                pipes.listen(listener, backlog, peer);
            }
            Call::StopListening { listener } => {
                own.has(Hold::Listener(listener))?;
                pipes.stop_listening(listener);
            }
            Call::Listener { listener } => pipes.listener(listener).put(out),
            Call::Connect {
                address,
                flow,
                from,
            } => {
                let connected = pipes.connect(&own.address(address)?, flow, from);
                if let Ok(Connect::Done(connection)) = &connected {
                    own.add_connection(connection);
                }
                connected.put(out);
            }
            Call::Accept { listener } => {
                own.has(Hold::Listener(listener))?;
                let connection = pipes.accept(listener);
                connection.iter().for_each(|c| own.add_connection(c));
                connection.put(out);
            }

            Call::CreatePair => {
                let pair = pipes.create_pair();
                pair.iter()
                    .for_each(|pair| own.add(Hold::Pair(*pair, Side::Screen)));
                pair.put(out);
            }
            Call::OpenPair { pair, unlock } => {
                let opened = pipes.open_pair(pair, unlock);
                opened
                    .map(|()| own.add(Hold::Pair(pair, Side::Program)))
                    .put(out);
            }
            Call::Pair { pair, side } => {
                own.has(Hold::Pair(pair, side))?;
                pipes.pair(pair, side).put(out);
            }
            Call::HasPair { pair } => pipes.has_pair(pair).put(out),
            Call::PairOf { session } => pipes.pair_of(session).put(out),
            Call::ReadPair { pair, side, len } => {
                own.has(Hold::Pair(pair, side))?;
                let mut buf = piece(len);
                let read = pipes.read_pair(pair, side, &mut buf);
                read.map(|n| n.map(|n| buf.get(..n).unwrap_or_default()))
                    .put(out);
            }
            Call::WritePair { pair, side, data } => {
                own.has(Hold::Pair(pair, side))?;
                pipes.write_pair(pair, side, data).put(out);
            }
            Call::ChangePair { pair, change } => {
                own.has_pair(pair)?;
                pipes.change_pair(pair, change);
            }
            Call::Session { of } => self.programs.session(pid, of).put(out),
            Call::NewSession => self.programs.new_session(pid).put(out),
            Call::EndWithParent { signal } => self.programs.end_with_parent(pid, signal),

            Call::Happened(event) => {
                if let FileEvent::Open { open, .. } = event {
                    own.has(Hold::Open(open))?;
                }
                files.open_files().happened(event);
            }
            Call::CreateWatcher => {
                let watcher = files.open_files().create_watcher();
                watcher.iter().for_each(|w| own.add(Hold::Watcher(*w)));
                watcher.put(out);
            }
            Call::Watch {
                watcher,
                node,
                events,
            } => {
                own.has(Hold::Watcher(watcher))?;
                files.open_files().watch(watcher, node, events).put(out);
            }
            Call::Unwatch { watcher, watch } => {
                own.has(Hold::Watcher(watcher))?;
                files.open_files().unwatch(watcher, watch).put(out);
            }
            Call::Watcher { watcher } => {
                own.has(Hold::Watcher(watcher))?;
                files.open_files().watcher(watcher).put(out);
            }
            Call::ReadEvents { watcher, len } => {
                own.has(Hold::Watcher(watcher))?;
                let room = len.min(MAX_PIECE as u64) as usize;
                let events = files.open_files().read_events(watcher, room);
                events.as_slice().put(out);
            }

            Call::Parent => self.programs.parent(pid).put(out),
            Call::Introduce { mut about } => {
                about.name.truncate(MAX_NAME);
                about.path.truncate(MAX_PATH);
                about.args.truncate(MAX_ARGUMENTS);
                self.programs.introduce(pid, about);
            }
            Call::Known { pid } => {
                let mut known = self.programs.known(pid);
                if let Some(known) = &mut known {
                    known.terminal = match pipes.pair_of(known.session) {
                        Some(pair) => pair_calls::device(pair, Side::Program).0 as u32,
                        None if self.programs.has_console(pid) => CONSOLE_DEVICE,
                        None => 0,
                    };
                }
                known.put(out);
            }
            Call::Group { pid: of } => self.programs.group(pid, of).put(out),
            Call::SetGroup { pid: of, group } => {
                self.programs.set_group(pid, of, group).put(out);
            }
            Call::Send { target, info } => self.programs.send(pid, target, info).put(out),
            Call::NextLetter => {
                let signal = self.programs.next_signal(pid);
                let signal = signal.map(|(thread, info)| Letter::Signal(thread, info));
                let letter = signal.or_else(|| {
                    let (id, errand) = self.errands.next(pid)?;
                    Some(Letter::Errand(id, errand))
                });
                letter.put(out);
            }
            Call::LetIn { who } => {
                let who = match who {
                    ANYONE | 0 => Some(who),
                    who => self.programs.named(pid, who),
                };
                let who = who.ok_or(HostError::NotFound);
                who.map(|who| self.errands.let_in(pid, who)).put(out);
            }
            Call::Ask { thread, of, errand } => {
                let programs = &mut self.programs;
                let asked = self.errands.ask(programs, (pid, thread), of, errand);
                asked.put(out);
            }
            Call::TakeAnswer { id } => self.errands.take(pid, id).put(out),
            Call::Answer { id, result } => self.errands.answer(pid, id, result),
            Call::Reap { which, events } => self.programs.reap(pid, which, events).put(out),
            Call::Stop { signal } => self.programs.stop(pid, signal).put(out),
            Call::Borrow { first } => {
                let child = self.programs.fork(pid, first);
                if let Ok(child) = child {
                    self.places.insert(child, process);
                }
                child.put(out);
            }
            Call::End { status } => self.end(pid, status),
            Call::Fork {
                holds,
                first,
                network,
                folder,
            } => {
                if !self.has_room_for_process() {
                    Err::<(u32, u32), _>(HostError::NoMemory).put(out);
                    return Ok(());
                }
                let child = match self.programs.fork(pid, first) {
                    Ok(child) => child,
                    Err(e) => {
                        Err::<(u32, u32), _>(e).put(out);
                        return Ok(());
                    }
                };
                let place = self.new_process(process, holds)?;
                self.places.insert(child, place);
                if network {
                    self.process(place).network = place;
                }
                if folder {
                    let own = self.process(process);
                    let shared = *own.folder.get_or_insert(process);
                    self.process(place).folder = Some(shared);
                }
                Ok((child, place)).put(out);
            }
            Call::SharersAreConfined => {
                let folder = self.process(process).folder;
                // One whose programs have all ended does nothing more, but its process is gone a moment later.
                let runs = |number| self.places.values().any(|place| *place == number);
                let mut others = self.processes.iter().filter(|(number, other)| {
                    folder.is_some()
                        && other.folder == folder
                        && **number != process
                        && runs(**number)
                });
                others.all(|(_, other)| other.confined.is_some()).put(out);
            }
            Call::UndoFork { child } => {
                let place = *self.places.get(&child).ok_or(BadRequest)?;
                if place == process || self.programs.parent(child) != pid {
                    return Err(BadRequest);
                }
                // Also those that it started and that borrow its process.
                for (pid, _) in self.places.extract_if(.., |_, other| *other == place) {
                    files.open_files().locks.release_program(pid);
                    self.errands.ended(pid);
                    self.programs.forget(pid);
                }
                let child = self.processes.remove(&place).unwrap_or_default();
                let (holds, own) = (child.holds, self.process(process));
                if let (Some(files), Some(more)) = (&mut own.confined, child.confined) {
                    files.take_back(more);
                }
                for (hold, count) in holds {
                    (0..count).for_each(|_| own.add(hold));
                }
            }
            Call::MoveOut { holds } => {
                if !self.has_room_for_process() {
                    Err::<u32, _>(HostError::NoMemory).put(out);
                    return Ok(());
                }
                let place = self.new_process(process, holds)?;
                self.places.insert(pid, place);
                Ok(place).put(out);
            }
            Call::NewNumbers => self.programs.new_threads(pid, NUMBERS).put(out),
            Call::ThreadsEnded { numbers } => {
                self.errands.threads_ended(pid, &numbers);
                self.programs.threads_ended(pid, &numbers);
            }
            Call::AreReady { sources } => {
                sources.len().put(out);
                for source in sources {
                    own.may_ask(source)?;
                    let ready =
                        is_ready(files, pipes, (&self.programs, &self.errands), pid, source);
                    ready.put(out);
                    own.told(source, ready);
                }
            }
            Call::Terminal => self.terminal.put(out),
            Call::SetTerminal { terminal } => self.terminal = terminal,
            Call::Confine { files } => self.confine(process, files)?,
            Call::WakeMe => {
                own.asked = Some(Asked {
                    pid,
                    answers: BTreeMap::new(),
                    changed: BTreeSet::new(),
                    woken: false,
                    looked: BTreeMap::new(),
                });
            }
            // It is in every answer.
            Call::News => {}
        }
        Ok(())
    }

    fn new_process(&mut self, from: u32, holds: Vec<Hold>) -> Result<u32, BadRequest> {
        let number = self.next_process;
        self.next_process = number.checked_add(1).ok_or(BadRequest)?;
        let from_process = self.process(from);
        from_process.remove_all(&holds)?;
        let confined = from_process.confined.clone();
        let network = from_process.network;
        // A number that is used for another file later must not come with the rights to this one.
        from_process.forget_files();
        let new = self.process(number);
        (new.maker, new.confined, new.network) = (Some(from), confined, network);
        holds.into_iter().for_each(|hold| new.add(hold));
        new.forget_files();
        Ok(number)
    }

    pub(super) fn release(&mut self, hold: Hold) {
        match hold {
            Hold::Node(node) if is_system(node) => {}
            Hold::Node(node) if is_in_memory(node) => {
                let (folders, memories) = (&mut self.folders, &mut self.memories);
                Tree { folders, memories }.release(node);
            }
            Hold::Node(node) => self.files.release(node),
            Hold::Open(open) => self.files.release_open(open),
            Hold::End(pipe, end) => {
                self.close_direct(pipe);
                self.pipes.release(pipe, end);
            }
            Hold::Listener(listener) => self.pipes.release_listener(listener),
            Hold::Counter(counter) => self.pipes.release_counter(counter),
            Hold::Pair(pair, side) => self.pipes.release_pair(pair, side),
            Hold::Watcher(watcher) => self.files.open_files().release_watcher(watcher),
            Hold::Card(card) => self.release_card(card),
            Hold::Sent(sent) => self.sent.release(sent),
        }
    }

    fn end(&mut self, pid: u32, status: Status) {
        self.files.open_files().locks.release_program(pid);
        self.places.remove(&pid);
        self.errands.ended(pid);
        self.programs.end(pid, status);
        self.pipes.pairs.session_ended(pid);
        self.deliver_signals(0);
    }

    /// The process is gone. If a program in it did not say that it ends, it was killed. Everything that it held is
    /// given back.
    pub fn process_ended(&mut self, process: u32) {
        self.touched.push(Touched::Anything);
        let programs = self.places.iter().filter(|(_, place)| **place == process);
        // A child that borrowed ends before the program that waits for it.
        for pid in programs.map(|(pid, _)| *pid).rev().collect::<Vec<_>>() {
            self.end(pid, Status::Killed(SIGKILL));
        }
        let holds = self.processes.remove(&process).unwrap_or_default().holds;
        for (hold, count) in holds {
            (0..count).for_each(|_| self.release(hold));
        }
        self.release_lost();
        self.deliver_signals(0);
    }

    /// Send what the terminals sent, on behalf of the program `from`, which looks for its own at the end
    /// of its call.
    fn deliver_signals(&mut self, from: u32) {
        for (to, info) in self.pipes.pairs.signals() {
            // Perhaps nobody is left there.
            let _ = self.programs.raise(from, to, info);
        }
    }

    /// Give back what was on the way to a reader who is gone.
    pub(super) fn release_lost(&mut self) {
        loop {
            // Those can be sockets too, with more on the way.
            let lost = self.pipes.lost();
            if lost.is_empty() {
                break;
            }
            let holds = lost.iter().flat_map(|passed| passed.0.holds());
            holds.for_each(|hold| self.release(hold));
        }
    }
}
