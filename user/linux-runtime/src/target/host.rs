// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the library needs from the system, with Toren's system calls.

use super::heap::{MAP_ON_DEMAND, MAP_WRITE};
use super::later::{Done, Jobs, Step};
use super::link::{Link, Shared};
use super::network::Net;
use super::threads::Threads;
use super::{COUNTS_PAGES, PAGE, SHARED, fail};
use crate::app;
use crate::files::told::Counts;
use crate::files::{self, Service};
use crate::pages::{FilePages, Pages, State};
use crate::protocol::{
    self, COUNTS, ERR_GRANTS_FULL, ERR_MALFORMED, FAILURE, MAP_IF_WRITTEN, MAP_OR_COPY,
    MAPPED_BYTES, PICKED_FILE, SHARED_BYTES, SHARED_PAGES, TREE_COUNTS, TREE_DOOR, TREE_MAP,
    TREE_PAGES, TREE_PICKS, TREE_READ, TREE_READ_SHARED, TREE_SYNC, TREE_WRITE, TREE_WRITE_SHARED,
};
use crate::text::{Output, for_console};
use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;
use core::ops::Range;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{
    Deadline, Endpoint, Error, Handle, KILL_ON_CLOSE, MAX_GRANTS, Message, OwnedHandle, SpawnGrant,
    clock_get, console_size, console_write, debug_write, file_time_ns, flags, mem_create,
    process_clone, rights, window,
};
use linux_image::input::{Input, Mode};
use linux_image::places::{GRANTS, MOST};
use toren_linux::shared::{FileAccess, Member, is_in_memory};
use toren_linux::{
    Bases, Cards, Clock, CounterClock, Exception, ExtendedState, Files, Host, HostError, Later,
    NetError, NetSocket, NetWork, Network, Node, Protection, Registers, Remote, SentSocket,
    SharedFile, Source, Spawn, Spot, Stream, Terminal, Transport, Watching, Work,
};

/// The most that the kernel maps in one call.
const MAX_MAP: u64 = 16 << 20;
/// Longer parts of files that a program only reads are copied, or they would take the room of others.
const MAX_READ_ONLY: u64 = 1 << 20;

/// What every program of the group has, by handles that only mean something in its own process.
#[derive(Clone, Copy)]
pub struct Capabilities {
    /// What a process gives up when it locks itself in ([`Host::confine`]).
    pub open: Option<OpenCapabilities>,
    /// The right to turn pages into code (`new-code`, ADR-0047).
    pub new_code: Handle,
    /// The right to make copies of this process (`copier`, ADR-0050).
    pub copier: Handle,
}

/// In the order of [`linux_image::places::GRANTS`], the first ones.
pub type Folders = [Option<Handle>; MOST];

/// What is of no use to a program that only works with what it is given.
#[derive(Clone, Copy)]
pub struct OpenCapabilities {
    /// The folder that is the program's `/`, and those in it.
    pub files: Folders,
    /// The page for what the user types.
    pub input: Handle,
    /// The program's terminal. Without one it writes as other programs do.
    pub console: Option<Handle>,
}

/// How a copy of this process goes on.
pub enum Start {
    /// As the program's child, which has this number, and perhaps the network of its parent.
    Child { pid: u32, network: bool },
    /// With another program, for the child that borrowed this process and has this number.
    Program(u32, Box<Spawn>),
}

impl Start {
    pub fn pid(&self) -> u32 {
        match self {
            Start::Child { pid, .. } | Start::Program(pid, _) => *pid,
        }
    }

    fn has_network(&self) -> bool {
        !matches!(self, Start::Child { network: false, .. })
    }
}

/// The handles of a copy: for the service, its notification, the [`Capabilities`], and the network. Those from the
/// folder on are only there if this process has them. Then come the sockets for the network.
static HANDLES: [AtomicU32; MAX_GRANTS] = [const { AtomicU32::new(0) }; MAX_GRANTS];

/// The system calls that [`Toren::confine`] gives up (ADR-0063 step 6), by their numbers in docs/ABI.md: the
/// screen (23), what the user types (24, 25, 32, 33), the devices (27, 28, 29, 30, 31, 45), turning the
/// machine off (35), starting a program from an image (37), the console (39, 40, 41, 44, 54), the launcher
/// (43), other machines (51, 52, 53), the hardware log (55) and setting the clock (58). A confined renderer
/// holds no capability for any of these, so giving them up stops nothing it does and closes them to whoever
/// takes it over.
const GIVEN_UP: u64 = {
    let calls = [
        23, 24, 25, 27, 28, 29, 30, 31, 32, 33, 35, 37, 39, 40, 41, 43, 44, 45, 51, 52, 53, 54, 55,
        58,
    ];
    let mut mask = 0u64;
    let mut i = 0;
    while i < calls.len() {
        mask |= 1 << calls[i];
        i += 1;
    }
    mask
};

/// Those of [`GIVEN_UP`] that a program can still need before it locks itself in, with other threads: writing to the
/// terminal and asking for its size. Both do nothing without the capability for a terminal, which goes with the lock.
const LATER: u64 = 1 << 41 | 1 << 54;

pub struct Toren {
    pages: Pages,
    /// The program's code, which the kernel mapped when it created the process.
    code: Vec<Range<u64>>,
    /// What is not this program's own.
    pub shared: Shared,
    /// Where a copy of this process begins ([`Toren::copy`]).
    pub start: Option<Start>,
    /// The other capabilities that a copy gets.
    capabilities: Capabilities,
    output: [Output; 2],
    /// What the user types. A program that locked itself in does not see it.
    input: Option<&'static Input>,
    /// The machine's memory when it did that ([`Host::memory`]), which it still asks for.
    memory: [u64; 2],
    /// The program has just locked itself in, and what its other threads left on their stacks has to go.
    pub must_wipe: bool,
    /// The program is in a namespace for users of its own, so it is about to lock itself in.
    pub will_lock: bool,
    /// It has given up all of [`GIVEN_UP`] but [`LATER`].
    gave_up: bool,
    pub threads: Threads,
    /// What they do without the lock.
    pub jobs: Jobs,
    pub net: Net,
    /// When the library wants to look again ([`Host::interrupt_at`]), and whether that has changed
    /// since the threads that sleep were told.
    pub deadline: u64,
    pub deadline_is_new: bool,
    /// The thread lets others run when it has given the lock back.
    pub yields: bool,
    /// The monotonic clock without a system call, where the processor's counter serves for that.
    clock: Option<CounterClock>,
}

/// The endpoint for the program's folder. A disk can be slow, so there is no limit to the time; the user can
/// end the program.
pub struct FileService(pub Endpoint);

impl FileService {
    /// The memory that is the file's from `start`, a multiple of [`MAPPED_BYTES`]. `access` as in [`TREE_MAP`].
    fn part(&self, file: Node, start: u64, access: u8) -> Result<OwnedHandle, HostError> {
        const REQUEST: usize = 17;
        // Room for a failure's code too.
        let mut bytes = [0; HEADER_SIZE + REQUEST];
        let size = protocol::encode(&mut bytes, TREE_MAP, REQUEST).map_err(|_| HostError::Io)?;
        let payload = &mut bytes[HEADER_SIZE..size];
        payload[..8].copy_from_slice(&file.to_le_bytes());
        payload[8..16].copy_from_slice(&start.to_le_bytes());
        payload[16] = access;
        let mut message = Message::new(&mut bytes).map_err(host_error)?;
        message.set_len(size).map_err(host_error)?;
        self.0
            .call(&mut message, Deadline::Never)
            .map_err(host_error)?;
        if let Some(memory) = message.caps().next() {
            return Ok(OwnedHandle::from_received(memory));
        }
        let reply = protocol::decode(message.bytes()).map_err(|_| HostError::Io)?;
        let full = ERR_GRANTS_FULL.to_le_bytes();
        Err(match (reply.op, reply.payload) {
            (FAILURE, code) if *code == full => HostError::NoMemory,
            _ => HostError::Io,
        })
    }

    /// Pages with the [`MAPPED_BYTES`] bytes of the file from `start`, and how many of them are the file's ([`TREE_PAGES`]).
    fn pages(&self, file: Node, start: u64) -> Result<(OwnedHandle, u32), HostError> {
        const REQUEST: usize = 16;
        let mut bytes = [0; HEADER_SIZE + REQUEST];
        let size = protocol::encode(&mut bytes, TREE_PAGES, REQUEST).map_err(|_| HostError::Io)?;
        let payload = &mut bytes[HEADER_SIZE..size];
        payload[..8].copy_from_slice(&file.to_le_bytes());
        payload[8..].copy_from_slice(&start.to_le_bytes());
        let mut message = Message::new(&mut bytes).map_err(host_error)?;
        message.set_len(size).map_err(host_error)?;
        self.0
            .call(&mut message, Deadline::Never)
            .map_err(host_error)?;
        let pages = message.caps().next().map(OwnedHandle::from_received);
        let reply = protocol::decode(message.bytes()).map_err(|_| HostError::Io)?;
        match (pages, reply.op, reply.payload.first_chunk()) {
            (Some(pages), TREE_PAGES, Some(len)) => Ok((pages, u32::from_le_bytes(*len))),
            _ => Err(HostError::Io),
        }
    }

    /// Everything that was written is on the disk when this returns. Uses no heap.
    pub fn sync(&self) -> Result<(), HostError> {
        // Room for a failure's code.
        let mut bytes = [0; HEADER_SIZE + 4];
        let size = protocol::encode(&mut bytes, TREE_SYNC, 0).map_err(|_| HostError::Io)?;
        let mut message = Message::new(&mut bytes).map_err(host_error)?;
        message.set_len(size).map_err(host_error)?;
        self.0
            .call(&mut message, Deadline::Never)
            .map_err(host_error)?;
        let reply = protocol::decode(message.bytes()).map_err(|_| HostError::Io)?;
        match (reply.op, reply.payload.first_chunk()) {
            (TREE_SYNC, _) => Ok(()),
            (FAILURE, Some(code)) => Err(files::host_error(u32::from_le_bytes(*code))),
            _ => Err(HostError::Io),
        }
    }

    /// A door that leads to no file yet (`TREE_DOOR`): its number, and the capability for whoever gets it.
    pub fn door(&self) -> Option<(u64, OwnedHandle)> {
        // Room for the number.
        let mut bytes = [0; HEADER_SIZE + 8];
        let size = protocol::encode(&mut bytes, TREE_DOOR, 0).ok()?;
        let mut message = Message::new(&mut bytes).ok()?;
        message.set_len(size).ok()?;
        self.0.call(&mut message, Deadline::Never).ok()?;
        let door = message.caps().next().map(OwnedHandle::from_received)?;
        let reply = protocol::decode(message.bytes()).ok()?;
        let number = reply.payload.first_chunk()?;
        (reply.op == TREE_DOOR).then_some((u64::from_le_bytes(*number), door))
    }
}

/// Whoever knows it can bring files that the user picked to the programs' tree (`TREE_PICKS`). Only this service does.
pub type PickKey = [u8; 16];

impl FileService {
    /// Say with which key picked files come to this tree.
    pub fn take_picks(&self, key: &PickKey) -> Result<(), HostError> {
        ask_with_key(self.0, TREE_PICKS, key, |_| ())
    }
}

/// Bring the file of the grant `file` to the tree that has `key` (`PICKED_FILE`). Returns the answer.
pub fn bring(file: &OwnedHandle, key: &PickKey) -> Result<Vec<u8>, HostError> {
    ask_with_key(Endpoint(file.handle()), PICKED_FILE, key, <[u8]>::to_vec)
}

fn ask_with_key<R>(
    service: Endpoint,
    op: u32,
    key: &PickKey,
    read: impl FnOnce(&[u8]) -> R,
) -> Result<R, HostError> {
    let mut bytes = [0; HEADER_SIZE + 4 + 255];
    let size = protocol::encode(&mut bytes, op, key.len()).map_err(|_| HostError::Io)?;
    bytes[HEADER_SIZE..size].copy_from_slice(key);
    let mut message = Message::new(&mut bytes).map_err(host_error)?;
    message.set_len(size).map_err(host_error)?;
    service
        .call(&mut message, Deadline::Never)
        .map_err(host_error)?;
    let reply = protocol::decode(message.bytes()).map_err(|_| HostError::Io)?;
    match reply.op == op {
        true => Ok(read(reply.payload)),
        false => Err(HostError::Denied),
    }
}

impl FileService {
    /// New memory with a copy of `data`, for the service to read. With the lock.
    pub fn lend(data: &[u8]) -> Option<OwnedHandle> {
        let pages = (data.len() as u64).div_ceil(PAGE);
        // A new one each time, so nobody sees more than this write.
        let memory = mem_create(pages).ok()?;
        let at = window(SHARED);
        // SAFETY: the window is reserved for this, and nothing uses it between two calls.
        unsafe { libtoren::mem_map_object_part(memory.handle(), at, true, 0, pages as u32) }
            .ok()?;
        // SAFETY: just mapped, writable and as long. Nobody else has the memory yet.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), at as *mut u8, data.len()) };
        // SAFETY: just mapped, and there are no references.
        unsafe { libtoren::mem_unmap(at, pages * PAGE) }.ok()?;
        let access = rights::READ | rights::MAP;
        memory.handle().derive(access, flags::TRANSFERABLE).ok()
    }

    /// [`Service::write_shared`], for the first `len` bytes of what was lent.
    pub fn write_lent(
        &self,
        file: Node,
        offset: u64,
        len: usize,
        lent: &OwnedHandle,
    ) -> Option<Result<(u64, usize), HostError>> {
        const REQUEST: usize = 20;
        let mut bytes = [0; HEADER_SIZE + REQUEST];
        let size = protocol::encode(&mut bytes, TREE_WRITE_SHARED, REQUEST).ok()?;
        let payload = &mut bytes[HEADER_SIZE..size];
        payload[..8].copy_from_slice(&file.to_le_bytes());
        payload[8..16].copy_from_slice(&offset.to_le_bytes());
        payload[16..].copy_from_slice(&u32::try_from(len).ok()?.to_le_bytes());
        let mut message = Message::new(&mut bytes).ok()?;
        message.set_len(size).ok()?;
        message.push_cap(lent.handle()).ok()?;
        self.0.call(&mut message, Deadline::Never).ok()?;
        let reply = protocol::decode(message.bytes()).ok()?;
        let end = reply.payload.first_chunk();
        let written = reply.payload.get(8..).and_then(<[u8]>::first_chunk);
        match (reply.op, end.zip(written)) {
            (TREE_WRITE_SHARED, Some((end, written))) => {
                let written = (u32::from_le_bytes(*written) as usize).min(len);
                Some(Ok((u64::from_le_bytes(*end), written)))
            }
            // It has understood, and could not do it.
            (FAILURE, _) if reply.payload != ERR_MALFORMED.to_le_bytes() => {
                Some(Err(HostError::Io))
            }
            _ => None,
        }
    }

    /// Memory of the service with at most `len` bytes of the file, for [`FileService::copy_lent`], how many there are, and whether
    /// they may be kept.
    pub fn read_lent(
        &self,
        file: Node,
        offset: u64,
        len: usize,
    ) -> Option<(OwnedHandle, usize, bool)> {
        const REQUEST: usize = 20;
        let mut bytes = [0; HEADER_SIZE + REQUEST];
        let size = protocol::encode(&mut bytes, TREE_READ_SHARED, REQUEST).ok()?;
        let payload = &mut bytes[HEADER_SIZE..size];
        payload[..8].copy_from_slice(&file.to_le_bytes());
        payload[8..16].copy_from_slice(&offset.to_le_bytes());
        payload[16..].copy_from_slice(&u32::try_from(len).ok()?.to_le_bytes());
        let mut message = Message::new(&mut bytes).ok()?;
        message.set_len(size).ok()?;
        self.0.call(&mut message, Deadline::Never).ok()?;
        let memory = message.caps().next().map(OwnedHandle::from_received)?;
        let reply = protocol::decode(message.bytes()).ok()?;
        if reply.op != TREE_READ_SHARED {
            return None;
        }
        let there = u32::from_le_bytes(*reply.payload.first_chunk()?) as usize;
        let can_be_kept = reply.payload.get(4) == Some(&1);
        (there <= len).then_some((memory, there, can_be_kept))
    }

    /// Fill `buf` from there. `None`: the service has begun to use the memory for something else. With the lock.
    pub fn copy_lent(memory: &OwnedHandle, buf: &mut [u8]) -> Option<()> {
        let at = window(SHARED);
        // SAFETY: nothing else uses this part of the window, and only one thread at a time has the lock.
        unsafe {
            libtoren::mem_map_object_part(memory.handle(), at, false, 0, SHARED_PAGES as u32)
        }
        .ok()?;
        let whole = copy_shared(at, buf);
        // SAFETY: just mapped, and `copy_shared` left no references.
        unsafe { libtoren::mem_unmap(at, SHARED_PAGES * PAGE) }.ok()?;
        whole.then_some(())
    }
}

/// A file at its service, for a [`later::Job`](super::later::Job).
pub struct Direct {
    pub service: FileService,
    /// The service's number for it.
    pub node: Node,
    /// Large writes go through shared memory.
    pub shares_writes: bool,
}

impl Direct {
    /// One request. The answer's payload is in `message`, and has the length that is returned.
    fn ask(
        &self,
        op: u32,
        parts: [&[u8]; 2],
        message: &mut [u8; MAX_MESSAGE],
    ) -> Result<usize, HostError> {
        let len = 8 + parts[0].len() + parts[1].len();
        let size = protocol::encode(message, op, len).map_err(|_| HostError::Io)?;
        let mut room = &mut message[HEADER_SIZE..size];
        for part in [&self.node.to_le_bytes()[..], parts[0], parts[1]] {
            let (to, rest) = room.split_at_mut(part.len());
            to.copy_from_slice(part);
            room = rest;
        }
        let mut request = Message::new(message).map_err(host_error)?;
        request.set_len(size).map_err(host_error)?;
        self.service
            .0
            .call(&mut request, Deadline::Never)
            .map_err(host_error)?;
        let reply = protocol::decode(request.bytes()).map_err(|_| HostError::Io)?;
        match (reply.op, reply.payload.first_chunk()) {
            (answer, _) if answer == op => Ok(reply.payload.len()),
            (FAILURE, Some(code)) => Err(files::host_error(u32::from_le_bytes(*code))),
            _ => Err(HostError::Io),
        }
    }

    /// Fill `buf` from `offset`. Less only at the end of the file, or before an error.
    pub fn read(&self, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        let mut message = [0; MAX_MESSAGE];
        let mut done = 0;
        for piece in buf.chunks_mut(MAX_MESSAGE - HEADER_SIZE) {
            let Some(at) = offset.checked_add(done as u64) else {
                break;
            };
            let len = (piece.len() as u32).to_le_bytes();
            let n = match self.ask(TREE_READ, [&at.to_le_bytes(), &len], &mut message) {
                Ok(n) => n,
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            let room = piece.get_mut(..n).ok_or(HostError::Io)?;
            room.copy_from_slice(&message[HEADER_SIZE..HEADER_SIZE + n]);
            done += n;
            if n < piece.len() {
                break;
            }
        }
        Ok(done)
    }

    /// Returns how much was written before an error.
    pub fn write(&self, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        let mut message = [0; MAX_MESSAGE];
        let mut done = 0;
        for piece in data.chunks(files::PIECE) {
            let at = offset.saturating_add(done as u64).to_le_bytes();
            match self.ask(TREE_WRITE, [&at, piece], &mut message) {
                Ok(_) => done += piece.len(),
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }
}

impl Service for FileService {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; MAX_MESSAGE - HEADER_SIZE],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        let mut buf = [0; MAX_MESSAGE];
        let size = protocol::encode(&mut buf, op, len).map_err(|_| HostError::Io)?;
        buf[HEADER_SIZE..size].copy_from_slice(&message[..len]);
        let mut request = Message::new(&mut buf).map_err(host_error)?;
        request.set_len(size).map_err(host_error)?;
        self.0
            .call(&mut request, Deadline::Never)
            .map_err(host_error)?;
        let reply = protocol::decode(request.bytes()).map_err(|_| HostError::Io)?;
        message[..reply.payload.len()].copy_from_slice(reply.payload);
        Ok((reply.op, reply.payload.len()))
    }

    fn read_shared(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Option<(usize, bool)> {
        let (memory, len, can_be_kept) = self.read_lent(file, offset, buf.len())?;
        Self::copy_lent(&memory, &mut buf[..len])?;
        Some((len, can_be_kept))
    }

    fn write_shared(
        &mut self,
        file: Node,
        offset: u64,
        data: &[u8],
    ) -> Option<Result<(u64, usize), HostError>> {
        let lent = Self::lend(data);
        let written = lent.and_then(|lent| self.write_lent(file, offset, data.len(), &lent));
        if written.is_none() {
            let _ = debug_write("linux: large writes take the slow way\n");
        }
        written
    }

    fn counts(&mut self, place: usize) -> Option<Box<dyn Counts>> {
        let mut bytes = [0; HEADER_SIZE];
        let size = protocol::encode(&mut bytes, TREE_COUNTS, 0).ok()?;
        let mut message = Message::new(&mut bytes).ok()?;
        message.set_len(size).ok()?;
        self.0.call(&mut message, Deadline::Never).ok()?;
        let memory = message.caps().next().map(OwnedHandle::from_received)?;
        if place >= MOST {
            return None;
        }
        let at = window(COUNTS_PAGES) + place as u64 * PAGE;
        // SAFETY: the page of the window is reserved for this place.
        unsafe { libtoren::mem_map_object_part(memory.handle(), at, false, 0, 1) }.ok()?;
        Some(Box::new(CountsPage(at)))
    }
}

/// The counts of a place, mapped at this address.
struct CountsPage(u64);

impl Counts for CountsPage {
    fn read(&self, at: usize) -> u64 {
        assert!(at < COUNTS);
        // SAFETY: inside the page, which stays mapped until this is dropped. Only the service writes there, whole words at a time. If
        // it revokes the mapping there are zeros.
        unsafe { AtomicU64::from_ptr((self.0 as *mut u64).add(at)) }.load(Ordering::Acquire)
    }
}

impl Drop for CountsPage {
    fn drop(&mut self) {
        // SAFETY: mapped by `counts`, and nothing has references there. In a copy of the process there is nothing.
        let _ = unsafe { libtoren::mem_unmap(self.0, PAGE) };
    }
}

/// Copy from the second page at `at`. Whether the service had not begun to use the memory again.
fn copy_shared(at: u64, buf: &mut [u8]) -> bool {
    const WORD: usize = 8;
    // SAFETY: the caller mapped as many pages as `SHARED_PAGES`, and `buf` is no longer than what they
    // hold. The service may write there, and all access here is atomic. If it revokes the mapping
    // there are zeros.
    let word = |i: usize| unsafe { AtomicU64::from_ptr((at as *mut u64).add(i)) };
    for (i, bytes) in buf.chunks_mut(WORD).enumerate() {
        let word = word(PAGE as usize / WORD + i).load(Ordering::Relaxed);
        bytes.copy_from_slice(&word.to_ne_bytes()[..bytes.len()]);
    }
    fence(Ordering::SeqCst);
    word(0).load(Ordering::Relaxed) != 0
}

pub fn host_error(e: Error) -> HostError {
    match e {
        Error::NoMemory => HostError::NoMemory,
        Error::CapDenied | Error::CapRevoked => HostError::Denied,
        Error::NotSupported | Error::WxViolation => HostError::NotSupported,
        Error::InvalidArgument => HostError::Fault,
        _ => HostError::Io,
    }
}

fn pieces(range: Range<u64>) -> impl Iterator<Item = (u64, u64)> {
    let end = range.end;
    range
        .step_by(MAX_MAP as usize)
        .map(move |at| (at, (end - at).min(MAX_MAP)))
}

/// Give pages back to the kernel. It skips those that are not mapped.
fn drop_pages(range: Range<u64>) {
    for (at, len) in pieces(range) {
        // SAFETY: the callers pass only pages of the program, which the runtime has no references
        // to. If the program still uses them that is its own fault.
        let _ = unsafe { libtoren::mem_unmap(at, len) };
    }
}

/// New zeroed pages, all or nothing. They are there when the program touches them.
fn new_pages(range: Range<u64>, flags: u64) -> Result<(), HostError> {
    for (at, len) in pieces(range.clone()) {
        // SAFETY: the library gives the program only addresses outside the runtime, and the kernel
        // refuses pages that are mapped.
        if let Err(e) = unsafe { libtoren::mem_map(at, len, flags | MAP_ON_DEMAND) } {
            if at > range.start {
                drop_pages(range.start..at);
            }
            return Err(host_error(e));
        }
    }
    Ok(())
}

impl Toren {
    pub fn new(
        code: Vec<Range<u64>>,
        shared: Shared,
        capabilities: Capabilities,
        input: &'static Input,
        threads: Threads,
        net: Net,
        clock: Option<CounterClock>,
    ) -> Toren {
        Toren {
            pages: Pages::default(),
            code,
            shared,
            start: None,
            capabilities,
            output: Default::default(),
            input: Some(input),
            memory: [0; 2],
            must_wipe: false,
            will_lock: false,
            gave_up: false,
            threads,
            jobs: Jobs::default(),
            net,
            deadline: u64::MAX,
            deadline_is_new: false,
            yields: false,
            clock,
        }
    }

    /// Start a copy of this process as `process` of the group. It goes on in `threads::go_on`.
    /// It gets `sockets`, as many as there is room for, if it gets the network.
    pub fn copy(
        &mut self,
        process: u32,
        start: Start,
        sockets: Vec<NetSocket>,
    ) -> Result<(), HostError> {
        let [service, wake] = self.shared.link().access(process);
        let Capabilities {
            open,
            new_code,
            copier,
        } = self.capabilities;
        let pass = |name, handle, rights| SpawnGrant {
            name,
            handle,
            rights,
            flags: flags::TRANSFERABLE,
        };
        let page = rights::READ | rights::WRITE | rights::MAP;
        let requests = SpawnGrant {
            name: "requests",
            handle: service.handle(),
            rights: rights::SEND | rights::GRANT,
            flags: 0,
        };
        // In the order of `HANDLES`.
        let mut grants = Vec::from([
            requests,
            // The network service raises it too.
            pass("wake", wake.handle(), rights::SEND | rights::RECEIVE),
            pass("new-code", new_code, rights::EXECUTE),
            pass("copier", copier, rights::EXECUTE),
        ]);
        if let Some(open) = open {
            let files = GRANTS.into_iter().zip(open.files);
            grants.extend(files.filter_map(|(name, files)| {
                Some(pass(name, files?, rights::SEND | rights::GRANT))
            }));
            grants.push(pass("input", open.input, page));
            let console = open.console;
            grants.extend(console.map(|console| pass("console", console, rights::WRITE)));
        }
        let has_network = start.has_network();
        let net = self.net.service().filter(|_| has_network);
        grants.extend(net.map(|net| pass("net", net, rights::SEND)));
        let sockets = if has_network { sockets } else { Vec::new() };
        let sockets = self.net.hand_over(sockets, MAX_GRANTS - grants.len());
        // The kernel takes each name only once.
        let names: Vec<_> = (0..sockets.len()).map(|n| format!("socket-{n}")).collect();
        let sockets = names.iter().zip(sockets);
        grants.extend(sockets.map(|(name, door)| pass(name, door, rights::SEND | rights::GRANT)));
        self.start = Some(start);
        let at = self.threads.copy_start();
        // SAFETY: the copy starts on the stack of this thread's place, of which it needs nothing. The
        // lock is held, so the state is whole, and `become_copy` replaces the handles.
        // And so is the heap, which other threads use without the lock.
        let child = super::heap::while_still(|| unsafe {
            process_clone(copier, at, KILL_ON_CLOSE, &grants, &HANDLES)
        });
        self.start = None;
        self.net.handed_over();
        let child = child.map_err(host_error)?;
        self.shared.link().started(process, child);
        Ok(())
    }

    /// In the copy: use the handles that it got.
    /// `sockets`: those for the network that its program holds.
    pub fn become_copy(&mut self, start: &Start, sockets: &[NetSocket]) -> Result<(), Error> {
        let [service, wake, new_code, copier, others @ ..] = &HANDLES;
        let handle = |at: &AtomicU32| Handle::from_raw(at.load(Ordering::Relaxed));
        let mut others = others.iter().map(handle);
        let mut next = |had: Option<Handle>| had.and_then(|_| others.next()).transpose();
        if let Some(open) = &mut self.capabilities.open {
            for files in &mut open.files {
                if files.is_some() {
                    *files = Some(next(*files)?.ok_or(Error::InvalidHandle)?);
                }
            }
            open.input = next(Some(open.input))?.ok_or(Error::InvalidHandle)?;
            open.console = next(open.console)?;
        }
        let net = next(self.net.service().filter(|_| start.has_network()))?;
        self.capabilities.new_code = handle(new_code)?;
        self.capabilities.copier = handle(copier)?;
        self.jobs.became();
        let open = self.capabilities.open;
        self.shared.became(
            handle(service)?,
            handle(wake)?,
            start.pid(),
            open.map(|open| open.files),
        );
        let doors = others.map_while(|door| door.ok().map(OwnedHandle::from_received));
        self.net.became(net, self.shared.wake(), doors, sockets);
        if let Some(open) = open {
            // SAFETY: the page was there before, and is not in the copy.
            unsafe { libtoren::mem_map_object(open.input, window(super::INPUT), true)? };
        }
        self.output = Default::default();
        self.deadline = u64::MAX;
        self.deadline_is_new = false;
        self.threads.become_copy()
    }

    /// Map `range` of the program to pages of a file, which can have other pages of it now.
    /// `access` is for the file service, as in [`TREE_MAP`]. Files in memory have room for all.
    fn map_pages(
        &mut self,
        range: Range<u64>,
        file: FilePages,
        access: u8,
    ) -> Result<(), HostError> {
        const PART: u64 = MAPPED_BYTES as u64;
        if file.access == Protection::None {
            drop_pages(range);
            return Ok(());
        }
        let writable = file.access == Protection::ReadWrite;
        let mut at = range.start;
        while at < range.end {
            let offset = file.offset(at);
            let (start, size, memory) = if is_in_memory(file.node) {
                // The service has to know first that this process holds it.
                self.shared.member.flush();
                let wanted = range.end - at;
                self.shared
                    .link()
                    .memory(file.node, offset, wanted, writable)?
            } else {
                let start = offset - offset % PART;
                let (service, node) = self.shared.files().service_of(file.node)?;
                (start, PART, service.part(node, start, access)?)
            };
            let within = offset - start;
            let len = (size - within).min(range.end - at);
            let (first, pages) = ((within / PAGE) as u32, (len / PAGE) as u32);
            // Another thread that uses the pages just now comes to `restore`.
            drop_pages(at..at + len);
            // SAFETY: the program's own pages, which the runtime has no references to.
            unsafe { libtoren::mem_map_object_part(memory.handle(), at, writable, first, pages) }
                .map_err(host_error)?;
            at += len;
        }
        Ok(())
    }

    /// In a copy of this process: the pages of files are not in it.
    pub fn map_files(&mut self) -> Result<(), HostError> {
        let mut files = self.pages.files().into_iter();
        files.try_for_each(|(range, file)| {
            self.map_pages(range, file, file.access.writable().into())
        })
    }

    /// After a fault of the program: whether it was at a page of a file that was not there only because
    /// another thread was changing its access, or because the file service took it back. It is there
    /// now, unless the service has none for it any more.
    pub fn restore(&mut self, exception: &Exception) -> bool {
        const PAGE_FAULT: u32 = 14;
        const WRITE: u32 = 2;
        const FETCH: u32 = 16;
        if exception.number != PAGE_FAULT || exception.error & FETCH != 0 {
            return false;
        }
        let Some(file) = self.pages.file_at(exception.address) else {
            return false;
        };
        let allowed = match exception.error & WRITE {
            0 => file.access.readable(),
            _ => file.access.writable(),
        };
        let page = exception.address - exception.address % PAGE;
        let access = file.access.writable().into();
        allowed && self.map_pages(page..page + PAGE, file, access).is_ok()
    }

    /// Nothing of the program stays, for another one.
    pub fn clear(&mut self) {
        for (range, state) in core::mem::take(&mut self.pages).all() {
            if state != State::Reserved {
                drop_pages(range);
            }
        }
        for range in core::mem::take(&mut self.code) {
            drop_pages(range);
        }
    }

    /// Pages from `new_pages` become code, which cannot be written.
    fn make_code(&self, range: &Range<u64>) -> Result<(), HostError> {
        // SAFETY: the program's own pages, which the runtime has no references to. What the code
        // does is as much the program's own doing as what the rest of its code does.
        unsafe {
            libtoren::mem_make_code(
                range.start,
                range.end - range.start,
                self.capabilities.new_code,
            )
            .map(drop)
            .map_err(host_error)
        }
    }

    /// Write what is left of the output.
    pub fn finish(&mut self) {
        let Some(open) = self.capabilities.open else {
            return;
        };
        for output in &mut self.output {
            let text = output.finish();
            let _ = show(open.console, &text);
            if open.console.is_none() {
                let _ = app::log(&mut self.shared, &text);
            }
        }
    }

    /// Whether the desktop started the program: what it writes goes to its log, and nobody sees it.
    pub fn has_log(&self) -> bool {
        let open = self.capabilities.open;
        open.is_some_and(|open| open.console.is_none())
    }

    /// Say something about the program where what it writes itself goes.
    pub fn note(&mut self, text: &str) {
        let _ = debug_write(text);
        if self.has_log() {
            let _ = app::log(&mut self.shared, text);
        }
    }
}

fn show(console: Option<Handle>, text: &str) -> Result<(), Error> {
    match console {
        Some(console) => console_write(console, &for_console(text)).map(drop),
        None => debug_write(text).map(drop),
    }
}

/// Whether it is the service that knows if this is ready.
pub fn at_the_service(source: &Source) -> bool {
    !matches!(
        source,
        Source::ConsoleInput | Source::NetChanged(..) | Source::Time(_)
    )
}

/// The processor's counter, not read ahead of what comes before it.
fn counter() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: reads a register that every program can read, and changes nothing else.
    unsafe {
        core::arch::asm!("lfence", "rdtsc", out("eax") low, out("edx") high,
            options(nomem, nostack, preserves_flags));
    }
    u64::from(high) << 32 | u64::from(low)
}

impl Host for Toren {
    type Files = Shared;
    type Pipes = Member<Link>;
    type Processes = Shared;

    fn files(&mut self) -> &mut Shared {
        &mut self.shared
    }

    fn pipes(&mut self) -> &mut Member<Link> {
        &mut self.shared.member
    }

    fn processes(&mut self) -> &mut Shared {
        &mut self.shared
    }

    fn watching(&mut self) -> &mut dyn Watching {
        &mut self.shared.member
    }

    fn cards(&mut self) -> Option<&mut dyn Cards> {
        Some(&mut self.shared.member)
    }

    fn network(&mut self) -> Option<&mut dyn Network> {
        self.net.service()?;
        Some(&mut self.net)
    }

    fn leave_network(&mut self) {
        self.net.leave();
    }

    fn later(&mut self, mut work: Work<'_>) -> Later<Result<usize, HostError>> {
        if self.threads.has_one() {
            return Later::Now;
        }
        let thread = self.threads.current();
        let (node, spot, writes) = match &work {
            Work::Read(node, spot, _) => (*node, *spot, false),
            Work::Write(node, spot, _) => (*node, *spot, true),
            Work::Sync => {
                return match self.jobs.sync(thread) {
                    Step::Now => Later::Now,
                    Step::Busy => Later::Soon,
                    Step::Done(done) => Later::Done(done),
                    Step::New => match self.shared.disk_service() {
                        Some(service) => {
                            self.jobs.add_sync(thread, service);
                            Later::Soon
                        }
                        None => Later::Now,
                    },
                };
            }
        };
        let mut step = self.jobs.file(thread, &mut work);
        if let Step::Done(done) = &mut step
            && let Some(ahead) = done.ahead.take()
        {
            self.shared.keep_part(node, done.at, ahead);
        }
        match step {
            Step::Now => Later::Now,
            Step::Busy => Later::Soon,
            Step::Done(Done {
                at,
                taken: Some(len),
                result,
                ..
            }) => Later::Done(match (result, work) {
                // Nobody else gets the rest, so it has to be read here.
                (None | Some(Ok(_)), Work::Read(_, _, buf)) => {
                    let n = result.and_then(Result::ok).unwrap_or(0);
                    let len = len.min(buf.len());
                    match buf.get_mut(n..len).filter(|rest| !rest.is_empty()) {
                        Some(rest) => {
                            let more =
                                Files::read_file(&mut self.shared, node, at + n as u64, rest);
                            more.map(|more| n + more)
                        }
                        None => Ok(n),
                    }
                }
                (result, _) => result.unwrap_or(Err(HostError::Io)),
            }),
            Step::Done(Done { at, result, .. }) => match result {
                Some(result) => {
                    if let (Spot::Next(open), Ok(n)) = (spot, result) {
                        self.shared.move_on(open, at, n);
                    }
                    Later::Done(result)
                }
                None => Later::Now,
            },
            Step::New
                if let (Spot::Next(open), Work::Read(_, _, buf)) = (spot, &mut work)
                    && let Some(file) = self.shared.direct_for_others(node, open) =>
            {
                let len = buf.len().min(SHARED_BYTES);
                match self.shared.take_next(open, node, len) {
                    Ok((_, 0)) => Later::Done(Ok(0)),
                    Ok((at, len)) => match self.shared.read_kept(node, at, &mut buf[..len]) {
                        // Exactly so much was taken.
                        Ok(n) if n == len => Later::Done(Ok(n)),
                        ahead => {
                            let ahead = ahead.err().flatten();
                            self.jobs
                                .add_taken(thread, (node, spot), file, at, len, ahead);
                            Later::Soon
                        }
                    },
                    Err(e) => Later::Done(Err(e)),
                }
            }
            Step::New => {
                let Some((file, at)) = self.shared.direct(node, spot, writes) else {
                    return Later::Now;
                };
                let mut ahead = None;
                if let Work::Read(_, _, buf) = &mut work {
                    match self.shared.read_kept(node, at, buf) {
                        Ok(n) => {
                            if let Spot::Next(open) = spot {
                                self.shared.move_on(open, at, n);
                            }
                            return Later::Done(Ok(n));
                        }
                        Err(since) => ahead = since,
                    }
                }
                match self.jobs.add_file(thread, &work, file, at, ahead) {
                    true => Later::Soon,
                    false => Later::Now,
                }
            }
        }
    }

    fn later_in_network(
        &mut self,
        mut work: NetWork<'_>,
    ) -> Later<Result<(usize, Remote), NetError>> {
        if self.threads.has_one() {
            return Later::Now;
        }
        let thread = self.threads.current();
        match self.jobs.network(thread, &mut work) {
            Step::Now => Later::Now,
            Step::Busy => Later::Soon,
            Step::Done(done) => Later::Done(done),
            Step::New
                if let NetWork::Receive(socket, _) = work
                    && self.net.is_empty(socket) == Some(true) =>
            {
                Later::Done(Err(NetError::Wait))
            }
            Step::New => match self.net.way(&work) {
                Some(way) => {
                    self.jobs.add_network(thread, &work, way);
                    Later::Soon
                }
                None => Later::Now,
            },
        }
    }

    fn send_socket(&mut self, socket: NetSocket) -> Result<SentSocket, NetError> {
        let socket = self.net.share(socket)?;
        let sent = self.shared.link().send_socket(socket);
        sent.ok_or(NetError::Busy)
    }

    fn receive_socket(
        &mut self,
        sent: SentSocket,
        transport: Transport,
    ) -> Result<NetSocket, NetError> {
        // The service has to know first that this process has it.
        self.shared.member.flush();
        let socket = self.shared.link().receive_socket(sent);
        self.net.adopt(socket, transport)
    }

    fn hold_sent(&mut self, sent: SentSocket) {
        self.shared.member.hold_sent(sent, true);
    }

    fn release_sent(&mut self, sent: SentSocket) {
        self.shared.member.hold_sent(sent, false);
    }

    fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError> {
        // A lock of the program, which another thread can change at this moment, is read whole.
        if let Ok(word) = <&mut [u8; 4]>::try_from(&mut *buf)
            && addr.is_multiple_of(4)
        {
            // SAFETY: as below, and aligned.
            let value = unsafe { AtomicU32::from_ptr(addr as *mut u32) }.load(Ordering::SeqCst);
            *word = value.to_le_bytes();
            return Ok(());
        }
        // SAFETY: the library checked that the program can read this, in its own map of the memory,
        // which nobody changes without the lock that this thread has. A mistake ends this process
        // only. Other threads can write there meanwhile: then the program gets some mixture, as it
        // would from Linux.
        unsafe { core::ptr::copy(addr as *const u8, buf.as_mut_ptr(), buf.len()) };
        Ok(())
    }

    fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError> {
        if let Ok(word) = <[u8; 4]>::try_from(data)
            && addr.is_multiple_of(4)
        {
            // SAFETY: as below, and aligned.
            unsafe { AtomicU32::from_ptr(addr as *mut u32) }
                .store(u32::from_le_bytes(word), Ordering::SeqCst);
            return Ok(());
        }
        if let Ok(word) = <[u8; 8]>::try_from(data)
            && addr.is_multiple_of(8)
        {
            // SAFETY: as below, and aligned.
            unsafe { AtomicU64::from_ptr(addr as *mut u64) }
                .store(u64::from_le_bytes(word), Ordering::SeqCst);
            return Ok(());
        }
        // SAFETY: as above, for writing. The runtime's own memory is not in the program's map.
        unsafe { core::ptr::copy(data.as_ptr(), addr as *mut u8, data.len()) };
        Ok(())
    }

    fn exchange(&mut self, addr: u64, old: u32, new: u32) -> Result<u32, HostError> {
        // SAFETY: as above, and the library only asks for aligned addresses.
        let there = unsafe { AtomicU32::from_ptr(addr as *mut u32) };
        let result = there.compare_exchange(old, new, Ordering::SeqCst, Ordering::SeqCst);
        Ok(result.unwrap_or_else(|other| other))
    }

    fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        let range = addr..addr + len;
        let (state, flags) = match prot {
            Protection::None => (State::Reserved, None),
            Protection::Read => (State::ReadOnly, Some(0)),
            Protection::ReadWrite => (State::Writable, Some(MAP_WRITE)),
            Protection::ReadExecute => (State::NewCode, Some(0)),
        };
        if let Some(flags) = flags {
            new_pages(range.clone(), flags)?;
        }
        if state == State::NewCode
            && let Err(e) = self.make_code(&range)
        {
            drop_pages(range);
            return Err(e);
        }
        self.pages.insert(range, state);
        Ok(())
    }

    fn can_map_filled(&self) -> bool {
        true
    }

    fn map_filled(&mut self, addr: u64, data: &[u8], prot: Protection) -> Result<(), HostError> {
        let (state, code) = match prot {
            Protection::Read => (State::ReadOnly, None),
            Protection::ReadWrite => (State::Writable, None),
            Protection::ReadExecute => (State::NewCode, Some(self.capabilities.new_code)),
            Protection::None => return Err(HostError::NotSupported),
        };
        // SAFETY: the library gives the program only addresses outside the runtime, and the kernel refuses pages
        // that are mapped. What code does is the program's own doing, as in `make_code`.
        unsafe { libtoren::mem_map_filled(addr, data, state == State::Writable, code) }
            .map_err(host_error)?;
        self.pages.insert(addr..addr + data.len() as u64, state);
        Ok(())
    }

    fn map_same(
        &mut self,
        addr: u64,
        len: u64,
        prot: Protection,
        file: Node,
        offset: u64,
    ) -> Result<u64, HostError> {
        const PART: u64 = MAPPED_BYTES as u64;
        let (state, code) = match prot {
            Protection::Read => (State::ReadOnly, None),
            Protection::ReadExecute => (State::NewCode, Some(self.capabilities.new_code)),
            // The kernel maps them to read, and lets the program write to its own copy of a page only after that. Another
            // thread could try in between.
            Protection::ReadWrite if self.threads.has_one() => (State::ReadOnly, None),
            _ => return Err(HostError::NotSupported),
        };
        if is_in_memory(file) {
            return Err(HostError::NotSupported);
        }
        let within = offset % PART;
        let (service, node) = self.shared.files().service_of(file)?;
        let read_instead = |_| HostError::NotSupported;
        let (pages, there) = service.pages(node, offset - within).map_err(read_instead)?;
        let there = u64::from(there).saturating_sub(within).min(len);
        if there == 0 {
            return Ok(0);
        }
        let mapped = there.next_multiple_of(PAGE);
        let first = (within / PAGE) as u32;
        // SAFETY: as in `map_filled`.
        unsafe { libtoren::mem_map_lent(addr, mapped, pages.handle(), first, code) }.map_err(
            // The service may have taken the object back already.
            |e| match e {
                Error::NoMemory => HostError::NoMemory,
                _ => HostError::NotSupported,
            },
        )?;
        self.pages.insert(addr..addr + mapped, state);
        if prot.writable()
            && let Err(e) = self.protect(addr, mapped, prot)
        {
            self.unmap(addr, mapped)?;
            return Err(e);
        }
        Ok(there)
    }

    fn map_code(&mut self, addr: u64, len: u64, at: u64, code: &[u8]) -> Result<(), HostError> {
        let range = addr..addr + len;
        let index = self.code.iter().position(|c| *c == range);
        let Some(index) = index else {
            // Not in the file that the process started from: what `execve` loads, or a program's
            // interpreter.
            self.map(addr, len, Protection::ReadWrite)?;
            let filled = self.write_memory(at, code);
            return filled.and_then(|()| self.protect(addr, len, Protection::ReadExecute));
        };
        // SAFETY: the kernel mapped the range from the file that the launcher made, and nothing
        // changes it. `at` and the code are inside, as the library checked.
        let mapped = unsafe { core::slice::from_raw_parts(at as *const u8, code.len()) };
        if mapped != code {
            return Err(HostError::Fault);
        }
        self.code.swap_remove(index);
        self.pages.insert(range, State::Code);
        Ok(())
    }

    fn map_file(
        &mut self,
        addr: u64,
        len: u64,
        prot: Protection,
        file: SharedFile,
    ) -> Result<(), HostError> {
        let range = addr..addr + len;
        let pages = FilePages::new(file.node, file.offset, addr, prot);
        // The library then gives the program a copy.
        if !file.writable && !is_in_memory(file.node) && len > MAX_READ_ONLY {
            return Err(HostError::NotSupported);
        }
        let access = if file.writable {
            prot.writable().into()
        } else {
            MAP_OR_COPY
        };
        if let Err(e) = self.map_pages(range.clone(), pages, access) {
            drop_pages(range);
            // The library then gives a program that only reads a copy.
            return Err(match e {
                HostError::NoMemory if !file.writable => HostError::NotSupported,
                e => e,
            });
        }
        self.pages.insert(range, State::File(pages));
        Ok(())
    }

    fn map_changing(
        &mut self,
        addr: u64,
        len: u64,
        file: Node,
        offset: u64,
    ) -> Result<(), HostError> {
        let range = addr..addr + len;
        let pages = FilePages::new(file, offset, addr, Protection::Read);
        self.map_pages(range.clone(), pages, MAP_IF_WRITTEN)
            .inspect_err(|_| drop_pages(range.clone()))?;
        self.pages.insert(range, State::File(pages));
        Ok(())
    }

    fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError> {
        for (range, state) in self.pages.parts(addr..addr + len) {
            self.pages.remove(range.start);
            if state != State::Reserved {
                drop_pages(range);
            }
        }
        Ok(())
    }

    /// The code that the kernel mapped stays code, readable, whatever the program asks for.
    fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        use libtoren::Access;
        let parts = self.pages.parts(addr..addr + len);
        let (new, access) = match prot {
            Protection::None => (State::Closed, Access::None),
            Protection::Read => (State::ReadOnly, Access::Read),
            Protection::ReadWrite => (State::Writable, Access::ReadWrite),
            Protection::ReadExecute => (State::NewCode, Access::Read),
        };
        if new == State::Writable && parts.iter().any(|(_, state)| *state == State::Code) {
            return Err(HostError::NotSupported);
        }
        for (range, state) in parts {
            match state {
                State::Code => continue,
                State::File(file) => {
                    let file =
                        FilePages::new(file.node, file.offset(range.start), range.start, prot);
                    self.map_pages(range.clone(), file, file.access.writable().into())?;
                    self.pages.insert(range, State::File(file));
                    continue;
                }
                State::Reserved if new == State::Closed => continue,
                State::Reserved => {
                    let flags = if new == State::Writable { MAP_WRITE } else { 0 };
                    new_pages(range.clone(), flags)?;
                    if new == State::NewCode {
                        self.pages.insert(range.clone(), State::ReadOnly);
                        self.make_code(&range)?;
                    }
                }
                _ if new == State::NewCode => self.make_code(&range)?,
                // SAFETY: the program's own pages from `new_pages`. The runtime has no references
                // to them.
                _ => unsafe { libtoren::mem_protect(range.start, range.end - range.start, access) }
                    .map(drop)
                    .map_err(host_error)?,
            }
            self.pages.insert(range, new);
        }
        Ok(())
    }

    fn set_bases(&mut self, bases: Bases) -> Result<(), HostError> {
        // SAFETY: the runtime does not use FS.
        unsafe { libtoren::thread_set_base(0, bases.fs) }.map_err(host_error)?;
        // The runtime uses GS itself: `linux_resume` sets the program's.
        self.threads.set_bases(bases);
        Ok(())
    }

    fn set_data32(&mut self, base: u32) -> Result<(), HostError> {
        // SAFETY: the runtime uses neither FS nor 32-bit code.
        unsafe { libtoren::thread_set_base(3, base.into()) }.map_err(host_error)?;
        // Whoever gives up calls loses this too. So such a program can only lock itself in while it has one thread.
        self.will_lock = false;
        Ok(())
    }

    fn extended_state(&mut self) -> Result<ExtendedState, HostError> {
        let mut area = Area([0; AREA]);
        // SAFETY: `area` has the size and the alignment that the instruction wants.
        unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) &raw mut area) };
        let [parts, ..] = &mut area.0[LEGACY..] else {
            return Err(HostError::Fault);
        };
        *parts = FEATURES as u8;
        Ok(ExtendedState {
            features: FEATURES,
            bytes: area.0.into(),
        })
    }

    fn set_extended_state(&mut self, bytes: &[u8]) -> Result<(), HostError> {
        let mut area = Area([0; AREA]);
        if !bytes.is_empty() {
            if bytes.len() != AREA {
                return Err(HostError::Fault);
            }
            area.0.copy_from_slice(bytes);
        }
        let word = |at: usize| {
            let bytes = area.0[at..].first_chunk().copied();
            bytes.map_or(0, u64::from_le_bytes)
        };
        let (parts, mxcsr) = (word(LEGACY), word(MXCSR) as u32);
        // Unknown parts, or the compact form.
        if parts & !FEATURES != 0 || word(LEGACY + 8) != 0 {
            return Err(HostError::Fault);
        }
        if parts & X87 == 0 {
            area.0[..MXCSR].fill(0);
            area.0[32..160].fill(0);
            area.0[..2].copy_from_slice(&0x37f_u16.to_le_bytes());
        }
        if parts & SSE == 0 {
            area.0[160..LEGACY].fill(0);
            area.0[MXCSR..MXCSR + 4].copy_from_slice(&0x1f80_u32.to_le_bytes());
        } else if mxcsr & !0xffff != 0 {
            // The processor refuses it.
            return Err(HostError::Fault);
        }
        // SAFETY: as for saving. The runtime and the library do not use these registers.
        unsafe { core::arch::asm!("fxrstor64 [{}]", in(reg) &raw const area) };
        Ok(())
    }

    fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError> {
        let Some(open) = self.capabilities.open else {
            return Ok(data.len());
        };
        let output = match stream {
            Stream::Output => &mut self.output[0],
            Stream::Error => &mut self.output[1],
        };
        // At most three times as long as text for the console, whose limit is 4096 bytes in one piece.
        let data = data.get(..1024).unwrap_or(data);
        let text = output.write(data);
        show(open.console, &text).map_err(host_error)?;
        if open.console.is_none() {
            // It is only for people who look for a fault: the program goes on without.
            let _ = app::log(&mut self.shared, &text);
        }
        Ok(data.len())
    }

    fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError> {
        // Without it, this is the end of what was typed.
        Ok(self.input.map_or(0, |input| input.read(buf)))
    }

    fn console_size(&mut self) -> Option<(u16, u16)> {
        let size = console_size(self.capabilities.open?.console?);
        Some(size.ok().flatten().unwrap_or((0, 0)))
    }

    fn terminal(&mut self) -> Terminal {
        self.shared.member.terminal()
    }

    fn set_terminal(&mut self, terminal: &Terminal) {
        let Some(input) = self.input else {
            return;
        };
        self.shared.member.set_terminal(*terminal);
        input.set_mode(Mode {
            raw: !terminal.lines(),
            silent: !terminal.echo(),
            no_interrupt: !terminal.signals(),
            enter_return: !terminal.enter_is_line_feed(),
        });
    }

    fn drop_console_input(&mut self) {
        if let Some(input) = self.input {
            input.drop_waiting();
        }
    }

    fn now(&mut self, clock: Clock) -> u64 {
        match clock {
            Clock::Real => file_time_ns(),
            Clock::Monotonic => match &self.clock {
                Some(clock) => clock.nanoseconds(counter()),
                None => clock_get().unwrap_or(0),
            },
        }
    }

    fn memory(&mut self) -> [u64; 2] {
        self.input.map_or(self.memory, Input::memory)
    }

    fn is_ready(&mut self, source: Source) -> bool {
        match source {
            Source::ConsoleInput => self.input.is_none_or(Input::is_ready),
            Source::NetChanged(socket, came, went) => self.net.has_changed(socket, [came, went]),
            source => self.shared.member.is_ready(source),
        }
    }

    fn are_ready(&mut self, sources: &[Source]) -> Vec<bool> {
        if sources.iter().all(at_the_service) {
            return self.shared.member.are_ready(sources);
        }
        // The questions about those at the service together, and then each.
        let there: Vec<Source> = sources.iter().copied().filter(at_the_service).collect();
        self.shared.member.are_ready(&there);
        sources
            .iter()
            .map(|source| self.is_ready(*source))
            .collect()
    }

    fn new_thread(&mut self, registers: &Registers, bases: Bases) -> Result<u32, HostError> {
        // The kernel takes calls only from a process with one thread, and Firefox locks itself in when it has more.
        if self.will_lock && !self.gave_up && self.threads.are_others_gone() {
            self.gave_up = libtoren::give_up_syscalls(GIVEN_UP & !LATER).is_ok();
        }
        // No other program may have the same.
        let number = self.shared.member.new_number();
        self.threads.start(number, registers, bases)
    }

    fn end_other_threads(&mut self) {
        let all = self.shared.wake();
        self.threads.end_others(all);
        // What the program has goes after this, and a call without it could reach something else.
        self.jobs.wait_for_all();
    }

    fn interrupt_at(&mut self, deadline: u64) {
        self.deadline_is_new |= deadline != self.deadline;
        self.deadline = deadline;
    }

    fn yield_now(&mut self) {
        self.yields = true;
    }

    fn confine(&mut self, files: Vec<FileAccess>) -> Result<(), HostError> {
        // The first process has more capabilities than the library knows here, from the shell.
        if self.shared.is_first() {
            return Err(HostError::NotSupported);
        }
        // Without the second layer there is no lock.
        if !self.gave_up && !self.threads.are_others_gone() {
            return Err(HostError::NotSupported);
        }
        let Some(open) = self.capabilities.open else {
            return Err(HostError::NotSupported);
        };
        self.finish();
        self.jobs.wait_for_all();
        self.shared.confine(files);
        self.memory = self.memory();
        // From here on the program goes on without these, or not at all.
        (self.capabilities.open, self.input) = (None, None);
        // SAFETY: `input` was the only reference to the page.
        let unmapped = unsafe { libtoren::mem_unmap(window(super::INPUT), PAGE) };
        let others = [Some(open.input), open.console];
        let handles = open.files.into_iter().chain(others).flatten();
        let mut closed = handles.map(Handle::close);
        if unmapped.is_err() || !closed.all(|closed| closed.is_ok()) {
            fail("a program that wanted to lock itself in could not");
        }
        self.output = Default::default();
        self.net.wipe();
        self.must_wipe = true;
        // The second layer (ADR-0063 step 6): give up the system calls a confined Linux program never needs,
        // so that code which takes it over cannot reach them through the runtime either. These are the calls
        // for devices, the screen, the console, what the user types, other machines, turning the computer
        // off, and starting programs from an image; a confined renderer holds no capability for any of them.
        // The runtime keeps the calls it still uses: messages, memory, its threads, the clock, randomness,
        // and making copies of itself. The copies inherit what is given up. A program with more threads did all but
        // `LATER` of it before it had them.
        if libtoren::give_up_syscalls(GIVEN_UP).is_err() && !self.gave_up {
            fail("a program that locked itself in could not give up system calls");
        }
        Ok(())
    }

    fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError> {
        for piece in buf.chunks_mut(256) {
            libtoren::random_fill(piece).map_err(host_error)?;
        }
        Ok(())
    }
}

/// `fxsave64` writes 512 bytes, and the 64 after them say which parts are there (the standard form
/// of `XSAVE`).
const LEGACY: usize = 512;
const AREA: usize = LEGACY + 64;
const MXCSR: usize = 24;
const X87: u64 = 1;
const SSE: u64 = 2;
const FEATURES: u64 = X87 | SSE;

#[repr(C, align(16))]
struct Area([u8; AREA]);
