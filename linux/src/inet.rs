// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sockets for the internet (`AF_INET`): TCP and UDP. The host has the connections; here is what a
//! Linux program expects around them. `sockets.rs` has the sockets inside the machine.

use crate::calls::{Reply, int};
use crate::files::{Object, Open};
use crate::layout::words;
use crate::network::{
    NetError, NetSocket, NetState, Network, Phase, Remote, SentSocket, Transport,
};
use crate::ready::{INPUT, OUTPUT, State, when};
use crate::{Errno, Files, Host, Later, NetWork, Process, Source};
use alloc::vec::Vec;
use linux_raw_sys::{general as raw, net};

/// `struct sockaddr_in`.
const ADDRESS: usize = 16;
const LOOPBACK: u8 = 127;
/// More than any datagram that goes out.
const DATAGRAM: usize = 4096;
/// `struct msghdr`, and one with the result for `sendmmsg`.
const MSGHDR: usize = 56;
const MMSGHDR: u64 = 64;
const MAX_MESSAGES: u64 = 1024;
const MAX_VECTORS: u64 = 1024;
/// The part of a socket type that is not flags. Not in `linux-raw-sys`.
const KIND: u32 = 0xF;
/// Room in a socket, as the option tells it.
const BUFFER: u32 = 65_536;

/// Options that change nothing here, or only how fast something goes.
const HARMLESS: [(u32, u32); 21] = [
    (net::SOL_SOCKET, net::SO_SNDBUF),
    (net::SOL_SOCKET, net::SO_RCVBUF),
    (net::SOL_SOCKET, net::SO_REUSEADDR),
    (net::SOL_SOCKET, net::SO_REUSEPORT),
    (net::SOL_SOCKET, net::SO_KEEPALIVE),
    (net::SOL_SOCKET, net::SO_PRIORITY),
    (net::SOL_SOCKET, net::SO_OOBINLINE),
    (net::SOL_SOCKET, net::SO_LINGER),
    (TCP, net::TCP_CORK),
    (TCP, net::TCP_KEEPIDLE),
    (TCP, net::TCP_KEEPINTVL),
    (TCP, net::TCP_KEEPCNT),
    (TCP, net::TCP_USER_TIMEOUT),
    (TCP, net::TCP_SYNCNT),
    (TCP, net::TCP_QUICKACK),
    (IP, net::IP_TOS),
    (IP, net::IP_TTL),
    (IP, net::IP_MTU_DISCOVER),
    (IP, net::IP_RECVERR),
    (IP, net::IP_FREEBIND),
    (IP, net::IP_BIND_ADDRESS_NO_PORT),
];
const IP: u32 = net::IPPROTO_IP as u32;
const TCP: u32 = net::IPPROTO_TCP as u32;
const UDP: u32 = net::IPPROTO_UDP as u32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Inet {
    /// Of this process. Nothing while it is on its way.
    pub(crate) socket: NetSocket,
    /// It is on its way to another program.
    pub(crate) sent: Option<SentSocket>,
    pub(crate) transport: Transport,
    /// Whom it is connected to, or was told to. [`Inet::peer`] knows it too if another program did that.
    pub(crate) peer: Option<Remote>,
    /// What `bind` chose, for `listen`.
    pub(crate) bound: Option<Remote>,
    /// The program knows that TCP is connected.
    pub(crate) announced: bool,
    /// The program has been told why the connection ended. That is told only once.
    pub(crate) told: bool,
    /// What `shutdown` has ended: receiving and sending.
    pub(crate) shut: [bool; 2],
    /// `TCP_NODELAY`.
    pub(crate) no_delay: bool,
    /// How long to wait at most for receiving and for sending (`SO_RCVTIMEO`), in nanoseconds.
    pub(crate) patience: [u64; 2],
    /// Another program got it from this one, or the other way round.
    pub(crate) is_shared: bool,
}

/// What a wait for a socket is for.
#[derive(Clone, Copy)]
enum Side {
    Receive,
    Send,
}

fn network(host: &mut impl Host) -> Result<&mut dyn Network, Errno> {
    host.network().ok_or(Errno::EAFNOSUPPORT)
}

impl Remote {
    fn to_bytes(self) -> [u8; ADDRESS] {
        let [f0, f1] = (net::AF_INET as u16).to_le_bytes();
        let [p0, p1] = self.port.to_be_bytes();
        let [a, b, c, d] = self.address;
        [f0, f1, p0, p1, a, b, c, d, 0, 0, 0, 0, 0, 0, 0, 0]
    }

    fn from_bytes(bytes: [u8; ADDRESS]) -> Remote {
        let [_, _, p0, p1, a, b, c, d, ..] = bytes;
        Remote {
            address: [a, b, c, d],
            port: u16::from_be_bytes([p0, p1]),
        }
    }

    fn is_loopback(self) -> bool {
        self.address.first() == Some(&LOOPBACK)
    }
}

/// Datagrams inside this machine are not built, so nobody is there.
fn cannot_reach(e: NetError, to: Option<Remote>) -> Errno {
    if e == NetError::Address && to.is_some_and(Remote::is_loopback) {
        Errno::ECONNREFUSED
    } else {
        e.into()
    }
}

impl Inet {
    /// What the program would find out by a call now.
    pub(crate) fn poll(&self, host: &mut impl Host) -> State {
        let Ok(network) = network(host) else {
            return State::always(OUTPUT | raw::POLLHUP);
        };
        let state = network.state(self.socket);
        let [no_input, no_output] = self.shut;
        // Input without a byte is the end of it.
        let end = self.transport == Transport::Tcp && state.can_receive && state.waiting == 0;
        let mut ready =
            when(state.can_receive || no_input, INPUT) | when(end || no_input, raw::POLLRDHUP);
        ready |= when(state.can_send || no_output, OUTPUT);
        ready |= match state.phase {
            Phase::Unconnected => OUTPUT | raw::POLLHUP,
            Phase::Listening => 0,
            Phase::Connecting | Phase::Connected => when(end && no_output, raw::POLLHUP),
            Phase::Ended(why) => raw::POLLHUP | when(why.is_some() && !self.told, raw::POLLERR),
        };
        State {
            ready,
            changes: state.changes.map(u64::from),
            sources: alloc::vec![self.source(&state)],
        }
    }

    /// The same socket, on its way to another program. This one keeps it.
    pub(crate) fn send(&self, host: &mut impl Host) -> Result<Inet, Errno> {
        Ok(Inet {
            sent: Some(host.send_socket(self.socket)?),
            socket: 0,
            is_shared: true,
            ..*self
        })
    }

    /// It has arrived.
    pub(crate) fn receive(&mut self, host: &mut impl Host) -> Result<(), Errno> {
        if let Some(sent) = self.sent {
            self.socket = host.receive_socket(sent, self.transport)?;
            self.sent = None;
            host.release_sent(sent);
        }
        Ok(())
    }

    /// Whom it is connected to, or a UDP socket was told to send to.
    fn peer(&self, host: &mut impl Host) -> Result<Option<Remote>, Errno> {
        if !self.is_shared {
            return Ok(self.peer);
        }
        let [_, peer] = network(host)?.addresses(self.socket);
        Ok((peer != Remote::default()).then_some(peer))
    }

    fn source(&self, state: &NetState) -> Source {
        let [came, went] = state.changes;
        Source::NetChanged(self.socket, came, went)
    }

    fn patience(&self, side: Side) -> u64 {
        let [receive, send] = self.patience;
        match side {
            Side::Receive => receive,
            Side::Send => send,
        }
    }
}

impl Process {
    pub(crate) fn inet(&self, fd: u64) -> Option<Inet> {
        match self.files.get(fd).ok()?.object {
            Object::Inet(inet) => Some(inet),
            _ => None,
        }
    }

    fn inet_mut(&mut self, fd: u64) -> Result<&mut Inet, Errno> {
        match &mut self.files.get_mut(fd)?.object {
            Object::Inet(inet) => Ok(inet),
            _ => Err(Errno::ENOTSOCK),
        }
    }

    pub(crate) fn new_inet(&mut self, host: &mut impl Host, kind: u64, protocol: u64) -> Reply {
        let kind = int(kind);
        let options = kind & (raw::O_NONBLOCK | raw::O_CLOEXEC);
        if kind & !(options | KIND) != 0 {
            return Err(Errno::EINVAL);
        }
        let network = network(host)?;
        let transport = match (kind & KIND, int(protocol)) {
            (net::SOCK_STREAM, IP | TCP) => Transport::Tcp,
            (net::SOCK_DGRAM, IP | UDP) => Transport::Udp,
            (net::SOCK_STREAM | net::SOCK_DGRAM, _) => return Err(Errno::EPROTONOSUPPORT),
            (net::SOCK_RAW, _) => return Err(Errno::EPERM),
            _ => return Err(Errno::ESOCKTNOSUPPORT),
        };
        let limit = self.open_files();
        self.files.check_room(1, limit)?;
        let inet = Inet {
            socket: network.open(transport)?,
            sent: None,
            transport,
            peer: None,
            bound: None,
            announced: false,
            told: false,
            shut: [false; 2],
            no_delay: false,
            patience: [u64::MAX; 2],
            is_shared: false,
        };
        let flags = raw::O_RDWR | options & raw::O_NONBLOCK;
        let open = Open::new(host, Object::Inet(inet), flags);
        self.files.open(open, limit, options & raw::O_CLOEXEC != 0)
    }

    /// `None` for `AF_UNSPEC`, which ends the connection of a UDP socket.
    fn read_inet_address(
        &self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
    ) -> Result<Option<Remote>, Errno> {
        if (int(len) as usize) < 2 || i32::try_from(int(len)).is_err() {
            return Err(Errno::EINVAL);
        }
        let family = u32::from(u16::from_le_bytes(self.get(host, addr)?));
        if family == net::AF_UNSPEC {
            return Ok(None);
        }
        if family != net::AF_INET {
            return Err(Errno::EAFNOSUPPORT);
        }
        if (int(len) as usize) < ADDRESS {
            return Err(Errno::EINVAL);
        }
        Ok(Some(Remote::from_bytes(self.get(host, addr)?)))
    }

    /// The same for whom to reach: Linux takes "any address" for this machine.
    fn read_destination(
        &self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
    ) -> Result<Option<Remote>, Errno> {
        let to = self.read_inet_address(host, addr, len)?;
        Ok(to.map(|to| match to.address {
            [0, 0, 0, 0] => Remote {
                address: [LOOPBACK, 0, 0, 1],
                ..to
            },
            _ => to,
        }))
    }

    /// Write an address to `addr`, as much as the number at `len` allows, and its whole size to `len`.
    fn put_inet_address(
        &mut self,
        host: &mut impl Host,
        remote: Remote,
        [addr, len]: [u64; 2],
    ) -> Reply {
        let room = i32::from_le_bytes(self.get(host, len)?);
        let room = usize::try_from(room).map_err(|_| Errno::EINVAL)?;
        let bytes = remote.to_bytes();
        let part = bytes.get(..room.min(ADDRESS)).unwrap_or_default();
        self.memory.write(host, addr, part)?;
        self.memory
            .write(host, len, &(ADDRESS as u32).to_le_bytes())?;
        Ok(0)
    }

    /// Wait for the socket to change from `state`.
    fn wait_inet(
        &mut self,
        host: &mut impl Host,
        inet: &Inet,
        state: &NetState,
        side: Side,
        flags: u32,
    ) -> Result<(), Errno> {
        let deadline = if flags & raw::O_NONBLOCK != 0 || self.call().now {
            0
        } else {
            self.deadline(host, inet.patience(side))
        };
        match self.wait(host, &[inet.source(state)], deadline)? {
            true => Ok(()),
            false => Err(Errno::EAGAIN),
        }
    }

    fn inet_flags(&self, host: &mut impl Host, fd: u64) -> Result<u32, Errno> {
        Ok(host.files().open_flags(self.files.get(fd)?.shared))
    }

    pub(crate) fn connect_inet(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        let to = self.read_destination(host, addr, len)?;
        let flags = self.inet_flags(host, fd)?;
        let mut inet = *self.inet_mut(fd)?;
        if inet.transport == Transport::Udp {
            // For those who have the socket too.
            network(host)?.connect(inet.socket, to.unwrap_or_default())?;
            self.inet_mut(fd)?.peer = to;
            return Ok(0);
        }
        let to = to.ok_or(Errno::EAFNOSUPPORT)?;
        let mut began = false;
        loop {
            let state = network(host)?.state(inet.socket);
            match state.phase {
                // The network service picks the port of a connection to somebody else.
                Phase::Unconnected
                    if inet
                        .bound
                        .is_some_and(|own| own.port != 0 && !own.is_loopback()) =>
                {
                    return Err(Errno::EADDRNOTAVAIL);
                }
                Phase::Listening => return Err(Errno::EISCONN),
                Phase::Unconnected => {
                    network(host)?
                        .connect(inet.socket, to)
                        .map_err(|e| cannot_reach(e, Some(to)))?;
                    inet.peer = Some(to);
                    *self.inet_mut(fd)? = inet;
                    began = true;
                    continue;
                }
                Phase::Connecting => {}
                Phase::Connected if inet.announced => return Err(Errno::EISCONN),
                // Also when it is there at once, as in the program itself. Linux says so every time, and Chromium in Wine waits for
                // an event that comes only then.
                Phase::Connected if began && flags & raw::O_NONBLOCK != 0 => {
                    return Err(Errno::EINPROGRESS);
                }
                Phase::Connected => {
                    self.inet_mut(fd)?.announced = true;
                    return Ok(0);
                }
                Phase::Ended(Some(why)) if !inet.told => {
                    self.inet_mut(fd)?.told = true;
                    return Err(why.into());
                }
                // Linux would let it connect once more. Programs make a new one.
                Phase::Ended(_) => return Err(Errno::ECONNABORTED),
            }
            match self.wait_inet(host, &inet, &state, Side::Send, flags) {
                Ok(()) => {}
                Err(Errno::EAGAIN) if began => return Err(Errno::EINPROGRESS),
                Err(Errno::EAGAIN) if flags & raw::O_NONBLOCK != 0 => return Err(Errno::EALREADY),
                // The time of `SO_SNDTIMEO` is over.
                Err(Errno::EAGAIN) => return Err(Errno::EINPROGRESS),
                Err(e) => return Err(e),
            }
        }
    }

    /// The connection is over: tell why, once.
    fn ended(&mut self, inet: &Inet, why: NetError) -> Option<Errno> {
        if inet.told {
            return None;
        }
        if self.call().done > 0 {
            // This call returns what it has done, and the next one tells.
            return Some(why.into());
        }
        self.files.inet_sockets_mut().for_each(|other| {
            if other.socket == inet.socket {
                other.told = true;
            }
        });
        Some(why.into())
    }

    /// Receive once over TCP, or one datagram, and who sent it.
    pub(crate) fn receive_inet(
        &mut self,
        host: &mut impl Host,
        inet: &Inet,
        flags: u32,
        buf: &mut [u8],
    ) -> Result<(usize, Remote), Errno> {
        let nobody = Remote::default();
        let peek = self.call().peek;
        let [no_input, _] = inet.shut;
        // Only the one it is connected to counts.
        let peer = match inet.transport {
            Transport::Tcp => None,
            Transport::Udp => inet.peer(host)?,
        };
        loop {
            if no_input && network(host)?.state(inet.socket).waiting == 0 {
                return Ok((0, nobody));
            }
            let later = match !peek && self.call().may_be_later {
                true => host.later_in_network(NetWork::Receive(inet.socket, &mut *buf)),
                false => Later::Now,
            };
            let received = match later {
                Later::Now => network(host)?.receive(inet.socket, buf, peek),
                Later::Soon => return Err(self.soon()),
                Later::Done(received) => received,
            };
            match received {
                Ok((_, from)) if peer.is_some_and(|peer| peer != from) => {
                    if peek {
                        // Out of the way.
                        network(host)?.receive(inet.socket, &mut [0], false)?;
                    }
                }
                Ok(came) => return Ok(came),
                Err(NetError::Wait) => {
                    let state = network(host)?.state(inet.socket);
                    // If not, it came just now.
                    if !state.can_receive {
                        self.wait_inet(host, inet, &state, Side::Receive, flags)?;
                    }
                }
                Err(e @ (NetError::NotConnected | NetError::Elsewhere | NetError::Invalid)) => {
                    return Err(e.into());
                }
                Err(why) => return self.ended(inet, why).map_or(Ok((0, nobody)), Err),
            }
        }
    }

    /// Send once: some bytes over TCP, or a datagram to `to`.
    pub(crate) fn send_inet(
        &mut self,
        host: &mut impl Host,
        inet: &Inet,
        flags: u32,
        to: Option<Remote>,
        data: &[u8],
    ) -> Result<usize, Errno> {
        let to = match inet.transport {
            Transport::Tcp => None,
            Transport::Udp => {
                let to = match to {
                    None => inet.peer(host)?,
                    to => to,
                };
                Some(to.ok_or(Errno::EDESTADDRREQ)?)
            }
        };
        let [_, no_output] = inet.shut;
        loop {
            let result = if no_output {
                Err(NetError::NotConnected)
            } else {
                let later = match self.call().may_be_later {
                    true => host.later_in_network(NetWork::Send(inet.socket, to, data)),
                    false => Later::Now,
                };
                match later {
                    Later::Now => network(host)?.send(inet.socket, to, data),
                    Later::Soon => return Err(self.soon()),
                    Later::Done(sent) => sent.map(|(n, _)| n),
                }
            };
            let error = match result {
                Ok(n) => return Ok(n),
                Err(NetError::Wait) => {
                    let state = network(host)?.state(inet.socket);
                    if !state.can_send {
                        self.wait_inet(host, inet, &state, Side::Send, flags)?;
                    }
                    continue;
                }
                Err(e) => e,
            };
            if to.is_some() || matches!(error, NetError::Elsewhere | NetError::Invalid) {
                return Err(cannot_reach(error, to));
            }
            if error != NetError::NotConnected
                && let Some(e) = self.ended(inet, error)
            {
                return Err(e);
            }
            if !self.call().quiet {
                self.send(raw::SIGPIPE, raw::SI_USER as i32)?;
            }
            return Err(Errno::EPIPE);
        }
    }

    /// The pairs of address and size at `addr`.
    fn inet_vectors(
        &self,
        host: &mut impl Host,
        addr: u64,
        count: u64,
    ) -> Result<Vec<[u64; 2]>, Errno> {
        if count > MAX_VECTORS {
            return Err(Errno::EMSGSIZE);
        }
        let mut table = alloc::vec![0; count.saturating_mul(16) as usize];
        self.memory.read(host, addr, &mut table)?;
        let entries = table.as_chunks::<16>().0.iter();
        Ok(entries.filter_map(|entry| words(entry)).collect())
    }

    /// One datagram from these parts of the program's memory.
    fn send_datagram(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        parts: &[[u64; 2]],
        [addr, len]: [u64; 2],
    ) -> Reply {
        let inet = *self.inet_mut(fd)?;
        let flags = self.inet_flags(host, fd)?;
        let to = match addr {
            0 => None,
            _ => Some(
                self.read_destination(host, addr, len)?
                    .ok_or(Errno::EAFNOSUPPORT)?,
            ),
        };
        let mut data = Vec::new();
        for [addr, len] in parts {
            let start = data.len();
            let end = usize::try_from(*len)
                .ok()
                .and_then(|n| start.checked_add(n));
            let end = end.filter(|end| *end <= DATAGRAM).ok_or(Errno::EMSGSIZE)?;
            data.resize(end, 0);
            let part = data.get_mut(start..).unwrap_or_default();
            self.memory.read(host, *addr, part)?;
        }
        if data.is_empty() {
            // The network service sends none. As if it was lost.
            return Ok(0);
        }
        Ok(self.send_inet(host, &inet, flags, to, &data)? as u64)
    }

    /// One datagram into these parts of the program's memory. Returns how long it was, and how much of it
    /// had room.
    fn receive_datagram(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        parts: &[[u64; 2]],
    ) -> Result<(u64, u64, Remote), Errno> {
        let inet = *self.inet_mut(fd)?;
        let flags = self.inet_flags(host, fd)?;
        let mut data = alloc::vec![0; DATAGRAM];
        let (n, from) = self.receive_inet(host, &inet, flags, &mut data)?;
        let mut rest = data.get(..n).unwrap_or_default();
        for [addr, len] in parts {
            let part = usize::try_from(*len).unwrap_or(usize::MAX).min(rest.len());
            let (now, later) = rest.split_at_checked(part).unwrap_or_default();
            self.memory.write(host, *addr, now)?;
            rest = later;
        }
        Ok((n as u64, n.saturating_sub(rest.len()) as u64, from))
    }

    fn is_datagram(&self, fd: u64) -> bool {
        self.inet(fd)
            .is_some_and(|inet| inet.transport == Transport::Udp)
    }

    /// `flags` are in the call already.
    pub(crate) fn sendto_inet(
        &mut self,
        host: &mut impl Host,
        [fd, addr, len]: [u64; 3],
        to: [u64; 2],
    ) -> Reply {
        if self.is_datagram(fd) {
            return self.send_datagram(host, fd, &[[addr, len]], to);
        }
        // Linux does not look at an address here.
        self.write(host, fd, addr, len)
    }

    pub(crate) fn recvfrom_inet(
        &mut self,
        host: &mut impl Host,
        [fd, addr, len, flags]: [u64; 4],
        from: [u64; 2],
    ) -> Reply {
        let [from_addr, from_len] = from;
        if !self.is_datagram(fd) {
            let n = self.read(host, fd, addr, len)?;
            if from_addr != 0 {
                self.put_optional(host, from_len, &[0; 4])?;
            }
            return Ok(n);
        }
        let (whole, fits, sender) = self.receive_datagram(host, fd, &[[addr, len]])?;
        if from_addr != 0 {
            self.put_inet_address(host, sender, from)?;
        }
        Ok(if int(flags) & net::MSG_TRUNC != 0 {
            whole
        } else {
            fits
        })
    }

    /// The name with its size, and the vectors with their number.
    fn inet_message(&self, host: &mut impl Host, addr: u64) -> Result<[[u64; 2]; 2], Errno> {
        let [name, size, vectors, count, ..]: [u64; 7] =
            words(&self.get::<MSGHDR>(host, addr)?).ok_or(Errno::EFAULT)?;
        Ok([[name, u64::from(int(size))], [vectors, count]])
    }

    pub(crate) fn sendmsg_inet(&mut self, host: &mut impl Host, fd: u64, message: u64) -> Reply {
        let [name, [vectors, count]] = self.inet_message(host, message)?;
        if !self.is_datagram(fd) {
            return self.vectored(host, fd, vectors, count, Self::write);
        }
        let parts = self.inet_vectors(host, vectors, count)?;
        self.send_datagram(host, fd, &parts, name)
    }

    pub(crate) fn recvmsg_inet(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        message: u64,
        flags: u64,
    ) -> Reply {
        let [[name, size], [vectors, count]] = self.inet_message(host, message)?;
        let (n, told, used) = if self.is_datagram(fd) {
            let parts = self.inet_vectors(host, vectors, count)?;
            let (whole, fits, from) = self.receive_datagram(host, fd, &parts)?;
            if name != 0 {
                let bytes = from.to_bytes();
                let part = bytes.get(..(size as usize).min(ADDRESS));
                self.memory.write(host, name, part.unwrap_or_default())?;
            }
            let cut = whole > fits;
            let all = cut && int(flags) & net::MSG_TRUNC != 0;
            let told = if cut { net::MSG_TRUNC } else { 0 };
            let used = if name == 0 { 0 } else { ADDRESS as u64 };
            (if all { whole } else { fits }, told, used)
        } else if self.call().peek && count > 1 {
            return Err(Errno::EOPNOTSUPP);
        } else {
            let n = self.vectored(host, fd, vectors, count, Self::read)?;
            (n, 0, 0)
        };
        // The size of the name, no control data, and the flags.
        for (field, value, size) in [(8, used, 4), (40, 0, 8), (48, u64::from(told), 4)] {
            let at = message.saturating_add(field);
            let value = u64::to_le_bytes(value);
            self.memory
                .write(host, at, value.get(..size).unwrap_or_default())?;
        }
        Ok(n)
    }

    /// Several datagrams in one call. Only for UDP, where resolvers use it.
    pub(crate) fn sendmmsg(
        &mut self,
        host: &mut impl Host,
        [fd, messages, count, flags]: [u64; 4],
    ) -> Reply {
        self.files.get(fd)?;
        if !self.is_datagram(fd) {
            return Err(Errno::ENOSYS);
        }
        self.set_message_flags(flags)?;
        let count = u64::from(int(count)).min(MAX_MESSAGES);
        for i in 0..count {
            let at = messages.saturating_add(i.saturating_mul(MMSGHDR));
            let sent = self.sendmsg_inet(host, fd, at).and_then(|n| {
                let result = at.saturating_add(MSGHDR as u64);
                self.memory.write(host, result, &int(n).to_le_bytes())
            });
            match sent {
                Ok(()) => {}
                // The next call tells it, or waits.
                Err(_) if i > 0 => return Ok(i),
                Err(e) => return Err(e),
            }
        }
        Ok(count)
    }

    /// For all addresses of the machine, or one that only this program and those that it started can reach. TCP remembers
    /// the port for `listen`, and UDP can only have one that the system picks.
    pub(crate) fn bind_inet(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        let to = self.read_inet_address(host, addr, len)?;
        let to = to.ok_or(Errno::EAFNOSUPPORT)?;
        let inet = *self.inet_mut(fd)?;
        if inet.peer.is_some() || inet.bound.is_some() {
            return Err(Errno::EINVAL);
        }
        if to.is_loopback() && inet.transport == Transport::Tcp {
            network(host)?.bind(inet.socket, to)?;
        } else if to.address != [0; 4] {
            // A program that chose one address wants nobody to reach it at the others.
            return Err(Errno::EADDRNOTAVAIL);
        }
        if inet.transport == Transport::Udp && to.port != 0 {
            return Err(Errno::EACCES);
        }
        self.inet_mut(fd)?.bound = Some(to);
        Ok(0)
    }

    pub(crate) fn listen_inet(&mut self, host: &mut impl Host, fd: u64, backlog: u64) -> Reply {
        let inet = *self.inet_mut(fd)?;
        if inet.transport == Transport::Udp {
            return Err(Errno::EOPNOTSUPP);
        }
        match network(host)?.state(inet.socket).phase {
            Phase::Unconnected => {}
            // Linux would change how many may wait.
            Phase::Listening => return Ok(0),
            _ => return Err(Errno::EINVAL),
        }
        // A negative number also means as many as possible.
        let backlog = u16::try_from(int(backlog)).unwrap_or(u16::MAX);
        let port = match inet.bound {
            Some(own) if !own.is_loopback() => own.port,
            // It has one already, or takes any.
            _ => 0,
        };
        network(host)?.listen(inet.socket, port, backlog)?;
        Ok(0)
    }

    pub(crate) fn accept_inet(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        [addr, len]: [u64; 2],
        options: u32,
    ) -> Reply {
        let limit = self.open_files();
        self.files.check_room(1, limit)?;
        let flags = self.inet_flags(host, fd)?;
        let (listener, socket, peer) = loop {
            // Another thread can have closed it while this one was waiting.
            let inet = *self.inet_mut(fd)?;
            if inet.transport == Transport::Udp {
                return Err(Errno::EOPNOTSUPP);
            }
            let state = network(host)?.state(inet.socket);
            match state.phase {
                Phase::Listening => {}
                Phase::Ended(Some(why)) => return Err(why.into()),
                _ => return Err(Errno::EINVAL),
            }
            match network(host)?.accept(inet.socket) {
                Ok((socket, peer)) => break (inet, socket, peer),
                // If one waited, another program was faster.
                Err(NetError::Wait) if state.can_receive => {}
                Err(NetError::Wait) => {
                    self.wait_inet(host, &inet, &state, Side::Receive, flags)?;
                }
                Err(e) => return Err(e.into()),
            }
        };
        let inet = Inet {
            socket,
            sent: None,
            transport: Transport::Tcp,
            peer: Some(peer),
            bound: None,
            announced: true,
            told: false,
            shut: [false; 2],
            no_delay: listener.no_delay,
            patience: listener.patience,
            is_shared: false,
        };
        if addr != 0
            && let Err(e) = self.put_inet_address(host, peer, [addr, len])
        {
            network(host)?.release(socket);
            return Err(e);
        }
        let open = Open::new(
            host,
            Object::Inet(inet),
            raw::O_RDWR | options & raw::O_NONBLOCK,
        );
        self.files.open(open, limit, options & raw::O_CLOEXEC != 0)
    }

    pub(crate) fn shutdown_inet(&mut self, host: &mut impl Host, fd: u64, how: u64) -> Reply {
        let (receive, send) = match int(how) {
            net::SHUT_RD => (true, false),
            net::SHUT_WR => (false, true),
            net::SHUT_RDWR => (true, true),
            _ => return Err(Errno::EINVAL),
        };
        let inet = *self.inet_mut(fd)?;
        let connected = match inet.transport {
            Transport::Udp => inet.peer(host)?.is_some(),
            Transport::Tcp => network(host)?.state(inet.socket).phase == Phase::Connected,
        };
        if !connected {
            return Err(Errno::ENOTCONN);
        }
        let [no_input, no_output] = inet.shut;
        if send && !no_output && inet.transport == Transport::Tcp {
            network(host)?.finish(inet.socket)?;
        }
        self.inet_mut(fd)?.shut = [no_input || receive, no_output || send];
        // Another thread may wait for what does not come any more.
        let calls = self.threads.values_mut().filter_map(|t| t.call.as_mut());
        calls.for_each(|call| call.again = true);
        Ok(0)
    }

    pub(crate) fn inet_name(
        &mut self,
        host: &mut impl Host,
        inet: &Inet,
        at: [u64; 2],
        peer: bool,
    ) -> Reply {
        let name = if peer {
            let tcp = inet.transport == Transport::Tcp;
            if tcp && network(host)?.state(inet.socket).phase != Phase::Connected {
                return Err(Errno::ENOTCONN);
            }
            inet.peer(host)?.ok_or(Errno::ENOTCONN)?
        } else {
            let [own, _] = network(host)?.addresses(inet.socket);
            match (inet.transport, inet.peer(host)?) {
                (Transport::Tcp, _) => own,
                (_, None) => Remote {
                    address: [0; 4],
                    ..own
                },
                (_, Some(peer)) if peer.is_loopback() => Remote {
                    address: [LOOPBACK, 0, 0, 1],
                    ..own
                },
                _ => own,
            }
        };
        self.put_inet_address(host, name, at)
    }

    pub(crate) fn inet_waiting(&self, host: &mut impl Host, inet: &Inet) -> Result<u32, Errno> {
        Ok(network(host)?.state(inet.socket).waiting)
    }

    pub(crate) fn getsockopt_inet(
        &mut self,
        host: &mut impl Host,
        [fd, level, option]: [u64; 3],
        addr: u64,
        len: u64,
    ) -> Reply {
        let inet = *self.inet_mut(fd)?;
        let room = i32::from_le_bytes(self.get(host, len)?);
        let room = usize::try_from(room).map_err(|_| Errno::EINVAL)?;
        let tcp = inet.transport == Transport::Tcp;
        let value = match (int(level), int(option)) {
            (net::SOL_SOCKET, net::SO_TYPE) if tcp => net::SOCK_STREAM,
            (net::SOL_SOCKET, net::SO_TYPE) => net::SOCK_DGRAM,
            (net::SOL_SOCKET, net::SO_DOMAIN) => net::AF_INET,
            (net::SOL_SOCKET, net::SO_PROTOCOL) if tcp => TCP,
            (net::SOL_SOCKET, net::SO_PROTOCOL) => UDP,
            (net::SOL_SOCKET, net::SO_SNDBUF | net::SO_RCVBUF) => BUFFER,
            (net::SOL_SOCKET, net::SO_ACCEPTCONN) => {
                (network(host)?.state(inet.socket).phase == Phase::Listening).into()
            }
            (net::SOL_SOCKET, net::SO_ERROR) => {
                let error = match network(host)?.state(inet.socket).phase {
                    Phase::Ended(Some(why)) => self.ended(&inet, why),
                    _ => None,
                };
                error.map_or(0, |e| e.code().into())
            }
            (TCP, net::TCP_NODELAY) if tcp => inet.no_delay.into(),
            option if HARMLESS.contains(&option) => 0,
            _ => return Err(Errno::ENOPROTOOPT),
        };
        let bytes = value.to_le_bytes();
        let part = bytes.get(..room.min(bytes.len())).unwrap_or_default();
        self.memory.write(host, addr, part)?;
        self.memory
            .write(host, len, &(part.len() as u32).to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn setsockopt_inet(
        &mut self,
        host: &mut impl Host,
        [fd, level, option]: [u64; 3],
        addr: u64,
        len: u64,
    ) -> Reply {
        let side = match (int(level), int(option)) {
            (net::SOL_SOCKET, net::SO_RCVTIMEO) => 0,
            (net::SOL_SOCKET, net::SO_SNDTIMEO) => 1,
            (TCP, net::TCP_NODELAY) => {
                if int(len) < 4 {
                    return Err(Errno::EINVAL);
                }
                let on = self.get::<4>(host, addr)? != [0; 4];
                let inet = self.inet_mut(fd)?;
                if inet.transport == Transport::Udp {
                    return Err(Errno::ENOPROTOOPT);
                }
                network(host)?.set_no_delay(inet.socket, on)?;
                inet.no_delay = on;
                return Ok(0);
            }
            option if HARMLESS.contains(&option) => {
                // Some may be one byte long.
                if int(len) == 0 {
                    return Err(Errno::EINVAL);
                }
                self.get::<1>(host, addr)?;
                return Ok(0);
            }
            _ => return Err(Errno::ENOPROTOOPT),
        };
        if int(len) < 16 {
            return Err(Errno::EINVAL);
        }
        let [seconds, micros] = words(&self.get::<16>(host, addr)?).unwrap_or_default();
        if micros >= 1_000_000 {
            return Err(Errno::EINVAL);
        }
        let time = seconds
            .saturating_mul(1_000_000_000)
            .saturating_add(micros.saturating_mul(1000));
        // 0 is without a limit.
        let time = if time == 0 { u64::MAX } else { time };
        if let Some(patience) = self.inet_mut(fd)?.patience.get_mut(side) {
            *patience = time;
        }
        Ok(0)
    }
}

/// One that is on its way.
#[cfg(test)]
pub(crate) fn on_its_way(sent: SentSocket) -> Inet {
    Inet {
        socket: 0,
        sent: Some(sent),
        transport: Transport::Tcp,
        peer: Some(Remote {
            address: [192, 0, 2, 7],
            port: 80,
        }),
        bound: None,
        announced: true,
        told: false,
        shut: [true, false],
        no_delay: true,
        patience: [1, u64::MAX],
        is_shared: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_calls::tests::{DATA, start};
    use crate::host::testing::TestHost;
    use crate::{Interface, Outcome, Registers};
    use raw::*;
    use std::collections::{BTreeMap, VecDeque};

    const AT: u64 = DATA + 0x800;
    const BUFFER: u64 = DATA + 0xA00;
    const FAR: [u8; 4] = [192, 0, 2, 7];
    const VISITOR: Remote = Remote {
        address: [192, 0, 2, 9],
        port: 4000,
    };

    struct Far {
        transport: Transport,
        phase: Phase,
        came: VecDeque<(Remote, Vec<u8>)>,
        changes: [u32; 2],
        holds: u32,
        full: bool,
        no_delay: bool,
        /// Those that wait for `accept`.
        visitors: u32,
        /// What `bind` gave it.
        own: Remote,
        /// Of the last `connect`.
        peer: Remote,
    }

    /// Everybody answers with what was sent, after so many more calls of the library.
    #[derive(Default)]
    struct Echo {
        sockets: BTreeMap<NetSocket, Far>,
        last: NetSocket,
        later: VecDeque<(NetSocket, Event)>,
        delay: u32,
        left: u32,
    }

    enum Event {
        Phase(Phase),
        Data(Remote, Vec<u8>),
        Visitor,
    }

    impl Echo {
        fn at(&mut self, socket: NetSocket) -> &mut Far {
            if !self.later.is_empty() {
                self.left = self.left.saturating_sub(1);
            }
            if self.left == 0 {
                for (socket, event) in self.later.drain(..) {
                    let Some(far) = self.sockets.get_mut(&socket) else {
                        continue;
                    };
                    match event {
                        Event::Phase(phase) => {
                            far.phase = phase;
                            far.changes = far.changes.map(|n| n + 1);
                        }
                        Event::Visitor => {
                            far.visitors += 1;
                            far.changes = far.changes.map(|n| n + 1);
                        }
                        Event::Data(from, data) => {
                            far.came.push_back((from, data));
                            far.changes = far.changes.map(|n| n + 1);
                        }
                    }
                    far.full = false;
                }
            }
            self.sockets.get_mut(&socket).expect("a socket")
        }

        fn soon(&mut self, socket: NetSocket, event: Event) {
            self.later.push_back((socket, event));
            self.left = self.delay;
        }
    }

    impl Network for Echo {
        fn interface(&mut self) -> Option<Interface> {
            Some(Interface {
                address: [192, 0, 2, 66],
                prefix: 26,
                router: [192, 0, 2, 65],
            })
        }

        fn open(&mut self, transport: Transport) -> Result<NetSocket, NetError> {
            self.last += 1;
            let far = Far {
                transport,
                phase: match transport {
                    Transport::Tcp => Phase::Unconnected,
                    Transport::Udp => Phase::Connected,
                },
                came: VecDeque::new(),
                changes: [0; 2],
                holds: 1,
                full: false,
                no_delay: false,
                visitors: 0,
                own: Remote::default(),
                peer: Remote::default(),
            };
            self.sockets.insert(self.last, far);
            Ok(self.last)
        }

        fn hold(&mut self, socket: NetSocket) {
            self.at(socket).holds += 1;
        }

        fn release(&mut self, socket: NetSocket) {
            let far = self.at(socket);
            far.holds -= 1;
            if far.holds == 0 {
                self.sockets.remove(&socket);
            }
        }

        fn connect(&mut self, socket: NetSocket, to: Remote) -> Result<(), NetError> {
            let far = self.at(socket);
            far.peer = to;
            if far.transport == Transport::Udp {
                return Ok(());
            }
            assert_eq!(far.phase, Phase::Unconnected);
            let end = match (to.address, to.port) {
                ([127, ..], _) => return Err(NetError::Address),
                ([10, ..], _) => return Err(NetError::Denied),
                (_, 80) => Phase::Connected,
                _ => Phase::Ended(Some(NetError::Refused)),
            };
            self.at(socket).phase = Phase::Connecting;
            self.soon(socket, Event::Phase(end));
            Ok(())
        }

        /// Two come at once, and only to port 80 (the next free one is that one too).
        fn listen(&mut self, socket: NetSocket, port: u16, _: u16) -> Result<(), NetError> {
            match port {
                0 | 80 => {}
                81 => return Err(NetError::InUse),
                _ => return Err(NetError::Denied),
            }
            self.at(socket).phase = Phase::Listening;
            self.soon(socket, Event::Visitor);
            self.soon(socket, Event::Visitor);
            Ok(())
        }

        fn accept(&mut self, socket: NetSocket) -> Result<(NetSocket, Remote), NetError> {
            let far = self.at(socket);
            assert_eq!(far.phase, Phase::Listening);
            far.visitors = far.visitors.checked_sub(1).ok_or(NetError::Wait)?;
            let id = self.open(Transport::Tcp)?;
            self.at(id).phase = Phase::Connected;
            Ok((id, VISITOR))
        }

        fn send(
            &mut self,
            socket: NetSocket,
            to: Option<Remote>,
            data: &[u8],
        ) -> Result<usize, NetError> {
            let far = self.at(socket);
            assert_eq!(to.is_some(), far.transport == Transport::Udp);
            match far.phase {
                Phase::Connected if far.full => return Err(NetError::Wait),
                Phase::Connected => {}
                Phase::Connecting => return Err(NetError::Wait),
                Phase::Ended(Some(why)) => return Err(why),
                _ => return Err(NetError::NotConnected),
            }
            let n = match to {
                // Half of it, and then none for a while.
                None => {
                    far.full = true;
                    data.len().div_ceil(2)
                }
                Some(to) if to.address[0] == 127 && to.port != 53 => return Err(NetError::Address),
                Some(_) => data.len(),
            };
            let event = if data == b"reset" {
                Event::Phase(Phase::Ended(Some(NetError::Reset)))
            } else {
                Event::Data(to.unwrap_or_default(), data[..n].into())
            };
            self.soon(socket, event);
            Ok(n)
        }

        fn receive(
            &mut self,
            socket: NetSocket,
            buf: &mut [u8],
            peek: bool,
        ) -> Result<(usize, Remote), NetError> {
            let far = self.at(socket);
            let Some((from, data)) = far.came.front_mut() else {
                return match far.phase {
                    Phase::Unconnected => Err(NetError::NotConnected),
                    Phase::Ended(Some(why)) => Err(why),
                    Phase::Ended(None) => Ok((0, Remote::default())),
                    _ => Err(NetError::Wait),
                };
            };
            let n = buf.len().min(data.len());
            buf[..n].copy_from_slice(&data[..n]);
            let from = *from;
            if !peek {
                data.drain(..n);
                if data.is_empty() || far.transport == Transport::Udp {
                    far.came.pop_front();
                }
            }
            Ok((n, from))
        }

        fn finish(&mut self, socket: NetSocket) -> Result<(), NetError> {
            assert_eq!(self.at(socket).phase, Phase::Connected);
            self.soon(socket, Event::Phase(Phase::Ended(None)));
            Ok(())
        }

        fn set_no_delay(&mut self, socket: NetSocket, on: bool) -> Result<(), NetError> {
            let far = self.at(socket);
            assert_eq!(far.transport, Transport::Tcp);
            far.no_delay = on;
            Ok(())
        }

        fn state(&mut self, socket: NetSocket) -> NetState {
            let far = self.at(socket);
            let ended = matches!(far.phase, Phase::Ended(_));
            NetState {
                phase: far.phase,
                can_receive: ended || !far.came.is_empty() || far.visitors > 0,
                can_send: ended || far.phase == Phase::Connected && !far.full,
                waiting: match far.phase {
                    Phase::Listening => far.visitors,
                    _ => far.came.front().map_or(0, |(_, data)| data.len() as u32),
                },
                changes: far.changes,
            }
        }

        fn bind(&mut self, socket: NetSocket, to: Remote) -> Result<(), NetError> {
            let far = self.at(socket);
            assert_eq!(far.transport, Transport::Tcp);
            if to.port == 81 {
                return Err(NetError::InUse);
            }
            far.own = Remote { port: 50_000, ..to };
            Ok(())
        }

        fn addresses(&mut self, socket: NetSocket) -> [Remote; 2] {
            let far = self.at(socket);
            let own = match far.phase {
                _ if far.own != Remote::default() => far.own,
                Phase::Unconnected => far.own,
                _ => Remote {
                    address: [192, 0, 2, 1],
                    port: 50_000,
                },
            };
            [own, far.peer]
        }
    }

    struct World {
        host: TestHost,
        process: Process,
    }

    fn error(e: Errno) -> i64 {
        -i64::from(e.code())
    }

    impl World {
        fn new(delay: u32) -> World {
            let mut host = TestHost::default();
            let process = start(&mut host);
            host.network = Some(Box::new(Echo {
                delay,
                ..Echo::default()
            }));
            World { host, process }
        }

        fn call(&mut self, number: u32, args: &[u64]) -> i64 {
            let mut six = [0; 6];
            six[..args.len()].copy_from_slice(args);
            let [rdi, rsi, rdx, r10, r8, r9] = six;
            let mut registers = Registers {
                rax: number.into(),
                rdi,
                rsi,
                rdx,
                r10,
                r8,
                r9,
                ..Registers::default()
            };
            let (p, host) = (&mut self.process, &mut self.host);
            let thread = p.thread();
            while p.syscall(host, thread, &mut registers) == Outcome::Wait {
                let mut looks = 0;
                while !p.can_continue(host, thread) {
                    looks += 1;
                    if looks == 100 {
                        // Nothing comes any more.
                        host.time = p.wakes_at(thread);
                        assert_ne!(host.time, u64::MAX, "the program would wait forever");
                    }
                }
            }
            registers.rax as i64
        }

        fn write(&mut self, at: u64, data: &[u8]) {
            self.host.write_memory(at, data).unwrap();
        }

        fn bytes<const N: usize>(&mut self, at: u64) -> [u8; N] {
            let mut out = [0; N];
            self.host.read_memory(at, &mut out).unwrap();
            out
        }

        fn socket(&mut self, kind: u32) -> u64 {
            let args = [net::AF_INET.into(), kind.into(), 0];
            self.call(__NR_socket, &args).try_into().unwrap()
        }

        fn connect(&mut self, fd: u64, address: [u8; 4], port: u16) -> i64 {
            self.write(AT, &Remote { address, port }.to_bytes());
            self.call(__NR_connect, &[fd, AT, 16])
        }

        fn send(&mut self, fd: u64, data: &[u8]) -> i64 {
            self.write(BUFFER, data);
            let quiet = net::MSG_NOSIGNAL.into();
            self.call(__NR_sendto, &[fd, BUFFER, data.len() as u64, quiet])
        }

        fn poll(&mut self, fd: u64, events: u32) -> u32 {
            self.write(AT, &(u64::from(events) << 32 | fd).to_le_bytes());
            let found = self.call(__NR_poll, &[AT, 1, u64::MAX]);
            assert_eq!(found, 1);
            let [.., low, high] = self.bytes::<8>(AT);
            u16::from_le_bytes([low, high]).into()
        }

        fn option(&mut self, fd: u64, option: u32) -> u32 {
            self.write(AT, &4u32.to_le_bytes());
            let args = [fd, net::SOL_SOCKET.into(), option.into(), BUFFER, AT];
            assert_eq!(self.call(__NR_getsockopt, &args), 0);
            u32::from_le_bytes(self.bytes(BUFFER))
        }
    }

    #[test]
    fn small_pieces_can_go_at_once() {
        let mut w = World::new(0);
        let (tcp, udp) = (w.socket(net::SOCK_STREAM), w.socket(net::SOCK_DGRAM));
        for on in [0u32, 1, 0] {
            w.write(BUFFER, &on.to_le_bytes());
            let mut args = [tcp, TCP.into(), net::TCP_NODELAY.into(), BUFFER, 4];
            assert_eq!(w.call(__NR_setsockopt, &args), 0);
            args[0] = udp;
            assert_eq!(w.call(__NR_setsockopt, &args), error(Errno::ENOPROTOOPT));
            args[0] = tcp;
            args[4] = 3;
            assert_eq!(w.call(__NR_setsockopt, &args), error(Errno::EINVAL));
            w.write(AT, &4u32.to_le_bytes());
            w.write(BUFFER, &[9; 4]);
            args[4] = AT;
            assert_eq!(w.call(__NR_getsockopt, &args), 0);
            assert_eq!(w.bytes(BUFFER), on.to_le_bytes());
        }
    }

    #[test]
    fn tcp_waits_for_what_comes_at_any_moment() {
        for delay in 0..12 {
            let mut w = World::new(delay);
            let fd = w.socket(net::SOCK_STREAM);
            assert_eq!(w.connect(fd, FAR, 80), 0, "after {delay}");
            assert_eq!(w.connect(fd, FAR, 80), error(Errno::EISCONN));
            // All of it, although there is room for only a part at a time.
            assert_eq!(w.send(fd, b"question"), 8, "after {delay}");
            let all = net::MSG_WAITALL.into();
            assert_eq!(w.call(__NR_recvfrom, &[fd, BUFFER, 8, all]), 8);
            assert_eq!(&w.bytes(BUFFER), b"question");
            assert_eq!(w.call(__NR_shutdown, &[fd, net::SHUT_WR.into()]), 0);
            assert_eq!(w.call(__NR_read, &[fd, BUFFER, 8]), 0, "after {delay}");
            assert_eq!(w.send(fd, b"late"), error(Errno::EPIPE));
            assert_eq!(w.call(__NR_close, &[fd]), 0);
        }
    }

    #[test]
    fn a_program_that_does_not_wait_is_told_when_it_can_go_on() {
        for delay in 1..12 {
            let mut w = World::new(delay + 8);
            let fd = w.socket(net::SOCK_STREAM | raw::O_NONBLOCK);
            assert_eq!(w.connect(fd, FAR, 80), error(Errno::EINPROGRESS));
            assert_eq!(w.connect(fd, FAR, 80), error(Errno::EALREADY));
            assert_eq!(w.poll(fd, raw::POLLOUT), raw::POLLOUT, "after {delay}");
            assert_eq!(w.option(fd, net::SO_ERROR), 0);
            assert_eq!(w.connect(fd, FAR, 80), 0);
            assert_eq!(w.call(__NR_read, &[fd, BUFFER, 8]), error(Errno::EAGAIN));
            assert_eq!(w.send(fd, b"x"), 1);
            assert_eq!(w.poll(fd, raw::POLLIN), raw::POLLIN, "after {delay}");
            // Looking does not take it.
            let peek = net::MSG_PEEK.into();
            assert_eq!(w.call(__NR_recvfrom, &[fd, BUFFER, 8, peek]), 1);
            assert_eq!(w.call(__NR_read, &[fd, BUFFER, 8]), 1);
        }
    }

    #[test]
    fn a_connection_that_is_there_at_once_is_on_its_way_for_who_does_not_wait() {
        let mut w = World::new(0);
        let fd = w.socket(net::SOCK_STREAM | raw::O_NONBLOCK);
        assert_eq!(w.connect(fd, FAR, 80), error(Errno::EINPROGRESS));
        assert_eq!(w.poll(fd, raw::POLLOUT), raw::POLLOUT);
        assert_eq!(w.option(fd, net::SO_ERROR), 0);
        assert_eq!(w.connect(fd, FAR, 80), 0);
        assert_eq!(w.connect(fd, FAR, 80), error(Errno::EISCONN));
        // It can also be used without asking once more.
        let fd = w.socket(net::SOCK_STREAM | raw::O_NONBLOCK);
        assert_eq!(w.connect(fd, FAR, 80), error(Errno::EINPROGRESS));
        assert_eq!(w.send(fd, b"x"), 1);
    }

    #[test]
    fn an_error_is_told_once() {
        let mut w = World::new(3);
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.connect(fd, FAR, 81), error(Errno::ECONNREFUSED));
        let ended = w.poll(fd, raw::POLLIN | raw::POLLOUT);
        assert_eq!(ended & (raw::POLLERR | raw::POLLHUP), raw::POLLHUP);
        assert_eq!(w.option(fd, net::SO_ERROR), 0);
        // Others find out by asking.
        let fd = w.socket(net::SOCK_STREAM | raw::O_NONBLOCK);
        assert_eq!(w.connect(fd, FAR, 81), error(Errno::EINPROGRESS));
        assert_ne!(w.poll(fd, raw::POLLOUT) & raw::POLLERR, 0);
        let refused = Errno::ECONNREFUSED.code();
        assert_eq!(w.option(fd, net::SO_ERROR), refused.into());
        assert_eq!(w.option(fd, net::SO_ERROR), 0);
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.connect(fd, FAR, 80), 0);
        // The end comes in the middle: the call says what it has sent, and the next one the rest.
        assert_eq!(w.send(fd, b"reset"), 3);
        assert_eq!(
            w.call(__NR_read, &[fd, BUFFER, 64]),
            error(Errno::ECONNRESET)
        );
        assert_eq!(w.call(__NR_read, &[fd, BUFFER, 64]), 0);
        // What the program may not reach, and this machine, where nobody listens.
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.connect(fd, [10, 0, 0, 1], 80), error(Errno::EACCES));
        assert_eq!(
            w.connect(fd, [127, 0, 0, 1], 80),
            error(Errno::ECONNREFUSED)
        );
        assert_eq!(w.connect(fd, [0; 4], 80), error(Errno::ECONNREFUSED));
    }

    #[test]
    fn datagrams_go_and_come_with_their_address() {
        for delay in 0..10 {
            let mut w = World::new(delay);
            let fd = w.socket(net::SOCK_DGRAM);
            assert_eq!(w.send(fd, b"x"), error(Errno::EDESTADDRREQ));
            // Two in one call, as glibc asks for both kinds of address.
            let server = Remote {
                address: [127, 0, 0, 1],
                port: 53,
            };
            w.write(AT, &server.to_bytes());
            assert_eq!(w.call(__NR_connect, &[fd, AT, 16]), 0);
            w.write(BUFFER, b"onetwo");
            let message = |vector: u64| [0, 0, vector, 1, 0, 0, 0, 0].map(u64::to_le_bytes);
            let vectors = [[BUFFER, 3], [BUFFER + 3, 3]].map(|v| v.map(u64::to_le_bytes));
            w.write(AT, vectors.as_flattened().as_flattened());
            let messages = [message(AT), message(AT + 16)];
            w.write(AT + 32, messages.as_flattened().as_flattened());
            assert_eq!(w.call(__NR_sendmmsg, &[fd, AT + 32, 2, 0]), 2);
            assert_eq!(w.bytes(AT + 32 + 56), 3u32.to_le_bytes());
            for (text, long) in [(b"on", 3), (b"tw", 3)] {
                assert_eq!(w.poll(fd, raw::POLLIN), raw::POLLIN);
                let waiting = ioctl(&mut w, fd);
                assert_eq!(waiting, 3, "after {delay}");
                w.write(AT, &16u32.to_le_bytes());
                let whole = net::MSG_TRUNC.into();
                let args = [fd, BUFFER, 2, whole, AT + 16, AT];
                assert_eq!(w.call(__NR_recvfrom, &args), long);
                assert_eq!(&w.bytes(BUFFER), text);
                assert_eq!(w.bytes(AT + 16), server.to_bytes());
            }
            // Nobody else is there on this machine.
            assert_eq!(w.connect(fd, [127, 0, 0, 1], 5353), 0);
            assert_eq!(w.send(fd, b"x"), error(Errno::ECONNREFUSED));
        }
    }

    /// Wine tells Windows programs of no network card without these.
    #[test]
    fn a_program_sees_the_way_to_other_networks() {
        let mut w = World::new(0);
        let routes = crate::netlink::routes_text(&mut w.host);
        assert!(routes.split_inclusive('\n').all(|line| line.len() == 128));
        let lines: Vec<Vec<&str>> = routes
            .lines()
            .skip(1)
            .map(|line| line.split_whitespace().collect())
            .collect();
        let zeros = ["0", "0", "0"];
        let router = [
            &["eth0", "00000000", "410200C0", "0003"][..],
            &zeros,
            &["00000000"],
            &zeros,
        ];
        let near = [
            &["eth0", "400200C0", "00000000", "0001"][..],
            &zeros,
            &["C0FFFFFF"],
            &zeros,
        ];
        assert_eq!(lines, [router.concat(), near.concat()]);
        let devices = crate::netlink::devices_text(&mut w.host);
        let names = devices
            .lines()
            .skip(2)
            .map(|line| line.split_whitespace().next());
        assert_eq!(names.collect::<Vec<_>>(), [Some("lo:"), Some("eth0:")]);
    }

    #[test]
    fn a_program_sees_the_address_of_the_machine() {
        let mut w = World::new(0);
        let (family, raw_kind) = (net::AF_NETLINK.into(), net::SOCK_RAW.into());
        let fd = w.call(__NR_socket, &[family, raw_kind, 0]) as u64;
        // `RTM_GETADDR`, all of them.
        let mut request = [0; 20];
        (request[0], request[4], request[6], request[7]) = (20, 22, 1, 3);
        w.write(BUFFER, &request);
        assert_eq!(w.call(__NR_sendto, &[fd, BUFFER, 20]), 20);
        assert!(w.call(__NR_recvfrom, &[fd, BUFFER, 0x400]) > 0);
        let all: [u8; 256] = w.bytes(BUFFER);
        for found in [
            &[2, 8, 128, 254, 1, 0, 0, 0, 8, 0, 1, 0, 127, 0, 0, 1][..],
            &[2, 26, 128, 0, 2, 0, 0, 0, 8, 0, 1, 0, 192, 0, 2, 66],
            &[8, 0, 4, 0, 192, 0, 2, 127],
            b"\x09\0\x03\0eth0\0",
        ] {
            assert!(all.windows(found.len()).any(|part| part == found));
        }
        // The same by `ioctl`.
        for (request, address) in [
            (linux_raw_sys::ioctl::SIOCGIFADDR, [192, 0, 2, 66]),
            (linux_raw_sys::ioctl::SIOCGIFNETMASK, [255, 255, 255, 192]),
            (linux_raw_sys::ioctl::SIOCGIFBRDADDR, [192, 0, 2, 127]),
        ] {
            w.write(BUFFER, b"eth0\0");
            assert_eq!(w.call(__NR_ioctl, &[fd, request.into(), BUFFER]), 0);
            assert_eq!(w.bytes::<8>(BUFFER + 16)[4..], address);
        }
        let list = linux_raw_sys::ioctl::SIOCGIFCONF.into();
        for (room, size) in [(100u64, 80u32), (79, 40)] {
            w.write(AT, &[room, BUFFER].map(u64::to_le_bytes).concat());
            assert_eq!(w.call(__NR_ioctl, &[fd, list, AT]), 0);
            assert_eq!(w.bytes(AT), size.to_le_bytes());
        }
        assert_eq!(&w.bytes(BUFFER), b"lo\0");
        assert_eq!(&w.bytes(BUFFER + 40), b"eth0\0");
    }

    fn ioctl(w: &mut World, fd: u64) -> u32 {
        let request = linux_raw_sys::ioctl::FIONREAD.into();
        assert_eq!(w.call(__NR_ioctl, &[fd, request, AT]), 0);
        u32::from_le_bytes(w.bytes(AT))
    }

    #[test]
    fn a_connected_socket_hears_only_the_other_side() {
        let mut w = World::new(0);
        let fd = w.socket(net::SOCK_DGRAM);
        for last in [7, 8] {
            let to = Remote {
                address: [192, 0, 2, last],
                port: 9,
            };
            w.write(AT, &to.to_bytes());
            w.write(BUFFER, &[last]);
            assert_eq!(w.call(__NR_sendto, &[fd, BUFFER, 1, 0, AT, 16]), 1);
        }
        assert_eq!(w.connect(fd, [192, 0, 2, 8], 9), 0);
        for flags in [net::MSG_PEEK, 0] {
            assert_eq!(w.call(__NR_recvfrom, &[fd, BUFFER, 9, flags.into()]), 1);
            assert_eq!(w.bytes(BUFFER), [8]);
        }
    }

    impl World {
        fn bind(&mut self, fd: u64, address: [u8; 4], port: u16) -> i64 {
            self.write(AT, &Remote { address, port }.to_bytes());
            self.call(__NR_bind, &[fd, AT, 16])
        }
    }

    #[test]
    fn a_server_gets_those_that_connect() {
        for delay in 0..12 {
            let mut w = World::new(delay);
            let fd = w.socket(net::SOCK_STREAM);
            assert_eq!(w.option(fd, net::SO_ACCEPTCONN), 0);
            assert_eq!(w.bind(fd, [0; 4], 80), 0);
            assert_eq!(w.bind(fd, [0; 4], 80), error(Errno::EINVAL));
            assert_eq!(w.call(__NR_listen, &[fd, 5]), 0);
            assert_eq!(w.call(__NR_listen, &[fd, 6]), 0);
            assert_eq!(w.option(fd, net::SO_ACCEPTCONN), 1);
            assert_eq!(w.connect(fd, FAR, 80), error(Errno::EISCONN));
            // One that waits in `accept`, and one that is told first.
            w.write(BUFFER, &16u32.to_le_bytes());
            let one = w.call(__NR_accept4, &[fd, AT, BUFFER, raw::O_CLOEXEC.into()]);
            assert_eq!(w.bytes(AT), VISITOR.to_bytes(), "after {delay}");
            assert_eq!(w.poll(fd, raw::POLLIN | raw::POLLOUT), raw::POLLIN);
            let two = w.call(__NR_accept, &[fd, 0, 0]);
            assert_eq!((one, two), (fd as i64 + 1, fd as i64 + 2));
            // It is a connection like others.
            let one = one as u64;
            assert_eq!(w.connect(one, FAR, 80), error(Errno::EISCONN));
            w.write(AT + 32, &16u32.to_le_bytes());
            assert_eq!(w.call(__NR_getpeername, &[one, AT, AT + 32]), 0);
            assert_eq!(w.bytes(AT), VISITOR.to_bytes());
            assert_eq!(w.send(one, b"hello"), 5);
            assert!(w.call(__NR_read, &[one, BUFFER, 5]) > 0);
            // Nobody else comes, and this one does not wait.
            let nonblocking = (raw::O_NONBLOCK | raw::O_RDWR).into();
            let set = raw::F_SETFL.into();
            assert_eq!(w.call(__NR_fcntl, &[fd, set, nonblocking]), 0);
            assert_eq!(w.call(__NR_accept, &[fd, 0, 0]), error(Errno::EAGAIN));
        }
    }

    #[test]
    fn a_server_that_cannot_be_reached_as_it_wants_is_told() {
        let mut w = World::new(0);
        for (port, e) in [(81, Errno::EADDRINUSE), (82, Errno::EACCES)] {
            let fd = w.socket(net::SOCK_STREAM);
            assert_eq!(w.bind(fd, [0; 4], port), 0);
            assert_eq!(w.call(__NR_listen, &[fd, 1]), error(e));
        }
        // One address must not become all of them.
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.bind(fd, FAR, 80), error(Errno::EADDRNOTAVAIL));
        // The port of a connection is not the program's choice.
        assert_eq!(w.bind(fd, [0; 4], 80), 0);
        assert_eq!(w.connect(fd, FAR, 80), error(Errno::EADDRNOTAVAIL));
        // An address that cannot be written: nothing is left behind.
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.call(__NR_listen, &[fd, 1]), 0);
        assert_eq!(w.call(__NR_accept, &[fd, 8, 8]), error(Errno::EFAULT));
        assert_eq!(w.call(__NR_accept, &[fd, 0, 0]), fd as i64 + 1);
    }

    #[test]
    fn a_server_for_this_program_alone() {
        const HERE: [u8; 4] = [127, 0, 0, 1];
        let mut w = World::new(0);
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.bind(fd, HERE, 81), error(Errno::EADDRINUSE));
        assert_eq!(w.bind(fd, HERE, 0), 0);
        assert_eq!(w.bind(fd, HERE, 0), error(Errno::EINVAL));
        // It has its port before others can connect.
        w.write(AT + 32, &16u32.to_le_bytes());
        assert_eq!(w.call(__NR_getsockname, &[fd, AT, AT + 32]), 0);
        let own = Remote {
            address: HERE,
            port: 50_000,
        };
        assert_eq!(w.bytes(AT), own.to_bytes());
        // `Echo` would refuse any port but 0 and 80: the network service knows it already.
        assert_eq!(w.call(__NR_listen, &[fd, 1]), 0);
        assert_eq!(w.call(__NR_accept, &[fd, 0, 0]), fd as i64 + 1);
        // One with a port there can connect.
        let fd = w.socket(net::SOCK_STREAM);
        assert_eq!(w.bind(fd, HERE, 5000), 0);
        assert_eq!(w.connect(fd, HERE, 80), error(Errno::ECONNREFUSED));
        // Datagrams are not built.
        let fd = w.socket(net::SOCK_DGRAM);
        assert_eq!(w.bind(fd, HERE, 0), error(Errno::EADDRNOTAVAIL));
    }

    /// Through a pair of Unix sockets, back to the same program. Returns its new number.
    fn pass(w: &mut World, fd: u64) -> u64 {
        w.write(AT + 64, &[0; 8]);
        assert_eq!(w.call(__NR_socketpair, &[1, 1, 0, AT + 64]), 0);
        let pair = w.bytes::<8>(AT + 64);
        let [here, there] =
            [0, 4].map(|at| u64::from(u32::from_le_bytes(pair[at..at + 4].try_into().unwrap())));
        let message = [0, 0, AT + 0x100, 1, AT + 0x120, 24, 0];
        w.write(AT + 0x80, &message.map(u64::to_le_bytes).concat());
        w.write(AT + 0x100, &[BUFFER, 1].map(u64::to_le_bytes).concat());
        w.write(
            AT + 0x120,
            &[20, 1 << 32 | 1, fd].map(u64::to_le_bytes).concat(),
        );
        assert_eq!(w.call(__NR_sendmsg, &[here, AT + 0x80, 0]), 1);
        w.write(AT + 0x130, &[0; 8]);
        assert_eq!(w.call(__NR_recvmsg, &[there, AT + 0x80, 0]), 1);
        for fd in [here, there] {
            assert_eq!(w.call(__NR_close, &[fd]), 0);
        }
        u32::from_le_bytes(w.bytes(AT + 0x130)).into()
    }

    #[test]
    fn a_socket_goes_to_another_program() {
        let mut w = World::new(0);
        let own = w.socket(net::SOCK_DGRAM);
        let theirs = pass(&mut w, own);
        assert_ne!(own, theirs);
        // What one of them does, the other sees.
        assert_eq!(
            w.call(__NR_write, &[theirs, BUFFER, 1]),
            error(Errno::EDESTADDRREQ)
        );
        assert_eq!(w.connect(own, FAR, 9), 0);
        w.write(BUFFER, b"x");
        assert_eq!(w.call(__NR_write, &[theirs, BUFFER, 1]), 1);
        assert_eq!(w.call(__NR_read, &[theirs, BUFFER, 9]), 1);
        // The socket stays as long as one has it.
        assert_eq!(w.call(__NR_close, &[own]), 0);
        assert_eq!(w.call(__NR_write, &[theirs, BUFFER, 1]), 1);
        assert_eq!(w.call(__NR_close, &[theirs]), 0);

        let own = w.socket(net::SOCK_STREAM);
        let theirs = pass(&mut w, own);
        assert_eq!(w.connect(own, FAR, 80), 0);
        w.write(AT + 32, &16u32.to_le_bytes());
        assert_eq!(w.call(__NR_getpeername, &[theirs, AT, AT + 32]), 0);
        let far = Remote {
            address: FAR,
            port: 80,
        };
        assert_eq!(w.bytes(AT), far.to_bytes());
    }

    #[test]
    fn a_wait_can_have_a_limit() {
        let mut w = World::new(0);
        let fd = w.socket(net::SOCK_DGRAM);
        assert_eq!(w.connect(fd, FAR, 9), 0);
        w.write(AT, &[2u64, 500_000].map(u64::to_le_bytes).concat());
        let level = net::SOL_SOCKET.into();
        let limit = net::SO_RCVTIMEO.into();
        assert_eq!(w.call(__NR_setsockopt, &[fd, level, limit, AT, 16]), 0);
        assert_eq!(w.call(__NR_read, &[fd, BUFFER, 9]), error(Errno::EAGAIN));
        assert_eq!(w.host.time, 2_500_000_000);
    }

    #[test]
    fn what_is_not_there_says_so() {
        let mut w = World::new(0);
        let kinds = [
            (net::AF_INET6, net::SOCK_STREAM, 0, Errno::EAFNOSUPPORT),
            (net::AF_INET, net::SOCK_RAW, 1, Errno::EPERM),
            (net::AF_INET, net::SOCK_DGRAM, 1, Errno::EPROTONOSUPPORT),
        ];
        for (family, kind, protocol, e) in kinds {
            let args = [family, kind, protocol].map(u64::from);
            assert_eq!(w.call(__NR_socket, &args), error(e));
        }
        let fd = w.socket(net::SOCK_STREAM);
        let any = |port| Remote {
            address: [0; 4],
            port,
        };
        w.write(AT, &any(0).to_bytes());
        assert_eq!(w.call(__NR_bind, &[fd, AT, 16]), 0);
        assert_eq!(w.call(__NR_accept, &[fd, 0, 0]), error(Errno::EINVAL));
        let datagrams = w.socket(net::SOCK_DGRAM);
        w.write(AT, &any(80).to_bytes());
        let args = [datagrams, AT, 16];
        assert_eq!(w.call(__NR_bind, &args), error(Errno::EACCES));
        let args = [datagrams, 1];
        assert_eq!(w.call(__NR_listen, &args), error(Errno::EOPNOTSUPP));
        assert_eq!(
            w.call(__NR_getpeername, &[fd, AT, AT + 32]),
            error(Errno::ENOTCONN)
        );
        assert_eq!(w.call(__NR_read, &[fd, AT, 1]), error(Errno::ENOTCONN));
        // Without a network at all.
        w.host.network = None;
        let args = [net::AF_INET, net::SOCK_STREAM, 0].map(u64::from);
        assert_eq!(w.call(__NR_socket, &args), error(Errno::EAFNOSUPPORT));
    }
}
