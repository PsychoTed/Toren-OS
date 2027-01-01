// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program's sockets for the network, from Toren's network service (ADR-0053, docs/NETWORK.md).
//!
//! A socket is a capability of this process, so what goes through it does not pass the programs' service.
//! The `net` capability says whom the program may reach; the network service checks that, not this file.

use super::{PAGE, SOCKET_STATES};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem::ManuallyDrop;
use core::sync::atomic::AtomicU64;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Handle, Message, Notification, OwnedHandle, flags, rights, window,
};
use protocol as np;
use toren_linux::{
    Interface, NetError, NetSocket, NetState, NetWork, Network, Phase, Remote, Transport,
};

#[path = "../../../net-protocol.rs"]
#[allow(dead_code)] // Shared with the network service and its other users.
mod protocol;

/// In the process's notification: something new for one of the sockets.
pub const NETWORK: u64 = 1 << 62;

/// The most data beside an address.
const DATAGRAM: usize = np::DATA_MAX - np::REMOTE_BYTES;

/// So many sockets of a process have their state in memory. For the others it is asked for.
const STATES: usize = 128;
const _: () = assert!(SOCKET_STATES + STATES as u64 * PAGE <= super::FONT);
/// So many questions about a socket before that: many are done sooner.
const FEW: u8 = 8;

/// The state of a socket, which the network service keeps in memory for this process (`LEND_STATE`).
struct Lent(usize);

impl Lent {
    fn new(memory: &OwnedHandle, place: usize) -> Option<Lent> {
        let lent = Lent(place);
        // SAFETY: the page is reserved for this place, and nobody has it.
        let mapped =
            unsafe { libtoren::mem_map_object_part(memory.handle(), lent.address(), false, 0, 1) };
        match mapped {
            Ok(()) => Some(lent),
            Err(_) => {
                // Nothing is there.
                core::mem::forget(lent);
                None
            }
        }
    }

    fn address(&self) -> u64 {
        window(SOCKET_STATES) + self.0 as u64 * PAGE
    }

    fn read(&self) -> Option<np::SocketState> {
        // SAFETY: mapped by `new` until this is dropped. The service writes there, whole words at a time. If it takes the memory
        // back there are zeros.
        np::read_state(unsafe { &*(self.address() as *const [AtomicU64; np::STATE_WORDS]) })
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        // SAFETY: mapped by `new`, and there are no references. A copy of the process does not drop those that it has not.
        let _ = unsafe { libtoren::mem_unmap(self.address(), PAGE) };
    }
}

enum State {
    /// Asked for so many times.
    Asked(u8),
    Lent(Lent),
}

struct Socket {
    door: OwnedHandle,
    transport: Transport,
    /// [`NETWORK`] is raised when something changes. In a copy of a process only once it asks for the state.
    is_watched: bool,
    holds: u32,
    /// The state when it was last asked for, and [`Net::news`] then.
    seen: Option<(u64, NetState)>,
    state: State,
}

pub struct Net {
    /// `None` for a program without a network.
    service: Option<Handle>,
    wake: Notification,
    sockets: BTreeMap<NetSocket, Socket>,
    last: NetSocket,
    /// Those that go to the copy of the process that is being made, in the order of its handles.
    handed: Vec<(NetSocket, OwnedHandle)>,
    /// How often [`NETWORK`] was raised. While it is the same, so are the sockets that a thread sleeps for:
    /// a change after that raises it again.
    news: u64,
    buffer: Box<[u8; MAX_MESSAGE]>,
}

fn error(code: u32) -> NetError {
    match code {
        np::ERR_WAIT => NetError::Wait,
        np::ERR_BUSY => NetError::Busy,
        np::ERR_RIGHT => NetError::Denied,
        np::ERR_ADDRESS => NetError::Address,
        np::ERR_NOT_CONNECTED => NetError::NotConnected,
        np::ERR_REFUSED => NetError::Refused,
        np::ERR_RESET => NetError::Reset,
        np::ERR_TIMEOUT => NetError::TimedOut,
        np::ERR_IN_USE => NetError::InUse,
        np::ERR_TOO_LONG => NetError::TooLong,
        np::ERR_MALFORMED => NetError::Invalid,
        // Also when the network has no name server.
        _ => NetError::Offline,
    }
}

/// What a socket looks like that a copy of the process did not get: at its end.
const GONE: NetState = NetState {
    phase: Phase::Ended(Some(NetError::Elsewhere)),
    can_receive: true,
    can_send: true,
    waiting: 0,
    changes: [0; 2],
};

impl Net {
    pub fn new(service: Option<Handle>, wake: Notification) -> Net {
        Net {
            service,
            wake,
            sockets: BTreeMap::new(),
            last: 0,
            handed: Vec::new(),
            news: 0,
            buffer: Box::new([0; MAX_MESSAGE]),
        }
    }

    /// Forget what was last sent or received.
    pub fn wipe(&mut self) {
        self.buffer.fill(0);
    }

    /// Give the network back for good, with all sockets.
    pub fn leave(&mut self) {
        self.sockets.clear();
        if let Some(service) = self.service.take() {
            // It was the process's own, so there is nothing that could be wrong.
            let _ = service.close();
        }
    }

    pub fn service(&self) -> Option<Handle> {
        self.service
    }

    /// Prepare to hand `sockets` to a copy of the process, at most `most` of them. What is returned has to be
    /// granted to it, in this order. Each is a capability of its own, so that the network service sees when
    /// the copy ends.
    pub fn hand_over(&mut self, sockets: Vec<NetSocket>, most: usize) -> Vec<Handle> {
        for id in sockets {
            let is_new = self.handed.iter().all(|(handed, _)| *handed != id);
            if self.handed.len() < most
                && is_new
                && let Ok(door) = self.share(id)
            {
                self.handed.push((id, door));
            }
        }
        self.handed.iter().map(|(_, door)| door.handle()).collect()
    }

    /// Another capability for a socket, for another program.
    pub fn share(&mut self, id: NetSocket) -> Result<OwnedHandle, NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        let door = socket.door.handle();
        let (_, door) = self.call(door, np::SHARE, [&[]; 2], None)?;
        door.ok_or(NetError::Offline)
    }

    /// The copy was made, or could not be.
    pub fn handed_over(&mut self) {
        self.handed.clear();
    }

    /// In a copy of the process, with what it got: `doors` for what was handed over. It has `holds`.
    pub fn became(
        &mut self,
        service: Option<Handle>,
        wake: Notification,
        doors: impl Iterator<Item = OwnedHandle>,
        holds: &[NetSocket],
    ) {
        self.service = service;
        self.wake = wake;
        // The handles are numbers in the other process, and must not be closed here.
        let mut before = ManuallyDrop::new(core::mem::take(&mut self.sockets));
        let handed = ManuallyDrop::new(core::mem::take(&mut self.handed));
        for ((id, _), door) in handed.iter().zip(doors) {
            let holds = holds.iter().filter(|held| *held == id).count() as u32;
            if let Some(socket) = before.get_mut(id) {
                let socket = Socket {
                    door,
                    transport: socket.transport,
                    is_watched: false,
                    holds,
                    seen: None,
                    state: State::Asked(0),
                };
                self.sockets.insert(*id, socket);
            }
        }
    }

    /// Have [`NETWORK`] raised from now on.
    fn watch(&mut self, id: NetSocket) -> Result<(), NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        if socket.is_watched {
            return Ok(());
        }
        let door = socket.door.handle();
        let wake = self.wake.0.derive(rights::SEND, flags::TRANSFERABLE);
        let wake = wake.map_err(|_| NetError::Busy)?;
        self.call(door, np::WATCH, [&NETWORK.to_le_bytes(), &[]], Some(&wake))?;
        if let Some(socket) = self.sockets.get_mut(&id) {
            socket.is_watched = true;
        }
        Ok(())
    }

    /// `bits` were raised for this process.
    pub fn note(&mut self, bits: u64) {
        self.news += u64::from(bits & NETWORK != 0);
    }

    /// Whether a socket is not as it was with these counts.
    pub fn has_changed(&mut self, id: NetSocket, changes: [u32; 2]) -> bool {
        let known = self.sockets.get(&id).and_then(|socket| match socket {
            // That costs as little.
            Socket {
                state: State::Lent(_),
                ..
            } => None,
            socket => socket.seen,
        });
        let state = match known {
            Some((news, state)) if news == self.news => state,
            _ => self.state(id),
        };
        state.changes != changes
    }

    /// One call. The answer's data is in `buffer`, behind the header, and has the length that is returned.
    fn call(
        &mut self,
        to: Handle,
        op: u32,
        parts: [&[u8]; 2],
        capability: Option<&OwnedHandle>,
    ) -> Result<(usize, Option<OwnedHandle>), NetError> {
        call(&mut self.buffer, to, op, parts, capability)
    }

    fn ask(&mut self, id: NetSocket, op: u32, parts: [&[u8]; 2]) -> Result<&[u8], NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        let door = socket.door.handle();
        let (length, _) = self.call(door, op, parts, None)?;
        Ok(&self.buffer[HEADER_SIZE..HEADER_SIZE + length])
    }

    /// A socket that the network service has made for us, held once.
    pub fn adopt(
        &mut self,
        door: Option<OwnedHandle>,
        transport: Transport,
    ) -> Result<NetSocket, NetError> {
        self.last += 1;
        let id = self.last;
        let socket = Socket {
            door: door.ok_or(NetError::Offline)?,
            transport,
            is_watched: false,
            holds: 1,
            seen: None,
            state: State::Asked(0),
        };
        self.sockets.insert(id, socket);
        self.watch(id).inspect_err(|_| self.release(id))?;
        Ok(id)
    }

    fn way_to(&self, id: NetSocket) -> Result<Way, NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        Ok(Way {
            door: socket.door.handle(),
            transport: socket.transport,
        })
    }

    /// The way for this step, for a thread without the lock.
    pub fn way(&self, work: &NetWork<'_>) -> Option<Way> {
        let (NetWork::Receive(id, _) | NetWork::Send(id, ..)) = work;
        self.way_to(*id).ok()
    }

    /// Whether nothing can be received now. `None`: only the service knows.
    pub fn is_empty(&mut self, id: NetSocket) -> Option<bool> {
        Some(!self.lent(id)?.can_receive)
    }

    /// The state from memory, if the service has it there.
    fn lent(&mut self, id: NetSocket) -> Option<NetState> {
        let socket = self.sockets.get_mut(&id)?;
        match &mut socket.state {
            State::Lent(lent) => return lent.read().map(net_state),
            // Not again after it did not work.
            State::Asked(times) if *times > FEW => return None,
            State::Asked(times) => *times += 1,
        }
        if !matches!(socket.state, State::Asked(times) if times > FEW) {
            return None;
        }
        let door = socket.door.handle();
        let (_, memory) = self.call(door, np::LEND_STATE, [&[]; 2], None).ok()?;
        let taken = |place: &usize| {
            let is_it = |socket: &Socket| matches!(&socket.state, State::Lent(l) if l.0 == *place);
            self.sockets.values().any(is_it)
        };
        let place = (0..STATES).find(|place| !taken(place))?;
        let lent = Lent::new(&memory?, place)?;
        let state = lent.read().map(net_state);
        self.sockets.get_mut(&id)?.state = State::Lent(lent);
        state
    }

    fn look(&mut self, id: NetSocket) -> Result<NetState, NetError> {
        if let Some(state) = self.lent(id) {
            return Ok(state);
        }
        let state = np::SocketState::decode(self.ask(id, np::STATE, [&[]; 2])?);
        state.map(net_state).ok_or(NetError::Offline)
    }
}

/// One call to the network service. The answer's data is in `buffer`, behind the header, and has the length that is returned.
fn call(
    buffer: &mut [u8; MAX_MESSAGE],
    to: Handle,
    op: u32,
    parts: [&[u8]; 2],
    capability: Option<&OwnedHandle>,
) -> Result<(usize, Option<OwnedHandle>), NetError> {
    let offline = |_| NetError::Offline;
    let [first, second] = parts;
    let length = first.len() + second.len();
    let size =
        header(buffer, np::PROTOCOL, np::VERSION, op, 0, length).map_err(|_| NetError::Invalid)?;
    let (a, b) = buffer[HEADER_SIZE..size].split_at_mut(first.len());
    a.copy_from_slice(first);
    b.copy_from_slice(second);
    let mut message = Message::new(buffer).map_err(offline)?;
    message.set_len(size).map_err(offline)?;
    if let Some(capability) = capability {
        message.push_cap(capability.handle()).map_err(offline)?;
    }
    // The service answers all of these at once.
    Endpoint(to)
        .call(&mut message, Deadline::Never)
        .map_err(offline)?;
    let mut capabilities = message.caps().map(OwnedHandle::from_received);
    let capability = capabilities.next();
    capabilities.for_each(drop);
    let reply = Packet::decode(message.bytes()).map_err(|_| NetError::Offline)?;
    match reply.op {
        np::OK => Ok((reply.payload.len(), capability)),
        np::FAILURE => Err(reply
            .payload
            .try_into()
            .map_or(NetError::Offline, |code| error(u32::from_le_bytes(code)))),
        _ => Err(NetError::Offline),
    }
}

/// The most that one [`later::Job`](super::later::Job) receives or sends.
pub const MOST: usize = 16 * np::DATA_MAX;

/// How to receive from a socket and send there. It uses nothing that belongs to the lock.
pub struct Way {
    door: Handle,
    transport: Transport,
}

impl Way {
    fn ask<'a>(
        &self,
        op: u32,
        parts: [&[u8]; 2],
        buffer: &'a mut [u8; MAX_MESSAGE],
    ) -> Result<&'a [u8], NetError> {
        let (length, _) = call(buffer, self.door, op, parts, None)?;
        Ok(&buffer[HEADER_SIZE..HEADER_SIZE + length])
    }

    /// [`Network::send`].
    pub fn send(&self, to: Option<Remote>, data: &[u8]) -> Result<usize, NetError> {
        let mut buffer = [0; MAX_MESSAGE];
        if let Some(to) = to {
            if data.len() > DATAGRAM {
                return Err(NetError::TooLong);
            }
            let to = np::encode_remote(to.address, to.port);
            self.ask(np::SEND, [&to, data], &mut buffer)?;
            return Ok(data.len());
        }
        let mut done = 0;
        for piece in data.chunks(np::DATA_MAX) {
            let taken = match self.ask(np::SEND, [piece, &[]], &mut buffer) {
                Ok(taken) => taken.try_into().map(u32::from_le_bytes),
                // The next call tells it.
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            let taken = taken.map_err(|_| NetError::Offline)? as usize;
            done += taken.min(piece.len());
            if taken < piece.len() {
                break;
            }
        }
        Ok(done)
    }

    /// [`Network::receive`].
    pub fn receive(&self, buf: &mut [u8], peek: bool) -> Result<(usize, Remote), NetError> {
        let mut buffer = [0; MAX_MESSAGE];
        let op = if peek { np::PEEK } else { np::RECEIVE };
        if self.transport == Transport::Udp {
            let most = (buf.len().min(DATAGRAM) + np::REMOTE_BYTES) as u32;
            let came = self.ask(op, [&most.to_le_bytes(), &[]], &mut buffer)?;
            let (from, data) = came
                .split_at_checked(np::REMOTE_BYTES)
                .ok_or(NetError::Offline)?;
            let room = buf.get_mut(..data.len()).ok_or(NetError::Offline)?;
            room.copy_from_slice(data);
            return Ok((data.len(), remote(from)?));
        }
        let mut done = 0;
        for piece in buf.chunks_mut(np::DATA_MAX) {
            let most = piece.len() as u32;
            let came = match self.ask(op, [&most.to_le_bytes(), &[]], &mut buffer) {
                Ok(came) => came,
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            let room = piece.get_mut(..came.len()).ok_or(NetError::Offline)?;
            room.copy_from_slice(came);
            done += came.len();
            // Looking again would show the same bytes.
            if came.len() < most as usize || peek {
                break;
            }
        }
        Ok((done, Remote::default()))
    }
}

fn net_state(state: np::SocketState) -> NetState {
    NetState {
        phase: match state.state {
            np::UNCONNECTED => Phase::Unconnected,
            np::CONNECTING => Phase::Connecting,
            np::CONNECTED => Phase::Connected,
            np::LISTENING => Phase::Listening,
            _ => Phase::Ended((state.reason != 0).then(|| error(state.reason))),
        },
        can_receive: state.can & np::CAN_READ != 0,
        can_send: state.can & np::CAN_WRITE != 0,
        waiting: state.waiting,
        changes: [state.came, state.went],
    }
}

fn remote(bytes: &[u8]) -> Result<Remote, NetError> {
    let (address, port) = np::decode_remote(bytes).ok_or(NetError::Offline)?;
    Ok(Remote { address, port })
}

impl Network for Net {
    fn interface(&mut self) -> Option<Interface> {
        let service = self.service?;
        let (size, _) = self.call(service, np::STATUS, [&[]; 2], None).ok()?;
        let reply = self.buffer.get(HEADER_SIZE..HEADER_SIZE + size)?;
        let status = np::Status::decode(reply)?;
        (status.state == np::ONLINE).then_some(Interface {
            address: status.address,
            prefix: status.prefix,
            router: status.router,
        })
    }

    fn open(&mut self, transport: Transport) -> Result<NetSocket, NetError> {
        let service = self.service.ok_or(NetError::Offline)?;
        let kind = match transport {
            Transport::Tcp => np::TCP,
            Transport::Udp => np::UDP,
        };
        let (_, door) = self.call(service, np::OPEN, [&kind.to_le_bytes(), &[]], None)?;
        self.adopt(door, transport)
    }

    fn bind(&mut self, id: NetSocket, to: Remote) -> Result<(), NetError> {
        let to = np::encode_remote(to.address, to.port);
        self.ask(id, np::BIND, [&to, &[]]).map(drop)
    }

    fn listen(&mut self, id: NetSocket, port: u16, backlog: u16) -> Result<(), NetError> {
        let (port, backlog) = (port.to_le_bytes(), backlog.to_le_bytes());
        self.ask(id, np::LISTEN, [&port, &backlog]).map(drop)
    }

    fn accept(&mut self, id: NetSocket) -> Result<(NetSocket, Remote), NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        let listener = socket.door.handle();
        let (_, door) = self.call(listener, np::ACCEPT, [&[]; 2], None)?;
        let id = self.adopt(door, Transport::Tcp)?;
        // Nothing, if the other side is gone already.
        let [_, peer] = self.addresses(id);
        Ok((id, peer))
    }

    fn hold(&mut self, id: NetSocket) {
        if let Some(socket) = self.sockets.get_mut(&id) {
            socket.holds += 1;
        }
    }

    fn release(&mut self, id: NetSocket) {
        if let Some(socket) = self.sockets.get_mut(&id) {
            socket.holds -= 1;
            if socket.holds == 0 {
                self.sockets.remove(&id);
            }
        }
    }

    fn connect(&mut self, id: NetSocket, to: Remote) -> Result<(), NetError> {
        let to = np::encode_remote(to.address, to.port);
        self.ask(id, np::CONNECT, [&to, &[]]).map(drop)
    }

    fn send(&mut self, id: NetSocket, to: Option<Remote>, data: &[u8]) -> Result<usize, NetError> {
        self.way_to(id)?.send(to, data)
    }

    fn receive(
        &mut self,
        id: NetSocket,
        buf: &mut [u8],
        peek: bool,
    ) -> Result<(usize, Remote), NetError> {
        self.way_to(id)?.receive(buf, peek)
    }

    fn finish(&mut self, id: NetSocket) -> Result<(), NetError> {
        self.ask(id, np::FINISH, [&[]; 2]).map(drop)
    }

    fn set_no_delay(&mut self, id: NetSocket, on: bool) -> Result<(), NetError> {
        let options = if on { np::NO_DELAY } else { 0 };
        self.ask(id, np::OPTIONS, [&options.to_le_bytes(), &[]])
            .map(drop)
    }

    fn state(&mut self, id: NetSocket) -> NetState {
        let state = match self.watch(id).and_then(|()| self.look(id)) {
            Ok(state) => state,
            Err(NetError::Elsewhere) => return GONE,
            // The network service is gone, or full.
            Err(why) => NetState {
                phase: Phase::Ended(Some(why)),
                changes: [u32::MAX; 2],
                ..GONE
            },
        };
        let news = self.news;
        if let Some(socket) = self.sockets.get_mut(&id) {
            socket.seen = Some((news, state));
        }
        state
    }

    fn addresses(&mut self, id: NetSocket) -> [Remote; 2] {
        let both = self.ask(id, np::ADDRESS, [&[]; 2]).unwrap_or_default();
        let (own, peer) = both.split_at_checked(np::REMOTE_BYTES).unwrap_or_default();
        [own, peer].map(|name| remote(name).unwrap_or_default())
    }
}
