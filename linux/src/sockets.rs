// SPDX-License-Identifier: MIT OR Apache-2.0

//! Connected sockets between programs of the same machine, and `eventfd`. A socket is two pipes, one in
//! each direction. There are none with a name or an address yet.

use crate::calls::{Reply, int};
use crate::files::{Object, Open};
use crate::{End, Errno, Host, Pipe, Pipes, Process, Source};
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

/// One end of a connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Socket {
    pub receive: Pipe,
    pub send: Pipe,
    /// The program that made the pair.
    pub creator: u32,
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
        let kind = int(kind);
        let options = raw::O_NONBLOCK | raw::O_CLOEXEC;
        if int(family) != net::AF_UNIX {
            return Err(Errno::EAFNOSUPPORT);
        }
        if !matches!(int(protocol), 0 | net::AF_UNIX) {
            return Err(Errno::EPROTONOSUPPORT);
        }
        // Those that keep messages apart are not supported yet.
        if kind & !options != net::SOCK_STREAM {
            return Err(Errno::ESOCKTNOSUPPORT);
        }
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
        let creator = self.config.pid;
        let flags = raw::O_RDWR | kind & raw::O_NONBLOCK;
        let pair = [(back, there), (there, back)].map(|(receive, send)| {
            let socket = Socket {
                receive,
                send,
                creator,
            };
            Open::new(host, Object::Socket(socket), flags)
        });
        self.open_pair(host, pair, limit, kind & raw::O_CLOEXEC != 0, addr)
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

    fn socket(&self, fd: u64) -> Result<Socket, Errno> {
        match self.files.get(fd)?.object {
            Object::Socket(socket) => Ok(socket),
            _ => Err(Errno::ENOTSOCK),
        }
    }

    /// The calls for sockets that wait for a connection or make one.
    pub(crate) fn unnamed_socket(&self, fd: u64) -> Reply {
        self.socket(fd)?;
        Err(Errno::EINVAL)
    }

    pub(crate) fn shutdown(&mut self, host: &mut impl Host, fd: u64, how: u64) -> Reply {
        let how = int(how);
        let socket = self.socket(fd)?;
        if how > net::SHUT_RDWR {
            return Err(Errno::EINVAL);
        }
        if how != net::SHUT_WR {
            host.pipes().shut(socket.receive, End::Read);
        }
        if how != net::SHUT_RD {
            host.pipes().shut(socket.send, End::Write);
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
        self.socket(fd)?;
        if to != 0 {
            return Err(Errno::EISCONN);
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
        self.socket(fd)?;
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
        self.socket(fd)?;
        let [name, vectors, count, control] = self.message(host, message)?;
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

    /// The address of either side: only the family, as for every pair.
    pub(crate) fn socket_name(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        self.socket(fd)?;
        let room = u32::from_le_bytes(self.get(host, len)?);
        if i32::try_from(room).is_err() {
            return Err(Errno::EINVAL);
        }
        let name = (net::AF_UNIX as u16).to_le_bytes();
        let part = name.get(..name.len().min(room as usize));
        self.memory.write(host, addr, part.unwrap_or_default())?;
        self.memory
            .write(host, len, &(name.len() as u32).to_le_bytes())?;
        Ok(0)
    }

    pub(crate) fn getsockopt(
        &mut self,
        host: &mut impl Host,
        [fd, level, option]: [u64; 3],
        addr: u64,
        len: u64,
    ) -> Reply {
        let socket = self.socket(fd)?;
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
                [socket.creator, user, user].map(u32::to_le_bytes).concat()
            }
            net::SO_SNDBUF | net::SO_RCVBUF => number(BUFFER),
            net::SO_ERROR | net::SO_PROTOCOL | net::SO_ACCEPTCONN => number(0),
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
