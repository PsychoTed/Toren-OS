// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sockets between programs of the same machine, and `eventfd`. A connected socket is two pipes, one in
//! each direction. Programs find each other by a path or an abstract name.

use crate::calls::{Reply, int};
use crate::file_calls::HERE;
use crate::files::{Object, Open};
use crate::{
    Address, Connect, Connection, End, Errno, Files, Host, HostError, Kind, Listener, Peer, Pipe,
    Pipes, Process, Source,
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
/// For descriptors that arrive, of which there are none. Not in `linux-raw-sys`.
const MSG_CMSG_CLOEXEC: u32 = 0x4000_0000;

/// The most connections that wait to be accepted, as Linux sets it by default.
const MAX_BACKLOG: u32 = 4096;
/// The part of a socket type that is not flags. Not in `linux-raw-sys`.
const KIND: u32 = 0xF;
/// `sun_path`, which need not end with a zero.
const MAX_NAME: usize = 108;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Socket {
    /// As the program gave it, without the zero at the end of a path. An abstract name starts with a zero.
    name: Arc<[u8]>,
    /// With a name: what holds it, and what programs connect to if this socket listens.
    listener: Option<Listener>,
    connection: Option<Connection>,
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

    pub fn hold(&self, host: &mut impl Host) {
        if let Some(listener) = self.listener {
            host.pipes().hold_listener(listener);
        }
        if let Some(connection) = &self.connection {
            host.pipes().hold(connection.receive, End::Read);
            host.pipes().hold(connection.send, End::Write);
        }
    }

    pub fn release(&self, host: &mut impl Host) {
        if let Some(listener) = self.listener {
            host.pipes().release_listener(listener);
        }
        if let Some(connection) = &self.connection {
            release(host, connection);
        }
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
fn check_kind(family: u64, kind: u64, protocol: u64) -> Result<u32, Errno> {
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
    // Those that keep messages apart are not supported yet.
    if kind & KIND != net::SOCK_STREAM {
        return Err(Errno::ESOCKTNOSUPPORT);
    }
    Ok(options)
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
        let options = check_kind(family, kind, protocol)?;
        let limit = self.open_files();
        self.files.check_room(2, limit)?;
        let there = host.pipes().create()?;
        let back = match host.pipes().create() {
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
        let options = check_kind(family, kind, protocol)?;
        self.open_socket(host, Socket::default(), options)
    }

    /// Give a socket the lowest number. If there is none it is released.
    fn open_socket(&mut self, host: &mut impl Host, socket: Socket, options: u32) -> Reply {
        let limit = self.open_files();
        if let Err(e) = self.files.check_room(1, limit) {
            socket.release(host);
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
        self.socket(fd)?;
        let name = self.read_address(host, addr, len)?;
        if self.socket(fd)?.listener.is_some() {
            return Err(Errno::EINVAL);
        }
        let listener = if let [0, name @ ..] = &*name {
            host.pipes().bind(Address::Name(name.to_vec()))
        } else {
            let found = self.find(host, HERE, &name, false)?;
            if found.node.is_some() {
                return Err(Errno::EADDRINUSE);
            }
            self.may_change(host, &found.folder)?;
            let permissions = self.new_permissions(0o777);
            let folder = found.folder.node();
            let node = host
                .files()
                .create(folder, &found.name, Kind::Socket, permissions)?;
            let listener = host.pipes().bind(Address::File(node));
            if listener.is_err() {
                host.files().remove(folder, &found.name)?;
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
        let socket = self.socket(fd)?;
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
        self.socket(fd)?;
        let name = self.read_address(host, addr, len)?;
        let address = if let [0, name @ ..] = &*name {
            Address::Name(name.to_vec())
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
            let from = self.as_peer(socket);
            match host.pipes().connect(&address, from) {
                Ok(Connect::Done(connection)) => break connection,
                Ok(Connect::Full(listener, seen)) => {
                    let source = Source::ListenerChanged(listener, seen);
                    if !self.wait(host, &[source], deadline)? {
                        return Err(Errno::EAGAIN);
                    }
                }
                Err(HostError::NotFound) => return Err(Errno::ECONNREFUSED),
                Err(e) => return Err(e.into()),
            }
        };
        self.socket_mut(fd)?.connection = Some(connection);
        Ok(0)
    }

    /// 0 for a socket that does not wait.
    fn socket_deadline(&self, host: &mut impl Host, fd: u64) -> Result<u64, Errno> {
        let flags = host.files().open_state(self.files.get(fd)?.shared).flags;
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
        self.socket(fd)?;
        self.files.check_room(1, self.open_files())?;
        let deadline = self.socket_deadline(host, fd)?;
        let (name, connection) = loop {
            let socket = self.socket(fd)?;
            let listener = socket.listens(host).ok_or(Errno::EINVAL)?;
            if let Some(connection) = host.pipes().accept(listener) {
                break (socket.name.clone(), connection);
            }
            let seen = host.pipes().listener(listener).changes;
            let source = Source::ListenerChanged(listener, seen);
            if !self.wait(host, &[source], deadline)? {
                return Err(Errno::EAGAIN);
            }
        };
        if addr != 0
            && let Err(e) = self.put_address(host, &connection.peer.name, addr, len)
        {
            release(host, &connection);
            return Err(e);
        }
        let socket = Socket {
            name,
            listener: None,
            connection: Some(connection),
        };
        self.open_socket(host, socket, options)
    }

    pub(crate) fn shutdown(&mut self, host: &mut impl Host, fd: u64, how: u64) -> Reply {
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
        to: u64,
    ) -> Reply {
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
    fn set_message_flags(&mut self, flags: u64) -> Result<(), Errno> {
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
        Ok(())
    }

    /// Also `recv`. The other side has no address.
    pub(crate) fn recvfrom(
        &mut self,
        host: &mut impl Host,
        [fd, addr, len, flags]: [u64; 4],
        [from, from_len]: [u64; 2],
    ) -> Reply {
        if self.socket(fd)?.connection.is_none() {
            return Err(Errno::EINVAL);
        }
        self.set_message_flags(flags)?;
        let n = self.read(host, fd, addr, len)?;
        if from != 0 {
            self.put_optional(host, from_len, &[0; 4])?;
        }
        Ok(n)
    }

    /// The parts of a `struct msghdr`: where the vectors are, how many, and the size of the control
    /// data.
    fn message(&self, host: &mut impl Host, addr: u64) -> Result<[u64; 4], Errno> {
        let [name, _, vectors, count, _, control, _] =
            crate::layout::words(&self.get::<MSGHDR>(host, addr)?).ok_or(Errno::EFAULT)?;
        Ok([name, vectors, count, control])
    }

    pub(crate) fn sendmsg(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        message: u64,
        flags: u64,
    ) -> Reply {
        let connected = self.socket(fd)?.connection.is_some();
        let [name, vectors, count, control] = self.message(host, message)?;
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
        // Descriptors cannot be sent to other programs yet.
        if control != 0 {
            return Err(Errno::EOPNOTSUPP);
        }
        self.set_message_flags(flags)?;
        self.vectored(host, fd, vectors, count, Self::write)
    }

    pub(crate) fn recvmsg(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        message: u64,
        flags: u64,
    ) -> Reply {
        self.socket(fd)?;
        let [_, vectors, count, _] = self.message(host, message)?;
        self.set_message_flags(flags)?;
        if self.call().peek && count > 1 {
            return Err(Errno::EOPNOTSUPP);
        }
        let n = self.vectored(host, fd, vectors, count, Self::read)?;
        // No name, no control data, no flags.
        for (field, size) in [(8, 4), (40, 8), (48, 4)] {
            let zero = [0u8; 8];
            let at = message.saturating_add(field);
            self.memory
                .write(host, at, zero.get(..size).unwrap_or_default())?;
        }
        Ok(n)
    }

    pub(crate) fn socket_name(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        let name = self.socket(fd)?.name.clone();
        self.put_address(host, &name, addr, len)
    }

    pub(crate) fn peer_name(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        let connection = self.socket(fd)?.connection.as_ref();
        let name = connection.ok_or(Errno::ENOTCONN)?.peer.name.clone();
        self.put_address(host, &name, addr, len)
    }

    /// Write an address to `addr`, as much as the number at `len` allows, and its whole size to `len`.
    fn put_address(&mut self, host: &mut impl Host, name: &[u8], addr: u64, len: u64) -> Reply {
        let room = u32::from_le_bytes(self.get(host, len)?);
        if i32::try_from(room).is_err() {
            return Err(Errno::EINVAL);
        }
        let address = address(name);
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
            net::SO_TYPE => number(net::SOCK_STREAM),
            net::SO_DOMAIN => number(net::AF_UNIX),
            net::SO_PEERCRED => {
                let user = self.config.user;
                let who = match &socket.connection {
                    Some(connection) => [connection.peer.program, user, user],
                    None => [0, u32::MAX, u32::MAX],
                };
                who.map(u32::to_le_bytes).concat()
            }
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
        self.socket(fd)?;
        if int(level) != net::SOL_SOCKET {
            return Err(Errno::EOPNOTSUPP);
        }
        if int(len) < 4 {
            return Err(Errno::EINVAL);
        }
        self.get::<4>(host, addr)?;
        if HARMLESS.contains(&int(option)) {
            Ok(0)
        } else {
            Err(Errno::ENOPROTOOPT)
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
            self.wait_counter(host, counter, flags)?;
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
            self.wait_counter(host, counter, flags)?;
        }
        Ok(8)
    }

    fn wait_counter(
        &mut self,
        host: &mut impl Host,
        counter: u64,
        flags: u32,
    ) -> Result<(), Errno> {
        let changes = host.pipes().counter(counter).changes;
        let deadline = if flags & raw::O_NONBLOCK != 0 {
            0
        } else {
            u64::MAX
        };
        if self.wait(host, &[Source::CounterChanged(counter, changes)], deadline)? {
            Ok(())
        } else {
            Err(Errno::EAGAIN)
        }
    }
}
