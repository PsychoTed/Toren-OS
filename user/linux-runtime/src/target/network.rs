// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program's sockets for the network, from Toren's network service (ADR-0053, docs/NETWORK.md).
//!
//! A socket is a capability of this process, so what goes through it does not pass the programs' service.
//! The `net` capability says whom the program may reach; the network service checks that, not this file.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header};
use libtoren::{Deadline, Endpoint, Handle, Message, Notification, OwnedHandle, flags, rights};
use protocol as np;
use toren_linux::{NetError, NetSocket, NetState, Network, Phase, Remote, Transport};

#[path = "../../../net-protocol.rs"]
#[allow(dead_code)] // Shared with the network service and its other users.
mod protocol;

/// In the process's notification: something new for one of the sockets.
pub const NETWORK: u64 = 1 << 62;

/// The most data beside an address.
const DATAGRAM: usize = np::DATA_MAX - np::REMOTE_BYTES;

struct Socket {
    door: OwnedHandle,
    transport: Transport,
    holds: u32,
    /// The state when it was last asked for, and [`Net::news`] then.
    seen: Option<(u64, NetState)>,
}

pub struct Net {
    /// `None` for a program without a network.
    service: Option<Handle>,
    wake: Notification,
    sockets: BTreeMap<NetSocket, Socket>,
    last: NetSocket,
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
        np::ERR_TOO_LONG => NetError::TooLong,
        np::ERR_MALFORMED => NetError::Invalid,
        // Also when the network has no name server.
        _ => NetError::Offline,
    }
}

/// What a socket of another process looks like: at its end.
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
            news: 0,
            buffer: Box::new([0; MAX_MESSAGE]),
        }
    }

    pub fn service(&self) -> Option<Handle> {
        self.service
    }

    /// In a copy of the process, with what it got.
    pub fn became(&mut self, service: Option<Handle>, wake: Notification) {
        self.service = service;
        self.wake = wake;
        // The handles are numbers in the other process, and must not be closed here.
        core::mem::forget(core::mem::take(&mut self.sockets));
    }

    /// `bits` were raised for this process.
    pub fn note(&mut self, bits: u64) {
        self.news += u64::from(bits & NETWORK != 0);
    }

    /// Whether a socket is not as it was with these counts.
    pub fn has_changed(&mut self, id: NetSocket, changes: [u32; 2]) -> bool {
        let known = self.sockets.get(&id).and_then(|socket| socket.seen);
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
        let offline = |_| NetError::Offline;
        let [first, second] = parts;
        let length = first.len() + second.len();
        let buffer = &mut self.buffer[..];
        let size = header(buffer, np::PROTOCOL, np::VERSION, op, 0, length)
            .map_err(|_| NetError::Invalid)?;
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

    fn ask(&mut self, id: NetSocket, op: u32, parts: [&[u8]; 2]) -> Result<&[u8], NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        let door = socket.door.handle();
        let (length, _) = self.call(door, op, parts, None)?;
        Ok(&self.buffer[HEADER_SIZE..HEADER_SIZE + length])
    }

    fn transport(&self, id: NetSocket) -> Result<Transport, NetError> {
        let socket = self.sockets.get(&id).ok_or(NetError::Elsewhere)?;
        Ok(socket.transport)
    }

    fn look(&mut self, id: NetSocket) -> Result<NetState, NetError> {
        let state = np::SocketState::decode(self.ask(id, np::STATE, [&[]; 2])?);
        let state = state.ok_or(NetError::Offline)?;
        Ok(NetState {
            phase: match state.state {
                np::UNCONNECTED => Phase::Unconnected,
                np::CONNECTING => Phase::Connecting,
                np::CONNECTED => Phase::Connected,
                _ => Phase::Ended((state.reason != 0).then(|| error(state.reason))),
            },
            can_receive: state.can & np::CAN_READ != 0,
            can_send: state.can & np::CAN_WRITE != 0,
            waiting: state.waiting,
            changes: [state.came, state.went],
        })
    }
}

fn remote(bytes: &[u8]) -> Result<Remote, NetError> {
    let (address, port) = np::decode_remote(bytes).ok_or(NetError::Offline)?;
    Ok(Remote { address, port })
}

impl Network for Net {
    fn open(&mut self, transport: Transport) -> Result<NetSocket, NetError> {
        let service = self.service.ok_or(NetError::Offline)?;
        let kind = match transport {
            Transport::Tcp => np::TCP,
            Transport::Udp => np::UDP,
        };
        let (_, door) = self.call(service, np::OPEN, [&kind.to_le_bytes(), &[]], None)?;
        let door = door.ok_or(NetError::Offline)?;
        let wake = self.wake.0.derive(rights::SEND, flags::TRANSFERABLE);
        let wake = wake.map_err(|_| NetError::Busy)?;
        let bits = NETWORK.to_le_bytes();
        self.call(door.handle(), np::WATCH, [&bits, &[]], Some(&wake))?;
        self.last += 1;
        let socket = Socket {
            door,
            transport,
            holds: 1,
            seen: None,
        };
        self.sockets.insert(self.last, socket);
        Ok(self.last)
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
        if let Some(to) = to {
            if data.len() > DATAGRAM {
                return Err(NetError::TooLong);
            }
            let to = np::encode_remote(to.address, to.port);
            self.ask(id, np::SEND, [&to, data])?;
            return Ok(data.len());
        }
        let mut done = 0;
        for piece in data.chunks(np::DATA_MAX) {
            let taken = match self.ask(id, np::SEND, [piece, &[]]) {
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

    fn receive(
        &mut self,
        id: NetSocket,
        buf: &mut [u8],
        peek: bool,
    ) -> Result<(usize, Remote), NetError> {
        let op = if peek { np::PEEK } else { np::RECEIVE };
        if self.transport(id)? == Transport::Udp {
            let most = (buf.len().min(DATAGRAM) + np::REMOTE_BYTES) as u32;
            let came = self.ask(id, op, [&most.to_le_bytes(), &[]])?;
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
            let came = match self.ask(id, op, [&most.to_le_bytes(), &[]]) {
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

    fn finish(&mut self, id: NetSocket) -> Result<(), NetError> {
        self.ask(id, np::FINISH, [&[]; 2]).map(drop)
    }

    fn state(&mut self, id: NetSocket) -> NetState {
        let state = match self.look(id) {
            Ok(state) => state,
            Err(NetError::Elsewhere) => return GONE,
            // The network service is gone.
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

    fn own_address(&mut self, id: NetSocket) -> Remote {
        let both = self.ask(id, np::ADDRESS, [&[]; 2]);
        both.and_then(|both| remote(both.get(..np::REMOTE_BYTES).unwrap_or_default()))
            .unwrap_or_default()
    }
}
