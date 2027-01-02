// SPDX-License-Identifier: MIT OR Apache-2.0

//! The messages between a program and its group. Both are the same build of this library, so there are no
//! versions. The program can write what it wants, so nothing here panics or trusts a length.

use crate::files::{Device, Hold, Object, Open};
use crate::inet::Inet;
use crate::netlink::Netlink;
use crate::paths::Location;
use crate::sockets::Socket;
use crate::{
    About, Address, Card, Carried, Children, Connect, Connection, Counter, CounterState, Detail,
    End, Entry, Errand, ErrandId, FileEvent, Flow, HostError, Info, Kind, Known, Letter, Listener,
    ListenerState, Lock, LockOwner, Metadata, News, Node, OpenFile, OpenState, Opened, PairChange,
    PairNumber, PairState, Passed, Peer, Pipe, PipeState, Reader, Remote, Seen, Server, Session,
    Side, Source, Status, Stream, Target, Terminal, Timer, Transport, Watcher, WatcherState,
};
use alloc::sync::Arc;
use alloc::vec::Vec;

pub trait Wire<'a>: Sized {
    fn put(&self, out: &mut Vec<u8>);
    /// Take it from the front. `None` if it is not there.
    fn take(from: &mut &'a [u8]) -> Option<Self>;
}

macro_rules! numbers {
    ($($ty:ty)*) => {
        $(impl Wire<'_> for $ty {
            fn put(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }

            fn take(from: &mut &[u8]) -> Option<Self> {
                let (bytes, rest) = from.split_first_chunk()?;
                *from = rest;
                Some(<$ty>::from_le_bytes(*bytes))
            }
        })*
    };
}
numbers!(u8 u16 u32 u64 i32);

/// Nothing here is larger than memory, on 64-bit systems.
impl Wire<'_> for usize {
    fn put(&self, out: &mut Vec<u8>) {
        (*self as u64).put(out);
    }

    fn take(from: &mut &[u8]) -> Option<Self> {
        u64::take(from)?.try_into().ok()
    }
}

impl Wire<'_> for bool {
    fn put(&self, out: &mut Vec<u8>) {
        u8::from(*self).put(out);
    }

    fn take(from: &mut &[u8]) -> Option<Self> {
        Some(u8::take(from)? != 0)
    }
}

impl Wire<'_> for () {
    fn put(&self, _: &mut Vec<u8>) {}

    fn take(_: &mut &[u8]) -> Option<Self> {
        Some(())
    }
}

impl<'a> Wire<'a> for &'a [u8] {
    fn put(&self, out: &mut Vec<u8>) {
        self.len().put(out);
        out.extend_from_slice(self);
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        let len = usize::take(from)?;
        let (bytes, rest) = from.split_at_checked(len)?;
        *from = rest;
        Some(bytes)
    }
}

impl Wire<'_> for Arc<[u8]> {
    fn put(&self, out: &mut Vec<u8>) {
        (&**self).put(out);
    }

    fn take(from: &mut &[u8]) -> Option<Self> {
        <&[u8]>::take(from).map(Arc::from)
    }
}

impl<'a, T: Wire<'a>> Wire<'a> for Vec<T> {
    fn put(&self, out: &mut Vec<u8>) {
        self.len().put(out);
        self.iter().for_each(|item| item.put(out));
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        // The length is not to be trusted: memory only for what is there.
        (0..usize::take(from)?).map(|_| T::take(from)).collect()
    }
}

impl<'a, T: Wire<'a>> Wire<'a> for Option<T> {
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        self.iter().for_each(|value| value.put(out));
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        Some(if bool::take(from)? {
            Some(T::take(from)?)
        } else {
            None
        })
    }
}

impl<'a, T: Wire<'a>> Wire<'a> for Result<T, HostError> {
    fn put(&self, out: &mut Vec<u8>) {
        self.is_ok().put(out);
        match self {
            Ok(value) => value.put(out),
            Err(e) => e.put(out),
        }
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        Some(if bool::take(from)? {
            Ok(T::take(from)?)
        } else {
            Err(HostError::take(from)?)
        })
    }
}

macro_rules! tuples {
    ($(($($name:ident)*))*) => {
        $(impl<'a, $($name: Wire<'a>),*> Wire<'a> for ($($name,)*) {
            #[expect(non_snake_case, reason = "the type parameters are also the names")]
            fn put(&self, out: &mut Vec<u8>) {
                let ($($name,)*) = self;
                $($name.put(out);)*
            }

            fn take(from: &mut &'a [u8]) -> Option<Self> {
                Some(($($name::take(from)?,)*))
            }
        })*
    };
}

impl<'a, T: Wire<'a>, const N: usize> Wire<'a> for [T; N] {
    fn put(&self, out: &mut Vec<u8>) {
        self.iter().for_each(|item| item.put(out));
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        let items: Option<Vec<T>> = (0..N).map(|_| T::take(from)).collect();
        items?.try_into().ok()
    }
}
tuples!((A B)(A B C)(A B C D));

/// All fields of a structure, in this order.
macro_rules! structures {
    ($($name:ident { $($field:tt)* })*) => {
        $(impl<'a> Wire<'a> for $name {
            fn put(&self, out: &mut Vec<u8>) {
                $(self.$field.put(out);)*
            }

            fn take(from: &mut &'a [u8]) -> Option<Self> {
                Some($name { $($field: Wire::take(from)?),* })
            }
        })*
    };
}

/// All variants, each with its number. The fields of a tuple have numbers as names.
macro_rules! variants {
    ($($name:ident $(<$life:lifetime>)? { $($tag:literal $variant:ident $(($($field:tt: $var:ident),*))?)* })*) => {
        $(impl<'a> Wire<'a> for $name$(<$life>)? {
            fn put(&self, out: &mut Vec<u8>) {
                match self {
                    $($name::$variant { $($($field: $var),*)? } => {
                        ($tag as u8).put(out);
                        $($($var.put(out);)*)?
                    })*
                }
            }

            fn take(from: &mut &'a [u8]) -> Option<Self> {
                Some(match u8::take(from)? {
                    $($tag => $name::$variant { $($($field: Wire::take(from)?),*)? },)*
                    _ => return None,
                })
            }
        })*
    };
}

impl Wire<'_> for Terminal {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_bytes());
    }

    fn take(from: &mut &[u8]) -> Option<Self> {
        let (bytes, rest) = from.split_first_chunk()?;
        *from = rest;
        Some(Terminal::from_bytes(*bytes))
    }
}

/// Without its path: the one who gets the file could not check what the sender says about it.
impl<'a> Wire<'a> for Open {
    fn put(&self, out: &mut Vec<u8>) {
        self.object.put(out);
        self.flags.put(out);
        self.shared.put(out);
        self.listing.put(out);
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        Some(Open {
            object: Wire::take(from)?,
            flags: Wire::take(from)?,
            shared: Wire::take(from)?,
            listing: Wire::take(from)?,
            path: Vec::new(),
        })
    }
}

structures! {
    Metadata { kind size permissions links modified to_read }
    Entry { node kind name }
    OpenState { position flags }
    Lock { owner write start end }
    PipeState { bytes next room readers writers reader_changes writer_changes named }
    PairState {
        bytes readable writable hung_up read_changes write_changes terminal size locked session foreground
    }
    Session { number console alone }
    About { name path args started }
    Known { parent group session terminal ended stopped about }
    CounterState { value changes timer }
    Opened { node place is_folder writable }
    WatcherState { bytes changes }
    Timer { next interval }
    ListenerState { listening waiting news changes }
    Seen { pipes counters listeners }
    Connection { receive send peer }
    Peer { name program }
    Info { signal code detail }
    Carried { len data }
    Passed { 0 }
    Socket { name listener connection flow lost named netlink }
    Netlink { port groups raw }
    Location { root steps }
    FileAccess { file read write }
    Remote { address port }
    Inet { socket sent transport peer bound announced told shut no_delay patience is_shared }
}

variants! {
    HostError {
        0 Fault 1 NoMemory 2 Denied 3 NotSupported 4 Io 5 NotFound 6 Exists 7 NotFolder 8 IsFolder
        9 NotEmpty 10 NoSpace 11 ReadOnly 12 TooLarge 13 Broken 14 BadName 15 Sealed 16 OtherPlace 17 Busy
    }
    Reader { 0 Renderer 1 Vulkan }
    Transport { 0 Tcp 1 Udp }
    Kind { 0 File 1 Folder 2 Link 3 Socket }
    LockOwner { 0 Program 1 Open(0: open) 2 Whole(0: open) }
    End { 0 Read 1 Write }
    Side { 0 Screen 1 Program }
    Flow { 0 Bytes 1 Messages 2 Datagrams }
    PairChange {
        0 Terminal(0: terminal) 1 Size(0: size) 2 Locked(0: locked) 3 Stopped(0: stopped)
        4 Owner(session: session, foreground: foreground) 5 DropInput 6 DropOutput 7 NoOwner
    }
    Address { 0 File(0: node) 1 Name(0: name) 2 Server(0: server) }
    Server { 0 Windows 1 Bus 2 Sound }
    Connect { 0 Done(0: connection) 1 Full(0: listener, 1: changes) }
    Target { 0 Process(0: pid) 1 Group(0: group) 2 Others 3 Thread(program: program, thread: thread) }
    Children { 0 Any 1 Process(0: pid) 2 Group(0: group) }
    Status { 0 Exit(0: status) 1 Killed(0: signal) }
    News { 0 Ended(0: status) 1 Stopped(0: signal) 2 Continued }
    Detail {
        0 None 1 Sender(pid: pid, user: user) 2 Address(0: address)
        3 Child(pid: pid, user: user, status: status)
        4 Call(address: address, number: number, architecture: architecture, data: data)
    }
    Source {
        0 ConsoleInput 1 PipeReadable(0: pipe) 2 PipeWritable(0: pipe)
        3 PipeChanged(0: pipe, 1: end, 2: seen) 4 CounterChanged(0: counter, 1: seen)
        5 ListenerChanged(0: listener, 1: seen) 6 Child(0: children, 1: events) 7 Unlocked(0: file, 1: lock)
        8 Time(0: time) 9 NetChanged(0: socket, 1: came, 2: went) 10 PairReadable(0: pair, 1: side)
        11 PairWritable(0: pair, 1: side) 12 PairChanged(0: pair, 1: side, 2: seen)
        13 WatcherChanged(0: watcher, 1: seen) 14 FlagsChanged(0: open, 1: flags) 15 Answered(0: id)
    }
    Letter { 0 Signal(0: thread, 1: info) 1 Errand(0: id, 1: errand) }
    Errand { 0 Read(at: at, len: len) 1 Write(at: at, data: data) }
    FileEvent<'a> {
        0 Open(open: open, events: events) 1 Node(node: node, place: place, events: events)
        2 Created(place: place, is_folder: is_folder)
        3 Removed(node: node, place: place, is_folder: is_folder, last: last)
        4 Moved(node: node, from: from, to: to, is_folder: is_folder, replaced: replaced)
    }
    Stream { 0 Output 1 Error }
    Device { 0 Null 1 Zero 2 Random }
    Hold { 0 Node(0: node) 1 Open(0: open) 2 End(0: pipe, 1: end) 3 Listener(0: listener) 4 Counter(0: counter) 5 Pair(0: pair, 1: side) 6 Watcher(0: watcher) 7 Card(0: card) 8 Sent(0: socket) }
    Call<'a> {
        0 Root
        1 Lookup(folder: folder, name: name)
        2 Metadata(node: node)
        3 List(folder: folder)
        4 ReadFile(file: file, offset: offset, len: len)
        5 WriteFile(file: file, offset: offset, data: data)
        6 SetSize(file: file, size: size)
        7 ReadLink(link: link)
        8 Create(folder: folder, name: name, kind: kind, permissions: permissions)
        9 CreateLink(folder: folder, name: name, target: target)
        10 AddName(file: file, folder: folder, name: name)
        11 Remove(folder: folder, name: name)
        12 Rename(folder: folder, name: name, to: to, new: new)
        13 SetPermissions(node: node, permissions: permissions)
        14 SetModified(node: node, time: time)
        15 Hold(0: hold)
        16 Release(0: hold)
        17 Open(flags: flags, file: file)
        18 OpenState(open: open)
        19 SetOpenState(open: open, state: state)
        20 ReadNext(open: open, file: file, len: len)
        21 WriteNext(open: open, file: file, data: data)
        22 Append(file: file, data: data)
        23 Lock(file: file, lock: lock)
        24 Unlock(file: file, owner: owner, start: start, end: end)
        25 FindLock(file: file, lock: lock)
        26 Sync
        27 Space
        28 CreatePipe(flow: flow)
        29 PipeState(pipe: pipe)
        30 ReadPipe(pipe: pipe, len: len)
        31 WritePipe(pipe: pipe, data: data, passed: passed)
        32 Peek(pipe: pipe, len: len)
        33 Shut(pipe: pipe, end: end)
        34 Lost
        35 CreateCounter(value: value)
        36 Counter(counter: counter)
        37 Add(counter: counter, value: value)
        38 Take(counter: counter, one: one)
        39 Bind(address: address, flow: flow)
        40 Listen(listener: listener, backlog: backlog, peer: peer)
        41 StopListening(listener: listener)
        42 Listener(listener: listener)
        43 Connect(address: address, flow: flow, from: from)
        44 Accept(listener: listener)
        45 Parent
        46 Group(pid: pid)
        47 SetGroup(pid: pid, group: group)
        48 Send(target: target, info: info)
        49 NextLetter
        50 Reap(which: which, events: events)
        51 Borrow(first: first)
        52 End(status: status)
        53 Fork(holds: holds, first: first, network: network, folder: folder)
        54 UndoFork(child: child)
        55 MoveOut(holds: holds)
        56 NewNumbers
        57 AreReady(sources: sources)
        58 Terminal
        59 SetTerminal(terminal: terminal)
        60 WakeMe
        61 CreateMemory(permissions: permissions, seals: seals, now: now)
        62 Seals(file: file)
        63 AddSeals(file: file, seals: seals)
        64 SetTimer(counter: counter, timer: timer)
        65 TakeRings(counter: counter, now: now)
        66 CreatePair
        67 OpenPair(pair: pair, unlock: unlock)
        68 Pair(pair: pair, side: side)
        69 PairOf(session: session)
        70 ReadPair(pair: pair, side: side, len: len)
        71 WritePair(pair: pair, side: side, data: data)
        72 ChangePair(pair: pair, change: change)
        73 Session(of: of)
        74 NewSession
        75 HasPair(pair: pair)
        76 Happened(0: event)
        77 CreateWatcher
        78 Watch(watcher: watcher, node: node, events: events)
        79 Unwatch(watcher: watcher, watch: watch)
        80 Watcher(watcher: watcher)
        81 ReadEvents(watcher: watcher, len: len)
        82 Introduce(about: about)
        83 Known(pid: pid)
        84 Stop(signal: signal)
        85 NameWriters(pipe: pipe, named: named)
        86 Look(0: ends, 1: counters, 2: listeners)
        87 Confine(files: files)
        88 ThreadsEnded(numbers: numbers)
        89 News
        90 EndWithParent(signal: signal)
        91 Took(pipe: pipe, len: len)
        92 OpenCard
        93 Capset(card: card)
        94 CreateBlob(card: card, size: size, reader: reader)
        95 ImportBlob(card: card, file: file)
        96 Blob(card: card, blob: blob)
        97 CloseBlob(card: card, blob: blob)
        98 Submit(card: card, timeline: timeline, commands: commands, fence: fence)
        99 SharersAreConfined
        100 LetIn(who: who)
        101 Ask(thread: thread, of: of, errand: errand)
        102 TakeAnswer(id: id)
        103 Answer(id: id, result: result)
        104 MoveOn(open: open, len: len, size: size)
        105 MoveBack(open: open, from: from, to: to)
    }
}

impl<'a> Wire<'a> for Object {
    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Object::Console { input, output } => {
                0u8.put(out);
                input.put(out);
                output.put(out);
            }
            Object::Device(device) => {
                1u8.put(out);
                device.put(out);
            }
            Object::Pipe(pipe, end) => {
                2u8.put(out);
                pipe.put(out);
                end.put(out);
            }
            Object::Socket(socket) => {
                3u8.put(out);
                socket.put(out);
            }
            Object::Counter {
                counter,
                one_by_one,
            } => {
                4u8.put(out);
                counter.put(out);
                one_by_one.put(out);
            }
            Object::Timer { counter, real } => {
                8u8.put(out);
                counter.put(out);
                real.put(out);
            }
            Object::Pair(pair, side) => {
                9u8.put(out);
                pair.put(out);
                side.put(out);
            }
            Object::Watcher(watcher) => {
                10u8.put(out);
                watcher.put(out);
            }
            Object::Card(card) => {
                11u8.put(out);
                card.put(out);
            }
            Object::Fence(counter) => {
                12u8.put(out);
                counter.put(out);
            }
            Object::File(node) => {
                5u8.put(out);
                node.put(out);
            }
            Object::Folder(location) => {
                6u8.put(out);
                location.put(out);
            }
            Object::Inet(inet) if inet.sent.is_some() => {
                13u8.put(out);
                inet.put(out);
            }
            // `sendmsg` refuses the first, and the others are not on their way. `take` would refuse them too.
            Object::Epoll(_) | Object::Inet(_) => 7u8.put(out),
        }
    }

    fn take(from: &mut &'a [u8]) -> Option<Self> {
        Some(match u8::take(from)? {
            0 => Object::Console {
                input: Wire::take(from)?,
                output: Wire::take(from)?,
            },
            1 => Object::Device(Wire::take(from)?),
            2 => Object::Pipe(Wire::take(from)?, Wire::take(from)?),
            3 => Object::Socket(Wire::take(from)?),
            4 => Object::Counter {
                counter: Wire::take(from)?,
                one_by_one: Wire::take(from)?,
            },
            5 => Object::File(Wire::take(from)?),
            6 => Object::Folder(Wire::take(from)?),
            8 => Object::Timer {
                counter: Wire::take(from)?,
                real: Wire::take(from)?,
            },
            9 => Object::Pair(Wire::take(from)?, Wire::take(from)?),
            10 => Object::Watcher(Wire::take(from)?),
            11 => Object::Card(Wire::take(from)?),
            12 => Object::Fence(Wire::take(from)?),
            13 => Object::Inet(Wire::take(from)?),
            _ => return None,
        })
    }
}

/// What every answer ends with, after those to the calls.
pub struct AnswerEnd {
    /// What is different from what the process was told since [`Call::WakeMe`]. `None` if it has to ask for everything
    /// again.
    pub changed: Option<Vec<(Source, bool)>>,
    /// Pipes as this end finds them now, that the process looked at before and that have changed or were used since. It
    /// has been told that their counts are still the same, as after [`Call::Look`]. For a writer only if no other process
    /// is one.
    pub states: Vec<((Pipe, End), PipeState)>,
    /// The bytes in some of them, or the first ones, of which this process is the only reader. They stay there until it says how much it
    /// took ([`Call::Took`]).
    pub ahead: Vec<(Pipe, Vec<u8>)>,
    /// Pipes that the process can have in memory that it shares with the one at the other end ([`super::ring`]), and whether
    /// it may write there.
    pub direct: Vec<(Pipe, bool)>,
    /// Another number when somebody can want to hear more of files than before. 0 while no program watches any.
    pub watched: u64,
    /// The `IN_*` that somebody wants to hear of these open files, which the process told something of.
    pub wanted: Vec<(OpenFile, u32)>,
}

impl AnswerEnd {
    pub fn put(&self, out: &mut Vec<u8>) {
        let start = out.len();
        let changed = self.changed.as_deref().unwrap_or_default();
        // Usually nothing has changed.
        let differs = !(changed.is_empty()
            && self.states.is_empty()
            && self.direct.is_empty()
            && self.wanted.is_empty());
        if differs {
            changed.len().put(out);
            changed.iter().for_each(|one| one.put(out));
            self.states.put(out);
            self.ahead.len().put(out);
            for (pipe, data) in &self.ahead {
                pipe.put(out);
                data.as_slice().put(out);
            }
            self.direct.put(out);
            self.wanted.put(out);
            out.len().saturating_sub(start).put(out);
        }
        self.watched.put(out);
        self.changed.is_some().put(out);
        differs.put(out);
    }

    /// Take it from the end.
    pub fn take(answer: &mut Vec<u8>) -> Option<AnswerEnd> {
        let mut flag = || Some(answer.pop()? != 0);
        let (differs, listens) = (flag()?, flag()?);
        let (rest, watched) = answer.split_last_chunk()?;
        let (len, watched) = (rest.len(), u64::from_le_bytes(*watched));
        answer.truncate(len);
        let (changed, states, ahead, direct, wanted) = if differs {
            let (rest, len) = answer.split_last_chunk()?;
            let len = usize::try_from(u64::from_le_bytes(*len)).ok()?;
            let start = rest.len().checked_sub(len)?;
            let mut all = rest.get(start..)?;
            let all = (
                Vec::take(&mut all)?,
                Vec::take(&mut all)?,
                Vec::<(Pipe, &[u8])>::take(&mut all)?
                    .into_iter()
                    .map(|(pipe, data)| (pipe, data.to_vec()))
                    .collect(),
                Vec::take(&mut all)?,
                Vec::take(&mut all)?,
            );
            answer.truncate(start);
            all
        } else {
            Default::default()
        };
        Some(AnswerEnd {
            changed: listens.then_some(changed),
            states,
            ahead,
            direct,
            watched,
            wanted,
        })
    }
}

/// For [`Call::Confine`].
#[derive(Clone, Copy, Debug)]
pub struct FileAccess {
    pub file: Node,
    pub read: bool,
    pub write: bool,
}

/// What a program asks its group: mostly [`Files`](crate::Files), [`Pipes`](crate::Pipes) and
/// [`Processes`](crate::Processes) with their arguments. A comment has the type of the answer.
#[derive(Clone, Debug)]
pub enum Call<'a> {
    Root, // Node
    Lookup {
        folder: Node,
        name: &'a [u8],
    }, // Result<(Node, Metadata)>
    Metadata {
        node: Node,
    }, // Result<Metadata>
    List {
        folder: Node,
    }, // Result<Vec<Entry>>
    ReadFile {
        file: Node,
        offset: u64,
        len: u64,
    }, // Result<&[u8]>
    WriteFile {
        file: Node,
        offset: u64,
        data: &'a [u8],
    }, // Result<usize>
    SetSize {
        file: Node,
        size: u64,
    }, // Result<()>
    ReadLink {
        link: Node,
    }, // Result<Vec<u8>>
    Create {
        folder: Node,
        name: &'a [u8],
        kind: Kind,
        permissions: u16,
    }, // Result<Node>
    CreateLink {
        folder: Node,
        name: &'a [u8],
        target: &'a [u8],
    }, // Result<()>
    AddName {
        file: Node,
        folder: Node,
        name: &'a [u8],
    }, // Result<()>
    Remove {
        folder: Node,
        name: &'a [u8],
    }, // Result<()>
    Rename {
        folder: Node,
        name: &'a [u8],
        to: Node,
        new: &'a [u8],
    }, // Result<()>
    SetPermissions {
        node: Node,
        permissions: u16,
    }, // Result<()>
    SetModified {
        node: Node,
        time: u64,
    }, // Result<()>
    /// No answer.
    Hold(Hold),
    /// No answer.
    Release(Hold),
    Open {
        flags: u32,
        file: Option<Opened>,
    }, // OpenFile
    OpenState {
        open: OpenFile,
    }, // OpenState
    /// No answer.
    SetOpenState {
        open: OpenFile,
        state: OpenState,
    },
    ReadNext {
        open: OpenFile,
        file: Node,
        len: u64,
    }, // Result<&[u8]>
    /// The process reads `len` bytes of a file itself that has `size`, or as many as there are from the position on. It moves
    /// there at once, so that nobody else reads the same. To write, `size` has no limit.
    MoveOn {
        open: OpenFile,
        len: u64,
        size: u64,
    }, // u64: where it was
    /// The process came only to `to`. If the position is still at `from`, it goes back there. No answer.
    MoveBack {
        open: OpenFile,
        from: u64,
        to: u64,
    },
    WriteNext {
        open: OpenFile,
        file: Node,
        data: &'a [u8],
    }, // Result<usize>
    Append {
        file: Node,
        data: &'a [u8],
    }, // Result<(usize, u64)>
    Lock {
        file: Node,
        lock: Lock,
    }, // Result<bool>
    /// No answer.
    Unlock {
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    },
    FindLock {
        file: Node,
        lock: Lock,
    }, // Option<(Lock, u32)>
    Sync,  // Result<()>
    Space, // (u64, u64)
    CreatePipe {
        flow: Flow,
    }, // Result<Pipe>
    PipeState {
        pipe: Pipe,
    }, // PipeState
    /// The states of all these.
    /// The process, if it asked to be woken, was told then that these have not changed since: for a pipe only as this
    /// end sees it.
    Look(Vec<(Pipe, End)>, Vec<Counter>, Vec<Listener>), // Seen
    ReadPipe {
        pipe: Pipe,
        len: u64,
    }, // Result<Option<(&[u8], Vec<Passed>, (Option<u32>, usize), bool)>>
    WritePipe {
        pipe: Pipe,
        data: &'a [u8],
        passed: Vec<Passed>,
    }, // Result<Option<usize>>
    Peek {
        pipe: Pipe,
        len: u64,
    }, // &[u8]
    /// No answer.
    Shut {
        pipe: Pipe,
        end: End,
    },
    /// No answer.
    NameWriters {
        pipe: Pipe,
        named: bool,
    },
    Lost, // Vec<Passed>
    CreateCounter {
        value: u64,
    }, // Result<Counter>
    Counter {
        counter: u64,
    }, // CounterState
    Add {
        counter: u64,
        value: u64,
    }, // bool
    Take {
        counter: u64,
        one: bool,
    }, // Option<u64>
    SetTimer {
        counter: u64,
        timer: Timer,
    }, // Timer
    TakeRings {
        counter: u64,
        now: u64,
    }, // u64
    Bind {
        address: Address,
        flow: Flow,
    }, // Result<Listener>
    /// No answer.
    Listen {
        listener: Listener,
        backlog: u32,
        peer: Peer,
    },
    /// No answer.
    StopListening {
        listener: Listener,
    },
    Listener {
        listener: Listener,
    }, // ListenerState
    Connect {
        address: Address,
        flow: Flow,
        from: Peer,
    }, // Result<Connect>
    Accept {
        listener: Listener,
    }, // Option<Connection>
    CreatePair, // Result<PairNumber>
    OpenPair {
        pair: PairNumber,
        unlock: bool,
    }, // Result<()>
    Pair {
        pair: PairNumber,
        side: Side,
    }, // PairState
    PairOf {
        session: u32,
    }, // Option<PairNumber>
    ReadPair {
        pair: PairNumber,
        side: Side,
        len: u64,
    }, // Result<Option<&[u8]>>
    WritePair {
        pair: PairNumber,
        side: Side,
        data: &'a [u8],
    }, // Result<Option<usize>>
    /// No answer.
    ChangePair {
        pair: PairNumber,
        change: PairChange,
    },
    Session {
        of: Target,
    }, // Result<Session>
    NewSession, // Result<()>
    Introduce {
        about: About,
    },
    Known {
        pid: u32,
    }, // Option<Known>
    HasPair {
        pair: PairNumber,
    }, // bool
    /// No answer.
    Happened(FileEvent<'a>),
    CreateWatcher, // Result<Watcher>
    Watch {
        watcher: Watcher,
        node: Node,
        events: u32,
    }, // Result<i32>
    Unwatch {
        watcher: Watcher,
        watch: i32,
    }, // Result<()>
    Watcher {
        watcher: Watcher,
    }, // WatcherState
    ReadEvents {
        watcher: Watcher,
        len: u64,
    }, // &[u8]
    Parent,        // u32
    Group {
        pid: u32,
    }, // Result<u32>
    SetGroup {
        pid: u32,
        group: u32,
    }, // Result<()>
    Send {
        target: Target,
        info: Info,
    }, // Result<()>
    NextLetter,    // Option<Letter>
    LetIn {
        who: u32,
    }, // Result<()>
    Ask {
        thread: u32,
        of: u32,
        errand: Errand,
    }, // Result<ErrandId>
    TakeAnswer {
        id: ErrandId,
    }, // Option<Result<Carried>>
    /// No answer.
    Answer {
        id: ErrandId,
        result: Result<Carried, HostError>,
    },
    Reap {
        which: Children,
        events: u32,
    }, // Result<Option<(u32, News)>>
    Stop {
        signal: u32,
    }, // bool
    /// A child in the same process.
    Borrow {
        /// It is the first of a new namespace for the numbers of programs.
        first: bool,
    }, // Result<u32>
    /// The program has ended. No answer.
    End {
        status: Status,
    },
    /// A child in a process of its own, which gets these of what this one holds.
    Fork {
        holds: Vec<Hold>,
        /// As for `Borrow`.
        first: bool,
        /// It gets a new namespace for the network, in which the abstract names of sockets are.
        network: bool,
        /// It has the same root and current folder as this one, also when one of the two changes them.
        folder: bool,
    }, // Result<(u32, u32)>: the program, the process
    /// The child never came to be. No answer: the parent has what it was given again.
    UndoFork {
        child: u32,
    },
    /// The program, a child that borrowed, goes on in a process of its own.
    MoveOut {
        holds: Vec<Hold>,
    }, // Result<u32>: the process
    /// [`NUMBERS`](super::group::NUMBERS) in a row.
    NewNumbers, // u32
    /// Numbers from `NewNumbers`. No answer.
    ThreadsEnded {
        numbers: Vec<u32>,
    },
    AreReady {
        sources: Vec<Source>,
    }, // Vec<bool>
    Terminal, // Terminal
    /// No answer.
    SetTerminal {
        terminal: Terminal,
    },
    /// Wake this process when something changes that a program may wait for. No answer.
    WakeMe,
    /// Nothing: what is different is in every answer.
    News,
    /// The program has read this much of what came with an answer ([`AnswerEnd::ahead`]). No answer.
    Took {
        pipe: Pipe,
        len: u64,
    },
    // As in [`Cards`](crate::Cards).
    OpenCard, // Result<Card>
    Capset {
        card: Card,
    }, // Result<&[u8]>
    CreateBlob {
        card: Card,
        size: u64,
        reader: Reader,
    }, // Result<u32>
    ImportBlob {
        card: Card,
        file: Node,
    }, // Result<u32>
    Blob {
        card: Card,
        blob: u32,
    }, // Result<(Node, u32, u64)>
    CloseBlob {
        card: Card,
        blob: u32,
    }, // Result<()>
    Submit {
        card: Card,
        timeline: u32,
        commands: &'a [u8],
        fence: bool,
    }, // Result<Option<Counter>>
    /// Held once.
    CreateMemory {
        permissions: u16,
        seals: u32,
        now: u64,
    }, // Result<Node>
    Seals {
        file: Node,
    }, // Result<u32>
    AddSeals {
        file: Node,
        seals: u32,
    }, // Result<()>
    /// Confine this process for good, and all that it starts from now on ([`confined`](super::confined)). It may go on
    /// using these files, which it holds. No answer.
    Confine {
        files: Vec<FileAccess>,
    },
    /// Whether all processes that share their root folder with this one are confined.
    SharersAreConfined, // bool
    /// No answer.
    EndWithParent {
        signal: u32,
    },
}
