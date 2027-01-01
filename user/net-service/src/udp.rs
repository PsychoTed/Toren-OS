// SPDX-License-Identifier: MIT OR Apache-2.0
//! UDP sockets of the programs (ADR-0053). A socket hears only those that it has sent to: to be
//! there for strangers takes the right `listen`. No system calls: `crate::doors` gives the sockets
//! to the programs.

use crate::net_link::FRAME_MAX;
use crate::places::free_place;
use crate::protocol::{
    CAN_READ, CAN_WRITE, CONNECTED, ENDED, ERR_BUSY, ERR_NOT_CONNECTED, ERR_OFFLINE, ERR_TOO_LONG,
    ERR_WAIT, SocketState,
};
use crate::tcp::{After, SOCKETS};
use alloc::vec::Vec;
use smoltcp::iface::{SocketHandle, SocketSet};
use smoltcp::socket::udp::{PacketBuffer, PacketMetadata, Socket};
use smoltcp::storage;
use smoltcp::wire::{IpAddress, IpEndpoint, Ipv4Address};

/// Datagrams that came and wait for the program, in bytes and in number. More are lost, as UDP allows.
const ROOM: (usize, usize) = (64 * 1024, 128);
/// For a socket that this was not enough for. A film over HTTP/3 comes through one socket: at 40 Mbit/s the first fills in 13 ms,
/// and a browser that draws does not always read that often. This takes 100 ms (DOS-364).
const MORE_ROOM: (usize, usize) = (512 * 1024, 1024);
/// So many sockets have that at the same time, and so many of one program.
const LARGE: usize = 8;
const LARGE_OF_ONE: usize = 4;
const SEND_BYTES: usize = 16 * 1024;
const SEND_COUNT: usize = 32;
/// Whom a socket has sent to last, and may hear.
const PEERS: usize = 16;
/// How long a datagram may wait for a machine nearby that does not say where it is.
const STUCK_NS: u64 = 3_000_000_000;
/// The headers of IPv4 and UDP.
const HEADERS: usize = 28;

pub type Peer = (Ipv4Address, u16);
type Received = storage::PacketBuffer<'static, Peer>;

struct Datagrams {
    /// `None` once the network is gone.
    socket: Option<SocketHandle>,
    owner: u64,
    port: u16,
    /// Whom the program wants to talk to, which only those want to know who share the socket.
    remote: Peer,
    /// The latest last.
    peers: Vec<Peer>,
    received: Received,
    /// It has [`MORE_ROOM`].
    is_large: bool,
    /// Since when nothing of so many bytes went out.
    stuck: Option<(u64, usize)>,
    could_send: bool,
    changed: bool,
    /// `came` and `went` of the state.
    changes: [u32; 2],
    /// The owner is gone; the socket goes with its last datagram.
    goodbye: bool,
}

impl Datagrams {
    /// For the owner. Without room it is lost.
    fn take(&mut self, from: Peer, data: &[u8], may_grow: bool) {
        if may_grow && !self.is_large && !has_room(&self.received, data.len()) {
            self.grow();
        }
        if let Ok(room) = self.received.enqueue(data.len(), from) {
            room.copy_from_slice(data);
            self.note([true, false]);
        }
    }

    /// Without memory it stays as it is.
    fn grow(&mut self) {
        let Some(mut larger) = received(MORE_ROOM) else {
            return;
        };
        while let Ok((from, data)) = self.received.dequeue() {
            if let Ok(room) = larger.enqueue(data.len(), from) {
                room.copy_from_slice(data);
            }
        }
        (self.received, self.is_large) = (larger, true);
    }

    /// There is something new to receive, or room to send.
    fn note(&mut self, news: [bool; 2]) {
        for (count, new) in self.changes.iter_mut().zip(news) {
            *count = count.wrapping_add(new.into());
            self.changed |= new;
        }
    }
}

/// On the heap, because the stack is small.
pub struct Sockets(Vec<Option<Datagrams>>);

fn filled<T: Clone>(value: T, count: usize) -> Option<Vec<T>> {
    let mut storage = Vec::new();
    storage.try_reserve_exact(count).ok()?;
    storage.resize(count, value);
    Some(storage)
}

fn received((bytes, count): (usize, usize)) -> Option<Received> {
    let datagrams = filled(storage::PacketMetadata::EMPTY, count)?;
    Some(storage::PacketBuffer::new(datagrams, filled(0, bytes)?))
}

/// Whether a datagram of that length surely fits, wherever the free room begins.
fn has_room(received: &Received, length: usize) -> bool {
    let free = received.payload_capacity() - received.payload_bytes_count();
    !received.is_full() && free >= 2 * length
}

/// smoltcp's side. What comes is taken out of it after every frame, so it needs room for one.
fn socket(port: u16) -> Option<Socket<'static>> {
    let one = PacketBuffer::new(filled(PacketMetadata::EMPTY, 1)?, filled(0, FRAME_MAX)?);
    let send = PacketBuffer::new(
        filled(PacketMetadata::EMPTY, SEND_COUNT)?,
        filled(0, SEND_BYTES)?,
    );
    let mut socket = Socket::new(one, send);
    socket.bind(port).ok()?;
    Some(socket)
}

/// Whether the longest datagram fits, wherever the free room begins.
fn can_send(socket: &Socket<'_>) -> bool {
    socket.can_send() && socket.send_queue() <= SEND_BYTES / 2
}

impl Sockets {
    pub fn new() -> Self {
        Self(Vec::with_capacity(SOCKETS))
    }

    /// Sockets in all, or of one owner.
    pub fn count(&self, owner: Option<u64>) -> usize {
        let all = self.0.iter().flatten();
        all.filter(|s| owner.is_none_or(|owner| s.owner == owner))
            .count()
    }

    /// The local one.
    pub fn port(&self, id: usize) -> Option<u16> {
        self.0[id].as_ref().map(|socket| socket.port)
    }

    pub fn remote(&self, id: usize) -> Option<Peer> {
        self.0[id].as_ref().map(|socket| socket.remote)
    }

    pub fn set_remote(&mut self, id: usize, remote: Peer) {
        if let Some(socket) = &mut self.0[id] {
            socket.remote = remote;
        }
    }

    pub fn owner(&self, id: usize) -> Option<u64> {
        self.0.get(id)?.as_ref().map(|socket| socket.owner)
    }

    /// `port` is the local one, which must be free.
    pub fn open(
        &mut self,
        sockets: &mut SocketSet<'static>,
        owner: u64,
        port: u16,
    ) -> Result<usize, u32> {
        let id = free_place(&mut self.0, SOCKETS).ok_or(ERR_BUSY)?;
        let received = received(ROOM).ok_or(ERR_BUSY)?;
        let peers = filled((Ipv4Address::UNSPECIFIED, 0), PEERS).ok_or(ERR_BUSY)?;
        let socket = socket(port).ok_or(ERR_BUSY)?;
        self.0[id] = Some(Datagrams {
            socket: Some(sockets.add(socket)),
            owner,
            port,
            remote: (Ipv4Address::UNSPECIFIED, 0),
            peers,
            received,
            is_large: false,
            stuck: None,
            could_send: true,
            changed: false,
            changes: [0; 2],
            goodbye: false,
        });
        Ok(id)
    }

    /// One datagram. The caller has checked where it goes.
    pub fn send(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'_>,
        to: Peer,
        data: &[u8],
        mtu: usize,
    ) -> Result<(), u32> {
        let own = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let socket = sockets.get_mut::<Socket<'_>>(own.socket.ok_or(ERR_OFFLINE)?);
        if data.len() + HEADERS > mtu {
            return Err(ERR_TOO_LONG);
        }
        own.could_send = can_send(socket);
        if !own.could_send {
            return Err(ERR_WAIT);
        }
        let endpoint = IpEndpoint::new(IpAddress::Ipv4(to.0), to.1);
        let sent = socket.send_slice(data, endpoint);
        own.could_send = can_send(socket);
        sent.map_err(|_| ERR_WAIT)?;
        match own.peers.iter().position(|peer| *peer == to) {
            Some(at) => own.peers[at..].rotate_left(1),
            None => {
                own.peers.rotate_left(1);
                own.peers[PEERS - 1] = to;
            }
        }
        Ok(())
    }

    /// The next datagram: who sent it, and how long it was. What `out` has no room for is lost.
    pub fn receive(&mut self, id: usize, out: &mut [u8], peek: bool) -> Result<(Peer, usize), u32> {
        let own = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let next = match peek {
            true => own.received.peek().map(|(from, data)| (*from, data)),
            false => own.received.dequeue().map(|(from, data)| (from, &*data)),
        };
        match next {
            Ok((from, data)) => {
                let length = data.len().min(out.len());
                out[..length].copy_from_slice(&data[..length]);
                Ok((from, length))
            }
            Err(_) if own.socket.is_none() => Err(ERR_OFFLINE),
            Err(_) => Err(ERR_WAIT),
        }
    }

    /// Whether one more socket, this one, can have [`MORE_ROOM`].
    fn may_grow(&self, id: usize) -> bool {
        let owner = self.owner(id);
        let large = self.0.iter().flatten().filter(|own| own.is_large);
        let (all, of_one) = large.fold((0, 0), |(all, of_one), own| {
            (all + 1, of_one + usize::from(Some(own.owner) == owner))
        });
        all < LARGE && of_one < LARGE_OF_ONE
    }

    /// A datagram for the owner that did not come from smoltcp's side.
    pub fn deliver(&mut self, id: usize, from: Peer, data: &[u8]) {
        let may_grow = self.may_grow(id);
        if let Some(own) = &mut self.0[id] {
            own.take(from, data, may_grow);
        }
    }

    pub fn state(
        &mut self,
        id: usize,
        sockets: &SocketSet<'_>,
        mtu: usize,
    ) -> Result<SocketState, u32> {
        let own = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let next = own.received.peek().ok().map(|(_, data)| data.len() as u32);
        let read = if next.is_some() { CAN_READ } else { 0 };
        let waiting = next.unwrap_or(0);
        let [came, went] = own.changes;
        let Some(handle) = own.socket else {
            return Ok(SocketState {
                state: ENDED,
                reason: ERR_OFFLINE,
                can: CAN_READ | CAN_WRITE,
                waiting,
                room: 0,
                came,
                went,
            });
        };
        own.could_send = can_send(sockets.get::<Socket<'_>>(handle));
        Ok(SocketState {
            state: CONNECTED,
            reason: 0,
            can: read | if own.could_send { CAN_WRITE } else { 0 },
            waiting,
            room: match own.could_send {
                true => (mtu - HEADERS) as u32,
                false => 0,
            },
            came,
            went,
        })
    }

    /// The owner is gone. What it sent still goes out.
    pub fn release(&mut self, id: usize) {
        if let Some(own) = &mut self.0[id] {
            own.goodbye = true;
        }
    }

    /// Forgets the machines that the owner `may` not talk to any more, and what came from them. What waits to go out goes too: it
    /// cannot be told whom it is for.
    pub fn cut(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'static>,
        may: impl Fn(Ipv4Address) -> bool,
    ) {
        let Some(own) = &mut self.0[id] else { return };
        let nobody = (Ipv4Address::UNSPECIFIED, 0);
        let is_cut = |peer: &Peer| *peer != nobody && !may(peer.0);
        if !own.peers.iter().any(is_cut) {
            return;
        }
        for peer in own.peers.iter_mut().filter(|peer| is_cut(peer)) {
            *peer = nobody;
        }
        while own.received.dequeue().is_ok() {}
        // Without memory for a new socket this one goes, as when the network does.
        if let Some(handle) = own.socket.take() {
            sockets.remove(handle);
            own.socket = socket(own.port).map(|fresh| sockets.add(fresh));
        }
        own.stuck = None;
        own.note([true; 2]);
    }

    /// Takes in what came. To call after every frame and after the timers.
    pub fn check(&mut self, sockets: &mut SocketSet<'static>, after: After, now: u64) {
        for id in 0..self.0.len() {
            let handle = self.0[id].as_ref().and_then(|own| own.socket);
            let has_news =
                handle.is_some_and(|handle| sockets.get::<Socket<'_>>(handle).can_recv());
            let may_grow = has_news && self.may_grow(id);
            let slot = &mut self.0[id];
            let Some(own) = slot else { continue };
            let Some(handle) = own.socket else {
                if own.goodbye {
                    *slot = None;
                }
                continue;
            };
            let smol = sockets.get_mut::<Socket<'_>>(handle);
            while let Ok((data, from)) = smol.recv() {
                let IpAddress::Ipv4(address) = from.endpoint.addr;
                let from = (address, from.endpoint.port);
                if own.goodbye || !own.peers.contains(&from) {
                    continue;
                }
                own.take(from, data, may_grow);
            }
            if after == After::Frame {
                continue;
            }
            let queue = smol.send_queue();
            own.stuck = match own.stuck {
                // A datagram without data does not count, but is not worth more.
                _ if queue == 0 => None,
                Some((since, bytes)) if bytes == queue => Some((since, bytes)),
                _ => Some((now, queue)),
            };
            let stuck = own
                .stuck
                .is_some_and(|(since, _)| now >= since.saturating_add(STUCK_NS));
            if own.goodbye && (queue == 0 || stuck) {
                sockets.remove(handle);
                *slot = None;
                continue;
            }
            if stuck {
                // smoltcp cannot drop a single one, so all that wait go. The others in the queue
                // would have been late too. Without memory for a new socket the old one stays.
                own.stuck = None;
                if let Some(fresh) = socket(own.port) {
                    sockets.remove(handle);
                    own.socket = Some(sockets.add(fresh));
                }
            }
            if let Some(handle) = own.socket {
                let can = can_send(sockets.get::<Socket<'_>>(handle));
                own.note([false, can && !own.could_send]);
                own.could_send = can;
            }
        }
    }

    /// The machine's address is gone, and the sockets with it.
    pub fn offline(&mut self, sockets: &mut SocketSet<'_>) {
        for own in self.0.iter_mut().flatten() {
            if let Some(handle) = own.socket.take() {
                sockets.remove(handle);
                own.note([true; 2]);
            }
        }
    }

    /// The next socket with something new for its owner.
    pub fn changed(&mut self) -> Option<usize> {
        let mut all = self.0.iter_mut().enumerate();
        all.find_map(|(id, own)| {
            let own = own.as_mut().filter(|own| own.changed && !own.goodbye)?;
            own.changed = false;
            Some(id)
        })
    }

    /// The machines that a datagram may be waiting for.
    pub fn remotes(&self) -> impl Iterator<Item = Ipv4Address> + '_ {
        let waiting = self.0.iter().flatten().filter(|own| own.stuck.is_some());
        waiting.flat_map(|own| own.peers.iter().map(|(address, _)| *address))
    }

    /// When to call [`Sockets::check`] if nothing else happens.
    pub fn next_check(&self) -> Option<u64> {
        let stuck = self.0.iter().flatten().filter_map(|own| own.stuck);
        stuck.map(|(since, _)| since.saturating_add(STUCK_NS)).min()
    }
}
