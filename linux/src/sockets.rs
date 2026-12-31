// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sockets between programs of the same machine, and `eventfd`. A connected socket is two pipes, one in
//! each direction. Programs find each other by a path or an abstract name.

use crate::calls::{Reply, int};
use crate::file_calls::{HERE, created};
use crate::files::{Hold, Object, Open};
use crate::{
    Address, BUS, Connect, Connection, End, Errno, Files, Flow, Host, HostError, Kind, Listener,
    MAX_MESSAGE, Netlink, Passed, Peer, Pipe, Pipes, Process, SOUND_SERVER, Server, Source,
    WINDOW_SERVER,
};
use alloc::sync::Arc;
use alloc::vec::Vec;
use linux_raw_sys::{general as raw, net};

/// Options with a number that programs set to be faster or safer. Without a network they do nothing.
const HARMLESS: [u32; 8] = [
    net::SO_SNDBUF,
    net::SO_RCVBUF,
    net::SO_REUSEADDR,
    net::SO_REUSEPORT,
    net::SO_KEEPALIVE,
    net::SO_PRIORITY,
    net::SO_BROADCAST,
    net::SO_OOBINLINE,
];
/// Room in a socket, as the option tells it.
const BUFFER: u32 = 65_536;
const MSGHDR: usize = 56;
/// `struct cmsghdr`.
const CMSGHDR: usize = 16;
/// The kinds of control data, which are not in `linux-raw-sys`.
const SCM_RIGHTS: u32 = 1;
const SCM_CREDENTIALS: u32 = 2;
/// The user of those that are not known, as Linux tells it.
const NOBODY: u32 = 65_534;
/// The most open files in one message, and the most control data (`net.core.optmem_max`).
const MAX_PASSED: usize = 253;
const MAX_CONTROL: u64 = 20_480;
/// Open files that arrive are closed by `execve`. Not in `linux-raw-sys`.
const MSG_CMSG_CLOEXEC: u32 = 0x4000_0000;

/// The most connections that wait to be accepted, as Linux sets it by default.
const MAX_BACKLOG: u32 = 4096;
/// The part of a socket type that is not flags. Not in `linux-raw-sys`.
pub(crate) const KIND: u32 = 0xF;
/// `sun_path`, which need not end with a zero.
const MAX_NAME: usize = 108;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Socket {
    /// As the program gave it, without the zero at the end of a path. An abstract name starts with a zero.
    pub(crate) name: Arc<[u8]>,
    /// With a name: what holds it, and what programs connect to if this socket listens.
    pub(crate) listener: Option<Listener>,
    pub(crate) connection: Option<Connection>,
    pub(crate) flow: Flow,
    /// The program was told that the other side of its datagrams is gone.
    pub(crate) lost: bool,
    /// Who sends to it is told, once it is connected (`SO_PASSCRED`). Then its pipe knows whether.
    pub(crate) named: bool,
    /// The other side is the library itself, which knows the network interfaces.
    pub(crate) netlink: Option<Netlink>,
}

impl Socket {
    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }

    pub fn listener(&self) -> Option<Listener> {
        self.listener
    }

    pub fn pipe(&self, end: End) -> Option<Pipe> {
        let connection = self.connection.as_ref()?;
        Some(match end {
            End::Read => connection.receive,
            End::Write => connection.send,
        })
    }

    /// What it holds of the host's.
    pub fn holds(&self) -> impl Iterator<Item = Hold> {
        let pipes = self.connection.iter().flat_map(|connection| {
            [
                Hold::End(connection.receive, End::Read),
                Hold::End(connection.send, End::Write),
            ]
        });
        self.listener.map(Hold::Listener).into_iter().chain(pipes)
    }

    fn listens(&self, host: &mut impl Host) -> Option<Listener> {
        self.listener
            .filter(|listener| host.pipes().listener(*listener).listening)
    }
}

fn release(host: &mut impl Host, connection: &Connection) {
    host.pipes().release(connection.receive, End::Read);
    host.pipes().release(connection.send, End::Write);
}

/// The size of control data with this many descriptors, and where the next one goes.
fn control_size(descriptors: usize) -> u64 {
    let numbers = descriptors.saturating_mul(4);
    CMSGHDR.saturating_add(numbers) as u64
}

/// `struct sockaddr_un` for a name.
fn address(name: &[u8]) -> Vec<u8> {
    let mut address = (net::AF_UNIX as u16).to_le_bytes().to_vec();
    address.extend_from_slice(name);
    if name.first().is_some_and(|first| *first != 0) {
        address.push(0);
    }
    address
}

/// Check the kind of a new socket, and return `O_NONBLOCK` and `O_CLOEXEC` if they are set.
fn check_kind(family: u64, kind: u64, protocol: u64) -> Result<(u32, Flow), Errno> {
    let kind = int(kind);
    let options = kind & (raw::O_NONBLOCK | raw::O_CLOEXEC);
    if kind & !(options | KIND) != 0 {
        return Err(Errno::EINVAL);
    }
    if int(family) != net::AF_UNIX {
        return Err(Errno::EAFNOSUPPORT);
    }
    if !matches!(int(protocol), 0 | net::AF_UNIX) {
        return Err(Errno::EPROTONOSUPPORT);
    }
    let flow = match kind & KIND {
        net::SOCK_STREAM => Flow::Bytes,
        net::SOCK_SEQPACKET => Flow::Messages,
        net::SOCK_DGRAM => Flow::Datagrams,
        _ => return Err(Errno::ESOCKTNOSUPPORT),
    };
    Ok((options, flow))
}

impl Process {
    pub(crate) fn socket_pair(
        &mut self,
        host: &mut impl Host,
        family: u64,
        kind: u64,
        protocol: u64,
        addr: u64,
    ) -> Reply {
        let (options, flow) = check_kind(family, kind, protocol)?;
        let limit = self.open_files();
        self.files.check_room(2, limit)?;
        let there = host.pipes().create(flow)?;
        let back = match host.pipes().create(flow) {
            Ok(pipe) => pipe,
            Err(e) => {
                host.pipes().release(there, End::Read);
                host.pipes().release(there, End::Write);
                return Err(e.into());
            }
        };
        let pair = [(back, there), (there, back)].map(|(receive, send)| {
            let peer = Peer {
                name: Arc::default(),
                program: self.config.pid,
            };
            let socket = Socket {
                connection: Some(Connection {
                    receive,
                    send,
                    peer,
                }),
                flow,
                ..Socket::default()
            };
            Open::new(
                host,
                Object::Socket(socket),
                raw::O_RDWR | options & raw::O_NONBLOCK,
            )
        });
        self.open_pair(host, pair, limit, options & raw::O_CLOEXEC != 0, addr)
    }

    /// Give two open files the lowest numbers, and write these to `addr`. There is room.
    pub(crate) fn open_pair(
        &mut self,
        host: &mut impl Host,
        pair: [Open; 2],
        limit: usize,
        close_on_exec: bool,
        addr: u64,
    ) -> Reply {
        let mut fds = [0; 2];
        for (slot, open) in fds.iter_mut().zip(pair) {
            *slot = self.files.open(open, limit, close_on_exec)?;
        }
        let numbers = fds.map(|fd| (fd as u32).to_le_bytes()).concat();
        if let Err(e) = self.memory.write(host, addr, &numbers) {
            for fd in fds {
                self.close(host, fd)?;
            }
            return Err(e);
        }
        Ok(0)
    }

    fn socket(&self, fd: u64) -> Result<&Socket, Errno> {
        match &self.files.get(fd)?.object {
            Object::Socket(socket) => Ok(socket),
            _ => Err(Errno::ENOTSOCK),
        }
    }

    fn socket_mut(&mut self, fd: u64) -> Result<&mut Socket, Errno> {
        match &mut self.files.get_mut(fd)?.object {
            Object::Socket(socket) => Ok(socket),
            _ => Err(Errno::ENOTSOCK),
        }
    }

    pub(crate) fn new_socket(
        &mut self,
        host: &mut impl Host,
        family: u64,
        kind: u64,
        protocol: u64,
    ) -> Reply {
        if int(family) == net::AF_INET {
            return self.new_inet(host, kind, protocol);
        }
        if int(family) == net::AF_NETLINK {
            return self.new_link(host, kind, protocol);
        }
        let (options, flow) = check_kind(family, kind, protocol)?;
        let socket = Socket {
            flow,
            ..Socket::default()
        };
        self.open_socket(host, socket, options)
    }

    /// Give a socket the lowest number. If there is none it is released.
    pub(crate) fn open_socket(
        &mut self,
        host: &mut impl Host,
        socket: Socket,
        options: u32,
    ) -> Reply {
        let limit = self.open_files();
        if let Err(e) = self.files.check_room(1, limit) {
            socket.holds().for_each(|hold| hold.release(host));
            return Err(e);
        }
        let flags = raw::O_RDWR | options & raw::O_NONBLOCK;
        let open = Open::new(host, Object::Socket(socket), flags);
        self.files.open(open, limit, options & raw::O_CLOEXEC != 0)
    }

    /// The name in a `struct sockaddr_un`, as [`Socket::name`] has it.
    fn read_address(&self, host: &mut impl Host, addr: u64, len: u64) -> Result<Arc<[u8]>, Errno> {
        let len = int(len) as usize;
        // One with no name at all asks Linux to choose one, which is not supported.
        let mut name = alloc::vec![0; len.saturating_sub(2)];
        if name.is_empty() || name.len() > MAX_NAME {
            return Err(Errno::EINVAL);
        }
        let family: [u8; 2] = self.get(host, addr)?;
        self.memory.read(host, addr.saturating_add(2), &mut name)?;
        if u32::from(u16::from_le_bytes(family)) != net::AF_UNIX {
            return Err(Errno::EINVAL);
        }
        if name.first() != Some(&0)
            && let Some(end) = name.iter().position(|byte| *byte == 0)
        {
            name.truncate(end);
        }
        Ok(name.into())
    }

    pub(crate) fn bind(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        if self.inet(fd).is_some() {
            return self.bind_inet(host, fd, addr, len);
        }
        if self.netlink(fd).is_some() {
            return self.bind_link(host, fd, addr, len);
        }
        let socket = self.socket(fd)?;
        if socket.flow == Flow::Datagrams && socket.connection.is_none() {
            // Datagrams only go between pairs yet.
            return Err(Errno::EOPNOTSUPP);
        }
        let name = self.read_address(host, addr, len)?;
        let socket = self.socket(fd)?;
        let (is_bound, flow) = (socket.listener.is_some(), socket.flow);
        let listener = if let [0, name @ ..] = &*name {
            if is_bound {
                return Err(Errno::EINVAL);
            }
            host.pipes().bind(Address::Name(name.to_vec()), flow)
        } else {
            let found = self.find(host, HERE, &name, false)?;
            if found.node.is_some() {
                return Err(Errno::EADDRINUSE);
            }
            self.may_change(host, &found.folder)?;
            // As on Linux, only after the name was found to be free.
            if is_bound {
                return Err(Errno::EINVAL);
            }
            let permissions = self.new_permissions(0o777);
            let folder = found.folder.node();
            let node = host
                .files()
                .create(folder, &found.name, Kind::Socket, permissions)?;
            let listener = host.pipes().bind(Address::File(node), flow);
            if listener.is_err() {
                host.files().remove(folder, &found.name)?;
            } else {
                created(host, &found, false);
            }
            listener
        };
        let listener = listener.map_err(|e| match e {
            HostError::Exists => Errno::EADDRINUSE,
            e => e.into(),
        })?;
        let socket = self.socket_mut(fd)?;
        socket.name = name;
        socket.listener = Some(listener);
        Ok(0)
    }

    pub(crate) fn listen(&mut self, host: &mut impl Host, fd: u64, backlog: u64) -> Reply {
        if self.inet(fd).is_some() {
            return self.listen_inet(host, fd, backlog);
        }
        let socket = self.socket(fd)?;
        if socket.flow == Flow::Datagrams {
            return Err(Errno::EOPNOTSUPP);
        }
        let Some(listener) = socket.listener.filter(|_| socket.connection.is_none()) else {
            return Err(Errno::EINVAL);
        };
        let peer = self.as_peer(socket);
        // A negative number also means as many as possible.
        host.pipes()
            .listen(listener, int(backlog).min(MAX_BACKLOG), peer);
        Ok(0)
    }

    fn as_peer(&self, socket: &Socket) -> Peer {
        Peer {
            name: socket.name.clone(),
            program: self.config.pid,
        }
    }

    pub(crate) fn connect(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        if self.inet(fd).is_some() {
            return self.connect_inet(host, fd, addr, len);
        }
        if self.netlink(fd).is_some() {
            return self.check_link(host, addr, len);
        }
        self.socket(fd)?;
        let name = self.read_address(host, addr, len)?;
        let address = if let [0, name @ ..] = &*name {
            Address::Name(name.to_vec())
        } else if *name == *WINDOW_SERVER {
            Address::Server(Server::Windows)
        } else if *name == *BUS {
            Address::Server(Server::Bus)
        } else if *name == *SOUND_SERVER {
            Address::Server(Server::Sound)
        } else {
            let found = self.find(host, HERE, &name, true)?;
            let (node, metadata) = found.node.ok_or(Errno::ENOENT)?;
            self.allowed(&metadata, raw::W_OK)?;
            if metadata.kind != Kind::Socket {
                return Err(Errno::ECONNREFUSED);
            }
            Address::File(node)
        };
        let deadline = self.socket_deadline(host, fd)?;
        let connection = loop {
            // Another thread can have used the socket while this one was waiting.
            let socket = self.socket(fd)?;
            if socket.connection.is_some() {
                return Err(Errno::EISCONN);
            }
            if socket.listens(host).is_some() {
                return Err(Errno::EINVAL);
            }
            let (from, flow) = (self.as_peer(socket), socket.flow);
            match host.pipes().connect(&address, flow, from) {
                Ok(Connect::Done(connection)) => break connection,
                Ok(Connect::Full(listener, seen)) => {
                    let source = Source::ListenerChanged(listener, seen);
                    if !self.wait(host, &[source], deadline)? {
                        return Err(Errno::EAGAIN);
                    }
                }
                Err(HostError::NotFound) => return Err(Errno::ECONNREFUSED),
                Err(HostError::NotSupported) => return Err(Errno::EPROTOTYPE),
                Err(e) => return Err(e.into()),
            }
        };
        let socket = self.socket_mut(fd)?;
        let (named, pipe) = (socket.named, connection.receive);
        socket.connection = Some(connection);
        if named {
            host.pipes().name_writers(pipe, true);
        }
        Ok(0)
    }

    /// 0 for a socket that does not wait.
    fn socket_deadline(&self, host: &mut impl Host, fd: u64) -> Result<u64, Errno> {
        let flags = host.files().open_flags(self.files.get(fd)?.shared);
        Ok(if flags & raw::O_NONBLOCK != 0 {
            0
        } else {
            u64::MAX
        })
    }

    pub(crate) fn accept(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        [addr, len]: [u64; 2],
        flags: u64,
    ) -> Reply {
        let options = int(flags);
        if options & !(raw::O_NONBLOCK | raw::O_CLOEXEC) != 0 {
            return Err(Errno::EINVAL);
        }
        if self.inet(fd).is_some() {
            return self.accept_inet(host, fd, [addr, len], options);
        }
        self.socket(fd)?;
        self.files.check_room(1, self.open_files())?;
        let deadline = self.socket_deadline(host, fd)?;
        let (name, flow, connection) = loop {
            let socket = self.socket(fd)?;
            let listener = socket.listens(host).ok_or(Errno::EINVAL)?;
            if let Some(connection) = host.pipes().accept(listener) {
                break (socket.name.clone(), socket.flow, connection);
            }
            let state = host.pipes().listener(listener);
            if state.waiting > 0 || !state.listening {
                // Another program did that just now. The count has it already, so nothing would end a wait.
                continue;
            }
            let source = Source::ListenerChanged(listener, state.changes);
            if !self.wait(host, &[source], deadline)? {
                return Err(Errno::EAGAIN);
            }
        };
        if addr != 0
            && let Err(e) = self.put_address(host, &address(&connection.peer.name), addr, len)
        {
            release(host, &connection);
            return Err(e);
        }
        let socket = Socket {
            name,
            connection: Some(connection),
            flow,
            ..Socket::default()
        };
        self.open_socket(host, socket, options)
    }

    pub(crate) fn shutdown(&mut self, host: &mut impl Host, fd: u64, how: u64) -> Reply {
        if self.inet(fd).is_some() {
            return self.shutdown_inet(host, fd, how);
        }
        if self.netlink(fd).is_some() {
            return Err(Errno::EOPNOTSUPP);
        }
        let how = int(how);
        let socket = self.socket(fd)?;
        if how > net::SHUT_RDWR {
            return Err(Errno::EINVAL);
        }
        let Some(connection) = &socket.connection else {
            if let Some(listener) = socket.listens(host).filter(|_| how != net::SHUT_WR) {
                host.pipes().stop_listening(listener);
            }
            return Ok(0);
        };
        if how != net::SHUT_WR {
            host.pipes().shut(connection.receive, End::Read);
        }
        if how != net::SHUT_RD {
            host.pipes().shut(connection.send, End::Write);
        }
        Ok(0)
    }

    /// Also `send`. The other side is fixed, so an address is an error.
    pub(crate) fn sendto(
        &mut self,
        host: &mut impl Host,
        [fd, addr, len, flags]: [u64; 4],
        [to, to_len]: [u64; 2],
    ) -> Reply {
        if self.inet(fd).is_some() {
            self.set_message_flags(flags)?;
            return self.sendto_inet(host, [fd, addr, len], [to, to_len]);
        }
        if self.netlink(fd).is_some() {
            self.set_message_flags(flags)?;
            if to != 0 {
                self.check_link(host, to, to_len)?;
            }
            return self.ask_link(host, fd, &[[addr, len]]);
        }
        let connected = self.socket(fd)?.connection.is_some();
        match (connected, to) {
            (true, 1..) => return Err(Errno::EISCONN),
            (false, 1..) => return Err(Errno::EOPNOTSUPP),
            (true, 0) => {}
            (false, 0) => return Err(Errno::ENOTCONN),
        }
        self.set_message_flags(flags)?;
        self.write(host, fd, addr, len)
    }

    /// `MSG_*` for the call that is being made.
    pub(crate) fn set_message_flags(&mut self, flags: u64) -> Result<(), Errno> {
        let flags = int(flags);
        let known = net::MSG_DONTWAIT
            | net::MSG_NOSIGNAL
            | net::MSG_MORE
            | net::MSG_EOR
            | net::MSG_WAITALL
            | net::MSG_PEEK
            | net::MSG_TRUNC
            | MSG_CMSG_CLOEXEC;
        if flags & !known != 0 {
            return Err(Errno::EOPNOTSUPP);
        }
        let call = self.call();
        call.now = flags & net::MSG_DONTWAIT != 0;
        call.quiet = flags & net::MSG_NOSIGNAL != 0;
        call.all = flags & net::MSG_WAITALL != 0;
        call.peek = flags & net::MSG_PEEK != 0;
        call.whole = flags & net::MSG_TRUNC != 0;
        Ok(())
    }

    /// Also `recv`. The other side has no address.
    pub(crate) fn recvfrom(
        &mut self,
        host: &mut impl Host,
        [fd, addr, len, flags]: [u64; 4],
        [from, from_len]: [u64; 2],
    ) -> Reply {
        if self.inet(fd).is_some() {
            self.set_message_flags(flags)?;
            return self.recvfrom_inet(host, [fd, addr, len, flags], [from, from_len]);
        }
        let socket = self.socket(fd)?;
        let has_messages = socket.flow != Flow::Bytes;
        if !has_messages && socket.connection.is_none() {
            return Err(Errno::EINVAL);
        }
        self.set_message_flags(flags)?;
        let n = if has_messages {
            self.receive_message(host, fd, &[[addr, len]])?
        } else {
            self.read(host, fd, addr, len)?
        };
        if from != 0 && self.netlink(fd).is_some() {
            let room = u32::from_le_bytes(self.get(host, from_len)?);
            let size = self.link_source(host, from, room)?;
            self.memory.write(host, from_len, &size.to_le_bytes())?;
        } else if from != 0 {
            self.put_optional(host, from_len, &[0; 4])?;
        }
        Ok(n)
    }

    /// Whether `fd` is a socket that keeps messages apart.
    pub(crate) fn has_messages(&self, fd: u64) -> bool {
        self.socket(fd)
            .is_ok_and(|socket| socket.flow != Flow::Bytes)
    }

    /// One message from all `parts` together, with the open files of the call.
    pub(crate) fn send_message(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        parts: &[[u64; 2]],
    ) -> Reply {
        if self.netlink(fd).is_some() {
            return self.ask_link(host, fd, parts);
        }
        let deadline = self.message_deadline(host, fd)?;
        let len = parts
            .iter()
            .fold(0u64, |sum, [_, len]| sum.saturating_add(*len));
        if self.socket(fd)?.connection.is_none() {
            return Err(Errno::ENOTCONN);
        }
        if len > MAX_MESSAGE as u64 {
            return Err(Errno::EMSGSIZE);
        }
        let mut data = alloc::vec![0; len as usize];
        let mut rest = data.as_mut_slice();
        for [addr, len] in parts {
            let (part, more) = core::mem::take(&mut rest)
                .split_at_mut_checked(*len as usize)
                .ok_or(Errno::EINVAL)?;
            self.memory.read(host, *addr, part)?;
            rest = more;
        }
        loop {
            // Another thread can have used the socket while this one was waiting.
            let socket = self.socket(fd)?;
            let connection = socket.connection.as_ref().filter(|_| !socket.lost);
            let pipe = connection.ok_or(Errno::ENOTCONN)?.send;
            match host.pipes().write(pipe, &data, &mut self.call().passed) {
                Ok(Some(_)) => return Ok(len),
                Ok(None) => {}
                Err(HostError::NotFound) if self.socket(fd)?.flow == Flow::Datagrams => {
                    self.socket_mut(fd)?.lost = true;
                    return Err(Errno::ECONNREFUSED);
                }
                // Without a signal, which only streams send.
                Err(HostError::NotFound | HostError::Broken) => return Err(Errno::EPIPE),
                Err(e) => return Err(e.into()),
            }
            let state = host.pipes().look_at(pipe, End::Write);
            if state.room >= data.len().max(1) || !state.readers {
                continue;
            }
            let source = Source::PipeChanged(pipe, End::Write, state.writer_changes);
            if !self.wait(host, &[source], deadline)? {
                return Err(Errno::EAGAIN);
            }
        }
    }

    /// One message to all `parts` in turn. What does not fit is lost.
    pub(crate) fn receive_message(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        parts: &[[u64; 2]],
    ) -> Reply {
        let deadline = self.message_deadline(host, fd)?;
        let len = parts
            .iter()
            .fold(0u64, |sum, [_, len]| sum.saturating_add(*len));
        let mut data = alloc::vec![0; len.min(MAX_MESSAGE as u64) as usize];
        let (came, whole) = loop {
            let socket = self.socket(fd)?;
            let connection = socket.connection.as_ref().ok_or(Errno::ENOTCONN)?;
            let (pipe, ends) = (connection.receive, socket.flow != Flow::Datagrams);
            if !self.call().peek
                && let Some(received) = host.pipes().read(pipe, &mut data)?
                && !received.end
            {
                let call = self.call();
                (call.passed, call.from) = (received.passed, received.from);
                call.named = Some(received.named);
                break (received.bytes, received.bytes.saturating_add(received.rest));
            }
            let state = host.pipes().look_at(pipe, End::Read);
            if let Some(next) = state.next {
                if self.call().peek {
                    break (host.pipes().peek(pipe, &mut data), next);
                }
                // It came just now.
                continue;
            }
            if !state.readers || ends && !state.writers {
                self.call().end = true;
                break (0, 0);
            }
            let source = Source::PipeChanged(pipe, End::Read, state.reader_changes);
            if !self.wait(host, &[source], deadline)? {
                return Err(Errno::EAGAIN);
            }
        };
        let mut rest = data.get(..came).unwrap_or_default();
        for [addr, len] in parts {
            let part = rest.len().min(usize::try_from(*len).unwrap_or(usize::MAX));
            let (part, more) = rest.split_at_checked(part).unwrap_or_default();
            self.memory.write(host, *addr, part)?;
            rest = more;
        }
        let call = self.call();
        call.cut = came < whole;
        Ok(if call.whole { whole } else { came } as u64)
    }

    fn message_deadline(&mut self, host: &mut impl Host, fd: u64) -> Result<u64, Errno> {
        let deadline = self.socket_deadline(host, fd)?;
        Ok(if self.call().now { 0 } else { deadline })
    }

    /// The parts of a `struct msghdr`: the name, the vectors and how many, the control data and its size.
    fn message(&self, host: &mut impl Host, addr: u64) -> Result<[u64; 5], Errno> {
        let [name, _, vectors, count, control, size, _] =
            crate::layout::words(&self.get::<MSGHDR>(host, addr)?).ok_or(Errno::EFAULT)?;
        Ok([name, vectors, count, control, size])
    }

    pub(crate) fn sendmsg(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        message: u64,
        flags: u64,
    ) -> Reply {
        if self.inet(fd).is_some() {
            self.set_message_flags(flags)?;
            return self.sendmsg_inet(host, fd, message);
        }
        let connected = self.socket(fd)?.connection.is_some();
        let [name, vectors, count, control, size] = self.message(host, message)?;
        if self.netlink(fd).is_some() {
            if name != 0 {
                let size = u32::from_le_bytes(self.get(host, message.saturating_add(8))?);
                self.check_link(host, name, size.into())?;
            }
            self.set_message_flags(flags)?;
            return self.writev(host, [fd, vectors, count]);
        }
        if !connected {
            return Err(if name == 0 {
                Errno::ENOTCONN
            } else {
                Errno::EOPNOTSUPP
            });
        }
        if name != 0 {
            return Err(Errno::EISCONN);
        }
        self.set_message_flags(flags)?;
        // The open files go with the first byte. A repeated call may have sent that already.
        if self.call().done == 0 {
            self.read_control(host, control, size)?;
        }
        self.writev(host, [fd, vectors, count])
    }

    pub(crate) fn recvmsg(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        message: u64,
        flags: u64,
    ) -> Reply {
        if self.inet(fd).is_some() {
            self.set_message_flags(flags)?;
            return self.recvmsg_inet(host, fd, message, flags);
        }
        self.socket(fd)?;
        let [name, vectors, count, control, room] = self.message(host, message)?;
        self.set_message_flags(flags)?;
        let n = if self.has_messages(fd) {
            let parts = self.vectors(host, vectors, count)?;
            self.receive_message(host, fd, &parts)?
        } else if self.call().peek && count > 1 {
            return Err(Errno::EOPNOTSUPP);
        } else {
            self.vectored(host, fd, vectors, count, Self::read)?
        };
        let close_on_exec = int(flags) & MSG_CMSG_CLOEXEC != 0;
        let (used, cut) = self.write_control(host, fd, control, room, close_on_exec)?;
        let told = if cut { net::MSG_CTRUNC } else { 0 }
            | if self.call().cut { net::MSG_TRUNC } else { 0 }
            | int(flags) & MSG_CMSG_CLOEXEC;
        // Others have no name.
        let name_size = if name != 0 && self.netlink(fd).is_some() {
            let room = u32::from_le_bytes(self.get(host, message.saturating_add(8))?);
            self.link_source(host, name, room)?
        } else {
            0
        };
        for (field, value, size) in [
            (8, name_size.into(), 4),
            (40, used, 8),
            (48, told.into(), 4),
        ] {
            let at = message.saturating_add(field);
            let value = u64::to_le_bytes(value);
            self.memory
                .write(host, at, value.get(..size).unwrap_or_default())?;
        }
        Ok(n)
    }

    /// Take the open files from a message's control data, held for the program that gets them.
    fn read_control(&mut self, host: &mut impl Host, addr: u64, size: u64) -> Result<(), Errno> {
        if size > MAX_CONTROL {
            return Err(Errno::ENOBUFS);
        }
        let mut control = alloc::vec![0; size as usize];
        self.memory.read(host, addr, &mut control)?;
        let mut rest = control.as_slice();
        let mut fds: Vec<u64> = Vec::new();
        while let Some((head, _)) = rest.split_first_chunk::<CMSGHDR>() {
            let [len, kind] = crate::layout::words(head).ok_or(Errno::EINVAL)?;
            let data = usize::try_from(len)
                .ok()
                .and_then(|len| rest.get(CMSGHDR..len))
                .ok_or(Errno::EINVAL)?;
            let numbers = data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|n| u32::from_le_bytes(*n));
            match (kind as u32, (kind >> 32) as u32) {
                (net::SOL_SOCKET, SCM_RIGHTS) => fds.extend(numbers.map(u64::from)),
                (net::SOL_SOCKET, SCM_CREDENTIALS) => {
                    let user = self.config.user;
                    if data.len() != 12 {
                        return Err(Errno::EINVAL);
                    }
                    // A program can only tell the truth about itself.
                    if !numbers.eq([self.shown(self.config.pid), user, user]) {
                        return Err(Errno::EPERM);
                    }
                }
                (net::SOL_SOCKET, _) => return Err(Errno::EINVAL),
                _ => {}
            }
            let next = CMSGHDR.saturating_add(data.len()).next_multiple_of(8);
            rest = rest.get(next..).unwrap_or_default();
        }
        if fds.len() > MAX_PASSED {
            return Err(Errno::EINVAL);
        }
        let opens = fds.into_iter().map(|fd| self.files.get(fd));
        let opens = opens.collect::<Result<Vec<_>, _>>()?;
        // What an epoll watches are numbers of this program.
        if opens
            .iter()
            .any(|open| matches!(open.object, Object::Epoll(_)))
        {
            return Err(Errno::EOPNOTSUPP);
        }
        let sockets = opens.iter().filter_map(|open| match &open.object {
            Object::Inet(inet) => Some(inet.socket),
            _ => None,
        });
        let sockets: Vec<_> = sockets.collect();
        let mut passed = Vec::new();
        let mut result = Ok(());
        for open in opens {
            match open.pass(host) {
                Ok(open) => passed.push(open),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        self.files.inet_sockets_mut().for_each(|inet| {
            inet.is_shared |= sockets.contains(&inet.socket);
        });
        // If not all could go, the call gives them back when it ends.
        self.call().passed = passed;
        result
    }

    /// Write who sent a message as control data, if the program wants to know, and then the open files that came
    /// with it. Returns how much of the room that took, and whether something found no place.
    fn write_control(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        room: u64,
        close_on_exec: bool,
    ) -> Result<(u64, bool), Errno> {
        let (from, end, user) = (self.call().from, self.call().end, self.config.user);
        // As Linux: the end of messages says nothing, and that of bytes only zeros.
        let named = match self.call().named {
            Some(named) => named,
            None => self.names_writers(host, fd)?,
        };
        let named = named && !(end && self.has_messages(fd));
        let (used, cut) = if named {
            let who = match from {
                Some(program) => [program, user, user],
                None if end => [0; 3],
                None => [0, NOBODY, NOBODY],
            };
            let who = who.map(u32::to_le_bytes).concat();
            self.put_control(host, addr, room, SCM_CREDENTIALS, &who)?
        } else {
            (0, false)
        };
        let addr = addr.saturating_add(used);
        let room = room.saturating_sub(used);
        let (files, files_cut) = self.write_files(host, addr, room, close_on_exec)?;
        Ok((used.saturating_add(files), cut || files_cut))
    }

    /// One piece of control data, or what fits of it. Returns as [`Self::write_control`].
    fn put_control(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        room: u64,
        kind: u32,
        data: &[u8],
    ) -> Result<(u64, bool), Errno> {
        if room < CMSGHDR as u64 {
            return Ok((0, true));
        }
        let len = (CMSGHDR.saturating_add(data.len()) as u64).min(room);
        let kind = u64::from(kind) << 32 | u64::from(net::SOL_SOCKET);
        let mut control = [len, kind].map(u64::to_le_bytes).concat();
        control.extend_from_slice(data);
        let whole = control.len() as u64 == len;
        let control = control.get(..len as usize).unwrap_or_default();
        self.memory.write(host, addr, control)?;
        Ok((len.next_multiple_of(8).min(room), !whole))
    }

    /// Whether the program asked who sends to the socket.
    fn names_writers(&self, host: &mut impl Host, fd: u64) -> Result<bool, Errno> {
        let socket = self.socket(fd)?;
        Ok(match &socket.connection {
            Some(connection) => host.pipes().state(connection.receive).named,
            None => socket.named,
        })
    }

    /// Give the open files that came with a message numbers in this program, and write these as control data.
    /// Returns how much of the room that took, and whether some files found no place.
    fn write_files(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        room: u64,
        close_on_exec: bool,
    ) -> Result<(u64, bool), Errno> {
        let came = self.call().passed.len();
        if came == 0 {
            return Ok((0, false));
        }
        let limit = self.open_files();
        let fits = (room.saturating_sub(CMSGHDR as u64) / 4).min(came as u64) as usize;
        let mut control = Vec::new();
        for i in 0..fits {
            if self.files.check_room(1, limit).is_err() {
                break;
            }
            let Passed(mut open) = self.call().passed.remove(0);
            if open.received(host).is_err() {
                // As one that has no room.
                open.release(host);
                break;
            }
            let fd = self.files.open(open, limit, close_on_exec)?;
            let at = addr.saturating_add(control_size(i));
            if let Err(e) = self.memory.write(host, at, &(fd as u32).to_le_bytes()) {
                self.close(host, fd)?;
                return Err(e);
            }
            control.push(fd);
        }
        if control.is_empty() {
            return Ok((0, true));
        }
        let len = control_size(control.len());
        let kind = u64::from(SCM_RIGHTS) << 32 | u64::from(net::SOL_SOCKET);
        let head = [len, kind].map(u64::to_le_bytes).concat();
        self.memory.write(host, addr, &head)?;
        let used = len.next_multiple_of(8).min(room);
        Ok((used, control.len() < came))
    }

    /// Give back the open files that a call has not sent, or not given to the program.
    pub(crate) fn release_passed(&mut self, host: &mut impl Host) {
        let Some(call) = self.thread.call.as_mut() else {
            return;
        };
        for Passed(open) in core::mem::take(&mut call.passed) {
            open.release(host);
        }
    }

    pub(crate) fn socket_name(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        if let Some(inet) = self.inet(fd) {
            return self.inet_name(host, &inet, [addr, len], false);
        }
        if let Some((link, _)) = self.netlink(fd) {
            return self.put_address(host, &self.link_name(link, false), addr, len);
        }
        let name = address(&self.socket(fd)?.name);
        self.put_address(host, &name, addr, len)
    }

    pub(crate) fn peer_name(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        if let Some(inet) = self.inet(fd) {
            return self.inet_name(host, &inet, [addr, len], true);
        }
        if let Some((link, _)) = self.netlink(fd) {
            return self.put_address(host, &self.link_name(link, true), addr, len);
        }
        let connection = self.socket(fd)?.connection.as_ref();
        let name = address(&connection.ok_or(Errno::ENOTCONN)?.peer.name);
        self.put_address(host, &name, addr, len)
    }

    /// Write an address to `addr`, as much as the number at `len` allows, and its whole size to `len`.
    fn put_address(&mut self, host: &mut impl Host, address: &[u8], addr: u64, len: u64) -> Reply {
        let room = u32::from_le_bytes(self.get(host, len)?);
        if i32::try_from(room).is_err() {
            return Err(Errno::EINVAL);
        }
        let part = address.get(..address.len().min(room as usize));
        self.memory.write(host, addr, part.unwrap_or_default())?;
        self.memory
            .write(host, len, &(address.len() as u32).to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn getsockopt(
        &mut self,
        host: &mut impl Host,
        [fd, level, option]: [u64; 3],
        addr: u64,
        len: u64,
    ) -> Reply {
        if self.inet(fd).is_some() {
            return self.getsockopt_inet(host, [fd, level, option], addr, len);
        }
        let socket = self.socket(fd)?.clone();
        let room = u32::from_le_bytes(self.get(host, len)?);
        if i32::try_from(room).is_err() {
            return Err(Errno::EINVAL);
        }
        if int(level) != net::SOL_SOCKET {
            return Err(Errno::EOPNOTSUPP);
        }
        let number = |n: u32| n.to_le_bytes().to_vec();
        let value: Vec<u8> = match int(option) {
            net::SO_TYPE if socket.netlink.is_some_and(|link| link.raw) => number(net::SOCK_RAW),
            net::SO_TYPE => number(match socket.flow {
                Flow::Bytes => net::SOCK_STREAM,
                Flow::Messages => net::SOCK_SEQPACKET,
                Flow::Datagrams => net::SOCK_DGRAM,
            }),
            net::SO_DOMAIN if socket.netlink.is_some() => number(net::AF_NETLINK),
            net::SO_DOMAIN => number(net::AF_UNIX),
            net::SO_PEERCRED => {
                let user = self.config.user;
                let who = match &socket.connection {
                    Some(connection) => [self.shown(connection.peer.program), user, user],
                    None => [0, u32::MAX, u32::MAX],
                };
                who.map(u32::to_le_bytes).concat()
            }
            net::SO_PASSCRED => number(self.names_writers(host, fd)?.into()),
            net::SO_SNDBUF | net::SO_RCVBUF => number(BUFFER),
            net::SO_ACCEPTCONN => number(socket.listens(host).is_some().into()),
            net::SO_ERROR | net::SO_PROTOCOL => number(0),
            option if HARMLESS.contains(&option) => number(0),
            _ => return Err(Errno::ENOPROTOOPT),
        };
        let size = value.len().min(room as usize);
        self.memory
            .write(host, addr, value.get(..size).unwrap_or_default())?;
        self.memory.write(host, len, &(size as u32).to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn setsockopt(
        &mut self,
        host: &mut impl Host,
        [fd, level, option]: [u64; 3],
        addr: u64,
        len: u64,
    ) -> Reply {
        if self.inet(fd).is_some() {
            return self.setsockopt_inet(host, [fd, level, option], addr, len);
        }
        let which = [int(level), int(option)];
        if let Some(reply) = self.link_option(host, fd, which, addr, len) {
            return reply;
        }
        self.socket(fd)?;
        if int(level) != net::SOL_SOCKET {
            return Err(Errno::EOPNOTSUPP);
        }
        if int(len) < 4 {
            return Err(Errno::EINVAL);
        }
        let value = u32::from_le_bytes(self.get(host, addr)?);
        match int(option) {
            net::SO_PASSCRED => {
                let socket = self.socket_mut(fd)?;
                socket.named = value != 0;
                if let Some(connection) = &socket.connection {
                    let pipe = connection.receive;
                    host.pipes().name_writers(pipe, value != 0);
                }
                Ok(0)
            }
            option if HARMLESS.contains(&option) => Ok(0),
            _ => Err(Errno::ENOPROTOOPT),
        }
    }

    pub(crate) fn eventfd(&mut self, host: &mut impl Host, value: u64, flags: u64) -> Reply {
        let flags = int(flags);
        if flags & !(raw::EFD_SEMAPHORE | raw::EFD_CLOEXEC | raw::EFD_NONBLOCK) != 0 {
            return Err(Errno::EINVAL);
        }
        let limit = self.open_files();
        self.files.check_room(1, limit)?;
        let object = Object::Counter {
            counter: host.pipes().create_counter(int(value).into())?,
            one_by_one: flags & raw::EFD_SEMAPHORE != 0,
        };
        let open = Open::new(host, object, raw::O_RDWR | flags & raw::EFD_NONBLOCK);
        self.files.open(open, limit, flags & raw::EFD_CLOEXEC != 0)
    }

    /// Take the value of an `eventfd`, or one of it.
    pub(crate) fn read_counter(
        &mut self,
        host: &mut impl Host,
        counter: u64,
        one: bool,
        flags: u32,
        [addr, len]: [u64; 2],
    ) -> Reply {
        if len < 8 {
            return Err(Errno::EINVAL);
        }
        let value = loop {
            if let Some(value) = host.pipes().take(counter, one) {
                break value;
            }
            self.wait_counter(host, counter, flags, |now| now > 0)?;
        };
        self.memory.write(host, addr, &value.to_le_bytes())?;
        Ok(8)
    }

    pub(crate) fn write_counter(
        &mut self,
        host: &mut impl Host,
        counter: u64,
        flags: u32,
        [addr, len]: [u64; 2],
    ) -> Reply {
        if len < 8 {
            return Err(Errno::EINVAL);
        }
        let value = u64::from_le_bytes(self.get(host, addr)?);
        if value == u64::MAX {
            return Err(Errno::EINVAL);
        }
        while !host.pipes().add(counter, value) {
            let has_room = |now: u64| now.checked_add(value).is_some_and(|sum| sum != u64::MAX);
            self.wait_counter(host, counter, flags, has_room)?;
        }
        Ok(8)
    }

    /// Wait for a change, if the value is not already one to go on with.
    fn wait_counter(
        &mut self,
        host: &mut impl Host,
        counter: u64,
        flags: u32,
        goes_on: impl Fn(u64) -> bool,
    ) -> Result<(), Errno> {
        let state = host.pipes().counter(counter);
        if goes_on(state.value) {
            // Another program changed it just now, and the count has that already.
            return Ok(());
        }
        let deadline = if flags & raw::O_NONBLOCK != 0 {
            0
        } else {
            u64::MAX
        };
        if self.wait(
            host,
            &[Source::CounterChanged(counter, state.changes)],
            deadline,
        )? {
            Ok(())
        } else {
            Err(Errno::EAGAIN)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::file_calls::tests::{DATA, start};
    use crate::host::testing::{Other, TestHost, syscall};
    use crate::ram::PipeTable;
    use crate::{Address, Connect, Flow, Host, Outcome, Peer, Pipes, Process, Registers};
    use linux_raw_sys::general as raw;

    const AT: u64 = DATA + 0xE00;

    fn call(p: &mut Process, host: &mut TestHost, number: u32, args: [u64; 3]) -> u64 {
        let [rdi, rsi, rdx] = args;
        let mut registers = Registers {
            rax: number.into(),
            rdi,
            rsi,
            rdx,
            ..Registers::default()
        };
        assert_eq!(syscall(p, host, &mut registers), Outcome::Continue);
        registers.rax
    }

    /// Whatever moment another program chooses, one that waits for it goes on.
    fn at_any_moment(
        prepare: impl Fn(&mut Process, &mut TestHost),
        other: Other,
        number: u32,
        args: [u64; 3],
        result: u64,
    ) {
        for uses in 0..12 {
            let mut host = TestHost::default();
            let mut p = start(&mut host);
            prepare(&mut p, &mut host);
            host.other = Some((uses, other));
            assert_eq!(
                call(&mut p, &mut host, number, args),
                result,
                "after {uses}"
            );
        }
    }

    #[test]
    fn others_come_at_any_moment() {
        let name = b"\0door";
        let listen = |p: &mut Process, host: &mut TestHost| {
            let address = [&[1, 0], &name[..]].concat();
            host.write_memory(AT, &address).unwrap();
            assert_eq!(call(p, host, raw::__NR_socket, [1, 1, 0]), 3);
            let bind = [3, AT, address.len() as u64];
            assert_eq!(call(p, host, raw::__NR_bind, bind), 0);
            assert_eq!(call(p, host, raw::__NR_listen, [3, 1, 0]), 0);
        };
        let connect = |pipes: &mut PipeTable| {
            let from = Peer {
                name: b""[..].into(),
                program: 2,
            };
            let done = pipes.connect(&Address::Name(b"door".to_vec()), Flow::Bytes, from);
            assert!(matches!(done, Ok(Connect::Done(_))));
        };
        at_any_moment(listen, connect, raw::__NR_accept, [3, 0, 0], 4);

        // The host numbers from 1.
        let counter = |p: &mut Process, host: &mut TestHost| {
            assert_eq!(call(p, host, raw::__NR_eventfd2, [0; 3]), 3);
        };
        let add = |pipes: &mut PipeTable| assert!(pipes.add(1, 5));
        at_any_moment(counter, add, raw::__NR_read, [3, AT, 8], 8);

        let full = |p: &mut Process, host: &mut TestHost| {
            counter(p, host);
            assert!(host.pipes.add(1, u64::MAX - 1));
            host.write_memory(AT, &1u64.to_le_bytes()).unwrap();
        };
        let take = |pipes: &mut PipeTable| assert_eq!(pipes.take(1, false), Some(u64::MAX - 1));
        at_any_moment(full, take, raw::__NR_write, [3, AT, 8], 8);
    }

    /// An epoll that `poll` waits for knows what each file in it waited for before. When that has happened and the file
    /// still has nothing to report, it must not end the next wait.
    #[test]
    fn waiting_for_an_epoll_does_not_end_at_once() {
        let mut host = TestHost::default();
        let mut p = start(&mut host);
        let mut ask = |host: &mut TestHost, number: u32, args: [u64; 4]| {
            let [rdi, rsi, rdx, r10] = args;
            let mut registers = Registers {
                rax: number.into(),
                rdi,
                rsi,
                rdx,
                r10,
                ..Registers::default()
            };
            let thread = p.thread();
            let outcome = p.syscall(host, thread, &mut registers);
            (outcome == Outcome::Continue)
                .then_some(registers.rax)
                .ok_or_else(|| p.can_continue(host, thread))
        };
        assert_eq!(ask(&mut host, raw::__NR_socketpair, [1, 1, 0, AT]), Ok(0));
        assert_eq!(ask(&mut host, raw::__NR_epoll_create1, [0; 4]), Ok(5));
        host.write_memory(AT, &raw::EPOLLIN.to_le_bytes()).unwrap();
        let add = [5, raw::EPOLL_CTL_ADD.into(), 3, AT];
        assert_eq!(ask(&mut host, raw::__NR_epoll_ctl, add), Ok(0));
        assert_eq!(ask(&mut host, raw::__NR_epoll_wait, [5, AT, 1, 0]), Ok(0));
        // The other side takes what came, so there is room again: a change, but nothing to read.
        assert_eq!(ask(&mut host, raw::__NR_write, [3, AT, 1, 0]), Ok(1));
        assert_eq!(ask(&mut host, raw::__NR_read, [4, AT, 1, 0]), Ok(1));
        let poll = [5u32.to_le_bytes(), raw::POLLIN.to_le_bytes()].concat();
        host.write_memory(AT, &poll).unwrap();
        let forever = u64::MAX;
        assert_eq!(
            ask(&mut host, raw::__NR_poll, [AT, 1, forever, 0]),
            Err(false)
        );
    }
}
