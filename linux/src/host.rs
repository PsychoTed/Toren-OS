// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::files::Open;
use crate::shared::FileAccess;
use crate::{
    About, Cards, Info, Known, NetError, NetSocket, Network, Opened, Registers, Remote, SentSocket,
    SharedFile, Terminal, Timer, Transport, Watcher, Watching,
};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Access to a mapped range. Writable and executable at once does not exist (W^X, ADR-0015).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Protection {
    None,
    Read,
    ReadWrite,
    ReadExecute,
}

impl Protection {
    pub fn readable(self) -> bool {
        self != Protection::None
    }

    pub fn executable(self) -> bool {
        self == Protection::ReadExecute
    }

    pub fn writable(self) -> bool {
        self == Protection::ReadWrite
    }
}

/// Where the segments FS and GS begin: programs keep what belongs to a thread there.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Bases {
    pub fs: u64,
    /// Linux programs hardly use it, but every 64-bit Windows program does.
    pub gs: u64,
}

/// The two output streams a program starts with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stream {
    Output,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Clock {
    /// Nanoseconds since 1970.
    Real,
    /// Nanoseconds since boot.
    Monotonic,
}

/// Why the host could not do something. There is one Linux error number for each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostError {
    /// The memory is not accessible.
    Fault,
    NoMemory,
    /// The process lacks the capability.
    Denied,
    NotSupported,
    Io,
    NotFound,
    Exists,
    NotFolder,
    IsFolder,
    NotEmpty,
    /// No room on the disk.
    NoSpace,
    ReadOnly,
    /// The file would be larger than the host can keep.
    TooLarge,
    /// Nobody reads from the pipe any more.
    Broken,
    /// The file name is not allowed there.
    BadName,
    /// The file was sealed against that ([`Files::add_seals`]).
    Sealed,
    /// The program sees one tree of files, but the two are in different places ([`Files::rename`]).
    OtherPlace,
    /// Something begins there that cannot go, such as another place.
    Busy,
}

/// The host's name for a file, folder or link. It names the same object as long as the object
/// exists, also when it is renamed.
pub type Node = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Folder,
    /// A symbolic link.
    Link,
    /// The name of a socket, see [`Address::File`].
    Socket,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Metadata {
    pub kind: Kind,
    /// Bytes in the file or the link's target.
    pub size: u64,
    /// The Linux permission bits (`0o7777`). The library applies them to the program, which keeps
    /// it from its own files. What it may reach at all is decided by capabilities.
    pub permissions: u16,
    pub links: u32,
    /// Nanoseconds since 1970.
    pub modified: u64,
    /// It lies where nothing can be changed, whatever its permissions are.
    pub to_read: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub node: Node,
    pub kind: Kind,
    pub name: Vec<u8>,
}

/// The host's name for an open file: what `open` makes, and what descriptors share after `dup` and
/// `fork`. No other open file ever gets the same. It has a position and some flags, and does not know which file it is for.
pub type OpenFile = u64;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OpenState {
    pub position: u64,
    /// Linux `O_*` flags that can change. The host only keeps them.
    pub flags: u32,
}

/// What a lock on a file belongs to, and so which locks it replaces and when it ends.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum LockOwner {
    /// This program: not its children, and gone when it ends.
    Program,
    /// The open file: gone when nobody holds that.
    Open(OpenFile),
    /// The same, for locks on the whole file. These and the other two kinds do not see each other.
    Whole(OpenFile),
}

/// A lock on the bytes from `start` to just before `end`. Several owners can lock the same bytes if
/// nobody writes.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Lock {
    pub owner: LockOwner,
    pub write: bool,
    pub start: u64,
    /// `1 << 63` for everything after `start`.
    pub end: u64,
}

/// What [`Files::walk`] found.
#[derive(Clone, Debug)]
pub struct Walk {
    pub folder: Metadata,
    /// For the first names.
    pub found: Vec<(Node, Metadata)>,
    /// Nothing has the next name. Otherwise that is not known.
    pub missing: bool,
}

/// [`Files::walk`] for a host with nothing better, and only the first name.
pub fn walk_one(
    files: &mut (impl Files + ?Sized),
    folder: Node,
    known: Option<Metadata>,
    names: &[&[u8]],
) -> Result<Walk, HostError> {
    let above = match known {
        Some(metadata) => metadata,
        None => files.metadata(folder)?,
    };
    let name = names.first().ok_or(HostError::NotFound)?;
    let (found, missing) = match files.lookup(folder, name) {
        Err(HostError::NotFound) => (Vec::new(), true),
        found => (Vec::from([found?]), false),
    };
    Ok(Walk {
        folder: above,
        found,
        missing,
    })
}

/// The files the program can reach: one tree, whose root is the program's `/`. The library
/// resolves paths, so the host gets single names (never empty, `.` or `..`, never with a `/`).
///
/// A node that is held keeps its contents after its last name was removed. Nothing can be created in
/// a folder that was removed (`NotFound`).
pub trait Files {
    fn root(&mut self) -> Node;
    /// The node with this name and its metadata, which saves the question that always follows.
    fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError>;
    fn metadata(&mut self, node: Node) -> Result<Metadata, HostError>;
    /// The metadata of `folder`, unless it is `known`, and then [`Files::lookup`] for each of these names, at least one,
    /// in the folder before it: up to the first that is not a folder, or fewer. A host where each question takes time asks once.
    fn walk(
        &mut self,
        folder: Node,
        known: Option<Metadata>,
        names: &[&[u8]],
    ) -> Result<Walk, HostError> {
        walk_one(self, folder, known, names)
    }
    /// Everything in the folder, in any order, without `.` and `..`.
    fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError>;

    /// Bytes read, 0 at or after the end.
    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError>;
    /// Bytes written, at least one. A gap before `offset` reads as zeroes.
    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError>;
    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError>;
    fn read_link(&mut self, link: Node) -> Result<Vec<u8>, HostError>;

    /// Create an empty file, folder or socket where nothing has that name.
    fn create(
        &mut self,
        folder: Node,
        name: &[u8],
        kind: Kind,
        permissions: u16,
    ) -> Result<Node, HostError>;
    fn create_link(&mut self, folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError>;
    /// Give a file one more name.
    fn add_name(&mut self, file: Node, folder: Node, name: &[u8]) -> Result<(), HostError>;
    /// Remove a name. A folder must be empty.
    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError>;
    /// Move a name, replacing a file or an empty folder of the same kind in one step. The library
    /// checks that a folder does not move into itself, but only knows the folders of its own
    /// program: a host with several programs must check again (`BadName`).
    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError>;
    fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError>;
    fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError>;

    fn hold(&mut self, node: Node);
    fn release(&mut self, node: Node);
    /// A new open file at position 0, held once. `file` is for those who watch it ([`Host::watching`]).
    fn open(&mut self, flags: u32, file: Option<Opened>) -> OpenFile;
    fn open_state(&mut self, open: OpenFile) -> OpenState;
    /// [`OpenState::flags`] of `open_state`. They seldom change, so the host can know them without asking.
    fn open_flags(&mut self, open: OpenFile) -> u32 {
        self.open_state(open).flags
    }
    fn set_open_state(&mut self, open: OpenFile, state: OpenState);
    fn hold_open(&mut self, open: OpenFile);
    fn release_open(&mut self, open: OpenFile);
    /// [`Files::read_file`] at the position of `open`, which moves on in the same step: other
    /// programs can use the same open file.
    fn read_next(&mut self, open: OpenFile, file: Node, buf: &mut [u8])
    -> Result<usize, HostError>;
    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError>;
    /// Before a call that reads or writes `len` bytes at the position of `open`, in steps. If others could do the same between
    /// two of them, the position moves on for the whole call at once: returns where it was and where it is now, which for reading
    /// is not beyond the end of the file. `None`: nobody can, or it is one step.
    fn take_position(
        &mut self,
        _open: OpenFile,
        _file: Node,
        _len: u64,
        _how: End,
    ) -> Result<Option<(u64, u64)>, HostError> {
        Ok(None)
    }
    /// The call came only to `to`. If the position is still where it moved to, `from`, it goes back there.
    fn give_back_position(&mut self, _open: OpenFile, _from: u64, _to: u64) {}
    /// Write at the end of the file, wherever that is now. Returns also the new end.
    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError>;

    /// Lock a part of a file, in one step instead of what the owner had locked there. False, and
    /// nothing changes, if the lock of another owner is in the way.
    fn lock(&mut self, file: Node, lock: Lock) -> Result<bool, HostError>;
    fn unlock(
        &mut self,
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    ) -> Result<(), HostError>;
    /// A lock that is in the way of this one, and the number of the program that made it.
    fn find_lock(&mut self, file: Node, lock: Lock) -> Option<(Lock, u32)>;

    /// A new empty file in memory, without a name and held once, made at the time `now`. Only these have
    /// seals: Linux `F_SEAL_*`, which forbid some changes for good.
    fn create_memory(
        &mut self,
        _permissions: u16,
        _seals: u32,
        _now: u64,
    ) -> Result<Node, HostError> {
        Err(HostError::NotSupported)
    }
    /// `NotSupported` for a file that has none, here and in `add_seals`.
    fn seals(&mut self, _file: Node) -> Result<u32, HostError> {
        Err(HostError::NotSupported)
    }
    /// Add to its seals, or `Sealed` when that was forbidden too. `BadName` for unknown ones. After
    /// `F_SEAL_WRITE` no program can write to pages of it that it had mapped. The library adds that one only
    /// when its own program has none.
    fn add_seals(&mut self, _file: Node, _seals: u32) -> Result<(), HostError> {
        Err(HostError::NotSupported)
    }

    /// Everything written so far survives a crash.
    fn sync(&mut self) -> Result<(), HostError>;
    /// Total and free bytes.
    fn space(&mut self) -> (u64, u64);
}

/// The host's name for a pipe.
pub type Pipe = u64;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum End {
    Read,
    Write,
}

/// What a pipe or a socket carries.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Flow {
    /// Bytes, however they were written.
    #[default]
    Bytes,
    /// One write is one read (`SOCK_SEQPACKET`).
    Messages,
    /// The same, but the end of the other side is not told to a reader (`SOCK_DGRAM`).
    Datagrams,
}

/// The most in one message.
pub const MAX_MESSAGE: usize = 1 << 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PipeState {
    /// All that waits, but only the next message of [`Flow::Datagrams`].
    pub bytes: usize,
    /// How much is there for one read, which can be a message with 0 bytes. `None` for nothing.
    pub next: Option<usize>,
    /// Bytes that can be written before somebody reads, or the longest message.
    pub room: usize,
    /// Whether any program still holds that end.
    pub readers: bool,
    pub writers: bool,
    /// Counts what matters to a reader: every write, and the end of the last writer.
    pub reader_changes: u64,
    /// Counts what matters to a writer: every read, and the end of the last reader.
    pub writer_changes: u64,
    /// The reader hears who wrote ([`Pipes::name_writers`]).
    pub named: bool,
}

impl PipeState {
    /// The count that matters to this end.
    pub fn changes(&self, end: End) -> u64 {
        match end {
            End::Read => self.reader_changes,
            End::Write => self.writer_changes,
        }
    }
}

/// What [`Pipes::look`] found, in the order of the questions.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub pipes: Vec<PipeState>,
    pub counters: Vec<CounterState>,
    pub listeners: Vec<ListenerState>,
}

/// An open file on its way through a socket. It holds what the file stands for.
#[derive(Clone, Debug)]
pub struct Passed(pub(crate) Open);

/// What [`Pipes::read`] found.
#[derive(Clone, Debug, Default)]
pub struct Received {
    pub bytes: usize,
    /// The open files that came with a write, when its first byte was read.
    pub passed: Vec<Passed>,
    /// Who wrote it, if the pipe names writers, and did so when it was written.
    pub from: Option<u32>,
    /// How much of that write is left, or of a message was too long for the reader and is lost.
    pub rest: usize,
    /// There was nothing, and there will never be more.
    pub end: bool,
    /// The pipe names writers now ([`PipeState::named`]).
    pub named: bool,
}

/// The host's name for a counter, which `eventfd` makes. One of `timerfd` has a timer, and no value.
pub type Counter = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CounterState {
    pub value: u64,
    /// Counts every change of the value and the timer.
    pub changes: u64,
    pub timer: Timer,
}

/// The host's name for a socket with an address, which programs can connect to while it listens.
pub type Listener = u64;

/// Where a program finds a socket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Address {
    /// A node of the kind [`Kind::Socket`]. No other file gets its number while a listener has it.
    File(Node),
    /// Any bytes, an abstract name. The programs of one world share these names.
    Name(Vec<u8>),
    /// Only the host itself binds these.
    Server(Server),
}

/// What the host itself answers for, if it has it. Neither is a file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Server {
    /// For windows (Wayland), at [`WINDOW_SERVER`].
    Windows,
    /// Where programs find each other (D-Bus), at [`BUS`].
    Bus,
    /// Sound (PulseAudio), at [`SOUND_SERVER`].
    Sound,
}

/// Where programs connect to [`Server::Windows`].
pub const WINDOW_SERVER: &[u8] = b"/run/wayland-0";
/// Where programs connect to [`Server::Bus`], as in Flatpak. Not where a program would put a bus of its own.
pub const BUS: &[u8] = b"/run/flatpak/bus";
/// Where programs connect to [`Server::Sound`], as in Flatpak.
pub const SOUND_SERVER: &[u8] = b"/run/flatpak/pulse/native";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ListenerState {
    pub listening: bool,
    /// Connections that nobody has accepted.
    pub waiting: usize,
    /// Counts new connections, and the end of listening.
    pub news: u64,
    /// Counts every change of `listening` and `waiting`.
    pub changes: u64,
}

/// One end of a new connection. The program that gets it holds the read end of `receive` and the write
/// end of `send`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Connection {
    pub receive: Pipe,
    pub send: Pipe,
    /// The other side.
    pub peer: Peer,
}

/// What the other side of a connection knows about a socket.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Peer {
    /// The name as the program wrote it. The host only keeps it.
    pub name: Arc<[u8]>,
    pub program: u32,
}

/// The answer to [`Pipes::connect`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Connect {
    Done(Connection),
    /// Too many are waiting. Try again when [`ListenerState::changes`] is another number.
    Full(Listener, u64),
}

/// The host's name for a pseudoterminal, `/dev/pts/<number>`: the lowest one that is free.
pub type PairNumber = u32;

/// The two ends of a pseudoterminal.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Side {
    /// `/dev/ptmx`: the program that shows the output and sends the keys.
    Screen,
    /// `/dev/pts/<number>`: programs that have it as their terminal.
    Program,
}

/// What one side of a pseudoterminal finds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairState {
    /// How many bytes this side can read.
    pub bytes: usize,
    /// A read or write would not wait.
    pub readable: bool,
    pub writable: bool,
    /// The other side is gone: for programs for good, for the screen until a program opens it again.
    pub hung_up: bool,
    /// Count what matters to a reader and to a writer on this side.
    pub read_changes: u64,
    pub write_changes: u64,
    pub terminal: Terminal,
    /// `struct winsize`: rows, columns, and the size in pixels. The host only keeps it.
    pub size: [u16; 4],
    /// Programs cannot open it by its name yet.
    pub locked: bool,
    /// The session that it belongs to, and the group that gets its signals. 0 for none.
    pub session: u32,
    pub foreground: u32,
}

/// Something new for a pseudoterminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairChange {
    Terminal(Terminal),
    /// The foreground group gets `SIGWINCH` if it is another size.
    Size([u16; 4]),
    Locked(bool),
    /// Programs cannot write until it goes on.
    Stopped(bool),
    Owner {
        session: u32,
        foreground: u32,
    },
    /// The foreground group gets `SIGHUP`, and the pair belongs to nobody.
    NoOwner,
    /// Forget what programs have not read, or what the screen has not.
    DropInput,
    DropOutput,
}

/// Pipes and what else connects programs. Several programs can hold the ends of one, so nothing here waits.
pub trait Pipes {
    /// A new pipe with both ends held once.
    fn create(&mut self, flow: Flow) -> Result<Pipe, HostError>;
    fn state(&mut self, pipe: Pipe) -> PipeState;
    /// [`Pipes::state`], [`Pipes::counter`] and [`Pipes::listener`] of all these, for a program that then waits for a
    /// change of them, of a pipe as this end sees it. A host where each question takes time asks once.
    fn look(&mut self, ends: &[(Pipe, End)], counters: &[Counter], listeners: &[Listener]) -> Seen {
        Seen {
            pipes: ends.iter().map(|(pipe, _)| self.state(*pipe)).collect(),
            counters: counters.iter().map(|c| self.counter(*c)).collect(),
            listeners: listeners.iter().map(|l| self.listener(*l)).collect(),
        }
    }
    /// [`Pipes::look`] at one end.
    fn look_at(&mut self, pipe: Pipe, end: End) -> PipeState {
        let state = self.look(&[(pipe, end)], &[], &[]).pipes.pop();
        state.unwrap_or_else(|| self.state(pipe))
    }
    /// `None` when there is nothing yet, 0 bytes when there will never be more. Stops where a write
    /// with open files ends, so that the program gets the files of one write at a time.
    fn read(&mut self, pipe: Pipe, buf: &mut [u8]) -> Result<Option<Received>, HostError>;
    /// `None` when there is no room. Up to `PIPE_BUF` (4,096) bytes are written together or not at
    /// all. `Broken` when nobody holds the other end. Takes the open files if it writes something. They
    /// belong to the first byte. A message, up to [`MAX_MESSAGE`], is never split, and can be empty. For those
    /// it is `NotFound` when the other end is gone, and `Broken` after [`Pipes::shut`].
    fn write(
        &mut self,
        pipe: Pipe,
        data: &[u8],
        passed: &mut Vec<Passed>,
    ) -> Result<Option<usize>, HostError>;
    /// Whether [`Received::from`] tells who wrote what is written from now on. Then a read also stops where what
    /// another program wrote begins. The host knows who writes.
    fn name_writers(&mut self, pipe: Pipe, named: bool);
    /// Take the open files that were on the way to a reader who is gone. The library asks after it has given
    /// back an end, and gives them back too. When a program ends without its library, that is up to the host.
    fn lost(&mut self) -> Vec<Passed>;
    fn hold(&mut self, pipe: Pipe, end: End);
    /// The pipe is gone when nobody holds any end.
    fn release(&mut self, pipe: Pipe, end: End);
    /// Copy what is in the pipe, or the next message, and leave it there.
    fn peek(&mut self, pipe: Pipe, buf: &mut [u8]) -> usize;
    /// From now on it is as if nobody held this end, although some still do and release it later. A
    /// reader still gets what was in the pipe, and then 0.
    fn shut(&mut self, pipe: Pipe, end: End);

    /// A new counter, held once.
    fn create_counter(&mut self, value: u64) -> Result<Counter, HostError>;
    fn counter(&mut self, counter: Counter) -> CounterState;
    /// False, and nothing changes, if the sum would be `u64::MAX` or more.
    fn add(&mut self, counter: Counter, value: u64) -> bool;
    /// Take everything, or `one`. `None` if the value is 0.
    fn take(&mut self, counter: Counter, one: bool) -> Option<u64>;
    /// Set the timer, and return how it was. The host only keeps it: nothing happens when it rings.
    fn set_timer(&mut self, counter: Counter, timer: Timer) -> Timer;
    /// How often the timer has rung until `now`. Those are over then ([`Timer::at`]).
    fn take_rings(&mut self, counter: Counter, now: u64) -> u64;
    fn hold_counter(&mut self, counter: Counter);
    fn release_counter(&mut self, counter: Counter);

    /// Take an address, and hold the listener once. `Exists` if another one has the address. Sockets with
    /// another flow have abstract names of their own.
    fn bind(&mut self, address: Address, flow: Flow) -> Result<Listener, HostError>;
    /// From now on programs can connect, and find this peer. Up to `backlog` and one more wait at the same
    /// time. Can be called again.
    fn listen(&mut self, listener: Listener, backlog: u32, peer: Peer);
    /// Nobody can connect any more, and those who were waiting have lost the connection. The address
    /// stays taken.
    fn stop_listening(&mut self, listener: Listener);
    /// Also for a listener that is gone: not listening, and its changes are `u64::MAX`.
    fn listener(&mut self, listener: Listener) -> ListenerState;
    /// `NotFound` when nobody listens there, `NotSupported` when a socket with another flow has the file.
    fn connect(&mut self, address: &Address, flow: Flow, from: Peer) -> Result<Connect, HostError>;
    /// The connection that has waited the longest, if there is any.
    fn accept(&mut self, listener: Listener) -> Option<Connection>;
    fn hold_listener(&mut self, listener: Listener);
    /// The address is free, and nobody can connect, when nobody holds the listener.
    fn release_listener(&mut self, listener: Listener);

    /// A new pseudoterminal, locked, whose screen is held once. The host sends the signals of its keys.
    fn create_pair(&mut self) -> Result<PairNumber, HostError>;
    /// Hold the side of the programs. `NotFound` if there is no such pair or its screen is gone, `Io` if it
    /// is locked and `unlock` is false.
    fn open_pair(&mut self, pair: PairNumber, unlock: bool) -> Result<(), HostError>;
    /// Whether [`Pipes::open_pair`] finds it.
    fn has_pair(&mut self, pair: PairNumber) -> bool;
    fn hold_pair(&mut self, pair: PairNumber, side: Side);
    /// When nobody holds the screen, the first program of the session gets `SIGHUP`. The pair is gone when nobody holds any side.
    fn release_pair(&mut self, pair: PairNumber, side: Side);
    fn pair(&mut self, pair: PairNumber, side: Side) -> PairState;
    /// The one that belongs to this session.
    fn pair_of(&mut self, session: u32) -> Option<PairNumber>;
    /// `None` when there is nothing yet. Programs get at most one line, if they want lines, and 0 bytes at
    /// the end of the input or without a screen. The screen gets `Io` when no program is left.
    fn read_pair(
        &mut self,
        pair: PairNumber,
        side: Side,
        buf: &mut [u8],
    ) -> Result<Option<usize>, HostError>;
    /// `None` when there is no room, `Io` for programs without a screen.
    fn write_pair(
        &mut self,
        pair: PairNumber,
        side: Side,
        data: &[u8],
    ) -> Result<Option<usize>, HostError>;
    fn change_pair(&mut self, pair: PairNumber, change: PairChange);
}

/// Which programs a signal goes to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Process(u32),
    /// One thread. The program is 0 when the sender did not say which one it belongs to.
    Thread {
        program: u32,
        thread: u32,
    },
    Group(u32),
    /// Every program that this one may reach, except itself.
    Others,
}

/// The programs that one terminal can control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Session {
    /// That of the program that began it.
    pub number: u32,
    /// The console belongs to it.
    pub console: bool,
    /// Nobody watches over the group that was asked about (an orphaned process group): no member has a
    /// parent that is in another group of the session and could continue it.
    pub alone: bool,
}

/// Which children a program waits for.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Children {
    Any,
    Process(u32),
    Group(u32),
}

/// How a program ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Exit(u8),
    Killed(u32),
}

/// What a program can hear about its child.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum News {
    Ended(Status),
    /// By this signal.
    Stopped(u32),
    Continued,
}

/// What one program sends another.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Letter {
    /// A signal for the program, or for the thread with this number.
    Signal(Option<u32>, Info),
    /// Somebody wants this of the program's memory, and waits for [`Processes::answer`].
    Errand(ErrandId, Errand),
}

/// No other errand ever gets the same.
pub type ErrandId = u64;

/// For [`Processes::let_in`].
pub const ANYONE: u32 = u32::MAX;

/// What a program wants with the memory of another (`process_vm_readv` and `process_vm_writev`). The other one does it: only
/// its own library knows what is there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Errand {
    Read { at: u64, len: u64 },
    Write { at: u64, data: Vec<u8> },
}

impl Errand {
    pub(crate) fn len(&self) -> u64 {
        match self {
            Errand::Read { len, .. } => *len,
            Errand::Write { data, .. } => data.len() as u64,
        }
    }
}

/// How many bytes of an [`Errand`] were read or written, up to the first that could not be, and those that were read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Carried {
    pub len: u64,
    pub data: Vec<u8>,
}

/// The Linux programs that know of each other, from the point of view of one of them. The host
/// notices when a program ends, tells its parent with `SIGCHLD`, and gives its children away.
/// It also continues a program that has stopped when somebody sends it `SIGCONT`.
pub trait Processes {
    /// The parent's number, 0 when it is not a Linux program.
    fn parent(&mut self) -> u32;
    fn group(&mut self, pid: u32) -> Result<u32, HostError>;
    /// Only for the program itself and its children, else `NotFound`. `Denied` when nobody in the
    /// session is in the group and it does not get the number of the program, and for a program that began
    /// a session or is in another one.
    fn set_group(&mut self, pid: u32, group: u32) -> Result<(), HostError>;
    /// The session of a program or a group.
    fn session(&mut self, of: Target) -> Result<Session, HostError>;
    /// Begin a session and a group with the program's own number. `Denied` if there is such a group.
    fn new_session(&mut self) -> Result<(), HostError>;
    /// Send this program `signal` when its parent ends, 0 for none (`PR_SET_PDEATHSIG`). Its children start with none.
    fn end_with_parent(&mut self, signal: u32);
    /// Whether all other processes that have the same root folder as this one, also when one of them changes it
    /// ([`Process::shares_folder`]), are locked in ([`Host::confine`]).
    ///
    /// [`Process::shares_folder`]: crate::Process::shares_folder
    fn sharers_are_confined(&mut self) -> bool;
    /// Signal 0 only checks that somebody is there (`NotFound`).
    fn send(&mut self, target: Target, info: Info) -> Result<(), HostError>;
    /// Take the next thing that somebody sent to this program.
    fn next_letter(&mut self) -> Option<Letter>;
    /// Let `who`, a program that this one can name, and all that it starts at the memory of this program, as those that
    /// have started it are: [`ANYONE`], or 0 for nobody more.
    fn let_in(&mut self, _who: u32) -> Result<(), HostError> {
        Err(HostError::NotSupported)
    }
    /// `thread` of this program wants this of the program with the thread `of`, instead of what it wanted before.
    /// `NotFound` when there is none that it can name, `Denied` when it may not do that.
    fn send_errand(
        &mut self,
        _thread: u32,
        _of: u32,
        _errand: Errand,
    ) -> Result<ErrandId, HostError> {
        Err(HostError::NotSupported)
    }
    /// What came of it, once. `None` if that is not known yet, and `NotFound` when the other program has ended.
    fn take_answer(&mut self, _id: ErrandId) -> Option<Result<Carried, HostError>> {
        Some(Err(HostError::NotSupported))
    }
    /// What came of [`Letter::Errand`].
    fn answer(&mut self, _id: ErrandId, _result: Result<Carried, HostError>) {}
    /// These threads have ended, and nobody can send them signals any more.
    fn threads_ended(&mut self, numbers: &[u32]);
    /// Take the news from one of these children: `WEXITED`, `WSTOPPED` and `WCONTINUED` in `events`
    /// say which. With `WNOWAIT` it stays news. `None` when there is none, `NotFound` when there are no
    /// such children.
    fn reap(&mut self, which: Children, events: u32) -> Result<Option<(u32, News)>, HostError>;
    /// This signal stops the program. False when it goes on, because nobody could continue it or somebody
    /// already has.
    fn stop(&mut self, signal: u32) -> bool;

    /// Others can know this about the program now.
    fn introduce(&mut self, _about: &About) {}
    /// What this program can know about one that exists.
    fn known(&mut self, _pid: u32) -> Option<Known> {
        None
    }

    /// Make a child that borrows this program's memory and processor (`vfork`), and return its
    /// number. Until [`Processes::give_back`] this program does not run, and the host acts for the
    /// child: this whole trait and [`Files::lock`] are about that. A child can do the same again.
    /// It is the `first` of a new namespace for numbers if the program asked for that ([`Process::new_namespaces`]):
    /// it can name nobody outside of it. `NoSpace` when there are too many of those in each other.
    ///
    /// [`Process::new_namespaces`]: crate::Process::new_namespaces
    fn borrow(&mut self, first: bool) -> Result<u32, HostError>;
    /// The child has ended, or has a process of its own (`None`, after [`Outcome::Spawn`]). The host
    /// acts for its parent again.
    ///
    /// [`Outcome::Spawn`]: crate::Outcome::Spawn
    fn give_back(&mut self, ended: Option<Status>);
    /// Make sure that there can be an empty process for the child that borrows, so that starting it
    /// cannot fail any more.
    fn prepare(&mut self) -> Result<(), HostError>;
}

/// Where in a file a [`Work`] is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Spot {
    At(u64),
    /// At the position of the open file, which moves along.
    Next(OpenFile),
}

/// One step of a system call that has to ask somebody, and that the host can do while other threads go on ([`Host::later`]).
#[derive(Debug)]
pub enum Work<'a> {
    /// [`Files::read_file`] and [`Files::read_next`].
    Read(Node, Spot, &'a mut [u8]),
    /// [`Files::write_file`] and [`Files::write_next`].
    Write(Node, Spot, &'a [u8]),
    /// [`Files::sync`]. It comes to 0 bytes.
    Sync,
}

/// The same for [`Network::receive`], not to look only, and [`Network::send`].
#[derive(Debug)]
pub enum NetWork<'a> {
    Receive(NetSocket, &'a mut [u8]),
    Send(NetSocket, Option<Remote>, &'a [u8]),
}

/// What becomes of a [`Work`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Later<T> {
    /// Do it now, in the usual way.
    Now,
    /// It is about to be done, or somebody else is busy at the same place. The thread's call ends with [`Outcome::Wait`]
    /// and is repeated, and then the host is told of the same step again.
    ///
    /// [`Outcome::Wait`]: crate::Outcome::Wait
    Soon,
    /// It was done. It can be less than was asked for, as with the usual way.
    Done(T),
}

/// Something to wait for.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Source {
    /// Reading from the console would not wait.
    ConsoleInput,
    /// There is something to read, or nobody writes any more.
    PipeReadable(Pipe),
    /// There is room for `PIPE_BUF` bytes, or nobody reads any more.
    PipeWritable(Pipe),
    /// [`PipeState::reader_changes`] or `writer_changes`, for this end, is not this number any more.
    PipeChanged(Pipe, End, u64),
    /// [`OpenState::flags`] are not these any more.
    FlagsChanged(OpenFile, u32),
    /// [`CounterState::changes`] is not this number any more.
    CounterChanged(Counter, u64),
    /// [`ListenerState::changes`] is not this number any more.
    ListenerChanged(Listener, u64),
    /// [`Pipes::read_pair`] or [`Pipes::write_pair`] would not wait.
    PairReadable(PairNumber, Side),
    PairWritable(PairNumber, Side),
    /// [`PairState::read_changes`] and `write_changes` are not these any more.
    PairChanged(PairNumber, Side, [u64; 2]),
    /// [`WatcherState::changes`](crate::WatcherState::changes) is not this number any more.
    WatcherChanged(Watcher, u64),
    /// [`Processes::reap`] has an answer.
    Child(Children, u32),
    /// [`Files::lock`] has nothing in its way.
    Unlocked(Node, Lock),
    /// [`Processes::take_answer`] has one.
    Answered(ErrandId),
    /// [`NetState::changes`] are not these numbers any more.
    NetChanged(NetSocket, u32, u32),
    /// This time of [`Clock::Monotonic`] is there. The library never asks the host for it.
    Time(u64),
}

impl Source {
    /// The pipe that it is about, and the end that waits.
    pub(crate) fn pipe(&self) -> Option<(Pipe, End)> {
        match *self {
            Source::PipeReadable(pipe) => Some((pipe, End::Read)),
            Source::PipeWritable(pipe) => Some((pipe, End::Write)),
            Source::PipeChanged(pipe, end, _) => Some((pipe, end)),
            _ => None,
        }
    }

    /// Whether it stays ready for ever once it is: something was counted since.
    pub(crate) fn stays_ready(&self) -> bool {
        matches!(
            self,
            Source::PipeChanged(..)
                | Source::CounterChanged(..)
                | Source::ListenerChanged(..)
                | Source::PairChanged(..)
                | Source::WatcherChanged(..)
                | Source::Answered(_)
        )
    }
}

/// Floating point and vector registers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedState {
    /// The parts that the processor and the system support (`XCR0`), without those that a program has
    /// to ask for (AMX).
    pub features: u64,
    /// The standard form of the `XSAVE` instruction, at least 576 bytes.
    pub bytes: Vec<u8>,
}

/// What the translation needs from the system below it. Nothing here waits. The current thread is the
/// one that the library was called for.
/// On Toren that is the native system calls
/// and IPC; in the tests it is a traced process on Linux.
///
/// The library checks every address against its own map of the program before it calls the host,
/// but the program can change its memory by other means, so the host must still answer
/// [`HostError::Fault`] instead of crashing.
pub trait Host {
    type Files: Files;
    type Pipes: Pipes;
    type Processes: Processes;

    fn files(&mut self) -> &mut Self::Files;
    fn pipes(&mut self) -> &mut Self::Pipes;
    fn processes(&mut self) -> &mut Self::Processes;
    /// Who watches the files.
    fn watching(&mut self) -> &mut dyn Watching;
    /// `None` for a host that never has a graphics card.
    fn cards(&mut self) -> Option<&mut dyn Cards> {
        None
    }
    /// `None` for a program without a network.
    fn network(&mut self) -> Option<&mut dyn Network> {
        None
    }
    /// Take the network away from this process, which has no sockets there, and from all that it starts from now on.
    fn leave_network(&mut self) {}
    /// Put a socket of the network on its way to another program, held once. It stays here too.
    fn send_socket(&mut self, _: NetSocket) -> Result<SentSocket, NetError> {
        Err(NetError::Elsewhere)
    }
    /// It has arrived: this process has it now, held once. That works once, and does not end the hold on `sent`.
    fn receive_socket(&mut self, _sent: SentSocket, _: Transport) -> Result<NetSocket, NetError> {
        Err(NetError::Elsewhere)
    }
    fn hold_sent(&mut self, _: SentSocket) {}
    /// Without a hold it is gone, if nobody has received it.
    fn release_sent(&mut self, _: SentSocket) {}

    /// Whether the host does this step while other threads go on. After [`Later::Soon`] the thread's call is made again until
    /// the step is done, also if a signal has come; the host forgets a step whose call ended without asking for it.
    fn later(&mut self, _: Work<'_>) -> Later<Result<usize, HostError>> {
        Later::Now
    }
    fn later_in_network(&mut self, _: NetWork<'_>) -> Later<Result<(usize, Remote), NetError>> {
        Later::Now
    }

    fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError>;
    fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError>;
    /// Put `new` at `addr`, a multiple of 4, if `old` is there: in one step for the other threads of the
    /// program, which may be running. Returns what was there.
    fn exchange(&mut self, addr: u64, old: u32, new: u32) -> Result<u32, HostError>;

    /// Map zeroed pages at exactly `addr`, where nothing is mapped. Page-aligned.
    fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError>;
    /// Map a part of a program file that is code: pages that can be read and executed, with `code` at `at`
    /// and zeroes around it, at `addr` where nothing is mapped. This is all that loading a program asks for
    /// as executable, so a host may refuse to make other memory executable (`NotSupported`).
    fn map_code(&mut self, addr: u64, len: u64, at: u64, code: &[u8]) -> Result<(), HostError> {
        debug_assert!(at >= addr);
        self.map(addr, len, Protection::ReadWrite)?;
        self.write_memory(at, code)?;
        self.protect(addr, len, Protection::ReadExecute)
    }
    /// Whether [`Host::map_filled`] works, and page faults of the program come to
    /// [`Process::fault`](crate::Process::fault).
    fn can_map_filled(&self) -> bool {
        false
    }
    /// Map pages at exactly `addr`, where nothing is mapped, that hold a copy of `data`, whole pages of at most
    /// 64 KiB. No thread of the program may see them before they do.
    fn map_filled(&mut self, _addr: u64, _data: &[u8], _: Protection) -> Result<(), HostError> {
        Err(HostError::NotSupported)
    }
    /// Map at exactly `addr`, where nothing is mapped, the pages of `file` from `offset`: whole pages inside one 64 KiB part of
    /// it, and as many of the next parts as it likes, up to `len`. For the program they are as from [`Host::map_filled`], but
    /// others can have the same ones as long as nobody writes there. Returns how many bytes of the file were mapped: no page after
    /// the one with the last of them. With `NotSupported` the library reads the file instead.
    fn map_same(
        &mut self,
        _addr: u64,
        _len: u64,
        _: Protection,
        _file: Node,
        _offset: u64,
    ) -> Result<u64, HostError> {
        Err(HostError::NotSupported)
    }
    /// Map pages of a file at exactly `addr`, where nothing is mapped: all programs that map them, and
    /// all that read and write the file, see the same bytes. A host that cannot do it says
    /// `NotSupported`. The host keeps the pages as long as they are mapped.
    fn map_file(
        &mut self,
        addr: u64,
        len: u64,
        prot: Protection,
        file: SharedFile,
    ) -> Result<(), HostError> {
        let _ = (addr, len, prot, file);
        Err(HostError::NotSupported)
    }
    /// Map at exactly `addr`, where nothing is mapped, whole pages of `file` from `offset`, inside one 64 KiB part of it, to
    /// read: as with [`Host::map_file`]. With `NotSupported` the program gets a copy instead. That is as good if no program can
    /// change the file in its memory, so the host does this only if one may.
    fn map_changing(
        &mut self,
        _addr: u64,
        _len: u64,
        _file: Node,
        _offset: u64,
    ) -> Result<(), HostError> {
        Err(HostError::NotSupported)
    }
    /// Remove mapped pages. The whole range is mapped.
    fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError>;
    /// Change the access of mapped pages. The whole range is mapped.
    fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError>;

    /// Set the current thread's bases. A host that needs GS for itself may refuse any but 0 there
    /// (`NotSupported`).
    fn set_bases(&mut self, bases: Bases) -> Result<(), HostError>;
    /// Let the current thread run 32-bit code: with segment 0x23, and segment 0x63 for data, which begins at
    /// `base`. What FS holds stays. A host without it runs only 64-bit programs.
    fn set_data32(&mut self, base: u32) -> Result<(), HostError> {
        let _ = base;
        Err(HostError::NotSupported)
    }

    fn extended_state(&mut self) -> Result<ExtendedState, HostError>;
    /// Load a state of the same size, or the initial one if `bytes` is empty. The program may have
    /// written it, so it can be invalid.
    fn set_extended_state(&mut self, bytes: &[u8]) -> Result<(), HostError>;

    /// Write to the console and return how many bytes were taken (at least one).
    fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError>;
    /// Return how many bytes were read, 0 at the end of the input. Only called when
    /// [`Source::ConsoleInput`] is ready.
    fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError>;
    /// Columns and rows, 0 if they are not known, or `None` when the program does not run on a terminal.
    fn console_size(&mut self) -> Option<(u16, u16)>;
    /// The settings of the terminal, which all programs on it share.
    fn terminal(&mut self) -> Terminal;
    /// Change them, for what is typed from now on. Only called when there is a terminal.
    fn set_terminal(&mut self, terminal: &Terminal);
    /// Drop what was typed and not read yet.
    fn drop_console_input(&mut self);

    fn now(&mut self, clock: Clock) -> u64;
    /// Bytes of memory that the program can have, and how many of them are free.
    fn memory(&mut self) -> [u64; 2];
    /// Whether something can be done with `source` now, without waiting.
    fn is_ready(&mut self, source: Source) -> bool;
    /// [`Host::is_ready`] for each of these. A host where each question takes time asks once.
    fn are_ready(&mut self, sources: &[Source]) -> Vec<bool> {
        sources
            .iter()
            .map(|source| self.is_ready(*source))
            .collect()
    }
    /// Start a thread in the program's memory, with these registers and these bases, and return its
    /// number, which is also its key (see [`Process::thread`](crate::Process::thread)): one that no
    /// program and no thread has. It must not run before the current call has returned.
    fn new_thread(&mut self, registers: &Registers, bases: Bases) -> Result<u32, HostError>;
    /// Stop all threads but the current one for good. None of them may run after this.
    fn end_other_threads(&mut self);
    /// Call [`Process::look`](crate::Process::look) at `deadline`, as for a signal from another
    /// program. Replaces the deadline from before, `u64::MAX` for none.
    fn interrupt_at(&mut self, deadline: u64);
    fn yield_now(&mut self);
    /// Take away from this process, and from all that it starts from now on, everything but what it holds: it finds no
    /// more files, sockets or programs, and has no terminal. Of the files that it holds it can use these. There is no way
    /// back, and nothing that the process had read before may be left in the host's memory. After an error it is as it was;
    /// a host that cannot go back ends the process instead.
    fn confine(&mut self, files: Vec<FileAccess>) -> Result<(), HostError> {
        let _ = files;
        Err(HostError::NotSupported)
    }
    fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError>;
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::memory::PAGE;
    use crate::ram::{PipeTable, Tree};
    use crate::{Outcome, Process};
    use std::collections::BTreeMap;

    pub struct Page {
        pub prot: Protection,
        pub data: Vec<u8>,
    }

    /// No other program.
    #[derive(Default)]
    pub struct Alone {
        /// How many programs wait while a child has their memory.
        pub lenders: u32,
    }

    impl Processes for Alone {
        fn parent(&mut self) -> u32 {
            0
        }

        fn group(&mut self, _pid: u32) -> Result<u32, HostError> {
            Err(HostError::NotFound)
        }

        fn set_group(&mut self, _pid: u32, _group: u32) -> Result<(), HostError> {
            Err(HostError::NotFound)
        }

        fn session(&mut self, _of: Target) -> Result<Session, HostError> {
            Err(HostError::NotFound)
        }

        fn new_session(&mut self) -> Result<(), HostError> {
            Err(HostError::Denied)
        }

        fn end_with_parent(&mut self, _signal: u32) {}

        fn sharers_are_confined(&mut self) -> bool {
            true
        }

        fn send(&mut self, _target: Target, _info: Info) -> Result<(), HostError> {
            Err(HostError::NotFound)
        }

        fn threads_ended(&mut self, _: &[u32]) {}

        fn next_letter(&mut self) -> Option<Letter> {
            None
        }

        fn reap(&mut self, _: Children, _: u32) -> Result<Option<(u32, News)>, HostError> {
            Err(HostError::NotFound)
        }

        fn stop(&mut self, _signal: u32) -> bool {
            false
        }

        fn borrow(&mut self, _first: bool) -> Result<u32, HostError> {
            self.lenders += 1;
            Ok(100 + self.lenders)
        }

        fn give_back(&mut self, _ended: Option<Status>) {
            self.lenders = self.lenders.checked_sub(1).expect("a child that borrows");
        }

        fn prepare(&mut self) -> Result<(), HostError> {
            assert!(self.lenders > 0);
            Ok(())
        }
    }

    /// What another program does with the pipes.
    pub type Other = fn(&mut PipeTable);

    /// A host in memory. It panics when the library breaks the contract of [`Host`].
    #[derive(Default)]
    pub struct TestHost {
        pub pages: BTreeMap<u64, Page>,
        pub bases: Bases,
        pub output: Vec<u8>,
        pub errors: Vec<u8>,
        pub input: Vec<u8>,
        pub size: Option<(u16, u16)>,
        pub terminal: Terminal,
        pub time: u64,
        pub tree: Tree,
        pub pipes: PipeTable,
        pub alone: Alone,
        pub network: Option<Box<dyn Network>>,
        /// Empty for the initial state.
        pub extended: Vec<u8>,
        /// The most bytes one console call takes; 0 for no limit.
        pub console_limit: usize,
        pub interrupt_at: Option<u64>,
        /// How many were started.
        pub threads: u32,
        /// No page is left for `map_filled`.
        pub full: bool,
        /// How much less is free than at first ([`Host::memory`]).
        pub taken: u64,
        /// How often `map_same` worked, if it does.
        pub same: Option<u32>,
        /// Another program, and how often this one uses the pipes before it does.
        pub other: Option<(u32, Other)>,
        /// A step that was done while the call waits for it, and what the program will be told.
        pub step: Option<(String, Done, Vec<u8>)>,
        /// Do every step at once.
        pub at_once: bool,
    }

    #[derive(Clone, Copy)]
    pub enum Done {
        File(Result<usize, HostError>),
        Network(Result<(usize, Remote), NetError>),
    }

    /// One system call of the only thread. Time passes at once while it waits.
    pub fn syscall(p: &mut Process, host: &mut TestHost, registers: &mut Registers) -> Outcome {
        let thread = p.thread();
        loop {
            match p.syscall(host, thread, registers) {
                Outcome::Wait => {}
                end => return end,
            }
            if !p.can_continue(host, thread) && host.other.is_some() {
                host.let_other();
            } else if !p.can_continue(host, thread) {
                let end = p
                    .wakes_at(thread)
                    .min(host.interrupt_at.unwrap_or(u64::MAX));
                assert_ne!(end, u64::MAX, "the program would wait forever");
                host.time = host.time.max(end);
                p.look(host);
            }
        }
    }

    fn pages(addr: u64, len: u64) -> impl Iterator<Item = u64> {
        assert!(
            addr.is_multiple_of(PAGE) && len.is_multiple_of(PAGE) && len > 0,
            "{addr:#x}+{len:#x}"
        );
        (addr..addr + len).step_by(PAGE as usize)
    }

    impl TestHost {
        fn let_other(&mut self) {
            let other = self.other.take().expect("another program");
            other.1(&mut self.pipes);
        }
    }

    impl Host for TestHost {
        type Files = Tree;
        type Pipes = PipeTable;
        type Processes = Alone;

        fn processes(&mut self) -> &mut Alone {
            &mut self.alone
        }

        fn watching(&mut self) -> &mut dyn Watching {
            &mut self.tree.opens
        }

        /// Every step is done later, and the call has to come to the same one again.
        fn later(&mut self, work: Work<'_>) -> Later<Result<usize, HostError>> {
            if self.at_once {
                return Later::Now;
            }
            let (what, mut buf) = match &work {
                Work::Read(file, spot, buf) => {
                    (format!("read {file} {spot:?}"), vec![0; buf.len()])
                }
                Work::Write(file, spot, data) => {
                    (format!("write {file} {spot:?} {data:?}"), Vec::new())
                }
                Work::Sync => ("sync".into(), Vec::new()),
            };
            if let Some((step, Done::File(done), bytes)) = self.step.take() {
                assert_eq!(step, what);
                if let (Work::Read(_, _, buf), Ok(n)) = (work, done) {
                    buf[..n].copy_from_slice(&bytes[..n]);
                }
                return Later::Done(done);
            }
            let done = match work {
                Work::Read(file, Spot::At(at), _) => self.tree.read_file(file, at, &mut buf),
                Work::Read(file, Spot::Next(open), _) => self.tree.read_next(open, file, &mut buf),
                Work::Write(file, Spot::At(at), data) => self.tree.write_file(file, at, data),
                Work::Write(file, Spot::Next(open), data) => self.tree.write_next(open, file, data),
                Work::Sync => self.tree.sync().map(|()| 0),
            };
            self.step = Some((what, Done::File(done), buf));
            Later::Soon
        }

        fn later_in_network(
            &mut self,
            work: NetWork<'_>,
        ) -> Later<Result<(usize, Remote), NetError>> {
            if self.at_once {
                return Later::Now;
            }
            let (what, mut buf) = match &work {
                NetWork::Receive(socket, buf) => (format!("receive {socket}"), vec![0; buf.len()]),
                NetWork::Send(socket, to, data) => {
                    (format!("send {socket} {to:?} {data:?}"), Vec::new())
                }
            };
            if let Some((step, Done::Network(done), bytes)) = self.step.take() {
                assert_eq!(step, what);
                if let (NetWork::Receive(_, buf), Ok((n, _))) = (work, done) {
                    buf[..n].copy_from_slice(&bytes[..n]);
                }
                return Later::Done(done);
            }
            let network = self.network.as_mut().expect("a network");
            let done = match work {
                NetWork::Receive(socket, _) => network.receive(socket, &mut buf, false),
                NetWork::Send(socket, to, data) => network
                    .send(socket, to, data)
                    .map(|n| (n, Remote::default())),
            };
            self.step = Some((what, Done::Network(done), buf));
            Later::Soon
        }

        fn network(&mut self) -> Option<&mut dyn Network> {
            Some(&mut **self.network.as_mut()?)
        }

        fn leave_network(&mut self) {
            self.network = None;
        }

        fn send_socket(&mut self, socket: NetSocket) -> Result<SentSocket, NetError> {
            self.hold_sent(socket);
            Ok(socket)
        }

        fn receive_socket(
            &mut self,
            sent: SentSocket,
            _: Transport,
        ) -> Result<NetSocket, NetError> {
            self.hold_sent(sent);
            Ok(sent)
        }

        fn hold_sent(&mut self, sent: SentSocket) {
            self.network.as_mut().unwrap().hold(sent);
        }

        fn release_sent(&mut self, sent: SentSocket) {
            self.network.as_mut().unwrap().release(sent);
        }

        fn pipes(&mut self) -> &mut PipeTable {
            match &mut self.other {
                Some((0, _)) => self.let_other(),
                Some((left, _)) => *left -= 1,
                None => {}
            }
            &mut self.pipes
        }

        fn files(&mut self) -> &mut Tree {
            &mut self.tree
        }

        fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError> {
            for (at, byte) in (addr..).zip(buf) {
                let page = self
                    .pages
                    .get(&(at & !(PAGE - 1)))
                    .filter(|p| p.prot.readable())
                    .ok_or(HostError::Fault)?;
                *byte = page.data[(at % PAGE) as usize];
            }
            Ok(())
        }

        fn exchange(&mut self, addr: u64, old: u32, new: u32) -> Result<u32, HostError> {
            let mut there = [0; 4];
            self.read_memory(addr, &mut there)?;
            if there == old.to_le_bytes() {
                self.write_memory(addr, &new.to_le_bytes())?;
            }
            Ok(u32::from_le_bytes(there))
        }

        fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError> {
            for (at, byte) in (addr..).zip(data) {
                let page = self
                    .pages
                    .get_mut(&(at & !(PAGE - 1)))
                    .filter(|p| p.prot.writable());
                page.ok_or(HostError::Fault)?.data[(at % PAGE) as usize] = *byte;
            }
            Ok(())
        }

        fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
            for at in pages(addr, len) {
                let old = self.pages.insert(
                    at,
                    Page {
                        prot,
                        data: vec![0; PAGE as usize],
                    },
                );
                assert!(old.is_none(), "page {at:#x} mapped twice");
            }
            Ok(())
        }

        fn can_map_filled(&self) -> bool {
            true
        }

        fn map_filled(
            &mut self,
            addr: u64,
            data: &[u8],
            prot: Protection,
        ) -> Result<(), HostError> {
            if self.full {
                return Err(HostError::NoMemory);
            }
            self.map(addr, data.len() as u64, Protection::ReadWrite)?;
            self.write_memory(addr, data)?;
            self.protect(addr, data.len() as u64, prot)
        }

        fn map_same(
            &mut self,
            addr: u64,
            len: u64,
            prot: Protection,
            file: Node,
            offset: u64,
        ) -> Result<u64, HostError> {
            assert!(offset % 0x1_0000 + len <= 0x4_0000 && offset.is_multiple_of(PAGE));
            assert!(prot.readable());
            let count = self.same.ok_or(HostError::NotSupported)?;
            // One part, or two, and so on.
            let len = len.min(0x1_0000 * (1 + u64::from(count % 4)) - offset % 0x1_0000);
            let mut data = vec![0; len as usize];
            let there = self.tree.read_file(file, offset, &mut data)?;
            data.truncate(there.next_multiple_of(PAGE as usize));
            if there > 0 {
                self.map_filled(addr, &data, prot)?;
            }
            self.same = Some(count + 1);
            Ok(there as u64)
        }

        fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError> {
            for at in pages(addr, len) {
                self.pages.remove(&at).expect("unmapped page");
            }
            Ok(())
        }

        fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
            for at in pages(addr, len) {
                self.pages.get_mut(&at).expect("unmapped page").prot = prot;
            }
            Ok(())
        }

        fn set_bases(&mut self, bases: Bases) -> Result<(), HostError> {
            self.bases = bases;
            Ok(())
        }

        fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError> {
            let n = if self.console_limit == 0 {
                data.len()
            } else {
                data.len().min(self.console_limit)
            };
            match stream {
                Stream::Output => self.output.extend_from_slice(&data[..n]),
                Stream::Error => self.errors.extend_from_slice(&data[..n]),
            }
            Ok(n)
        }

        fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError> {
            let n = buf.len().min(self.input.len());
            buf[..n].copy_from_slice(&self.input[..n]);
            self.input.drain(..n);
            Ok(n)
        }

        fn extended_state(&mut self) -> Result<ExtendedState, HostError> {
            self.extended.resize(832, 0);
            Ok(ExtendedState {
                features: 7,
                bytes: self.extended.clone(),
            })
        }

        fn set_extended_state(&mut self, bytes: &[u8]) -> Result<(), HostError> {
            assert!(bytes.is_empty() || bytes.len() == 832);
            self.extended = bytes.into();
            Ok(())
        }

        fn console_size(&mut self) -> Option<(u16, u16)> {
            self.size
        }

        fn terminal(&mut self) -> Terminal {
            self.terminal
        }

        fn set_terminal(&mut self, terminal: &Terminal) {
            self.terminal = *terminal;
        }

        fn drop_console_input(&mut self) {
            self.input.clear();
        }

        fn memory(&mut self) -> [u64; 2] {
            [1 << 30, (1 << 29) - self.taken]
        }

        fn now(&mut self, clock: Clock) -> u64 {
            match clock {
                Clock::Real => self.time + 1_000_000_000_000,
                Clock::Monotonic => self.time,
            }
        }

        fn is_ready(&mut self, source: Source) -> bool {
            match source {
                Source::ConsoleInput => !self.input.is_empty(),
                Source::Unlocked(file, lock) => self.tree.find_lock(file, lock).is_none(),
                Source::Answered(_) => true,
                Source::WatcherChanged(watcher, seen) => {
                    self.tree.opens.watcher(watcher).changes != seen
                }
                Source::NetChanged(socket, came, went) => {
                    let network = self.network.as_mut().expect("a network");
                    network.state(socket).changes != [came, went]
                }
                source => self.pipes().is_ready(source),
            }
        }

        fn new_thread(&mut self, _: &Registers, _: Bases) -> Result<u32, HostError> {
            self.threads += 1;
            Ok(1000 + self.threads)
        }

        fn end_other_threads(&mut self) {}

        fn interrupt_at(&mut self, deadline: u64) {
            self.interrupt_at = Some(deadline);
        }

        fn yield_now(&mut self) {}

        fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError> {
            buf.fill(0xA5);
            Ok(())
        }
    }
}
