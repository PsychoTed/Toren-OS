// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program's side of what Linux programs share: files, pipes and each other. `service.rs` is the
//! other side.
//!
//! What the files hold comes straight from Toren's file service, for which every program has the same
//! capability. The service for the programs only knows what is open, held and locked.

use super::host::{Direct, FileService, Folders};
use super::lock::{self, Guard};
use super::room::{self, Room};
use super::{NOT_STARTED, direct};
use crate::files::Disk;
use crate::files::told::Since;
use crate::text::label;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ptr::NonNull;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Error, Handle, LABEL_MAX, Message, Notification, OwnedHandle, exit,
    own_label,
};
use toren_linux::shared::{Channel, FileAccess, Member, add_entries, enter, is_of_group};
use toren_linux::{
    About, Carried, Children, End, Entry, Errand, ErrandId, Files, HostError, Info, Kind, Known,
    Letter, Lock, LockOwner, Metadata, Namespaces, News, Node, OpenFile, OpenState, Opened, Pipe,
    Processes, Session, Spot, Status, Target, Walk, walk_one,
};

const PROTOCOL: u16 = 0x4C58;
const VERSION: u16 = 1;
/// The most that one message holds.
pub const PIECE: usize = MAX_MESSAGE - HEADER_SIZE;
/// The answer to a request that no runtime makes.
pub const REFUSED: u32 = 0;
/// A part of a request that goes on with the next message.
pub const MORE: u32 = 1;
/// The last part. The answer is how long the whole answer is (u32), and its first part.
pub const LAST: u32 = 2;
/// The next part of the answer.
pub const REST: u32 = 3;
/// What a new process (u32) needs: this endpoint and its notification, as capabilities.
pub const ACCESS: u32 = 4;
/// The capability is the new process (u32), which the service keeps.
pub const STARTED: u32 = 5;
/// The process (u32) could not be started.
pub const LOST: u32 = 6;
/// A capability for memory of a file that is only memory: `u64` file, `u64` where in it, `u64` for how many
/// bytes, `u8` 1 to write. The answer is where in the file the memory starts (u64), and how long it is (u64),
/// which can be less than asked for. Empty, and without a capability, if there is none.
pub const MAP: u32 = 7;
pub const MAP_REQUEST: usize = 25;
/// Only from a confined process: the capabilities for the files that it may use (ADR-0063, point 4), one for each of its
/// folders, instead of those for the folders themselves. The service keeps them in step with what the process holds. An answer
/// has as many as fit in a message, and the next request gets the next ones. Without capabilities there are no more, or one
/// is missing.
pub const DOOR: u32 = 8;
/// The memory of a pipe (u64) that an answer offered, and what wakes the process at its other end, as capabilities. Without them
/// if there is none any more.
pub const DIRECT: u32 = 9;
/// The capability is a socket of the network for another program. The answer is its number (u64), or empty if there is no room or
/// the process may not.
pub const SEND_SOCKET: u32 = 10;
/// The socket with this number (u64), which the process got from another program. Without a capability if somebody has it already.
pub const RECEIVE_SOCKET: u32 = 11;
/// Memory for what does not fit in a message ([`Room`]), as a capability. Without it if there is none for this process, or it has it
/// already. From then on a long answer is there and not in the messages, if it fits.
pub const ROOM: u32 = 12;
/// As [`LAST`], but the whole request is in that memory. The payload is how long it is (u32).
pub const THERE: u32 = 13;

/// In a process's notification: there may be something for a thread that waits.
pub const CHANGED: u64 = 1;
/// And: a program in it got a signal.
pub const SIGNAL: u64 = 2;
/// And: a program watches files.
pub const WATCHED: u64 = 4;
/// From another thread of the same process: this thread can go on.
pub const GO_ON: u64 = 8;
/// From another program: there is something new in the memory of a pipe. The service knows nothing of it.
pub const DIRECT_NEWS: u64 = 16;

/// Put a message together. The parts fit in one ([`PIECE`]).
pub fn message<'a>(
    buf: &'a mut [u8; MAX_MESSAGE],
    op: u32,
    parts: &[&[u8]],
) -> Result<Message<'a>, Error> {
    let mut end = HEADER_SIZE;
    for part in parts {
        let start = end;
        end += part.len();
        let room = buf.get_mut(start..end).ok_or(Error::InvalidArgument)?;
        room.copy_from_slice(part);
    }
    let len = end - HEADER_SIZE;
    header(buf, PROTOCOL, VERSION, op, 0, len).map_err(|_| Error::InvalidArgument)?;
    let mut message = Message::new(buf)?;
    message.set_len(end)?;
    Ok(message)
}

/// The op and the payload.
pub fn read(message: &[u8]) -> Option<(u32, &[u8])> {
    let packet = Packet::decode(message).ok()?;
    let ours = packet.protocol == PROTOCOL && packet.version == VERSION;
    ours.then_some((packet.op, packet.payload))
}

/// The number at the start of a payload, and the rest.
pub fn number(payload: &[u8]) -> Option<(u32, &[u8])> {
    let (number, rest) = payload.split_first_chunk()?;
    Some((u32::from_le_bytes(*number), rest))
}

pub fn map_request(request: &[u8; MAP_REQUEST]) -> (Node, u64, u64, bool) {
    let (numbers, _) = request.as_chunks();
    let [file, at, len] = core::array::from_fn(|i| u64::from_le_bytes(numbers[i]));
    (file, at, len, request[MAP_REQUEST - 1] == 1)
}

/// The way to the service, for one thread at a time. While a thread asks without the library's lock, it has this.
pub struct Link {
    /// `None` while `away` has it.
    asker: Option<Box<Asker>>,
    /// From [`Channel::start`] to [`Channel::finish`].
    away: Option<NonNull<Away>>,
}

/// A thread has it from [`Channel::start`], which it calls with the library's lock, until it has the answer. Whoever takes it
/// with the library's lock too ([`Channel::finish`]) finds the answer.
static ASKS: lock::Lock<()> = lock::Lock::empty();

/// In a new process or a copy, as [`lock::Lock::renew`].
pub fn renew() -> Result<(), Error> {
    ASKS.renew()
}

struct Away {
    asker: Box<Asker>,
    request: Vec<u8>,
    answer: Vec<u8>,
}

/// A question for a thread to ask without the library's lock.
pub struct Asking {
    away: NonNull<Away>,
    _asks: Guard<'static, ()>,
}

impl Asking {
    /// The process makes no copy of itself meanwhile, so this can use the heap.
    pub fn run(self) {
        // SAFETY: from `Box::leak` in `start`, and `finish` does not touch it before it gets `ASKS`, which is given back after this.
        let away = unsafe { &mut *self.away.as_ptr() };
        away.asker.call(&away.request, &mut away.answer);
    }
}

/// Requests to the service. Without it nothing works any more, so every failure ends this process.
pub struct Asker {
    service: Endpoint,
    /// This is the process of the first program, which the shell waits for.
    first: bool,
    /// For each request and its answer. Cleared after use as far as it was written, like the heap.
    buffer: Box<[u8; MAX_MESSAGE]>,
    /// For long requests and answers, from the first one on.
    room: Option<Room>,
    /// It has asked for that.
    asked: bool,
}

fn gone() -> ! {
    super::fail("the service for Linux programs is gone")
}

impl Link {
    fn new(service: Handle, first: bool) -> Link {
        Link {
            asker: Some(Box::new(Asker {
                service: Endpoint(service),
                first,
                buffer: Box::new([0; MAX_MESSAGE]),
                room: None,
                asked: false,
            })),
            away: None,
        }
    }

    fn asker(&mut self) -> &mut Asker {
        match &mut self.asker {
            Some(asker) => asker,
            // `Member` finishes one before it begins the next.
            None => super::fail("two questions to the service at once"),
        }
    }
}

impl Asker {
    /// Returns the answer's payload, and hands its capabilities to `take`.
    fn ask(
        &mut self,
        op: u32,
        parts: &[&[u8]],
        cap: Option<OwnedHandle>,
        mut take: impl FnMut(&[u8], &mut dyn Iterator<Item = Handle>),
    ) {
        let Ok(mut request) = message(&mut self.buffer, op, parts) else {
            gone();
        };
        let asked = request.bytes().len();
        if let Some(cap) = &cap
            && request.push_cap(cap.handle()).is_err()
        {
            gone();
        }
        if self.service.call(&mut request, Deadline::Never).is_err() {
            if !self.first {
                // The first program has ended, and with it the command. That is nothing to report.
                exit(NOT_STARTED);
            }
            gone();
        }
        match read(request.bytes()) {
            Some((answer, payload)) if answer == op => take(payload, &mut request.caps()),
            _ => gone(),
        }
        let used = asked.max(request.bytes().len());
        self.buffer[..used].fill(0);
    }

    /// What the new process `process` needs, to be passed on to it.
    pub fn access(&mut self, process: u32) -> [OwnedHandle; 2] {
        let mut access = [None, None];
        self.ask(ACCESS, &[&process.to_le_bytes()], None, |_, caps| {
            access = [caps.next(), caps.next()];
        });
        access.map(|handle| OwnedHandle::from_received(handle.unwrap_or_else(|| gone())))
    }

    /// `child` runs as `process`. From now on the service keeps it.
    pub fn started(&mut self, process: u32, child: OwnedHandle) {
        self.ask(STARTED, &[&process.to_le_bytes()], Some(child), |_, _| ());
    }

    /// Memory of `file`, a file in memory, for the program's pages: `len` bytes from `at`. Returns where in
    /// the file it starts, how long it is, which can be too little, and the capability.
    pub fn memory(
        &mut self,
        file: Node,
        at: u64,
        len: u64,
        writable: bool,
    ) -> Result<(u64, u64, OwnedHandle), HostError> {
        let numbers = [file, at, len].map(u64::to_le_bytes);
        let mut found = Err(HostError::NoMemory);
        let parts = [numbers.as_flattened(), &[u8::from(writable)]];
        self.ask(MAP, &parts, None, |payload, caps| {
            if let ([start, len], Some(memory)) = (payload.as_chunks().0, caps.next()) {
                let memory = OwnedHandle::from_received(memory);
                found = Ok((u64::from_le_bytes(*start), u64::from_le_bytes(*len), memory));
            }
        });
        found
    }

    pub fn send_socket(&mut self, socket: OwnedHandle) -> Option<u64> {
        let mut number = None;
        self.ask(SEND_SOCKET, &[], Some(socket), |payload, _| {
            number = payload.try_into().map(u64::from_le_bytes).ok();
        });
        number
    }

    pub fn receive_socket(&mut self, number: u64) -> Option<OwnedHandle> {
        let mut socket = None;
        self.ask(RECEIVE_SOCKET, &[&number.to_le_bytes()], None, |_, caps| {
            socket = caps.next().map(OwnedHandle::from_received);
        });
        socket
    }

    /// The ways to the files that this process, which is confined, may use.
    fn doors(&mut self) -> Vec<OwnedHandle> {
        let mut doors = Vec::new();
        loop {
            let before = doors.len();
            self.ask(DOOR, &[], None, |_, caps| {
                doors.extend(caps.map(OwnedHandle::from_received));
            });
            if doors.len() == before {
                return doors;
            }
        }
    }

    /// The memory for something that does not fit in a message.
    fn room(&mut self) -> Option<&mut Room> {
        if !self.asked {
            self.asked = true;
            let mut memory = None;
            self.ask(ROOM, &[], None, |_, caps| {
                memory = caps.next().map(OwnedHandle::from_received);
            });
            if let Some(memory) = memory {
                // The service puts answers there from now on.
                self.room = Some(Room::from_service(memory).unwrap_or_else(|| gone()));
            }
        }
        self.room.as_mut()
    }

    fn lost(&mut self, process: u32) {
        self.ask(LOST, &[&process.to_le_bytes()], None, |_, _| ());
    }
}

impl Asker {
    fn call(&mut self, request: &[u8], answer: &mut Vec<u8>) {
        let mut len = 0;
        let mut first = |payload: &[u8], _: &mut dyn Iterator<Item = Handle>| {
            let (total, first) = number(payload).unwrap_or_else(|| gone());
            len = total as usize;
            answer.extend_from_slice(first);
        };
        if request.len() > PIECE && self.room().is_some_and(|room| room.put(request)) {
            let len = request.len() as u32;
            self.ask(THERE, &[&len.to_le_bytes()], None, &mut first);
        } else {
            let mut rest = request;
            while let Some((piece, more)) =
                rest.split_at_checked(PIECE).filter(|(_, m)| !m.is_empty())
            {
                self.ask(MORE, &[piece], None, |_, _| ());
                rest = more;
            }
            self.ask(LAST, &[rest], None, &mut first);
        }
        if answer.is_empty()
            && (1..=room::LEN).contains(&len)
            && let Some(room) = &self.room
        {
            room.take(len, answer).unwrap_or_else(|| gone());
        }
        let is_long = answer.len() < len;
        while answer.len() < len {
            let before = answer.len();
            self.ask(REST, &[], None, |payload, _| {
                answer.extend_from_slice(payload)
            });
            if answer.len() == before {
                gone();
            }
        }
        if is_long {
            // The next one does not come in pieces.
            self.room();
        }
    }
}

impl Channel for Link {
    fn call(&mut self, request: &[u8], answer: &mut Vec<u8>) {
        self.asker().call(request, answer);
    }

    type Asking = Asking;

    fn start(&mut self, request: Vec<u8>, answer: Vec<u8>) -> Asking {
        let Some(asker) = self.asker.take() else {
            super::fail("two questions to the service at once");
        };
        // Free: `finish` had it after the last one.
        let asks = ASKS.take();
        let away = NonNull::from(Box::leak(Box::new(Away {
            asker,
            request,
            answer,
        })));
        self.away = Some(away);
        Asking { away, _asks: asks }
    }

    fn finish(&mut self) -> (Vec<u8>, Vec<u8>) {
        let Some(away) = self.away.take() else {
            super::fail("no question to the service");
        };
        drop(ASKS.take());
        // SAFETY: from `Box::leak` in `start`, and the thread that used it has given `ASKS` back.
        let away = unsafe { Box::from_raw(away.as_ptr()) };
        let Away {
            asker,
            request,
            answer,
        } = *away;
        self.asker = Some(asker);
        (request, answer)
    }

    type Direct = direct::Shared;

    fn join(&mut self, pipe: Pipe) -> Option<direct::Shared> {
        let mut got = [None, None];
        self.asker()
            .ask(DIRECT, &[&pipe.to_le_bytes()], None, |_, caps| {
                got = [caps.next(), caps.next()].map(|cap| cap.map(OwnedHandle::from_received));
            });
        let [memory, other] = got;
        direct::Shared::new(memory?, other)
    }
}

/// The program's [`Files`] and [`Processes`]. For its pipes, `member` is enough.
pub struct Shared {
    pub member: Member<Link>,
    disk: Disk<FileService>,
    /// Raised by the service ([`CHANGED`], [`SIGNAL`]).
    wake: Notification,
    /// There has never been another program.
    alone: bool,
    /// The program's parent, once asked for while it was alone.
    parent: Option<u32>,
    /// Signals from others may wait at the service.
    signals: bool,
}

impl Shared {
    pub fn new(service: Handle, wake: Handle, pid: u32, disk: Disk<FileService>) -> Shared {
        Shared {
            member: Member::new(Link::new(service, true), pid),
            disk,
            wake: Notification(wake),
            alone: true,
            parent: None,
            signals: false,
        }
    }

    /// In a copy of the process, with what it got. If that is no way to the files, the process is confined from the
    /// start.
    pub fn became(&mut self, service: Handle, wake: Handle, pid: u32, files: Option<Folders>) {
        // What the last one shared with others is not here. Its handles mean something else now, and are not closed.
        self.member = Member::new(Link::new(service, false), pid);
        direct::forget_all();
        self.wake = Notification(wake);
        match files {
            Some(files) => {
                let services = files.into_iter().flatten();
                self.disk
                    .set_services(services.map(|files| FileService(Endpoint(files))));
            }
            None => self.use_doors(),
        }
        self.alone = false;
        self.signals = true;
    }

    /// Take away what [`Host::confine`](toren_linux::Host::confine) says at the service, and get the ways to these files
    /// instead of those to all. The caller closes them.
    pub fn confine(&mut self, files: Vec<FileAccess>) {
        self.alone = false;
        self.member.confine(files);
        self.use_doors();
        self.disk.wipe();
    }

    fn use_doors(&mut self) {
        let doors = self.link().doors();
        if doors.len() != self.disk.services().len() {
            super::fail("a program that locked itself in cannot have its files");
        }
        // They stay as long as the process.
        let doors = doors.into_iter().map(core::mem::ManuallyDrop::new);
        self.disk
            .set_services(doors.map(|door| FileService(Endpoint(door.handle()))));
        self.disk.write_in_messages();
    }

    /// This is the process of the program that the shell started.
    pub fn is_first(&mut self) -> bool {
        self.link().first
    }

    /// Where the files are.
    pub fn files(&self) -> &Disk<FileService> {
        &self.disk
    }

    pub fn wake(&self) -> Notification {
        self.wake
    }

    /// Nobody can have done anything that this program can see.
    pub fn is_alone(&self) -> bool {
        self.alone && !self.member.has_servers()
    }

    pub fn link(&mut self) -> &mut Asker {
        self.member.channel_mut().asker()
    }

    /// There is no process for the program in `process`, which ends as if it was killed.
    pub fn lost(&mut self, process: u32) {
        self.signals = true;
        self.link().lost(process);
    }

    /// `bits` were raised for this process.
    pub fn note(&mut self, bits: u64) {
        self.signals |= bits & SIGNAL != 0;
        if bits & WATCHED != 0 {
            self.member.set_watched();
        }
        if bits & CHANGED != 0 {
            self.member.woken();
        }
    }

    /// What was raised for this process, without waiting.
    pub fn look(&mut self) -> u64 {
        if self.is_alone() {
            return 0;
        }
        let bits = self.wake.wait(Deadline::Now).unwrap_or(0);
        if bits != 0 {
            self.note(bits);
        }
        bits
    }

    /// Before the program goes on.
    pub fn flush(&mut self) {
        // Nobody else can see it before that.
        if !self.is_alone() {
            self.member.flush_visible();
        }
    }
}

macro_rules! delegate {
    ($field:ident: $(fn $name:ident($($arg:ident: $type:ty),*) $(-> $result:ty)?;)*) => {
        $(fn $name(&mut self, $($arg: $type),*) $(-> $result)? {
            Files::$name(&mut self.$field, $($arg),*)
        })*
    };
}

/// What the service has itself, such as files that are only memory, comes from there.
macro_rules! delegate_by_file {
    ($(fn $name:ident($file:ident: Node $(, $arg:ident: $type:ty)*) -> $result:ty;)*) => {
        $(fn $name(&mut self, $file: Node $(, $arg: $type)*) -> $result {
            if is_of_group($file) {
                Files::$name(&mut self.member, $file $(, $arg)*)
            } else {
                Files::$name(&mut self.disk, $file $(, $arg)*)
            }
        })*
    };
}

impl Shared {
    /// The way to a file that a thread can go without the lock, and where `spot` is now. `None`: there is none, or it is
    /// wrong to write there.
    pub fn direct(&mut self, node: Node, spot: Spot, writes: bool) -> Option<(Direct, u64)> {
        if is_of_group(node) {
            return None;
        }
        let at = match spot {
            Spot::At(at) => at,
            Spot::Next(open) => *self.member.own_position(open)?,
        };
        let mut file = self.direct_to(node)?;
        if writes {
            file.shares_writes = self.disk.shares_writes(node).ok()?;
        }
        Some((file, at))
    }

    /// What [`Self::direct`] leads to, if it was read ahead. Otherwise whether to do that now.
    pub fn read_kept(
        &mut self,
        node: Node,
        at: u64,
        buf: &mut [u8],
    ) -> Result<usize, Option<Since>> {
        match self.disk.read_kept(node, at, buf) {
            Some(n) => Ok(n),
            None => Err(self.disk.reads_on(node, at, buf.len())),
        }
    }

    /// What was read ahead.
    pub fn keep_part(&mut self, node: Node, at: u64, (since, value): (Since, Vec<u8>)) {
        self.disk.keep_part(node, at, since, value);
    }

    /// To read `node`.
    fn direct_to(&self, node: Node) -> Option<Direct> {
        let (FileService(Endpoint(service)), node) = self.disk.service_of(node).ok()?;
        Some(Direct {
            service: FileService(Endpoint(*service)),
            node,
            shares_writes: false,
        })
    }

    /// The same, to read at a position that other processes have too: [`Self::take_next`].
    pub fn direct_for_others(&mut self, node: Node, open: OpenFile) -> Option<Direct> {
        if is_of_group(node) || self.member.own_position(open).is_some() {
            return None;
        }
        self.direct_to(node)
    }

    /// As [`Self::direct`], for what [`Files::sync`] asks.
    pub fn disk_service(&self) -> Option<FileService> {
        let (FileService(Endpoint(service)), _) = self.disk.service_of(0).ok()?;
        Some(FileService(Endpoint(*service)))
    }

    /// The next `len` bytes of a file on the disk, or those that there are, for this process to read. The position is not its own.
    pub fn take_next(
        &mut self,
        open: OpenFile,
        file: Node,
        len: usize,
    ) -> Result<(u64, usize), HostError> {
        let size = self.metadata(file)?.size;
        Ok(self.member.move_on(open, len, size))
    }

    /// So much was read or written at the position `at` of this open file.
    pub fn move_on(&mut self, open: OpenFile, at: u64, by: usize) {
        let next = at.saturating_add(by as u64);
        if let Some(position) = self.member.own_position(open) {
            // If not, another thread has set it meanwhile, as if that was after this.
            if *position == at {
                *position = next;
            }
            return;
        }
        // Another process has got it meanwhile.
        let state = self.member.open_state(open);
        if state.position == at {
            let state = OpenState {
                position: next,
                ..state
            };
            self.member.set_open_state(open, state);
        }
    }
}

impl Files for Shared {
    fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError> {
        if is_of_group(folder) {
            return self.member.lookup(folder, name);
        }
        match enter(self.disk.root(), folder, name) {
            Some(node) => Ok((node, self.member.metadata(node)?)),
            None => self.disk.lookup(folder, name),
        }
    }

    fn walk(
        &mut self,
        folder: Node,
        known: Option<Metadata>,
        names: &[&[u8]],
    ) -> Result<Walk, HostError> {
        let first = names.first().ok_or(HostError::NotFound)?;
        if is_of_group(folder) || enter(self.disk.root(), folder, first).is_some() {
            return walk_one(self, folder, known, names);
        }
        match self.disk.walk(folder, known, names) {
            // As for `metadata`.
            Err(HostError::Denied) => walk_one(self, folder, known, names),
            walk => walk,
        }
    }

    fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        if is_of_group(node) {
            return self.member.metadata(node);
        }
        match self.disk.metadata(node) {
            // The way to single files does not lead to a folder that a confined process still has open.
            Err(HostError::Denied) => self.member.metadata(node),
            metadata => metadata,
        }
    }

    fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        if is_of_group(folder) {
            return self.member.list(folder);
        }
        let mut entries = self.disk.list(folder)?;
        add_entries(self.disk.root(), folder, &mut entries);
        Ok(entries)
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &[u8]) -> Result<(), HostError> {
        if is_of_group(file) || is_of_group(folder) {
            self.member.add_name(file, folder, name)
        } else {
            self.disk.add_name(file, folder, name)
        }
    }

    // Changes that can remove a node wait for the service to hold it, if this program has just asked for that.
    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        if is_of_group(folder) {
            return self.member.remove(folder, name);
        }
        self.member.flush();
        self.disk.remove(folder, name)
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        if is_of_group(folder) || is_of_group(to) {
            return self.member.rename(folder, name, to, new);
        }
        self.member.flush();
        self.disk.rename(folder, name, to, new)
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        let Some(position) = self.member.own_position(open) else {
            if is_of_group(file) {
                return self.member.read_next(open, file, buf);
            }
            let (at, len) = self.take_next(open, file, buf.len())?;
            return self.read_file(file, at, &mut buf[..len]);
        };
        let at = *position;
        let n = self.read_file(file, at, buf)?;
        if let Some(position) = self.member.own_position(open) {
            *position = at.saturating_add(n as u64);
        }
        Ok(n)
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        let Some(position) = self.member.own_position(open) else {
            return self.member.write_next(open, file, data);
        };
        let at = *position;
        let n = self.write_file(file, at, data)?;
        if let Some(position) = self.member.own_position(open) {
            *position = at.saturating_add(n as u64);
        }
        Ok(n)
    }

    fn take_position(
        &mut self,
        open: OpenFile,
        file: Node,
        len: u64,
        how: End,
    ) -> Result<Option<(u64, u64)>, HostError> {
        if is_of_group(file) || how == End::Write {
            return self.member.take_position(open, file, len, how);
        }
        if self.member.own_position(open).is_some() {
            return Ok(None);
        }
        let size = self.metadata(file)?.size;
        Ok(self.member.take(open, len, size))
    }

    delegate! { disk:
        fn root() -> Node;
        fn sync() -> Result<(), HostError>;
        fn space() -> (u64, u64);
    }
    delegate_by_file! {
        fn read_link(link: Node) -> Result<Vec<u8>, HostError>;
        fn create(folder: Node, name: &[u8], kind: Kind, permissions: u16) -> Result<Node, HostError>;
        fn create_link(folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError>;
        fn read_file(file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError>;
        fn write_file(file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError>;
        fn append(file: Node, data: &[u8]) -> Result<(usize, u64), HostError>;
        fn set_size(file: Node, size: u64) -> Result<(), HostError>;
        fn set_permissions(node: Node, permissions: u16) -> Result<(), HostError>;
        fn set_modified(node: Node, time: u64) -> Result<(), HostError>;
    }
    delegate! { member:
        fn create_memory(permissions: u16, seals: u32, now: u64) -> Result<Node, HostError>;
        fn seals(file: Node) -> Result<u32, HostError>;
        fn add_seals(file: Node, seals: u32) -> Result<(), HostError>;
        fn hold(node: Node);
        fn release(node: Node);
        fn open(flags: u32, file: Option<Opened>) -> OpenFile;
        fn open_state(open: OpenFile) -> OpenState;
        fn open_flags(open: OpenFile) -> u32;
        fn set_open_state(open: OpenFile, state: OpenState);
        fn give_back_position(open: OpenFile, from: u64, to: u64);
        fn hold_open(open: OpenFile);
        fn release_open(open: OpenFile);
        fn lock(file: Node, lock: Lock) -> Result<bool, HostError>;
        fn unlock(file: Node, owner: LockOwner, start: u64, end: u64) -> Result<(), HostError>;
        fn find_lock(file: Node, lock: Lock) -> Option<(Lock, u32)>;
    }
}

impl Processes for Shared {
    fn introduce(&mut self, about: &About) {
        self.member.introduce(about);
        // Toren shows it too, and the program runs just as well if it does not.
        let _ = own_label(&label(&about.name, LABEL_MAX));
    }

    fn known(&mut self, pid: u32) -> Option<Known> {
        self.member.known(pid)
    }

    fn parent(&mut self) -> u32 {
        // It changes only when the parent ends.
        if !self.is_alone() {
            return self.member.parent();
        }
        *self.parent.get_or_insert_with(|| self.member.parent())
    }

    fn group(&mut self, pid: u32) -> Result<u32, HostError> {
        self.member.group(pid)
    }

    fn set_group(&mut self, pid: u32, group: u32) -> Result<(), HostError> {
        self.member.set_group(pid, group)
    }

    fn session(&mut self, of: Target) -> Result<Session, HostError> {
        self.member.session(of)
    }

    fn new_session(&mut self) -> Result<(), HostError> {
        self.member.new_session()
    }

    fn sharers_are_confined(&mut self) -> bool {
        self.member.sharers_are_confined()
    }

    fn end_with_parent(&mut self, signal: u32) {
        self.member.end_with_parent(signal);
    }

    fn send(&mut self, target: Target, info: Info) -> Result<(), HostError> {
        // It can be for this program too.
        self.signals = true;
        self.member.send(target, info)
    }

    fn threads_ended(&mut self, numbers: &[u32]) {
        self.member.threads_ended(numbers);
    }

    fn let_in(&mut self, who: u32) -> Result<(), HostError> {
        self.member.let_in(who)
    }

    fn send_errand(&mut self, thread: u32, of: u32, errand: Errand) -> Result<ErrandId, HostError> {
        self.member.send_errand(thread, of, errand)
    }

    fn take_answer(&mut self, id: ErrandId) -> Option<Result<Carried, HostError>> {
        self.member.take_answer(id)
    }

    fn answer(&mut self, id: ErrandId, result: Result<Carried, HostError>) {
        self.member.answer(id, result);
    }

    fn next_letter(&mut self) -> Option<Letter> {
        self.signals |= self.member.may_signal_itself();
        if !self.signals {
            return None;
        }
        let letter = self.member.next_letter();
        self.signals = letter.is_some();
        letter
    }

    fn borrow(&mut self, first: bool) -> Result<u32, HostError> {
        self.alone = false;
        self.member.borrow(first)
    }

    fn give_back(&mut self, ended: Option<Status>) {
        self.signals = true;
        self.member.give_back(ended);
    }

    fn prepare(&mut self) -> Result<(), HostError> {
        self.member.prepare()
    }

    fn stop(&mut self, signal: u32) -> bool {
        self.member.stop(signal)
    }

    fn reap(&mut self, which: Children, events: u32) -> Result<Option<(u32, News)>, HostError> {
        self.member.reap(which, events)
    }
}

/// The program becomes two.
impl Shared {
    /// The numbers of the new program and its process, which holds the same as this program. `new` from
    /// [`toren_linux::Process::new_namespaces`].
    pub fn fork(
        &mut self,
        holds: Vec<toren_linux::Hold>,
        new: Namespaces,
        folder: bool,
    ) -> Result<(u32, u32), HostError> {
        self.alone = false;
        self.member.fork(holds, new, folder)
    }

    /// There is no process for the child from [`Shared::fork`].
    pub fn undo_fork(&mut self, child: u32, process: u32) {
        self.member.undo_fork(child);
        self.member.flush();
        self.lost(process);
    }
}
