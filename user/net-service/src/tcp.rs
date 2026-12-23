// SPDX-License-Identifier: MIT OR Apache-2.0
//! TCP connections of the programs (ADR-0053): what smoltcp's sockets do not tell, such as why a
//! connection ended, and the limits. No system calls: `crate::doors` gives them to the programs.

use crate::protocol::{
    CAN_READ, CAN_WRITE, CONNECTED, CONNECTING, ENDED, ERR_BUSY, ERR_MALFORMED, ERR_NOT_CONNECTED,
    ERR_OFFLINE, ERR_REFUSED, ERR_RESET, ERR_TIMEOUT, ERR_WAIT, NO_DELAY, SocketState, UNCONNECTED,
};
use alloc::vec::Vec;
use smoltcp::iface::{Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{CongestionControl, Socket, SocketBuffer, State};
use smoltcp::time::Duration;
use smoltcp::wire::{IpAddress, IpEndpoint, Ipv4Address};

/// TCP and UDP sockets in all, those included that only say goodbye.
pub const SOCKETS: usize = 64;
/// Of them, for one program.
pub const PER_OWNER: usize = 32;
/// What arrives in one round trip at most: 128 KiB in 20 ms are 50 Mbit/s.
const RECEIVE_BYTES: usize = 128 * 1024;
const SEND_BYTES: usize = 32 * 1024;
const CONNECT_NS: u64 = 30_000_000_000;
/// How long the other side may leave sent data unanswered.
const ANSWER: Duration = Duration::from_secs(120);
/// How long a connection without an owner may take to send its last data and end.
const GOODBYE_NS: u64 = 60_000_000_000;
/// The dynamic ports, 49152 and up.
const PORTS: u16 = 0xc000;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Unconnected,
    /// Until then at most.
    Connecting(u64),
    Connected,
    /// 0: both sides are done.
    Ended(u32),
}

struct Connection {
    socket: SocketHandle,
    owner: u64,
    phase: Phase,
    remote: Ipv4Address,
    /// smoltcp's state when we last looked.
    state: State,
    /// What the owner knows: the bytes that wait, and whether there is room to send.
    seen: (usize, bool),
    changed: bool,
    /// `came` and `went` of the state.
    changes: [u32; 2],
    /// The owner is gone; the connection goes at this time at the latest.
    goodbye: Option<u64>,
}

/// What just happened when a connection turns out to have ended.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum After {
    /// A frame came in.
    Frame,
    /// Everything there was to send went out, and the timers ran.
    Timers,
}

/// On the heap, because the stack is small.
pub struct Connections(Vec<Option<Connection>>);

/// The memory of one direction, `None` when there is none left.
fn buffer(bytes: usize) -> Option<SocketBuffer<'static>> {
    let mut storage = Vec::new();
    storage.try_reserve_exact(bytes).ok()?;
    storage.resize(bytes, 0);
    Some(SocketBuffer::new(storage))
}

impl Connections {
    pub fn new() -> Self {
        Self((0..SOCKETS).map(|_| None).collect())
    }

    /// Connections in all, or of one owner.
    pub fn count(&self, owner: Option<u64>) -> usize {
        let all = self.0.iter().flatten();
        all.filter(|c| owner.is_none_or(|owner| c.owner == owner))
            .count()
    }

    pub fn open(&mut self, sockets: &mut SocketSet<'_>, owner: u64) -> Result<usize, u32> {
        let id = self.0.iter().position(Option::is_none).ok_or(ERR_BUSY)?;
        let buffers = buffer(RECEIVE_BYTES).zip(buffer(SEND_BYTES));
        let (receive, send) = buffers.ok_or(ERR_BUSY)?;
        let mut socket = Socket::new(receive, send);
        socket.set_congestion_control(CongestionControl::Reno);
        self.0[id] = Some(Connection {
            socket: sockets.add(socket),
            owner,
            phase: Phase::Unconnected,
            remote: Ipv4Address::UNSPECIFIED,
            state: State::Closed,
            seen: (0, false),
            changed: false,
            changes: [0; 2],
            goodbye: None,
        });
        Ok(id)
    }

    /// Starts to connect. `chance` is an interface with the machine's address and a seed that
    /// nobody has seen (`crate::stack`): the first sequence number comes from it. `port` picks the
    /// local port and must be random too.
    pub fn connect(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'_>,
        chance: &mut Interface,
        remote: (Ipv4Address, u16),
        port: u16,
        now: u64,
    ) -> Result<(), u32> {
        let used = |port| {
            let mut all = self.0.iter().flatten();
            all.any(|c| {
                let local = sockets.get::<Socket<'_>>(c.socket).local_endpoint();
                local.is_some_and(|local| local.port == port)
            })
        };
        let mut port = PORTS | port;
        while used(port) {
            port = PORTS | port.wrapping_add(1);
        }
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        if connection.phase != Phase::Unconnected {
            return Err(ERR_MALFORMED);
        }
        let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
        let to = IpEndpoint::new(IpAddress::Ipv4(remote.0), remote.1);
        // Only without an address of our own: the caller has checked the other side's.
        socket
            .connect(chance.context(), to, port)
            .map_err(|_| ERR_OFFLINE)?;
        connection.phase = Phase::Connecting(now.saturating_add(CONNECT_NS));
        connection.state = socket.state();
        connection.remote = remote.0;
        Ok(())
    }

    pub fn set_options(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'_>,
        options: u32,
    ) -> Result<(), u32> {
        let connection = self.0[id].as_ref().ok_or(ERR_NOT_CONNECTED)?;
        if options & !NO_DELAY != 0 {
            return Err(ERR_MALFORMED);
        }
        let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
        socket.set_nagle_enabled(options & NO_DELAY == 0);
        Ok(())
    }

    /// How many bytes were taken, at least one.
    pub fn send(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'_>,
        data: &[u8],
    ) -> Result<usize, u32> {
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
        let result = match connection.phase {
            Phase::Connecting(_) => Err(ERR_WAIT),
            Phase::Ended(code) if code != 0 => Err(code),
            _ if socket.can_send() => socket.send_slice(data).map_err(|_| ERR_NOT_CONNECTED),
            _ if socket.may_send() => Err(ERR_WAIT),
            _ => Err(ERR_NOT_CONNECTED),
        };
        connection.look(socket);
        result
    }

    /// How many bytes came, 0 when the other side has said that it is done.
    pub fn receive(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'_>,
        out: &mut [u8],
        peek: bool,
    ) -> Result<usize, u32> {
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
        let result = match connection.phase {
            // What came before the end can still be read.
            _ if socket.can_recv() => match peek {
                true => socket.peek_slice(out),
                false => socket.recv_slice(out),
            }
            .map_err(|_| ERR_NOT_CONNECTED),
            Phase::Unconnected => Err(ERR_NOT_CONNECTED),
            Phase::Connecting(_) => Err(ERR_WAIT),
            Phase::Ended(0) => Ok(0),
            Phase::Ended(code) => Err(code),
            Phase::Connected if socket.may_recv() => Err(ERR_WAIT),
            Phase::Connected => Ok(0),
        };
        connection.look(socket);
        result
    }

    /// Tells the other side that nothing more comes, after what is already waiting to be sent.
    pub fn finish(&mut self, id: usize, sockets: &mut SocketSet<'_>) -> Result<(), u32> {
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        if connection.phase != Phase::Connected {
            return Err(ERR_NOT_CONNECTED);
        }
        sockets.get_mut::<Socket<'_>>(connection.socket).close();
        Ok(())
    }

    pub fn state(&mut self, id: usize, sockets: &SocketSet<'_>) -> Result<SocketState, u32> {
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let socket = sockets.get::<Socket<'_>>(connection.socket);
        connection.look(socket);
        let (state, reason) = match connection.phase {
            Phase::Unconnected => (UNCONNECTED, 0),
            Phase::Connecting(_) => (CONNECTING, 0),
            Phase::Connected => (CONNECTED, 0),
            Phase::Ended(code) => (ENDED, code),
        };
        // An answer that is not `ERR_WAIT` counts, also when it is the end.
        let connected = connection.phase == Phase::Connected;
        let read = state == ENDED || socket.can_recv() || connected && !socket.may_recv();
        let write = state == ENDED || socket.can_send() || connected && !socket.may_send();
        Ok(SocketState {
            state,
            reason,
            can: if read { CAN_READ } else { 0 } | if write { CAN_WRITE } else { 0 },
            waiting: socket.recv_queue() as u32,
            room: (socket.send_capacity() - socket.send_queue()) as u32,
            came: connection.changes[0],
            went: connection.changes[1],
        })
    }

    /// The owner is gone. What it sent still goes out, but nobody reads what comes.
    pub fn release(&mut self, id: usize, sockets: &mut SocketSet<'_>, now: u64) {
        let Some(connection) = &mut self.0[id] else {
            return;
        };
        connection.goodbye = Some(now.saturating_add(GOODBYE_NS));
        let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
        if connection.phase == Phase::Connected && !socket.can_recv() {
            socket.close();
        } else {
            socket.abort();
        }
    }

    /// Looks what became of the connections. To call after every frame and after the timers, as
    /// only the order tells why one ended.
    pub fn check(&mut self, sockets: &mut SocketSet<'_>, after: After, now: u64) {
        for slot in self.0.iter_mut() {
            let Some(connection) = slot else { continue };
            let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
            let before = core::mem::replace(&mut connection.state, socket.state());
            let closed = connection.state == State::Closed;
            let phase = match connection.phase {
                Phase::Connecting(until) if connection.state == State::SynSent => {
                    if now >= until {
                        socket.abort();
                        connection.state = State::Closed;
                        Phase::Ended(ERR_TIMEOUT)
                    } else {
                        connection.phase
                    }
                }
                Phase::Connecting(_) if !closed => Phase::Connected,
                Phase::Connecting(_) => Phase::Ended(match after {
                    After::Frame => ERR_REFUSED,
                    After::Timers => ERR_OFFLINE,
                }),
                Phase::Connected if closed => Phase::Ended(match (before, after) {
                    (State::LastAck | State::Closing | State::TimeWait, _) => 0,
                    (_, After::Frame) => ERR_RESET,
                    (_, After::Timers) => ERR_TIMEOUT,
                }),
                phase => phase,
            };
            let news = phase != connection.phase || before != connection.state;
            connection.phase = phase;
            // smoltcp counts from the last sign of life, so the limit must not run while there is
            // nothing to answer.
            let unanswered = socket.send_queue() > 0;
            socket.set_timeout(unanswered.then_some(ANSWER));
            let seen = connection.seen;
            connection.look(socket);
            connection.note([
                news || connection.seen.0 > seen.0,
                news || connection.seen.1 && !seen.1,
            ]);

            let Some(until) = connection.goodbye else {
                continue;
            };
            if now >= until || socket.can_recv() {
                socket.abort();
            }
            // The last answer, or the reset, is out by now.
            let over = matches!(socket.state(), State::Closed | State::TimeWait);
            if after == After::Timers && over {
                sockets.remove(connection.socket);
                *slot = None;
            }
        }
    }

    /// The machine's address is gone, and the connections with it.
    pub fn offline(&mut self, sockets: &mut SocketSet<'_>) {
        for connection in self.0.iter_mut().flatten() {
            if matches!(connection.phase, Phase::Connecting(_) | Phase::Connected) {
                sockets.get_mut::<Socket<'_>>(connection.socket).abort();
                connection.phase = Phase::Ended(ERR_OFFLINE);
                connection.note([true; 2]);
            }
        }
    }

    /// The next connection with something new for its owner.
    pub fn changed(&mut self) -> Option<usize> {
        let id = self
            .0
            .iter()
            .position(|c| c.as_ref().is_some_and(|c| c.changed && c.goodbye.is_none()))?;
        if let Some(connection) = &mut self.0[id] {
            connection.changed = false;
        }
        Some(id)
    }

    /// The machines that are being connected to (`true`), and those with a connection.
    pub fn remotes(&self) -> impl Iterator<Item = (Ipv4Address, bool)> + '_ {
        let all = self.0.iter().flatten();
        all.filter_map(|c| match c.phase {
            Phase::Connecting(_) => Some((c.remote, true)),
            Phase::Connected => Some((c.remote, false)),
            _ => None,
        })
    }

    /// When to call [`Connections::check`] if nothing else happens. smoltcp's timers are not in it.
    pub fn next_check(&self) -> Option<u64> {
        let times = self.0.iter().flatten().flat_map(|c| {
            let connecting = match c.phase {
                Phase::Connecting(until) => Some(until),
                _ => None,
            };
            [connecting, c.goodbye]
        });
        times.flatten().min()
    }

    /// The own address and port, and the other side's.
    pub fn addresses(&self, id: usize, sockets: &SocketSet<'_>) -> [Option<IpEndpoint>; 2] {
        let Some(connection) = &self.0[id] else {
            return [None; 2];
        };
        let socket = sockets.get::<Socket<'_>>(connection.socket);
        [socket.local_endpoint(), socket.remote_endpoint()]
    }

    pub fn owner(&self, id: usize) -> Option<u64> {
        self.0[id].as_ref().map(|connection| connection.owner)
    }
}

impl Connection {
    /// There is something new to receive, or room to send.
    fn note(&mut self, news: [bool; 2]) {
        for (count, new) in self.changes.iter_mut().zip(news) {
            *count = count.wrapping_add(new.into());
            self.changed |= new;
        }
    }

    /// The owner is told what there is now, so only what comes later is news.
    fn look(&mut self, socket: &Socket<'_>) {
        self.seen = (socket.recv_queue(), socket.can_send());
    }
}
