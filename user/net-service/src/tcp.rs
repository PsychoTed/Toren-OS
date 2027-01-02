// SPDX-License-Identifier: MIT OR Apache-2.0
//! TCP connections of the programs (ADR-0053): what smoltcp's sockets do not tell, such as why a
//! connection ended, and the limits. No system calls: `crate::doors` gives them to the programs.

use crate::places::free_place;
use crate::protocol::{
    BACKLOG_MAX, CAN_READ, CAN_WRITE, CONNECTED, CONNECTING, ENDED, ERR_BUSY, ERR_IN_USE,
    ERR_MALFORMED, ERR_NOT_CONNECTED, ERR_OFFLINE, ERR_REFUSED, ERR_RESET, ERR_RIGHT, ERR_TIMEOUT,
    ERR_WAIT, LISTENING, NO_DELAY, SocketState, UNCONNECTED,
};
use alloc::vec::Vec;
use smoltcp::iface::{Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{CongestionControl, Socket, SocketBuffer, State};
use smoltcp::time::Duration;
use smoltcp::wire::{IpAddress, IpEndpoint, Ipv4Address};

/// TCP and UDP sockets in all, those included that only say goodbye.
pub const SOCKETS: usize = 256;
/// Of them, for one program. Firefox holds about 30 for one page with many pictures (DOS-345).
pub const PER_OWNER: usize = 192;
/// What arrives in one round trip at most: 128 KiB in 20 ms are 50 Mbit/s.
const RECEIVE_BYTES: usize = 128 * 1024;
/// For the first ones of a program: a single download from far away is bounded by it. 512 KiB in 40 ms are 100 Mbit/s, the
/// other 26 (DOS-384). smoltcp cannot give a connection more later.
const LARGE_RECEIVE_BYTES: usize = 512 * 1024;
/// So many connections have that at the same time, and so many of one program.
const LARGE: usize = 8;
const LARGE_OF_ONE: usize = 4;
const SEND_BYTES: usize = 32 * 1024;
const CONNECT_NS: u64 = 30_000_000_000;
/// How long the other side may leave sent data unanswered.
const ANSWER: Duration = Duration::from_secs(120);
/// How long a connection without an owner may take to send its last data and end.
const GOODBYE_NS: u64 = 60_000_000_000;
/// Connections from outside that no program has accepted yet, in all. They are the only ones that a
/// stranger can make, and must not take the place of everybody's own.
const INCOMING: usize = 16;
/// How long the other side may take to say that it has seen our answer.
const ARRIVE_NS: u64 = 10_000_000_000;
/// The dynamic ports, 49152 and up.
const PORTS: u16 = 0xc000;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Unconnected,
    /// The user is asked whether it may connect to `remote` and `port`. Until then at most.
    Held(u64),
    /// Until then at most.
    Connecting(u64),
    /// Somebody else connects. Until then at most.
    Arriving(u64),
    Connected,
    /// On `port`. The connection's own smoltcp socket is not used: each one that comes gets a new one.
    Listening,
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
    /// `Listening`: the port, and how many may wait. `Held`: the other side's port.
    port: u16,
    backlog: usize,
    /// It has [`LARGE_RECEIVE_BYTES`].
    is_large: bool,
    /// Came in through that one, and is not accepted yet.
    listener: Option<usize>,
    /// The other side began, also once it is accepted.
    incoming: bool,
    /// When it did.
    since: u64,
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
        Self(Vec::with_capacity(SOCKETS))
    }

    /// Connections in all, or of one owner.
    pub fn count(&self, owner: Option<u64>) -> usize {
        let all = self.0.iter().flatten();
        all.filter(|c| owner.is_none_or(|owner| c.owner == owner))
            .count()
    }

    pub fn open(&mut self, sockets: &mut SocketSet<'_>, owner: u64) -> Result<usize, u32> {
        let id = free_place(&mut self.0, SOCKETS).ok_or(ERR_BUSY)?;
        let large = |owner: Option<u64>| {
            let all = self.0.iter().flatten().filter(|c| c.is_large);
            all.filter(|c| owner.is_none_or(|owner| c.owner == owner))
                .count()
        };
        let may_be_large = large(None) < LARGE && large(Some(owner)) < LARGE_OF_ONE;
        self.0[id] = Some(Connection::new(sockets, owner, may_be_large)?);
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
                if c.phase == Phase::Listening && c.port == port {
                    return true;
                }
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

    /// Connects to `remote` when the user has said yes, which has until then.
    pub fn hold(&mut self, id: usize, remote: (Ipv4Address, u16), until: u64) -> Result<(), u32> {
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        if connection.phase != Phase::Unconnected {
            return Err(ERR_MALFORMED);
        }
        connection.phase = Phase::Held(until);
        (connection.remote, connection.port) = remote;
        Ok(())
    }

    /// One of `owner`'s that waits for the user, and where it wants to. It does not wait any more.
    pub fn next_held(&mut self, owner: u64) -> Option<(usize, (Ipv4Address, u16))> {
        let mut all = self.0.iter_mut().enumerate();
        all.find_map(|(id, slot)| {
            let own = slot.as_mut().filter(|c| c.owner == owner)?;
            let Phase::Held(_) = own.phase else {
                return None;
            };
            own.phase = Phase::Unconnected;
            Some((id, (own.remote, core::mem::take(&mut own.port))))
        })
    }

    /// It ends before it was one.
    pub fn refuse(&mut self, id: usize, why: u32) {
        if let Some(connection) = &mut self.0[id] {
            connection.phase = Phase::Ended(why);
            connection.note([true; 2]);
        }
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
            Phase::Held(_) | Phase::Connecting(_) => Err(ERR_WAIT),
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
            Phase::Unconnected | Phase::Listening => Err(ERR_NOT_CONNECTED),
            Phase::Held(_) | Phase::Connecting(_) | Phase::Arriving(_) => Err(ERR_WAIT),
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
        let phase = self.0[id].as_ref().map(|connection| connection.phase);
        // Only then it is worth to look at all of them.
        let waiting = match phase {
            Some(Phase::Listening) => self.waiting(id).count() as u32,
            _ => 0,
        };
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        let socket = sockets.get::<Socket<'_>>(connection.socket);
        connection.look(socket);
        let (state, reason) = match connection.phase {
            Phase::Listening => {
                return Ok(SocketState {
                    state: LISTENING,
                    can: if waiting > 0 { CAN_READ } else { 0 },
                    waiting,
                    came: connection.changes[0],
                    ..Default::default()
                });
            }
            Phase::Unconnected => (UNCONNECTED, 0),
            Phase::Held(_) | Phase::Connecting(_) | Phase::Arriving(_) => (CONNECTING, 0),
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
        // Nobody will accept those that wait.
        for connection in self.0.iter_mut().flatten() {
            if connection.listener == Some(id) {
                connection.drop_arrival(sockets);
            }
        }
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
        let mut arrived = Vec::new();
        for slot in self.0.iter_mut() {
            let Some(connection) = slot else { continue };
            let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
            let before = core::mem::replace(&mut connection.state, socket.state());
            let closed = connection.state == State::Closed;
            let phase = match connection.phase {
                Phase::Held(until) if now >= until => Phase::Ended(ERR_RIGHT),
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
                Phase::Arriving(until) => match connection.state {
                    State::SynReceived if now < until => connection.phase,
                    // `Listen`: smoltcp goes back to it when the other side breaks off.
                    State::SynReceived | State::Listen | State::Closed => {
                        connection.drop_arrival(sockets);
                        Phase::Ended(ERR_TIMEOUT)
                    }
                    _ => {
                        arrived.extend(connection.listener);
                        connection.since = now;
                        Phase::Connected
                    }
                },
                Phase::Connected if closed => Phase::Ended(match (before, after) {
                    (State::LastAck | State::Closing | State::TimeWait, _) => 0,
                    (_, After::Frame) => ERR_RESET,
                    (_, After::Timers) => ERR_TIMEOUT,
                }),
                phase => phase,
            };
            let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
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
        for id in arrived {
            if let Some(listener) = &mut self.0[id] {
                listener.note([true, false]);
            }
        }
    }

    /// Breaks off what `owner` may not have any more: connections with a machine that it `may` not talk to, those that others made to
    /// it, and the ports where it waits for them, unless it still `listens`.
    pub fn cut(
        &mut self,
        owner: u64,
        sockets: &mut SocketSet<'_>,
        listens: bool,
        may: impl Fn(Ipv4Address) -> bool,
    ) {
        for connection in self.0.iter_mut().flatten() {
            if connection.owner != owner {
                continue;
            }
            let keeps = match connection.phase {
                Phase::Connecting(_) => may(connection.remote),
                Phase::Connected if connection.incoming => listens,
                Phase::Connected => may(connection.remote),
                Phase::Arriving(_) | Phase::Listening => listens,
                Phase::Unconnected | Phase::Held(_) | Phase::Ended(_) => true,
            };
            if keeps {
                continue;
            }
            if connection.listener.is_some() {
                connection.drop_arrival(sockets);
            } else {
                sockets.get_mut::<Socket<'_>>(connection.socket).abort();
            }
            connection.phase = Phase::Ended(ERR_RESET);
            connection.note([true; 2]);
        }
    }

    /// The machine's address is gone, and the connections with it. Who listens goes on with the next one.
    pub fn offline(&mut self, sockets: &mut SocketSet<'_>) {
        for connection in self.0.iter_mut().flatten() {
            if connection.listener.is_some() {
                connection.drop_arrival(sockets);
                connection.phase = Phase::Ended(ERR_OFFLINE);
            } else if matches!(
                connection.phase,
                Phase::Held(_) | Phase::Connecting(_) | Phase::Connected
            ) {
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
            Phase::Connecting(_) | Phase::Arriving(_) => Some((c.remote, true)),
            Phase::Connected => Some((c.remote, false)),
            _ => None,
        })
    }

    /// When to call [`Connections::check`] if nothing else happens. smoltcp's timers are not in it.
    pub fn next_check(&self) -> Option<u64> {
        let times = self.0.iter().flatten().flat_map(|c| {
            let connecting = match c.phase {
                Phase::Held(until) | Phase::Connecting(until) | Phase::Arriving(until) => {
                    Some(until)
                }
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
        if connection.phase == Phase::Listening {
            let any = IpAddress::Ipv4(Ipv4Address::UNSPECIFIED);
            return [Some(IpEndpoint::new(any, connection.port)), None];
        }
        let socket = sockets.get::<Socket<'_>>(connection.socket);
        [socket.local_endpoint(), socket.remote_endpoint()]
    }

    pub fn owner(&self, id: usize) -> Option<u64> {
        self.0[id].as_ref().map(|connection| connection.owner)
    }

    /// `port` 0: any free one, `chance` or the next.
    pub fn listen(
        &mut self,
        id: usize,
        sockets: &mut SocketSet<'_>,
        (port, backlog): (u16, u16),
        chance: u16,
    ) -> Result<(), u32> {
        let used = |port| self.listener(port).is_some();
        let port = match port {
            0 => {
                let mut port = PORTS | chance;
                while used(port) {
                    port = PORTS | port.wrapping_add(1);
                }
                port
            }
            port if used(port) => return Err(ERR_IN_USE),
            port => port,
        };
        let connection = self.0[id].as_mut().ok_or(ERR_NOT_CONNECTED)?;
        if connection.phase != Phase::Unconnected {
            return Err(ERR_MALFORMED);
        }
        // Its buffers are not needed.
        let old = sockets.get::<Socket<'_>>(connection.socket).nagle_enabled();
        sockets.remove(connection.socket);
        let none = || SocketBuffer::new(Vec::new());
        let mut socket = Socket::new(none(), none());
        socket.set_nagle_enabled(old);
        connection.socket = sockets.add(socket);
        connection.is_large = false;
        connection.phase = Phase::Listening;
        connection.port = port;
        connection.backlog = backlog.clamp(1, BACKLOG_MAX).into();
        Ok(())
    }

    fn listener(&self, port: u16) -> Option<usize> {
        let listens =
            |c: &Connection| c.phase == Phase::Listening && c.port == port && c.goodbye.is_none();
        let mut all = self.0.iter();
        all.position(|c| c.as_ref().is_some_and(listens))
    }

    /// The ports that somebody listens on.
    pub fn ports(&self) -> Vec<u16> {
        let all = self.0.iter().flatten();
        let listening = all.filter(|c| c.phase == Phase::Listening && c.goodbye.is_none());
        listening.map(|c| c.port).collect()
    }

    /// Whether this machine and `remote` have a connection through `port` already.
    pub fn knows(&self, sockets: &SocketSet<'_>, port: u16, remote: IpEndpoint) -> bool {
        self.0.iter().flatten().any(|c| {
            let socket = sockets.get::<Socket<'_>>(c.socket);
            socket.remote_endpoint() == Some(remote)
                && socket.local_endpoint().is_some_and(|own| own.port == port)
        })
    }

    /// Makes a place for the connection that `remote` wants to `port`, whose first packet smoltcp must
    /// get next, and [`Connections::arrived`] be called after that. `None`: nobody listens, or too
    /// many wait. `full` tells whether an owner may have no more sockets.
    pub fn arrive(
        &mut self,
        sockets: &mut SocketSet<'_>,
        (port, remote): (u16, Ipv4Address),
        full: impl Fn(&Self, u64) -> bool,
        now: u64,
    ) -> Option<usize> {
        let id = self.listener(port)?;
        let listener = self.0[id].as_ref()?;
        let (owner, backlog) = (listener.owner, listener.backlog);
        let nagle = sockets.get::<Socket<'_>>(listener.socket).nagle_enabled();
        let of = |which: Option<usize>| {
            let all = self.0.iter().flatten().filter_map(|c| c.listener);
            all.filter(|&l| which.is_none_or(|id| id == l)).count()
        };
        if of(Some(id)) >= backlog || of(None) >= INCOMING || full(self, owner) {
            return None;
        }
        let place = free_place(&mut self.0, SOCKETS)?;
        let mut connection = Connection::new(sockets, owner, false).ok()?;
        let socket = sockets.get_mut::<Socket<'_>>(connection.socket);
        socket.set_nagle_enabled(nagle);
        // Does not fail: the socket is new, and the port is not 0.
        let _ = socket.listen(port);
        connection.phase = Phase::Arriving(now.saturating_add(ARRIVE_NS));
        connection.remote = remote;
        connection.listener = Some(id);
        connection.incoming = true;
        self.0[place] = Some(connection);
        Some(place)
    }

    /// smoltcp has seen the first packet of `id`. If it was no good, nothing has happened.
    pub fn arrived(&mut self, id: usize, sockets: &mut SocketSet<'_>) {
        let Some(connection) = &self.0[id] else {
            return;
        };
        let state = sockets.get::<Socket<'_>>(connection.socket).state();
        if state != State::SynReceived {
            sockets.remove(connection.socket);
            self.0[id] = None;
        }
    }

    /// The connections through the listener `id` that can be accepted.
    fn waiting(&self, id: usize) -> impl Iterator<Item = (u64, usize)> + '_ {
        let all = self.0.iter().enumerate();
        all.filter_map(move |(at, c)| {
            let c = c.as_ref().filter(|c| c.listener == Some(id))?;
            (!matches!(c.phase, Phase::Arriving(_))).then_some((c.since, at))
        })
    }

    /// The connection that has waited longest. It is not accepted before [`Connections::take`].
    pub fn first_waiting(&self, id: usize) -> Result<usize, u32> {
        let connection = self.0[id].as_ref().ok_or(ERR_NOT_CONNECTED)?;
        if connection.phase != Phase::Listening {
            return Err(ERR_MALFORMED);
        }
        self.waiting(id).min().map(|(_, at)| at).ok_or(ERR_WAIT)
    }

    /// From now on it has an owner like one that the program opened.
    pub fn take(&mut self, id: usize) {
        if let Some(connection) = &mut self.0[id] {
            connection.listener = None;
        }
    }
}

impl Connection {
    /// `may_be_large`: with [`LARGE_RECEIVE_BYTES`], if there is memory.
    fn new(sockets: &mut SocketSet<'_>, owner: u64, may_be_large: bool) -> Result<Self, u32> {
        let send = buffer(SEND_BYTES).ok_or(ERR_BUSY)?;
        let large = may_be_large.then(|| buffer(LARGE_RECEIVE_BYTES)).flatten();
        let is_large = large.is_some();
        let receive = large.or_else(|| buffer(RECEIVE_BYTES)).ok_or(ERR_BUSY)?;
        let mut socket = Socket::new(receive, send);
        socket.set_congestion_control(CongestionControl::Reno);
        Ok(Self {
            socket: sockets.add(socket),
            owner,
            phase: Phase::Unconnected,
            remote: Ipv4Address::UNSPECIFIED,
            state: State::Closed,
            seen: (0, false),
            changed: false,
            changes: [0; 2],
            port: 0,
            backlog: 0,
            is_large,
            listener: None,
            incoming: false,
            since: 0,
            goodbye: None,
        })
    }

    /// Nobody has accepted it, and nobody will.
    fn drop_arrival(&mut self, sockets: &mut SocketSet<'_>) {
        sockets.get_mut::<Socket<'_>>(self.socket).abort();
        self.listener = None;
        // The time is over.
        self.goodbye = Some(0);
    }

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
