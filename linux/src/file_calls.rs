// SPDX-License-Identifier: MIT OR Apache-2.0

//! System calls about files, folders and descriptors.

use crate::calls::{Reply, int};
use crate::cards;
use crate::files::{CHANGEABLE, Device, Object, Open, drop_locks};
use crate::layout::{self, Stat, bytes, words};
use crate::memory::{CHUNK, check_user};
use crate::netlink::asks_for_interface;
use crate::paths::{Found, Location, allowed, resolve};
use crate::shared::{is_card, is_in_memory};
use crate::system_files::{NOWHERE, is_system};
use crate::threads::Taken;
use crate::watching::{folder_bit, opened};
use crate::{
    Clock, End, Entry, Errno, FileEvent, Files, Flow, Host, HostError, Kind, Later, Metadata, Node,
    OpenFile, OpenState, PairNumber, Pipes, Process, Processes, Side, Source, Spot, Terminal, Work,
    pair_calls,
};
use alloc::vec::Vec;
use core::cell::Cell;
use linux_raw_sys::{general as raw, ioctl};

/// The most one `read` or `write` transfers (Linux: `MAX_RW_COUNT`).
const MAX_TRANSFER: u64 = 0x7FFF_F000;
const MAX_VECTORS: u64 = 1024;
/// "The current folder" as a register argument.
pub(crate) const HERE: u64 = raw::AT_FDCWD as i64 as u64;
const PERMISSIONS: u64 = 0o7777;
const TMPFS_MAGIC: u64 = 0x0102_1994;
/// Flags of `open` that `fcntl(F_GETFL)` shows. The others only matter while opening.
const STATUS_FLAGS: u32 =
    raw::O_ACCMODE | raw::O_APPEND | raw::O_NONBLOCK | raw::O_PATH | raw::O_DIRECTORY;

/// A file the library answers for itself, by its path.
fn device(path: &[u8]) -> Option<Device> {
    match path {
        b"/dev/null" => Some(Device::Null),
        b"/dev/zero" => Some(Device::Zero),
        b"/dev/random" | b"/dev/urandom" => Some(Device::Random),
        _ => None,
    }
}

// close_range(2). Not in `linux-raw-sys`.
const CLOSE_RANGE_UNSHARE: u32 = 2;
const CLOSE_RANGE_CLOEXEC: u32 = 4;

/// The descriptor that a path stands for: opening it opens the same file once more.
fn descriptor(path: &[u8]) -> Option<u64> {
    let number = match path {
        b"/dev/stdin" => b"0",
        b"/dev/stdout" => b"1",
        b"/dev/stderr" => b"2",
        _ => path
            .strip_prefix(b"/dev/fd/")
            .or_else(|| path.strip_prefix(b"/proc/self/fd/"))?,
    };
    // Not `+1`, which Rust would accept.
    let digits = number.iter().all(u8::is_ascii_digit);
    let number = core::str::from_utf8(number).ok().filter(|_| digits)?;
    number.parse::<u32>().ok().map(u64::from)
}

fn kind_bits(kind: Kind) -> u32 {
    match kind {
        Kind::File => raw::S_IFREG,
        Kind::Folder => raw::S_IFDIR,
        Kind::Link => raw::S_IFLNK,
        Kind::Socket => raw::S_IFSOCK,
    }
}

fn directory_type(kind: Kind) -> u8 {
    let kind = match kind {
        Kind::File => raw::DT_REG,
        Kind::Folder => raw::DT_DIR,
        Kind::Link => raw::DT_LNK,
        Kind::Socket => raw::DT_SOCK,
    };
    kind as u8
}

/// What an extended attribute would belong to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attributes {
    /// The file at a path.
    Follow,
    /// The same, or a link itself.
    Link,
    /// An open file.
    Open,
}

impl Process {
    /// [`descriptor`], also when the path has this program's number instead of `self`.
    fn descriptor(&self, path: &[u8]) -> Option<u64> {
        let own = alloc::format!("/proc/{}/fd/", self.config.pid);
        match path.strip_prefix(own.as_bytes()) {
            Some(number) => descriptor(&[b"/dev/fd/", number].concat()),
            None => descriptor(path),
        }
    }

    /// A path argument: at most 4,095 bytes and a zero.
    pub(crate) fn path(&self, host: &mut impl Host, addr: u64) -> Result<Vec<u8>, Errno> {
        let path = self
            .memory
            .read_text(host, addr, u64::from(raw::PATH_MAX))?;
        if path.len() == raw::PATH_MAX as usize {
            return Err(Errno::ENAMETOOLONG);
        }
        Ok(path)
    }

    /// Follow a path from the folder `at` (`AT_FDCWD` for the current one).
    pub(crate) fn find(
        &self,
        host: &mut impl Host,
        at: u64,
        path: &[u8],
        follow: bool,
    ) -> Result<Found, Errno> {
        let start = if path.starts_with(b"/") || int(at) as i32 == raw::AT_FDCWD {
            &self.folder
        } else {
            match &self.files.get(at)?.object {
                Object::Folder(location) => location,
                _ if path.is_empty() => return Err(Errno::ENOENT),
                _ => return Err(Errno::ENOTDIR),
            }
        };
        let found = resolve(host, self.root, start, path, follow, self.config.user)?;
        match found.node {
            Some((node, _)) if !self.has_place(node) => Err(Errno::ENOENT),
            _ => Ok(found),
        }
    }

    /// The path that was found, for what has its place only here. If nothing was found it is the path as the program
    /// gave it, unless it is in another root folder.
    fn absolute(&self, path: &[u8], found: &Result<Found, Errno>) -> Vec<u8> {
        match found {
            Ok(found) => found.path(),
            Err(_) if self.root == NOWHERE => Vec::new(),
            Err(_) => path.into(),
        }
    }

    pub(crate) fn allowed(&self, metadata: &Metadata, wanted: u32) -> Result<(), Errno> {
        allowed(metadata, self.config.user, wanted)
    }

    /// Check that names in this folder may change.
    pub(crate) fn may_change(&self, host: &mut impl Host, folder: &Location) -> Result<(), Errno> {
        if is_system(folder.node()) {
            return Err(Errno::EPERM);
        }
        self.allowed(
            &host.files().metadata(folder.node())?,
            raw::W_OK | raw::X_OK,
        )
    }

    /// The same for a new name. Linux finds nothing in `/proc` that could take one.
    fn may_add(&self, host: &mut impl Host, folder: &Location) -> Result<(), Errno> {
        if is_system(folder.node()) {
            return Err(Errno::ENOENT);
        }
        self.may_change(host, folder)
    }

    pub(crate) fn open(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        flags: u64,
        mode: u64,
    ) -> Reply {
        let flags = int(flags);
        let path = self.path(host, path)?;
        if flags & raw::O_TMPFILE == raw::O_TMPFILE {
            return Err(Errno::EOPNOTSUPP);
        }
        self.files.check_room(1, self.open_files())?;
        let exclusive = flags & (raw::O_CREAT | raw::O_EXCL) == raw::O_CREAT | raw::O_EXCL;
        let follow = flags & raw::O_NOFOLLOW == 0 && !exclusive;
        let found = self.find(host, at, &path, follow);
        let absolute = self.absolute(&path, &found);
        let terminal = self.open_terminal(host, &absolute, flags)?;
        let mut is_new = terminal.is_some();
        let number = self.descriptor(&absolute);
        let place = found.as_ref().ok().and_then(Found::place);
        let place = place.filter(|_| number.is_none());
        let place = place.map(|(folder, name)| (folder, name.into()));
        let file = if let Some(terminal) = terminal {
            terminal
        } else if let Some(device) = device(&absolute) {
            Object::Device(device)
        } else if let Some(fd) = number {
            self.reopen(host, fd, flags)?
        } else {
            match self.open_found(host, found?, flags, mode)? {
                Object::File(node) if is_card(node) && flags & raw::O_PATH == 0 => {
                    is_new = true;
                    let cards = host.cards().ok_or(Errno::ENODEV)?;
                    Object::Card(cards.open_card()?)
                }
                file => file,
            }
        };
        let close_on_exec = flags & raw::O_CLOEXEC != 0;
        if !is_new {
            file.hold(host);
        }
        let opened = opened(&file, place, flags);
        let mut open = Open::with_file(host, file, flags & STATUS_FLAGS, opened);
        open.path = match number.and_then(|fd| self.files.get(fd).ok()) {
            Some(from) => from.path.clone(),
            None => absolute,
        };
        // There is room, as checked above.
        self.files.open(open, self.open_files(), close_on_exec)
    }

    /// What `fd` is, for a new open file.
    fn reopen(&mut self, host: &mut impl Host, fd: u64, flags: u32) -> Result<Object, Errno> {
        let object = self
            .files
            .get(fd)
            .map_err(|_| Errno::ENOENT)?
            .object
            .clone();
        let mode = flags & raw::O_ACCMODE;
        let wanted = match mode {
            raw::O_RDONLY => raw::R_OK,
            raw::O_WRONLY => raw::W_OK,
            _ => raw::R_OK | raw::W_OK,
        };
        if flags & raw::O_PATH != 0 {
            return Ok(object);
        }
        match &object {
            Object::File(node) => {
                let metadata = host.files().metadata(*node)?;
                self.allowed(&metadata, wanted)?;
                if mode != raw::O_RDONLY {
                    self.check_writing(*node)?;
                }
                if flags & raw::O_TRUNC != 0 && mode != raw::O_RDONLY && !is_system(*node) {
                    host.files().set_size(*node, 0)?;
                    self.tell(host, fd, raw::IN_MODIFY);
                }
            }
            Object::Folder(location) => {
                if wanted != raw::R_OK {
                    return Err(Errno::EISDIR);
                }
                let metadata = host.files().metadata(location.node())?;
                self.allowed(&metadata, wanted)?;
            }
            Object::Pipe(pipe, _) => {
                let state = host.pipes().state(*pipe);
                let end = match mode {
                    raw::O_RDONLY if state.readers => End::Read,
                    raw::O_WRONLY if state.writers => End::Write,
                    // Both ends at once, or an end that is gone for good.
                    _ => return Err(Errno::ENXIO),
                };
                // More than it was given, which others may not have expected.
                let has_it = |open: &Open| matches!(open.object, Object::Pipe(p, e) if (p, e) == (*pipe, end));
                if self.root == NOWHERE && !self.files.all().any(has_it) {
                    return Err(Errno::EACCES);
                }
                return Ok(Object::Pipe(*pipe, end));
            }
            // As on Linux, these can only be passed on.
            Object::Socket(_)
            | Object::Inet(_)
            | Object::Counter { .. }
            | Object::Timer { .. }
            | Object::Epoll(_)
            | Object::Watcher(_)
            | Object::Card(_)
            | Object::Fence(_)
            | Object::Pair(_, Side::Screen) => {
                return Err(Errno::ENXIO);
            }
            Object::Console { .. } | Object::Device(_) | Object::Pair(..) => {}
        }
        Ok(object)
    }

    fn open_found(
        &mut self,
        host: &mut impl Host,
        found: Found,
        flags: u32,
        mode: u64,
    ) -> Result<Object, Errno> {
        let has = |flag: u32| flags & flag == flag;
        let writes = matches!(flags & raw::O_ACCMODE, raw::O_WRONLY | raw::O_RDWR);
        let Some((node, metadata)) = found.node else {
            if !has(raw::O_CREAT) {
                return Err(Errno::ENOENT);
            }
            if found.must_be_folder {
                return Err(Errno::EISDIR);
            }
            self.may_add(host, &found.folder)?;
            let permissions = self.new_permissions(mode);
            let folder = found.folder.node();
            let file = host
                .files()
                .create(folder, &found.name, Kind::File, permissions)?;
            created(host, &found, false);
            return Ok(Object::File(file));
        };
        if has(raw::O_CREAT | raw::O_EXCL) {
            return Err(Errno::EEXIST);
        }
        if metadata.kind == Kind::Link {
            // Only with O_NOFOLLOW. O_PATH would open the link itself, which is not supported.
            return Err(Errno::ELOOP);
        }
        if metadata.kind == Kind::Folder {
            if !has(raw::O_PATH) {
                if writes || has(raw::O_CREAT) {
                    return Err(Errno::EISDIR);
                }
                self.allowed(&metadata, raw::R_OK)?;
            }
            return found.into_folder().map(Object::Folder);
        }
        if has(raw::O_DIRECTORY) {
            return Err(Errno::ENOTDIR);
        }
        if !has(raw::O_PATH) {
            let wanted = match flags & raw::O_ACCMODE {
                raw::O_RDONLY => raw::R_OK,
                raw::O_WRONLY => raw::W_OK,
                _ => raw::R_OK | raw::W_OK,
            };
            self.allowed(&metadata, wanted)?;
            if metadata.kind == Kind::Socket {
                return Err(Errno::ENXIO);
            }
            if writes {
                self.check_writing(node)?;
            }
            if has(raw::O_TRUNC) && writes && !is_system(node) {
                host.files().set_size(node, 0)?;
                changed(host, node, &found, raw::IN_MODIFY);
            }
        }
        Ok(Object::File(node))
    }

    /// Permissions for a new file: what the program asks for without its `umask`.
    pub(crate) fn new_permissions(&self, mode: u64) -> u16 {
        (mode & PERMISSIONS) as u16 & !self.umask
    }

    pub(crate) fn close(&mut self, host: &mut impl Host, fd: u64) -> Reply {
        let locked = self.files.file(fd);
        let closed = self.files.close(fd)?;
        if let Some(file) = locked {
            drop_locks(host, file);
        }
        release(host, closed);
        Ok(0)
    }

    pub(crate) fn close_range(
        &mut self,
        host: &mut impl Host,
        first: u64,
        last: u64,
        flags: u64,
    ) -> Reply {
        let (first, last, flags) = (int(first), int(last), int(flags));
        // There is no other thread to stop sharing the descriptors with.
        if first > last || flags & !(CLOSE_RANGE_UNSHARE | CLOSE_RANGE_CLOEXEC) != 0 {
            return Err(Errno::EINVAL);
        }
        let end = self.files.end().min(u64::from(last).saturating_add(1));
        for fd in u64::from(first)..end {
            // Most of them are not open.
            let _ = if flags & CLOSE_RANGE_CLOEXEC != 0 {
                self.files.set_close_on_exec(fd, true).map(|()| 0)
            } else {
                self.close(host, fd)
            };
        }
        Ok(0)
    }

    pub(crate) fn pipe(&mut self, host: &mut impl Host, addr: u64, flags: u64) -> Reply {
        let flags = int(flags);
        // O_DIRECT, which keeps every write apart, is not supported.
        if flags & !(raw::O_CLOEXEC | raw::O_NONBLOCK) != 0 {
            return Err(Errno::EINVAL);
        }
        let close_on_exec = flags & raw::O_CLOEXEC != 0;
        let limit = self.open_files();
        self.files.check_room(2, limit)?;
        let pipe = host.pipes().create(Flow::Bytes)?;
        let status = flags & raw::O_NONBLOCK;
        let read = Open::new(host, Object::Pipe(pipe, End::Read), raw::O_RDONLY | status);
        let write = Open::new(host, Object::Pipe(pipe, End::Write), raw::O_WRONLY | status);
        self.open_pair(host, [read, write], limit, close_on_exec, addr)
    }

    /// The flags of a file that is about to be used. Those of a pipe matter only when there is nothing in it, or no room,
    /// and are asked for then: [`Process::patience`].
    fn flags_of(host: &mut impl Host, file: &Object, shared: OpenFile, end: End) -> Option<u32> {
        let is_pipe = file.pipe(end).is_some();
        (!is_pipe).then(|| host.files().open_flags(shared))
    }

    /// Until when a file with these flags is waited for.
    fn patience(host: &mut impl Host, flags: Option<u32>, at: At) -> u64 {
        let flags = flags.unwrap_or_else(|| match at {
            At::Next(open) => host.files().open_flags(open),
            At::Offset(_) => 0,
        });
        if flags & raw::O_NONBLOCK != 0 {
            0
        } else {
            u64::MAX
        }
    }

    /// Let the host do a step while other threads go on. `None`: it has to be done now.
    fn later<'a>(
        &mut self,
        host: &mut impl Host,
        work: impl FnOnce(Spot) -> Work<'a>,
        at: At,
    ) -> Result<Option<usize>, Errno> {
        if !self.call().may_be_later {
            return Ok(None);
        }
        let spot = match at {
            At::Next(open) => Spot::Next(open),
            At::Offset(offset) => Spot::At(offset),
        };
        match host.later(work(spot)) {
            Later::Now => Ok(None),
            Later::Soon => Err(self.soon()),
            Later::Done(n) => Ok(Some(n?)),
        }
    }

    /// Read once. Waits for the first byte from the console or a pipe, unless `flags` has
    /// `O_NONBLOCK`.
    fn read_some(
        &mut self,
        host: &mut impl Host,
        file: &Object,
        flags: Option<u32>,
        at: At,
        buf: &mut [u8],
    ) -> Result<usize, Errno> {
        // `readv` returns what it has.
        let call = self.call();
        let at_once = call.now || (call.done != 0 && !call.all);
        if let Some(pipe) = file.pipe(End::Read) {
            return loop {
                if self.call().peek {
                    let n = host.pipes().peek(pipe, buf);
                    if n != 0 {
                        break Ok(n);
                    }
                }
                // Never past the end of a message that brought open files.
                let room = self.call().rest.unwrap_or(buf.len()).min(buf.len());
                let part = buf.get_mut(..room).unwrap_or_default();
                if part.is_empty() {
                    break Ok(0);
                }
                if let Some(received) = host.pipes().read(pipe, part)? {
                    let call = self.call();
                    (call.end, call.named) = (received.end, Some(received.named));
                    if let Some(rest) = &mut call.rest {
                        *rest = rest.saturating_sub(received.bytes);
                    } else if !received.passed.is_empty() || received.from.is_some() {
                        call.rest = Some(received.rest);
                        call.passed = received.passed;
                        call.from = received.from;
                    }
                    break Ok(received.bytes);
                }
                let deadline = match at_once {
                    true => 0,
                    false => Self::patience(host, flags, at),
                };
                if !self.wait(host, &[Source::PipeReadable(pipe)], deadline)? {
                    break Err(Errno::EAGAIN);
                }
            };
        }
        let deadline = match at_once {
            true => 0,
            false => Self::patience(host, flags, at),
        };
        let n = match file {
            Object::Pair(pair, side) => self.read_pair(host, (*pair, *side), deadline, buf)?,
            Object::Console { input: true, .. } => {
                let patience = match host.console_size() {
                    Some(_) if deadline != 0 => host.terminal().patience(),
                    _ => None,
                };
                let deadline = match patience {
                    None => deadline,
                    Some(time) => self.deadline(host, time),
                };
                if !self.wait(host, &[Source::ConsoleInput], deadline)? {
                    // A terminal that waits only for a time then has read nothing.
                    return patience.map(|_| 0).ok_or(Errno::EAGAIN);
                }
                host.read_console(buf)?
            }
            Object::Device(Device::Null) => 0,
            Object::Device(Device::Zero) => {
                buf.fill(0);
                buf.len()
            }
            Object::Device(Device::Random) => {
                host.random(buf)?;
                buf.len()
            }
            Object::File(node) => match at {
                At::Next(open) if is_system(*node) => {
                    let position = host.files().open_state(open).position;
                    let n = self.read_node(host, *node, position, buf)?;
                    set_position(host, open, position.saturating_add(n as u64));
                    n
                }
                At::Offset(offset) if is_system(*node) => {
                    self.read_node(host, *node, offset, buf)?
                }
                _ => match self.later(host, |spot| Work::Read(*node, spot, buf), at)? {
                    Some(n) => n,
                    None => match at {
                        At::Next(open) => host.files().read_next(open, *node, buf)?,
                        At::Offset(offset) => host.files().read_file(*node, offset, buf)?,
                    },
                },
            },
            Object::Inet(inet) => {
                self.receive_inet(host, inet, flags.unwrap_or_default(), buf)?
                    .0
            }
            Object::Folder(_) => return Err(Errno::EISDIR),
            // Epoll; the others are not read here.
            _ => return Err(Errno::EINVAL),
        };
        Ok(n.min(buf.len()))
    }

    /// Write once, at least one byte. Waits for room in a pipe, unless `flags` has `O_NONBLOCK`.
    fn write_some(
        &mut self,
        host: &mut impl Host,
        file: &Object,
        flags: Option<u32>,
        at: At,
        data: &[u8],
    ) -> Result<usize, Errno> {
        let at_once = self.call().now;
        if let Some(pipe) = file.pipe(End::Write) {
            return loop {
                match host.pipes().write(pipe, data, &mut self.call().passed) {
                    Ok(Some(n)) => break Ok(n),
                    Ok(None) => {}
                    Err(e) => {
                        if e == HostError::Broken && !self.call().quiet {
                            self.send(raw::SIGPIPE, raw::SI_USER as i32)?;
                        }
                        break Err(e.into());
                    }
                }
                let deadline = match at_once {
                    true => 0,
                    false => Self::patience(host, flags, at),
                };
                if !self.wait(host, &[Source::PipeWritable(pipe)], deadline)? {
                    break Err(Errno::EAGAIN);
                }
            };
        }
        let deadline = match at_once {
            true => 0,
            false => Self::patience(host, flags, at),
        };
        let flags = flags.unwrap_or_default();
        match file {
            Object::Pair(pair, side) => self.write_pair(host, (*pair, *side), deadline, data),
            Object::Console {
                output: Some(stream),
                ..
            } => Ok(host.write_console(*stream, data)?),
            Object::Device(_) => Ok(data.len()),
            Object::File(node) if is_system(*node) => match at {
                At::Next(open) => {
                    let position = host.files().open_state(open).position;
                    let n = self.write_system(*node, position, data)?;
                    set_position(host, open, position.saturating_add(n as u64));
                    Ok(n)
                }
                At::Offset(_) => Err(Errno::ESPIPE),
            },
            Object::File(node) if flags & raw::O_APPEND != 0 => {
                let (written, end) = host.files().append(*node, data)?;
                if let At::Next(open) = at {
                    let position = OpenState {
                        position: end,
                        flags,
                    };
                    host.files().set_open_state(open, position);
                }
                Ok(written)
            }
            Object::File(node) => {
                if let Some(n) = self.later(host, |spot| Work::Write(*node, spot, data), at)? {
                    return Ok(n);
                }
                Ok(match at {
                    At::Next(open) => host.files().write_next(open, *node, data)?,
                    At::Offset(offset) => host.files().write_file(*node, offset, data)?,
                })
            }
            Object::Inet(inet) => self.send_inet(host, inet, flags, None, data),
            // Epoll; the others are not written here.
            _ => Err(Errno::EINVAL),
        }
    }

    /// Read into the program's memory, at `offset` or at the file's own position.
    fn read_at(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
        offset: Option<u64>,
    ) -> Reply {
        let open = self.files.get(fd)?;
        if !open.readable() {
            return Err(Errno::EBADF);
        }
        let (file, shared) = (open.object.clone(), open.shared);
        let flags = Self::flags_of(host, &file, shared, End::Read);
        let start = offset.map_or(At::Next(shared), At::Offset);
        check_user(addr, len)?;
        if matches!(file, Object::Folder(_)) {
            return Err(Errno::EISDIR);
        }
        if let Object::Counter {
            counter,
            one_by_one,
        } = file
        {
            return self.read_counter(
                host,
                counter,
                one_by_one,
                flags.unwrap_or_default(),
                [addr, len],
            );
        }
        if let Object::Timer { counter, .. } = file {
            return self.read_timer(host, counter, flags.unwrap_or_default(), [addr, len]);
        }
        if let Object::Watcher(watcher) = file {
            return self.read_watcher(host, watcher, flags.unwrap_or_default(), [addr, len]);
        }
        let len = len.min(MAX_TRANSFER);
        let mut buf = Vec::new();
        let all = self.call().all;
        let mut done = self.already_done(len);
        let (start, len) = self.taken_from(start, done, len);
        while done < len {
            let at = addr.saturating_add(done);
            let room = self
                .memory
                .accessible(at, len.saturating_sub(done).min(CHUNK), true);
            let step = if room == 0 {
                Err(Errno::EFAULT)
            } else {
                buf.resize(room as usize, 0);
                self.read_some(host, &file, flags, start.after(done), &mut buf)
                    .and_then(|n| {
                        self.memory
                            .write(host, at, buf.get(..n).unwrap_or_default())
                            .map(|()| n)
                    })
            };
            match step {
                Ok(n) => {
                    done = done.saturating_add(n as u64);
                    self.call().done = self.call().done.saturating_add(n as u64);
                    // The console gives what it has. A file gives everything up to its end.
                    let has_more = matches!(file, Object::File(_) | Object::Device(_)) || all;
                    if n == 0 || !has_more {
                        break;
                    }
                }
                Err(Errno::WAIT) => return Err(Errno::WAIT),
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
            }
        }
        if done > 0 {
            self.tell(host, fd, raw::IN_ACCESS);
        }
        Ok(done)
    }

    /// How many of these `len` bytes were already transferred before the call had to wait.
    fn already_done(&mut self, len: u64) -> u64 {
        let call = self.call();
        let done = call.skip.min(len);
        call.skip = call.skip.saturating_sub(done);
        done
    }

    /// Do `work`, which transfers `len` bytes at the position of a file, and so that other processes with the same open file find
    /// it done as a whole, or not yet (DOS-358). On Linux the call holds the position. Here it takes its part first.
    fn as_one<H: Host>(
        &mut self,
        host: &mut H,
        fd: u64,
        len: u64,
        how: End,
        work: impl FnOnce(&mut Self, &mut H) -> Reply,
    ) -> Reply {
        let open = self.files.get(fd)?;
        let (shared, may) = match how {
            End::Read => (open.shared, open.readable()),
            End::Write => (open.shared, open.writable()),
        };
        let file = match open.object {
            Object::File(node) if may && !is_system(node) => node,
            _ => return work(self, host),
        };
        let appends = how == End::Write && host.files().open_flags(shared) & raw::O_APPEND != 0;
        // Not when it is repeated.
        if !appends && self.call().taken.is_none() && self.call().done == 0 {
            // What is wrong the first step says too.
            let len = len.min(MAX_TRANSFER);
            let taken = host.files().take_position(shared, file, len, how);
            let taken = taken.ok().flatten();
            self.call().taken = taken.map(|(start, end)| Taken {
                open: shared,
                start,
                end,
            });
        }
        let reply = work(self, host);
        if !matches!(reply, Err(Errno::WAIT))
            && let Some(taken) = self.call().taken.take().filter(|t| t.open == shared)
        {
            let to = taken.start.saturating_add(self.call().done);
            if to < taken.end {
                host.files().give_back_position(shared, taken.end, to);
            }
        }
        reply
    }

    /// Where a transfer of `len` bytes that begins at `start`, and of which `done` are done, really goes, and how long it is: in
    /// the part that its call has taken, if it has.
    fn taken_from(&mut self, start: At, done: u64, len: u64) -> (At, u64) {
        let call = self.call();
        match (start, call.taken) {
            (At::Next(open), Some(taken)) if open == taken.open => {
                let next = taken.start.saturating_add(call.done);
                let left = taken.end.saturating_sub(next);
                // With what other buffers of the call hold, and without what this one does.
                let first = next.saturating_sub(done);
                (At::Offset(first), len.min(done.saturating_add(left)))
            }
            _ => (start, len),
        }
    }

    /// Write from the program's memory, at `offset` or at the file's own position. What is in several `parts` goes together:
    /// a reader of the pipe gets no half of what has room in it, nor does another writer come between.
    fn write_at(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        parts: &[[u64; 2]],
        offset: Option<u64>,
    ) -> Reply {
        let open = self.files.get(fd)?;
        if !open.writable() {
            return Err(Errno::EBADF);
        }
        let (file, shared) = (open.object.clone(), open.shared);
        let flags = Self::flags_of(host, &file, shared, End::Write);
        let start = offset.map_or(At::Next(shared), At::Offset);
        for [addr, len] in parts {
            check_user(*addr, *len)?;
        }
        if let (Object::Counter { counter, .. }, [part]) = (&file, parts) {
            return self.write_counter(host, *counter, flags.unwrap_or_default(), *part);
        }
        if matches!(file, Object::Timer { .. }) {
            return Err(Errno::EINVAL);
        }
        if matches!(&file, Object::Socket(socket) if socket.connection().is_none()) {
            return Err(Errno::ENOTCONN);
        }
        let len = total(parts).min(MAX_TRANSFER);
        let mut buf = Vec::new();
        let mut done = self.already_done(len);
        let (start, len) = self.taken_from(start, done, len);
        while done < len {
            let most = len.saturating_sub(done).min(CHUNK);
            let step = self.gather(host, parts, done, most, &mut buf);
            // A pipe takes whole pages up to an address that is not there, and a file every byte.
            if matches!(file, Object::Pipe { .. }) && (buf.len() as u64) < most {
                let rest = buf.len().checked_rem(raw::PIPE_BUF as usize).unwrap_or(0);
                buf.truncate(buf.len().saturating_sub(rest));
            }
            let step = step.and_then(|()| match buf.is_empty() {
                true => Err(Errno::EFAULT),
                false => self.write_some(host, &file, flags, start.after(done), &buf),
            });
            match step {
                Ok(0) => break,
                Ok(n) => {
                    done = done.saturating_add(n as u64);
                    self.call().done = self.call().done.saturating_add(n as u64);
                }
                Err(Errno::WAIT) => return Err(Errno::WAIT),
                // What was written before the error counts; the next call reports the error.
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
            }
        }
        if done > 0 {
            self.tell(host, fd, raw::IN_MODIFY);
        }
        Ok(done)
    }

    /// Fill `buf` with what is in `parts` after the first `skip` bytes, up to `most` or to what the program may not read.
    fn gather(
        &self,
        host: &mut impl Host,
        parts: &[[u64; 2]],
        mut skip: u64,
        most: u64,
        buf: &mut Vec<u8>,
    ) -> Result<(), Errno> {
        buf.clear();
        for [addr, len] in parts {
            let passed = skip.min(*len);
            skip = skip.saturating_sub(passed);
            let (at, before) = (addr.saturating_add(passed), buf.len());
            let wanted = len
                .saturating_sub(passed)
                .min(most.saturating_sub(before as u64));
            let there = self.memory.accessible(at, wanted, false);
            buf.resize(before.saturating_add(there as usize), 0);
            let into = buf.get_mut(before..).unwrap_or_default();
            self.memory.read(host, at, into)?;
            if there < wanted {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        if self.has_messages(fd) {
            // As on Linux, this asks for nothing.
            return match len {
                0 => Ok(0),
                _ => self.receive_message(host, fd, &[[addr, len]]),
            };
        }
        self.as_one(host, fd, len, End::Read, |process, host| {
            process.read_at(host, fd, addr, len, None)
        })
    }

    pub(crate) fn write(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        if self.has_messages(fd) {
            return self.send_message(host, fd, &[[addr, len]]);
        }
        self.write_parts(host, fd, &[[addr, len]])
    }

    /// At the position of the file, if it has one.
    fn write_parts(&mut self, host: &mut impl Host, fd: u64, parts: &[[u64; 2]]) -> Reply {
        let len = total(parts);
        self.as_one(host, fd, len, End::Write, |process, host| {
            process.write_at(host, fd, parts, None)
        })
    }

    pub(crate) fn readv(&mut self, host: &mut impl Host, [fd, vectors, count]: [u64; 3]) -> Reply {
        let parts = self.vectors(host, vectors, count)?;
        if !self.has_messages(fd) {
            return self.as_one(host, fd, total(&parts), End::Read, |process, host| {
                let read = |process: &mut Self, host: &mut _, fd, addr, len| {
                    process.read_at(host, fd, addr, len, None)
                };
                process.vectored(host, fd, vectors, count, read)
            });
        }
        if parts.iter().all(|[_, len]| *len == 0) {
            return Ok(0);
        }
        self.receive_message(host, fd, &parts)
    }

    pub(crate) fn writev(&mut self, host: &mut impl Host, [fd, vectors, count]: [u64; 3]) -> Reply {
        let open = self.files.get(fd)?;
        // Each part is a number of its own.
        if matches!(open.object, Object::Counter { .. }) {
            return self.vectored(host, fd, vectors, count, Self::write);
        }
        if !open.writable() {
            return Err(Errno::EBADF);
        }
        let parts = self.vectors(host, vectors, count)?;
        match self.has_messages(fd) {
            true => self.send_message(host, fd, &parts),
            false => self.write_parts(host, fd, &parts),
        }
    }

    /// Check the arguments of `pread64` and `pwrite64`.
    fn position(&self, fd: u64, offset: u64) -> Result<u64, Errno> {
        if i64::try_from(offset).is_err() {
            return Err(Errno::EINVAL);
        }
        match self.files.get(fd)?.object {
            Object::Console { .. }
            | Object::Pair(..)
            | Object::Pipe(..)
            | Object::Socket(_)
            | Object::Inet(_)
            | Object::Counter { .. }
            | Object::Timer { .. }
            | Object::Epoll(_)
            | Object::Watcher(_)
            | Object::Fence(_) => Err(Errno::ESPIPE),
            _ => Ok(offset),
        }
    }

    pub(crate) fn pread(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
        offset: u64,
    ) -> Reply {
        let offset = self.position(fd, offset)?;
        self.read_at(host, fd, addr, len, Some(offset))
    }

    pub(crate) fn pwrite(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
        offset: u64,
    ) -> Reply {
        let offset = self.position(fd, offset)?;
        self.write_at(host, fd, &[[addr, len]], Some(offset))
    }

    /// `preadv` and `pwritev`: `one` for each buffer, each behind the one before.
    pub(crate) fn vectored_at<H: Host>(
        &mut self,
        host: &mut H,
        [fd, vectors, count, offset]: [u64; 4],
        one: impl Fn(&mut Self, &mut H, u64, u64, u64, u64) -> Reply,
    ) -> Reply {
        let next = Cell::new(self.position(fd, offset)?);
        self.vectored(host, fd, vectors, count, |process, host, fd, addr, len| {
            let offset = next.get();
            next.set(offset.saturating_add(len));
            one(process, host, fd, addr, len, offset)
        })
    }

    /// `readv` and `writev`: `one` for each buffer until one is not filled.
    pub(crate) fn vectored<H: Host>(
        &mut self,
        host: &mut H,
        fd: u64,
        vectors: u64,
        count: u64,
        one: impl Fn(&mut Self, &mut H, u64, u64, u64) -> Reply,
    ) -> Reply {
        self.files.get(fd)?;
        let table = self.vectors(host, vectors, count)?;
        let mut done = 0u64;
        for [addr, len] in table.into_iter().filter(|[_, len]| *len != 0) {
            match one(self, host, fd, addr, len) {
                Ok(n) => {
                    done = done.saturating_add(n);
                    if n < len {
                        break;
                    }
                }
                Err(Errno::WAIT) => return Err(Errno::WAIT),
                Err(e) if done == 0 => return Err(e),
                Err(_) => break,
            }
        }
        Ok(done)
    }

    /// A table of `struct iovec`: addresses and lengths.
    pub(crate) fn vectors(
        &self,
        host: &mut impl Host,
        vectors: u64,
        count: u64,
    ) -> Result<Vec<[u64; 2]>, Errno> {
        if count > MAX_VECTORS {
            return Err(Errno::EINVAL);
        }
        let mut table = alloc::vec![0; count.saturating_mul(16) as usize];
        self.memory.read(host, vectors, &mut table)?;
        let table: Vec<[u64; 2]> = table
            .as_chunks::<16>()
            .0
            .iter()
            .filter_map(|entry| words(entry))
            .collect();
        let total = table
            .iter()
            .try_fold(0u64, |sum, [_, len]| sum.checked_add(*len));
        if total.is_none_or(|t| i64::try_from(t).is_err()) {
            return Err(Errno::EINVAL);
        }
        Ok(table)
    }

    /// Copy between two descriptors without passing the program's memory.
    pub(crate) fn sendfile(
        &mut self,
        host: &mut impl Host,
        to: u64,
        from: u64,
        offset: u64,
        count: u64,
    ) -> Reply {
        let source = self.files.get(from)?;
        let target = self.files.get(to)?;
        if !source.readable() || !target.writable() {
            return Err(Errno::EBADF);
        }
        let Object::File(source_node) = source.object else {
            return Err(Errno::EINVAL);
        };
        let source_open = source.shared;
        let (target_file, target_open) = (target.object.clone(), target.shared);
        let target_flags = host.files().open_flags(target_open);
        // What would be one message?
        if target_flags & raw::O_APPEND != 0 || self.has_messages(to) {
            return Err(Errno::EINVAL);
        }
        let own_position = host.files().open_state(source_open).position;
        let start = if offset == 0 {
            own_position
        } else {
            u64::from_le_bytes(self.get(host, offset)?)
        };
        if i64::try_from(start).is_err() {
            return Err(Errno::EINVAL);
        }
        let count = count.min(MAX_TRANSFER);
        let mut buf = alloc::vec![0; count.min(CHUNK) as usize];
        let mut done = 0u64;
        while done < count {
            let want = count.saturating_sub(done).min(CHUNK) as usize;
            let part = buf.get_mut(..want).ok_or(Errno::EIO)?;
            let n = self.read_node(host, source_node, start.saturating_add(done), part)?;
            let mut rest = part.get(..n).unwrap_or_default();
            if rest.is_empty() {
                break;
            }
            while !rest.is_empty() {
                let written = match self.write_some(
                    host,
                    &target_file,
                    Some(target_flags),
                    At::Next(target_open),
                    rest,
                ) {
                    // As on Linux, it does not wait for more room when it has written something.
                    Err(e) if done == 0 => return Err(e),
                    Err(_) | Ok(0) => break,
                    Ok(n) => n,
                };
                done = done.saturating_add(written as u64);
                rest = rest.get(written..).unwrap_or_default();
            }
            if !rest.is_empty() {
                break;
            }
        }
        if done > 0 {
            self.tell(host, from, raw::IN_ACCESS);
            self.tell(host, to, raw::IN_MODIFY);
        }
        let end = start.saturating_add(done);
        if offset == 0 {
            set_position(host, source_open, end);
        } else {
            self.memory.write(host, offset, &end.to_le_bytes())?;
        }
        Ok(done)
    }

    pub(crate) fn lseek(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        offset: u64,
        whence: u64,
    ) -> Reply {
        let open = self.files.get(fd)?;
        let shared = open.shared;
        let end = match &open.object {
            Object::Console { .. }
            | Object::Pair(..)
            | Object::Pipe(..)
            | Object::Socket(_)
            | Object::Inet(_) => {
                return Err(Errno::ESPIPE);
            }
            Object::Device(_)
            | Object::Counter { .. }
            | Object::Timer { .. }
            | Object::Epoll(_)
            | Object::Watcher(_)
            | Object::Card(_)
            | Object::Fence(_) => return Ok(0),
            Object::File(node) => host.files().metadata(*node)?.size,
            Object::Folder(_) => i64::MAX as u64,
        };
        let from = match int(whence) {
            raw::SEEK_SET => 0,
            raw::SEEK_CUR => host.files().open_state(open.shared).position,
            raw::SEEK_END => end,
            // One piece of data, and a hole at its end.
            raw::SEEK_DATA | raw::SEEK_HOLE if offset >= end => return Err(Errno::ENXIO),
            raw::SEEK_DATA => offset,
            raw::SEEK_HOLE => end,
            _ => return Err(Errno::EINVAL),
        };
        let relative = int(whence) == raw::SEEK_CUR
            || int(whence) == raw::SEEK_END
            || int(whence) == raw::SEEK_SET;
        let position = if relative {
            from.checked_add_signed(offset as i64)
        } else {
            Some(from)
        };
        let position = position
            .filter(|p| i64::try_from(*p).is_ok())
            .ok_or(Errno::EINVAL)?;
        set_position(host, shared, position);
        Ok(position)
    }

    pub(crate) fn dup2(&mut self, host: &mut impl Host, old: u64, new: u64) -> Reply {
        if int(old) == int(new) {
            return self.files.get(old).map(|_| u64::from(int(new)));
        }
        self.duplicate_to(host, old, new, false)?;
        Ok(u64::from(int(new)))
    }

    fn duplicate_to(
        &mut self,
        host: &mut impl Host,
        old: u64,
        new: u64,
        close_on_exec: bool,
    ) -> Result<(), Errno> {
        let limit = self.open_files();
        let locked = self.files.file(new);
        let closed = self.files.duplicate_to(old, new, limit, close_on_exec)?;
        if let Some(file) = locked {
            drop_locks(host, file);
        }
        release(host, closed);
        Ok(())
    }

    pub(crate) fn dup3(&mut self, host: &mut impl Host, old: u64, new: u64, flags: u64) -> Reply {
        if int(old) == int(new) || int(flags) & !raw::O_CLOEXEC != 0 {
            return Err(Errno::EINVAL);
        }
        self.duplicate_to(host, old, new, int(flags) != 0)?;
        Ok(u64::from(int(new)))
    }

    pub(crate) fn fcntl(&mut self, host: &mut impl Host, fd: u64, command: u64, arg: u64) -> Reply {
        let limit = self.open_files();
        let open = self.files.get(fd)?;
        let state = host.files().open_state(open.shared);
        match int(command) {
            command @ (raw::F_DUPFD | raw::F_DUPFD_CLOEXEC) => {
                let lowest = usize::try_from(int(arg))
                    .ok()
                    .filter(|n| *n < limit)
                    .ok_or(Errno::EINVAL)?;
                self.files
                    .duplicate(fd, lowest, limit, command == raw::F_DUPFD_CLOEXEC)
            }
            raw::F_GETFD => Ok(u64::from(self.files.close_on_exec(fd)?)),
            raw::F_SETFD => {
                self.files
                    .set_close_on_exec(fd, arg & u64::from(raw::FD_CLOEXEC) != 0)?;
                Ok(0)
            }
            // Programs built for 64-bit files see this flag on every file they opened.
            raw::F_GETFL
                if !matches!(
                    open.object,
                    Object::File(_) | Object::Folder(_) | Object::Device(_)
                ) =>
            {
                Ok(u64::from(open.flags | state.flags))
            }
            raw::F_GETFL => Ok(u64::from(open.flags | state.flags | raw::O_LARGEFILE)),
            raw::F_SETFL => {
                let flags = int(arg) & CHANGEABLE;
                host.files()
                    .set_open_state(open.shared, OpenState { flags, ..state });
                Ok(0)
            }
            command @ (raw::F_GETLK
            | raw::F_SETLK
            | raw::F_SETLKW
            | raw::F_OFD_GETLK
            | raw::F_OFD_SETLK
            | raw::F_OFD_SETLKW) => self.fcntl_lock(host, fd, command, arg),
            command @ (raw::F_GET_SEALS | raw::F_ADD_SEALS) => {
                let writable = open.writable();
                let Object::File(node) = open.object else {
                    return Err(Errno::EINVAL);
                };
                self.seals(host, node, writable, command == raw::F_ADD_SEALS, int(arg))
            }
            _ => Err(Errno::EINVAL),
        }
    }

    fn seals(
        &mut self,
        host: &mut impl Host,
        file: Node,
        writable: bool,
        add: bool,
        new: u32,
    ) -> Reply {
        let seals = match host.files().seals(file) {
            Err(HostError::NotSupported) => return Err(Errno::EINVAL),
            seals => seals?,
        };
        if !add {
            return Ok(seals.into());
        }
        if !writable {
            return Err(Errno::EPERM);
        }
        let ends_writing = new & !seals & raw::F_SEAL_WRITE != 0 && seals & raw::F_SEAL_SEAL == 0;
        if ends_writing && self.memory.may_write_to(file) {
            return Err(Errno::EBUSY);
        }
        host.files().add_seals(file, new)?;
        Ok(0)
    }

    /// The name is only checked: there is no `/proc/self/maps` that could show it.
    pub(crate) fn memfd_create(&mut self, host: &mut impl Host, name: u64, flags: u64) -> Reply {
        /// Linux puts `memfd:` before it, and that has to fit in a file name.
        const LONGEST_NAME: u64 = 249;
        let flags = int(flags);
        let run = flags & (raw::MFD_EXEC | raw::MFD_NOEXEC_SEAL);
        let known = raw::MFD_CLOEXEC | raw::MFD_ALLOW_SEALING;
        if flags & !(known | run) != 0 || run == raw::MFD_EXEC | raw::MFD_NOEXEC_SEAL {
            return Err(Errno::EINVAL);
        }
        let name = self.memory.read_text(host, name, LONGEST_NAME + 1)?;
        if name.len() as u64 > LONGEST_NAME {
            return Err(Errno::EINVAL);
        }
        self.files.check_room(1, self.open_files())?;
        let (permissions, seals) = match run {
            raw::MFD_NOEXEC_SEAL => (0o666, raw::F_SEAL_EXEC),
            _ if flags & raw::MFD_ALLOW_SEALING != 0 => (0o777, 0),
            _ => (0o777, raw::F_SEAL_SEAL),
        };
        let now = host.now(Clock::Real);
        // Held once, by the open file from here on.
        let node = host.files().create_memory(permissions, seals, now)?;
        let open = Open::new(host, Object::File(node), raw::O_RDWR);
        // There is room, as checked above.
        let close_on_exec = flags & raw::MFD_CLOEXEC != 0;
        self.files.open(open, self.open_files(), close_on_exec)
    }

    pub(crate) fn ioctl(&mut self, host: &mut impl Host, fd: u64, request: u64, arg: u64) -> Reply {
        if int(request) == ioctl::FIONBIO {
            let on = self.get::<4>(host, arg)? != [0; 4];
            let open = self.files.get(fd)?.shared;
            let state = host.files().open_state(open);
            let flag = if on { raw::O_NONBLOCK } else { 0 };
            let flags = state.flags & !raw::O_NONBLOCK | flag;
            host.files()
                .set_open_state(open, OpenState { flags, ..state });
            return Ok(0);
        }
        let object = &self.files.get(fd)?.object;
        let is_socket = matches!(object, Object::Socket(_) | Object::Inet(_));
        if is_socket && asks_for_interface(int(request)) {
            return self.interface_ioctl(host, int(request), arg);
        }
        match object {
            Object::Console { .. } => {}
            Object::Card(card) => return self.card_ioctl(host, *card, int(request), arg),
            Object::Fence(counter) => return self.fence_ioctl(host, *counter, int(request), arg),
            Object::File(file) if is_in_memory(*file) => {
                return self.shared_memory_ioctl(host, int(request), arg);
            }
            Object::Pair(pair, side) => return self.pair_ioctl(host, (*pair, *side), request, arg),
            Object::Watcher(watcher) if int(request) == ioctl::FIONREAD => {
                let bytes = host.watching().watcher(*watcher).bytes as u32;
                self.memory.write(host, arg, &bytes.to_le_bytes())?;
                return Ok(0);
            }
            object @ (Object::Pipe(..) | Object::Socket(_)) if int(request) == ioctl::FIONREAD => {
                let pipe = match object {
                    Object::Pipe(pipe, _) => Some(*pipe),
                    _ => object.pipe(End::Read),
                };
                let bytes = pipe.map_or(0, |pipe| host.pipes().state(pipe).bytes as u32);
                self.memory.write(host, arg, &bytes.to_le_bytes())?;
                return Ok(0);
            }
            Object::Inet(inet) if int(request) == ioctl::FIONREAD => {
                let bytes = self.inet_waiting(host, inet)?;
                self.memory.write(host, arg, &bytes.to_le_bytes())?;
                return Ok(0);
            }
            _ => return Err(Errno::ENOTTY),
        }
        let (columns, rows) = host.console_size().ok_or(Errno::ENOTTY)?;
        match int(request) {
            ioctl::TIOCGWINSZ => {
                let [[a, b], [c, d]] = [rows.to_le_bytes(), columns.to_le_bytes()];
                self.memory.write(host, arg, &[a, b, c, d, 0, 0, 0, 0])?;
                Ok(0)
            }
            ioctl::TCGETS => {
                let settings = host.terminal().to_bytes();
                self.memory.write(host, arg, &settings)?;
                Ok(0)
            }
            // Output is never kept back, so there is nothing to wait for before the change.
            request @ (ioctl::TCSETS | ioctl::TCSETSW | ioctl::TCSETSF) => {
                let settings = Terminal::from_bytes(self.get(host, arg)?);
                if request == ioctl::TCSETSF {
                    host.drop_console_input();
                }
                host.set_terminal(&settings);
                Ok(0)
            }
            ioctl::TCFLSH => match int(arg) {
                raw::TCIFLUSH | raw::TCIOFLUSH => {
                    host.drop_console_input();
                    Ok(0)
                }
                raw::TCOFLUSH => Ok(0),
                _ => Err(Errno::EINVAL),
            },
            _ => Err(Errno::ENOTTY),
        }
    }

    fn stat_of(&self, node: Node, m: &Metadata) -> Stat {
        let user = self.config.user;
        if is_card(node) {
            return self.device(cards::DEVICE);
        }
        Stat {
            // `/proc` is another file system, as its `mountinfo` says.
            dev: if is_system(node) { 6 } else { 1 },
            ino: node,
            nlink: self.links_of(node).unwrap_or(m.links).into(),
            mode: kind_bits(m.kind) | u32::from(m.permissions),
            uid: user,
            gid: user,
            rdev: 0,
            size: m.size,
            mtime_ns: m.modified,
        }
    }

    fn pair_stat(&self, pair: PairNumber, side: Side) -> Stat {
        let (rdev, permissions) = pair_calls::device(pair, side);
        let owner = match side {
            Side::Screen => 0,
            Side::Program => self.config.user,
        };
        Stat {
            dev: 2,
            ino: rdev,
            nlink: 1,
            mode: raw::S_IFCHR | permissions,
            uid: owner,
            gid: owner,
            rdev,
            ..Stat::default()
        }
    }

    /// What `path` says about a pseudoterminal, if it leads to one.
    fn pair_at(&self, host: &mut impl Host, path: &[u8]) -> Option<Result<Stat, Errno>> {
        if pair_calls::is_screen(path) {
            return Some(Ok(self.pair_stat(0, Side::Screen)));
        }
        let pair = pair_calls::number(path)?;
        let exists = host.pipes().has_pair(pair);
        Some(if exists {
            Ok(self.pair_stat(pair, Side::Program))
        } else {
            Err(Errno::ENOENT)
        })
    }

    /// A device that everybody can use.
    fn device(&self, rdev: u64) -> Stat {
        Stat {
            dev: 2,
            ino: rdev,
            nlink: 1,
            mode: raw::S_IFCHR | 0o666,
            rdev,
            ..Stat::default()
        }
    }

    fn device_stat(&self, device: Device) -> Stat {
        self.device(match device {
            Device::Null => 0x103,
            Device::Zero => 0x105,
            Device::Random => 0x109,
        })
    }

    pub(crate) fn fstat(&mut self, host: &mut impl Host, fd: u64, addr: u64) -> Reply {
        let stat = self.open_stat(host, fd)?;
        self.memory.write(host, addr, &stat.to_bytes())?;
        Ok(0)
    }

    fn open_stat(&self, host: &mut impl Host, fd: u64) -> Result<Stat, Errno> {
        let user = self.config.user;
        let open = self.files.get(fd)?;
        Ok(match open.object {
            Object::Console { .. } => {
                // A terminal is a character device; anything else that carries bytes looks like a pipe.
                let mode = if host.console_size().is_some() {
                    raw::S_IFCHR | 0o620
                } else {
                    raw::S_IFIFO | 0o600
                };
                Stat {
                    nlink: 1,
                    mode,
                    uid: user,
                    gid: user,
                    ..Stat::default()
                }
            }
            Object::Pair(pair, side) => self.pair_stat(pair, side),
            Object::Pipe(pipe, _) => {
                let mode = raw::S_IFIFO | 0o600;
                Stat {
                    dev: 3,
                    ino: pipe,
                    nlink: 1,
                    mode,
                    uid: user,
                    gid: user,
                    ..Stat::default()
                }
            }
            Object::Socket(_) | Object::Inet(_) => Stat {
                dev: 4,
                ino: open.shared,
                nlink: 1,
                mode: raw::S_IFSOCK | 0o777,
                uid: user,
                gid: user,
                ..Stat::default()
            },
            Object::Counter { .. }
            | Object::Timer { .. }
            | Object::Epoll(_)
            | Object::Watcher(_)
            | Object::Fence(_) => Stat {
                dev: 5,
                ino: 1,
                nlink: 1,
                mode: 0o600,
                ..Stat::default()
            },
            Object::Device(device) => self.device_stat(device),
            Object::Card(_) => self.device(cards::DEVICE),
            Object::File(node) => self.stat_of(node, &host.files().metadata(node)?),
            Object::Folder(ref location) => {
                self.stat_of(location.node(), &host.files().metadata(location.node())?)
            }
        })
    }

    pub(crate) fn stat(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        addr: u64,
        flags: u64,
    ) -> Reply {
        let stat = self.path_stat(host, at, path, int(flags))?;
        self.memory.write(host, addr, &stat.to_bytes())?;
        Ok(0)
    }

    pub(crate) fn statx(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        flags: u64,
        mask: u64,
        addr: u64,
    ) -> Reply {
        // How fresh the answer must be: it always is.
        const FRESHNESS: u32 = raw::AT_STATX_SYNC_TYPE;
        let flags = int(flags);
        if flags & FRESHNESS == FRESHNESS || int(mask) & raw::STATX__RESERVED != 0 {
            return Err(Errno::EINVAL);
        }
        let stat = self.path_stat(host, at, path, flags & !FRESHNESS)?;
        self.memory.write(host, addr, &stat.to_statx())?;
        Ok(0)
    }

    /// The files here have no handles, as those of some file systems on Linux. libudev asks, and does without.
    pub(crate) fn name_to_handle(
        &self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        flags: u64,
    ) -> Reply {
        let flags = int(flags);
        let follow = flags & raw::AT_SYMLINK_FOLLOW != 0;
        let how = if follow { 0 } else { raw::AT_SYMLINK_NOFOLLOW };
        self.path_stat(host, at, path, flags & !raw::AT_SYMLINK_FOLLOW | how)?;
        Err(Errno::EOPNOTSUPP)
    }

    fn path_stat(
        &self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        flags: u32,
    ) -> Result<Stat, Errno> {
        if flags & !(raw::AT_SYMLINK_NOFOLLOW | raw::AT_NO_AUTOMOUNT | raw::AT_EMPTY_PATH) != 0 {
            return Err(Errno::EINVAL);
        }
        let empty_allowed = flags & raw::AT_EMPTY_PATH != 0;
        let path = if path == 0 && empty_allowed {
            Vec::new()
        } else {
            self.path(host, path)?
        };
        if path.is_empty() && empty_allowed && int(at) as i32 != raw::AT_FDCWD {
            return self.open_stat(host, at);
        }
        let path = if path.is_empty() && empty_allowed {
            b".".into()
        } else {
            path
        };
        let found = self.find(host, at, &path, flags & raw::AT_SYMLINK_NOFOLLOW == 0);
        let absolute = self.absolute(&path, &found);
        if let Some(device) = device(&absolute) {
            return Ok(self.device_stat(device));
        }
        if let Some(stat) = self.pair_at(host, &absolute) {
            return stat;
        }
        if let Some(fd) = self.descriptor(&absolute) {
            return self.open_stat(host, fd).map_err(|_| Errno::ENOENT);
        }
        let (node, metadata) = found?.existing()?;
        Ok(self.stat_of(node, &metadata))
    }

    /// Extended attributes are not kept.
    pub(crate) fn attributes(&self, host: &mut impl Host, target: u64, how: Attributes) -> Reply {
        match how {
            Attributes::Open => {
                self.files.get(target)?;
            }
            Attributes::Follow | Attributes::Link => {
                let path = self.path(host, target)?;
                let follow = how == Attributes::Follow;
                self.find(host, HERE, &path, follow)?.existing()?;
            }
        }
        Err(Errno::EOPNOTSUPP)
    }

    /// Advice on how a file will be read. Doing nothing with it is a correct answer.
    pub(crate) fn fadvise(&self, fd: u64, len: u64, advice: u64) -> Reply {
        if matches!(self.files.get(fd)?.object, Object::Pipe(..)) {
            return Err(Errno::ESPIPE);
        }
        if (len as i64) < 0 || int(advice) > raw::POSIX_FADV_NOREUSE {
            return Err(Errno::EINVAL);
        }
        Ok(0)
    }

    /// A socket call on a descriptor, which cannot be a socket.
    pub(crate) fn access(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        wanted: u64,
        flags: u64,
    ) -> Reply {
        let path = self.path(host, path)?;
        let wanted = int(wanted);
        if wanted & !(raw::R_OK | raw::W_OK | raw::X_OK) != 0
            || int(flags) & !(raw::AT_EACCESS | raw::AT_SYMLINK_NOFOLLOW | raw::AT_EMPTY_PATH) != 0
        {
            return Err(Errno::EINVAL);
        }
        let found = self.find(host, at, &path, int(flags) & raw::AT_SYMLINK_NOFOLLOW == 0);
        let absolute = self.absolute(&path, &found);
        let pair = self.pair_at(host, &absolute).transpose()?;
        if device(&absolute).is_some() || pair.is_some() {
            return if wanted & raw::X_OK == 0 {
                Ok(0)
            } else {
                Err(Errno::EACCES)
            };
        }
        let metadata = if let Some(fd) = self.descriptor(&absolute) {
            match self.files.get(fd).map_err(|_| Errno::ENOENT)?.object {
                Object::File(node) => host.files().metadata(node)?,
                Object::Folder(ref location) => host.files().metadata(location.node())?,
                _ => return Ok(0),
            }
        } else {
            found?.existing()?.1
        };
        self.allowed(&metadata, wanted)?;
        Ok(0)
    }

    pub(crate) fn readlink(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        let len = u64::try_from(int(len) as i32)
            .ok()
            .filter(|len| *len != 0)
            .ok_or(Errno::EINVAL)?;
        let path = self.path(host, path)?;
        let own = self.own_link(&path).filter(|_| self.root != NOWHERE);
        let target = if let Some(target) = own {
            target?
        } else if let Some(target) = self.path_of_open(host, &path) {
            target
        } else {
            let (node, metadata) = self.find(host, at, &path, false)?.existing()?;
            if metadata.kind != Kind::Link {
                return Err(Errno::EINVAL);
            }
            host.files().read_link(node)?
        };
        let part = target
            .get(..(len as usize).min(target.len()))
            .unwrap_or_default();
        self.memory.write(host, addr, part)?;
        Ok(part.len() as u64)
    }

    /// Where the file is that a link in `/proc/self/fd` leads to, if this program opened it by its name. When another file, or
    /// none, has that name now, it says what Linux says of a removed file: nobody here follows a file to its new name.
    fn path_of_open(&self, host: &mut impl Host, link: &[u8]) -> Option<Vec<u8>> {
        let open = self.files.get(self.descriptor(link)?).ok()?;
        if open.path.is_empty() || self.root == NOWHERE {
            return None;
        }
        let mut path = open.path.clone();
        let node = match &open.object {
            Object::File(node) => *node,
            Object::Folder(folder) => folder.node(),
            _ => return Some(path),
        };
        let found = self.find(host, u64::from(raw::AT_FDCWD as u32), &path, false);
        let now = found.and_then(|found| found.existing());
        if !now.is_ok_and(|(now, _)| now == node) {
            path.extend_from_slice(b" (deleted)");
        }
        Some(path)
    }

    /// Where a link below `/proc` leads: the C library and many programs find themselves with
    /// `/proc/self/exe`. Some ask for each part of that path in turn.
    fn own_link(&self, path: &[u8]) -> Option<Result<Vec<u8>, Errno>> {
        let rest = path.strip_prefix(b"/proc")?;
        let own = alloc::format!("/{}", self.config.pid);
        if rest == b"/self" {
            return Some(Ok(own.into_bytes().split_off(1)));
        }
        if rest.is_empty() {
            return Some(Err(Errno::EINVAL));
        }
        let rest = rest
            .strip_prefix(b"/self".as_slice())
            .or_else(|| rest.strip_prefix(own.as_bytes()))?;
        match rest {
            b"" => Some(Err(Errno::EINVAL)),
            b"/exe" => Some(Ok(self.name.clone())),
            _ => match self.files.get(self.descriptor(path)?).ok()?.object {
                // `ttyname` finds the name of a terminal in this way.
                Object::Pair(pair, side) => Some(Ok(pair_calls::path(pair, side))),
                _ => None,
            },
        }
    }

    pub(crate) fn getdents(&mut self, host: &mut impl Host, fd: u64, addr: u64, len: u64) -> Reply {
        let open = self.files.get(fd)?;
        let Object::Folder(location) = open.object.clone() else {
            return Err(Errno::ENOTDIR);
        };
        if open.flags & raw::O_PATH != 0 {
            return Err(Errno::EBADF);
        }
        let position = host.files().open_state(open.shared).position;
        if open.listing.is_none() || position == 0 {
            let folder = |node, name: &[u8]| Entry {
                node,
                kind: Kind::Folder,
                name: name.into(),
            };
            let mut parent = location.clone();
            parent.steps_up();
            let mut listing =
                alloc::vec![folder(location.node(), b"."), folder(parent.node(), b"..")];
            listing.append(&mut self.list_node(host, location.node())?);
            self.files.get_mut(fd)?.listing = Some(listing);
        }
        let open = self.files.get(fd)?;
        let room = u64::from(int(len)).min(CHUNK) as usize;
        let mut out = Vec::new();
        let shared = open.shared;
        let mut next = position;
        let entries = open
            .listing
            .iter()
            .flatten()
            .skip(usize::try_from(next).unwrap_or(usize::MAX));
        for entry in entries {
            // Node, position of the next entry, length of this one, type, name, zero, padding.
            let size = entry.name.len().saturating_add(20).next_multiple_of(8);
            if out.len().saturating_add(size) > room {
                if out.is_empty() {
                    return Err(Errno::EINVAL);
                }
                break;
            }
            next = next.saturating_add(1);
            let end = out.len().saturating_add(size);
            out.extend_from_slice(&bytes::<2, 16>([entry.node, next]));
            out.extend_from_slice(&(size as u16).to_le_bytes());
            out.push(directory_type(entry.kind));
            out.extend_from_slice(&entry.name);
            out.resize(end, 0);
        }
        self.memory.write(host, addr, &out)?;
        set_position(host, shared, next);
        self.tell(host, fd, raw::IN_ACCESS);
        Ok(out.len() as u64)
    }

    pub(crate) fn getcwd(&mut self, host: &mut impl Host, addr: u64, len: u64) -> Reply {
        if host.files().metadata(self.folder.node())?.links == 0 {
            return Err(Errno::ENOENT);
        }
        let mut path = self.folder.path();
        path.push(0);
        if path.len() as u64 > len {
            return Err(Errno::ERANGE);
        }
        self.memory.write(host, addr, &path)?;
        Ok(path.len() as u64)
    }

    pub(crate) fn chdir(&mut self, host: &mut impl Host, path: u64) -> Reply {
        let path = self.path(host, path)?;
        let folder = self.find(host, HERE, &path, true)?.into_folder()?;
        self.enter(host, folder)
    }

    pub(crate) fn fchdir(&mut self, host: &mut impl Host, fd: u64) -> Reply {
        let Object::Folder(folder) = &self.files.get(fd)?.object else {
            return Err(Errno::ENOTDIR);
        };
        self.enter(host, folder.clone())
    }

    fn enter(&mut self, host: &mut impl Host, folder: Location) -> Reply {
        // The other program would not go along. If it is locked in, it finds nothing from its folder anyway.
        if self.shares_folder && !host.processes().sharers_are_confined() {
            return Err(Errno::EPERM);
        }
        self.allowed(&host.files().metadata(folder.node())?, raw::X_OK)?;
        host.files().hold(folder.node());
        host.files().release(self.folder.node());
        self.folder = folder;
        Ok(0)
    }

    pub(crate) fn mkdir(&mut self, host: &mut impl Host, at: u64, path: u64, mode: u64) -> Reply {
        let path = self.path(host, path)?;
        let found = self.find(host, at, &path, false)?;
        self.check_new(host, &found)?;
        // Folders have no set-user-ID or set-group-ID from `mkdir`.
        let permissions = self.new_permissions(mode & 0o1777);
        host.files()
            .create(found.folder.node(), &found.name, Kind::Folder, permissions)?;
        created(host, &found, true);
        Ok(0)
    }

    /// Nothing may have the name yet, and the folder must allow new names.
    fn check_new(&self, host: &mut impl Host, found: &Found) -> Result<(), Errno> {
        if found.node.is_some() {
            return Err(Errno::EEXIST);
        }
        self.may_add(host, &found.folder)
    }

    pub(crate) fn symlink(
        &mut self,
        host: &mut impl Host,
        target: u64,
        at: u64,
        path: u64,
    ) -> Reply {
        let target = self.path(host, target)?;
        let path = self.path(host, path)?;
        if target.is_empty() {
            return Err(Errno::ENOENT);
        }
        let found = self.find(host, at, &path, false)?;
        self.check_new(host, &found)?;
        if found.must_be_folder {
            return Err(Errno::ENOENT);
        }
        host.files()
            .create_link(found.folder.node(), &found.name, &target)?;
        created(host, &found, false);
        Ok(0)
    }

    pub(crate) fn link(
        &mut self,
        host: &mut impl Host,
        from: [u64; 2],
        to: [u64; 2],
        flags: u64,
    ) -> Reply {
        if int(flags) & !raw::AT_SYMLINK_FOLLOW != 0 {
            return Err(Errno::EINVAL);
        }
        let old = self.path(host, from[1])?;
        let new = self.path(host, to[1])?;
        let (node, metadata) = self
            .find(
                host,
                from[0],
                &old,
                int(flags) & raw::AT_SYMLINK_FOLLOW != 0,
            )?
            .existing()?;
        let found = self.find(host, to[0], &new, false)?;
        self.check_new(host, &found)?;
        if metadata.kind == Kind::Folder {
            return Err(Errno::EPERM);
        }
        if found.must_be_folder {
            return Err(Errno::ENOENT);
        }
        if is_system(node) {
            return Err(Errno::EXDEV);
        }
        host.files()
            .add_name(node, found.folder.node(), &found.name)?;
        // The number of its names.
        host.watching().happened(FileEvent::Node {
            node,
            place: None,
            events: raw::IN_ATTRIB,
        });
        created(host, &found, false);
        Ok(0)
    }

    pub(crate) fn unlink(&mut self, host: &mut impl Host, at: u64, path: u64, flags: u64) -> Reply {
        let flags = int(flags);
        if flags & !raw::AT_REMOVEDIR != 0 {
            return Err(Errno::EINVAL);
        }
        let folder = flags & raw::AT_REMOVEDIR != 0;
        let path = self.path(host, path)?;
        let last = path.rsplit(|b| *b == b'/').find(|name| !name.is_empty());
        if folder {
            match last {
                Some(b".") => return Err(Errno::EINVAL),
                Some(b"..") => return Err(Errno::ENOTEMPTY),
                None if !path.is_empty() => return Err(Errno::EBUSY),
                _ => {}
            }
        }
        let found = self.find(host, at, &path, false)?;
        if found.name.is_empty() {
            return Err(Errno::EISDIR);
        }
        let (node, metadata) = found.existing()?;
        self.may_change(host, &found.folder)?;
        match (folder, metadata.kind) {
            (true, Kind::File | Kind::Link | Kind::Socket) => return Err(Errno::ENOTDIR),
            (false, Kind::Folder) => return Err(Errno::EISDIR),
            _ => {}
        }
        host.files().remove(found.folder.node(), &found.name)?;
        host.watching().happened(FileEvent::Removed {
            node,
            place: (found.folder.node(), &found.name),
            is_folder: folder,
            last: folder || metadata.links <= 1,
        });
        Ok(0)
    }

    pub(crate) fn rename(
        &mut self,
        host: &mut impl Host,
        from: [u64; 2],
        to: [u64; 2],
        flags: u64,
    ) -> Reply {
        let flags = int(flags);
        if flags & !raw::RENAME_NOREPLACE != 0 {
            return Err(Errno::EINVAL);
        }
        let old = self.path(host, from[1])?;
        let new = self.path(host, to[1])?;
        let source = self.find(host, from[0], &old, false)?;
        let target = self.find(host, to[0], &new, false)?;
        if source.name.is_empty() || target.name.is_empty() {
            return Err(Errno::EBUSY);
        }
        let (node, metadata) = source.existing()?;
        if target.node.is_some() && flags & raw::RENAME_NOREPLACE != 0 {
            return Err(Errno::EEXIST);
        }
        if metadata.kind != Kind::Folder && (source.must_be_folder || target.must_be_folder) {
            return Err(Errno::ENOTDIR);
        }
        // Into itself or below itself.
        if target.folder.contains(node) {
            return Err(Errno::EINVAL);
        }
        self.may_change(host, &source.folder)?;
        self.may_change(host, &target.folder)?;
        let moves_folder = metadata.kind == Kind::Folder;
        if moves_folder && source.folder.node() != target.folder.node() {
            // Its `..` changes.
            self.allowed(&metadata, raw::W_OK)?;
        }
        if let Some((replaced, replaced_metadata)) = target.node {
            if replaced == node {
                return Ok(0);
            }
            if source.folder.contains(replaced) {
                return Err(Errno::ENOTEMPTY);
            }
            match (moves_folder, replaced_metadata.kind == Kind::Folder) {
                (true, false) => return Err(Errno::ENOTDIR),
                (false, true) => return Err(Errno::EISDIR),
                _ => {}
            }
        }
        host.files().rename(
            source.folder.node(),
            &source.name,
            target.folder.node(),
            &target.name,
        )?;
        host.watching().happened(FileEvent::Moved {
            node,
            from: (source.folder.node(), &source.name),
            to: (target.folder.node(), &target.name),
            is_folder: moves_folder,
            replaced: target
                .node
                .map(|(old, metadata)| (old, moves_folder || metadata.links <= 1)),
        });
        if moves_folder {
            let ways = self.files.folders_mut().chain([&mut self.folder]);
            ways.for_each(|way| way.moved(node, &target.folder, &target.name));
        }
        Ok(0)
    }

    pub(crate) fn chmod(&mut self, host: &mut impl Host, at: u64, path: u64, mode: u64) -> Reply {
        let path = self.path(host, path)?;
        let found = self.find(host, at, &path, true)?;
        let (node, _) = found.existing()?;
        host.files()
            .set_permissions(node, (mode & PERMISSIONS) as u16)?;
        changed(host, node, &found, raw::IN_ATTRIB);
        Ok(0)
    }

    pub(crate) fn fchmod(&mut self, host: &mut impl Host, fd: u64, mode: u64) -> Reply {
        host.files()
            .set_permissions(self.node(fd)?, (mode & PERMISSIONS) as u16)?;
        self.tell(host, fd, raw::IN_ATTRIB);
        Ok(0)
    }

    /// The file or folder behind a descriptor.
    fn node(&self, fd: u64) -> Result<Node, Errno> {
        let open = self.files.get(fd)?;
        if open.flags & raw::O_PATH != 0 {
            return Err(Errno::EBADF);
        }
        match &open.object {
            Object::File(node) => Ok(*node),
            Object::Folder(location) => Ok(location.node()),
            _ => Err(Errno::EINVAL),
        }
    }

    /// Everything belongs to the program's user. Giving it to that user changes nothing, giving it
    /// away is not possible.
    fn check_owner(&self, user: u64, group: u64) -> Reply {
        let own = |id: u64| int(id) == u32::MAX || int(id) == self.config.user;
        if own(user) && own(group) {
            Ok(0)
        } else {
            Err(Errno::EPERM)
        }
    }

    pub(crate) fn chown(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        owner: [u64; 2],
        flags: u64,
    ) -> Reply {
        let path = self.path(host, path)?;
        if path.is_empty() && int(flags) & raw::AT_EMPTY_PATH != 0 {
            self.files.get(at)?;
        } else {
            self.find(host, at, &path, int(flags) & raw::AT_SYMLINK_NOFOLLOW == 0)?
                .existing()?;
        }
        self.check_owner(owner[0], owner[1])
    }

    pub(crate) fn fchown(&mut self, fd: u64, user: u64, group: u64) -> Reply {
        self.files.get(fd)?;
        self.check_owner(user, group)
    }

    pub(crate) fn truncate(&mut self, host: &mut impl Host, path: u64, size: u64) -> Reply {
        let path = self.path(host, path)?;
        if i64::try_from(size).is_err() {
            return Err(Errno::EINVAL);
        }
        let found = self.find(host, HERE, &path, true)?;
        let (node, metadata) = found.existing()?;
        if metadata.kind == Kind::Folder {
            return Err(Errno::EISDIR);
        }
        if metadata.kind != Kind::File {
            return Err(Errno::EINVAL);
        }
        self.allowed(&metadata, raw::W_OK)?;
        if is_system(node) {
            return Ok(0);
        }
        host.files().set_size(node, size)?;
        changed(host, node, &found, raw::IN_MODIFY);
        Ok(0)
    }

    pub(crate) fn ftruncate(&mut self, host: &mut impl Host, fd: u64, size: u64) -> Reply {
        if i64::try_from(size).is_err() {
            return Err(Errno::EINVAL);
        }
        let open = self.files.get(fd)?;
        match open.object {
            Object::File(node) if open.writable() && is_system(node) => {}
            Object::File(node) if open.writable() => host.files().set_size(node, size)?,
            _ => return Err(Errno::EINVAL),
        }
        self.tell(host, fd, raw::IN_MODIFY);
        Ok(0)
    }

    /// Only to make the file longer. Room on the disk is not set aside, but it is checked that there is
    /// some: the disk is one that writes nothing in place, so the promise of Linux could not be kept.
    pub(crate) fn fallocate(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        mode: u64,
        offset: u64,
        len: u64,
    ) -> Reply {
        let open = self.files.get(fd)?;
        if offset > i64::MAX as u64 || len == 0 || len > i64::MAX as u64 {
            return Err(Errno::EINVAL);
        }
        if int(mode) != 0 {
            return Err(Errno::EOPNOTSUPP);
        }
        if !open.writable() {
            return Err(Errno::EBADF);
        }
        let node = match open.object {
            Object::File(node) if is_system(node) => return Err(Errno::EOPNOTSUPP),
            Object::File(node) => node,
            Object::Pipe(..) => return Err(Errno::ESPIPE),
            _ => return Err(Errno::ENODEV),
        };
        let end = offset.saturating_add(len);
        if end > i64::MAX as u64 {
            return Err(Errno::EFBIG);
        }
        let size = host.files().metadata(node)?.size;
        if end > size {
            if !is_in_memory(node) && end.saturating_sub(size) > host.files().space().1 {
                return Err(Errno::ENOSPC);
            }
            host.files().set_size(node, end)?;
        }
        self.tell(host, fd, raw::IN_MODIFY);
        Ok(0)
    }

    pub(crate) fn utimensat(
        &mut self,
        host: &mut impl Host,
        at: u64,
        path: u64,
        times: u64,
        flags: u64,
    ) -> Reply {
        if int(flags) & !(raw::AT_SYMLINK_NOFOLLOW | raw::AT_EMPTY_PATH) != 0 {
            return Err(Errno::EINVAL);
        }
        let now = host.now(Clock::Real);
        // The access time is not kept, but it must be a valid time.
        let (accessed, modified) = if times == 0 {
            (Some(now), Some(now))
        } else {
            let raw: [u8; 32] = self.get(host, times)?;
            let (accessed, modified) = raw.split_at(16);
            (time_argument(accessed, now)?, time_argument(modified, now)?)
        };
        let found = if path == 0 {
            None
        } else {
            let path = self.path(host, path)?;
            let follow = int(flags) & raw::AT_SYMLINK_NOFOLLOW == 0;
            Some(self.find(host, at, &path, follow)?)
        };
        let node = match &found {
            None => self.node(at)?,
            Some(found) => found.existing()?.0,
        };
        if let Some(time) = modified {
            host.files().set_modified(node, time)?;
        }
        // Only one of them looks as if the program had read or written.
        let events = match (accessed, modified) {
            (Some(_), Some(_)) => raw::IN_ATTRIB,
            (Some(_), None) => raw::IN_ACCESS,
            (None, Some(_)) => raw::IN_MODIFY,
            (None, None) => return Ok(0),
        };
        match &found {
            None => self.tell(host, at, events),
            Some(found) => changed(host, node, found, events),
        }
        Ok(0)
    }

    pub(crate) fn fsync(&mut self, host: &mut impl Host, fd: u64) -> Reply {
        if is_in_memory(self.node(fd)?) {
            return Ok(0);
        }
        // The disk takes its time, and only this thread asked for that.
        match self.call().may_be_later.then(|| host.later(Work::Sync)) {
            Some(Later::Soon) => return Err(self.soon()),
            Some(Later::Done(done)) => drop(done?),
            Some(Later::Now) | None => host.files().sync()?,
        }
        Ok(0)
    }

    /// `struct statfs` for the one file system there is.
    pub(crate) fn statfs(&mut self, host: &mut impl Host, addr: u64) -> Reply {
        const BLOCK: u64 = 4096;
        let (total, free) = host.files().space();
        let (total, free) = (total / BLOCK, free / BLOCK);
        let name_max = u64::from(raw::NAME_MAX);
        let fields = [
            TMPFS_MAGIC,
            BLOCK,
            total,
            free,
            free,
            0,
            0,
            0,
            name_max,
            BLOCK,
            0,
            0,
            0,
            0,
            0,
        ];
        self.memory.write(host, addr, &bytes::<15, 120>(fields))?;
        Ok(0)
    }

    pub(crate) fn statfs_path(&mut self, host: &mut impl Host, path: u64, addr: u64) -> Reply {
        let path = self.path(host, path)?;
        self.find(host, HERE, &path, true)?.existing()?;
        self.statfs(host, addr)
    }

    /// The bytes of a file for a private mapping, which starts as a copy.
    /// A file to map, and whether it is open for writing.
    pub(crate) fn mapped_file(&self, fd: u64) -> Result<(Node, bool), Errno> {
        let open = self.files.get(fd)?;
        match open.object {
            Object::File(node) if is_system(node) => Err(Errno::ENODEV),
            Object::File(node) if open.readable() => Ok((node, open.writable())),
            Object::File(_) => Err(Errno::EACCES),
            _ => Err(Errno::ENODEV),
        }
    }
}

/// `struct timespec` with its two special values: now, and "leave it" (`None`).
fn time_argument(raw_time: &[u8], now: u64) -> Result<Option<u64>, Errno> {
    match words(raw_time) {
        Some([_, ns]) if ns == u64::from(raw::UTIME_NOW) => Ok(Some(now)),
        Some([_, ns]) if ns == u64::from(raw::UTIME_OMIT) => Ok(None),
        _ => layout::parse_timespec(raw_time)
            .map(Some)
            .ok_or(Errno::EINVAL),
    }
}

/// How much is in these parts of the memory.
fn total(parts: &[[u64; 2]]) -> u64 {
    parts
        .iter()
        .fold(0, |sum, [_, len]| sum.saturating_add(*len))
}

/// Where a transfer happens.
#[derive(Clone, Copy, Debug)]
enum At {
    /// At the position of the open file, which moves on.
    Next(OpenFile),
    Offset(u64),
}

impl At {
    /// Where the rest goes.
    fn after(self, done: u64) -> At {
        match self {
            At::Next(_) => self,
            At::Offset(offset) => At::Offset(offset.saturating_add(done)),
        }
    }
}

/// Something has a new name in a folder.
pub(crate) fn created(host: &mut impl Host, found: &Found, is_folder: bool) {
    host.watching().happened(FileEvent::Created {
        place: (found.folder.node(), &found.name),
        is_folder,
    });
}

/// Something happened to a node that was found by its name.
fn changed(host: &mut impl Host, node: Node, found: &Found, events: u32) {
    let is_folder = found
        .node
        .is_some_and(|(_, metadata)| metadata.kind == Kind::Folder);
    host.watching().happened(FileEvent::Node {
        node,
        place: found.place(),
        events: events | folder_bit(is_folder),
    });
}

fn set_position(host: &mut impl Host, open: OpenFile, position: u64) {
    let state = host.files().open_state(open);
    host.files()
        .set_open_state(open, OpenState { position, ..state });
}

pub(crate) fn release(host: &mut impl Host, closed: Option<Open>) {
    if let Some(open) = closed {
        open.release(host);
    }
}

/// Fill mapped memory with a file's bytes; what is after its end stays zero.
pub(crate) fn fill(
    host: &mut impl Host,
    node: Node,
    offset: u64,
    addr: u64,
    len: u64,
) -> Result<(), HostError> {
    let mut buf = alloc::vec![0; len.min(CHUNK) as usize];
    let mut done = 0u64;
    while done < len {
        let want = len.saturating_sub(done).min(CHUNK) as usize;
        let part = buf.get_mut(..want).ok_or(HostError::Io)?;
        let n = host
            .files()
            .read_file(node, offset.saturating_add(done), part)?;
        if n == 0 {
            break;
        }
        host.write_memory(addr.saturating_add(done), part.get(..n).unwrap_or_default())?;
        done = done.saturating_add(n as u64);
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::host::testing::{self, TestHost};
    use crate::{Config, Outcome, Program, Registers};
    use proptest::prelude::*;

    pub const DATA: u64 = 0x40_1000;
    const PATHS: [&str; 20] = [
        "",
        "/",
        ".",
        "..",
        "a",
        "b",
        "a/b",
        "a/../b",
        "a/b/c",
        "./a/",
        "../a",
        "/dev/null",
        "/a/.",
        "b/..",
        "l",
        "l/b",
        "/dev/fd/1",
        "/proc/self/fd/3",
        "/dev/fd/4",
        "/dev/stdin",
    ];
    /// Where the paths are, 32 bytes each, before a buffer.
    const BUFFER: u64 = DATA + 32 * PATHS.len() as u64;

    /// A program with a page of data at [`DATA`].
    pub fn start(host: &mut TestHost) -> Process {
        let segments = [
            (1, 5, 0, 0x40_0000, 0x1000, 0x1000),
            (1, 6, 0x1000, DATA, 0x1000, 0x1000),
        ];
        let mut file = crate::elf::tests::build(2, 0x40_0100, &segments, 0x2000);
        for (i, path) in PATHS.iter().enumerate() {
            let at = 0x1000 + 32 * i;
            file[at..at + path.len()].copy_from_slice(path.as_bytes());
        }
        let config = Config {
            faults: true,
            space: 0x1_0000..0x7000_0000_0000,
            reserved: Vec::new(),
            base: 0x5555_5555_4000,
            bases: 0x5555_5555_4000..0x5555_5555_5000,
            stack_size: 1 << 16,
            pid: 1,
            user: 1000,
            cpus: 1,
            hwcap: 0,
            clock: None,
            release: "5.15.0-toren",
            memory_cap: None,
        };
        let program = Program {
            file: &file,
            name: b"p",
            args: &[b"p"],
            env: &[],
            folder: b"/",
        };
        Process::load(host, config, program)
            .expect("a program that loads")
            .0
    }

    fn call(p: &mut Process, host: &mut TestHost, number: u32, args: [u64; 6]) -> Outcome {
        let [rdi, rsi, rdx, r10, r8, r9] = args;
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
        testing::syscall(p, host, &mut registers)
    }

    fn argument() -> impl Strategy<Value = u64> {
        prop_oneof![
            6 => (0..PATHS.len() as u64).prop_map(|i| DATA + 32 * i),
            3 => 0..8u64,
            1 => Just(HERE),
            1 => Just(BUFFER),
            1 => (0..24u32).prop_map(|bit| 1 << bit),
            1 => Just(0o777),
            1 => Just(0o102),
            1 => any::<u64>(),
        ]
    }

    fn calls(numbers: &[u32]) -> impl Strategy<Value = Vec<(u32, [u64; 6])>> + use<> {
        let number = prop_oneof![
            20 => prop::sample::select(numbers.to_vec()),
            1 => Just(raw::__NR_vfork),
            1 => Just(raw::__NR_exit),
        ];
        prop::collection::vec((number, prop::array::uniform6(argument())), 1..60)
    }

    /// `tcgetattr`, `tcsetattr` and `tcflush`, and what they change for reading.
    #[test]
    fn files_have_no_handles() {
        let mut host = TestHost::default();
        let mut p = start(&mut host);
        for (path, flags, errno) in [
            (&b"/\0"[..], 0, Errno::EOPNOTSUPP),
            (b"/\0", raw::AT_SYMLINK_FOLLOW, Errno::EOPNOTSUPP),
            (b"/not-there\0", 0, Errno::ENOENT),
            (b"/\0", 1, Errno::EINVAL),
        ] {
            p.memory.write(&mut host, DATA, path).unwrap();
            let answer = p.name_to_handle(&mut host, HERE, DATA, flags.into());
            assert_eq!(answer, Err(errno));
        }
    }

    #[test]
    fn terminal() {
        let mut host = TestHost::default();
        let mut p = start(&mut host);
        let mut ask = |host: &mut TestHost, number, args| {
            let [rdi, rsi, rdx, r10, r8, r9] = args;
            let mut registers = Registers {
                rax: u64::from(number),
                rdi,
                rsi,
                rdx,
                r10,
                r8,
                r9,
                ..Registers::default()
            };
            assert_eq!(
                testing::syscall(&mut p, host, &mut registers),
                Outcome::Continue
            );
            registers.rax as i64
        };
        let ioctl = |request: u32, arg| (raw::__NR_ioctl, [0, request.into(), arg, 0, 0, 0]);
        let read = (raw::__NR_read, [0, BUFFER, 10, 0, 0, 0]);
        let no_terminal = -i64::from(linux_raw_sys::errno::ENOTTY);

        let (get, set) = (ioctl(ioctl::TCGETS, BUFFER), ioctl(ioctl::TCSETS, BUFFER));
        assert_eq!(ask(&mut host, get.0, get.1), no_terminal);
        host.size = Some((0, 0));
        assert_eq!(ask(&mut host, get.0, get.1), 0);
        let mut settings = [0; crate::terminal::SIZE];
        host.read_memory(BUFFER, &mut settings).unwrap();
        assert_eq!(settings, Terminal::default().to_bytes());

        // Keys at once, and a read that waits half a second at most.
        settings[12] &= !(raw::ICANON | raw::ECHO) as u8;
        settings[17 + raw::VMIN as usize] = 0;
        settings[17 + raw::VTIME as usize] = 5;
        host.write_memory(BUFFER, &settings).unwrap();
        assert_eq!(ask(&mut host, set.0, set.1), 0);
        assert!(!host.terminal.lines() && !host.terminal.echo() && host.terminal.signals());
        let before = host.time;
        assert_eq!(ask(&mut host, read.0, read.1), 0);
        assert_eq!(host.time - before, 500_000_000);
        host.input = b"x".into();
        assert_eq!(ask(&mut host, read.0, read.1), 1);

        // `TCSETSF` and `tcflush` drop what waits; a bad address changes nothing.
        for (request, arg, answer, left) in [
            (
                ioctl::TCSETSF,
                0,
                -i64::from(linux_raw_sys::errno::EFAULT),
                3,
            ),
            (
                ioctl::TCFLSH,
                9,
                -i64::from(linux_raw_sys::errno::EINVAL),
                3,
            ),
            (ioctl::TCFLSH, raw::TCOFLUSH.into(), 0, 3),
            (ioctl::TCFLSH, raw::TCIFLUSH.into(), 0, 0),
            (ioctl::TCSETSF, DATA, 0, 0),
        ] {
            host.input = b"old".into();
            let (number, args) = ioctl(request, arg);
            assert_eq!(
                ask(&mut host, number, args),
                answer,
                "{request:#x} {arg:#x}"
            );
            assert_eq!(host.input.len(), left);
        }
    }

    proptest! {
        /// Whatever the program asks, the library keeps its contract with the host (the test host
        /// panics otherwise), and forgets no file.
        #[test]
        fn any_calls_keep_the_contract_with_the_host(
            calls in prop_oneof![
                calls(CALLS),
                calls(SOCKET_CALLS),
                // One socket that listens. Chance seldom makes these calls in order.
                calls(SOCKET_CALLS).prop_map(|calls| {
                    let first = [raw::__NR_socket, raw::__NR_bind, raw::__NR_listen];
                    first.map(|call| (call, [0; 6])).into_iter().chain(calls).collect()
                }),
            ],
        ) {
            let mut host = TestHost::default();
            let mut p = start(&mut host);
            // A wait without end ends with it.
            call(&mut p, &mut host, raw::__NR_alarm, [1000, 0, 0, 0, 0, 0]);
            let mut ended = false;
            for (number, args) in calls {
                if number == raw::__NR_exit && host.alone.lenders == 0 {
                    continue;
                }
                // Chance would seldom find the arguments that give a pair.
                let near = |fd: u64| 3 + (fd ^ (fd / 32)) % 4;
                let args = match (number, args) {
                    (raw::__NR_socketpair, [n, _, _, addr, ..]) => {
                        [1, [1, 2, 5][n as usize % 3], 0, addr, 0, 0]
                    }
                    (raw::__NR_socket, [_, flags, ..]) => {
                        let nonblock = if flags % 8 == 1 { 0 } else { 0o4000 };
                        [1, 1 | nonblock, 0, 0, 0, 0]
                    }
                    (raw::__NR_sendto | raw::__NR_recvfrom, [fd, addr, len, flags, ..]) => {
                        let some = len % 100;
                        [near(fd), addr, some, if flags % 2 == 0 { 0x40 } else { flags }, 0, 0]
                    }
                    (raw::__NR_close | raw::__NR_shutdown | raw::__NR_dup, [fd, how, ..])
                        if how % 2 == 0 =>
                    {
                        [near(fd), how / 32 % 4, 0, 0, 0, 0]
                    }
                    (raw::__NR_listen | raw::__NR_accept, [fd, backlog, ..]) => {
                        [near(fd), backlog, 0, 0, 0, 0]
                    }
                    (raw::__NR_bind | raw::__NR_connect, [fd, addr, len, ..]) => {
                        // An abstract name, a path, or whatever is there.
                        match len / 32 % 3 {
                            0 => host.write_memory(BUFFER, b"\x01\0\0name"),
                            1 => host.write_memory(BUFFER, b"\x01\0door\0"),
                            _ => Ok(()),
                        }
                        .unwrap_or_default();
                        let addr = if addr % 7 == 1 { addr } else { BUFFER };
                        [near(fd), addr, 7, 0, 0, 0]
                    }
                    _ => args,
                };
                let outcome = call(&mut p, &mut host, number, args);
                // Writing to a pipe that nobody reads.
                match outcome {
                    Outcome::Continue => {}
                    Outcome::Killed(signal) => {
                        prop_assert!([raw::SIGPIPE, raw::SIGALRM].contains(&signal));
                        ended = true;
                        break;
                    }
                    _ => prop_assert!(false),
                }
                if number == raw::__NR_vfork {
                    call(&mut p, &mut host, raw::__NR_alarm, [1000, 0, 0, 0, 0, 0]);
                }
            }
            // Children that borrow the memory.
            while host.alone.lenders > 0 {
                call(&mut p, &mut host, raw::__NR_exit, [0; 6]);
            }
            for fd in 0..OPEN {
                call(&mut p, &mut host, raw::__NR_close, [fd, 0, 0, 0, 0, 0]);
            }
            // Only the current folder is still in use, or nothing when the program has ended.
            prop_assert_eq!(host.tree.held(), u32::from(!ended));
            prop_assert!(host.tree.opens.is_empty());
            prop_assert!(host.pipes.is_empty());
            // And it is a real one: following it from the root ends in the same place.
            if !ended && host.tree.metadata(p.folder.node()).unwrap().links != 0 {
                let path = p.folder.path();
                let root = Location::root(host.tree.root());
                let again = resolve(&mut host, root.node(), &root, &path, false, 0).unwrap().into_folder();
                prop_assert_eq!(again, Ok(p.folder.clone()));
            }
        }
    }

    const OPEN: u64 = 1024;
    const CALLS: &[u32] = &[
        raw::__NR_statx,
        raw::__NR_close_range,
        raw::__NR_getxattr,
        raw::__NR_fadvise64,
        raw::__NR_read,
        raw::__NR_write,
        raw::__NR_pread64,
        raw::__NR_pwrite64,
        raw::__NR_readv,
        raw::__NR_writev,
        raw::__NR_preadv,
        raw::__NR_pwritev,
        raw::__NR_mincore,
        raw::__NR_mlock,
        raw::__NR_getrusage,
        raw::__NR_capget,
        raw::__NR_waitid,
        raw::__NR_sendfile,
        raw::__NR_lseek,
        raw::__NR_open,
        raw::__NR_open,
        raw::__NR_openat,
        raw::__NR_creat,
        raw::__NR_close,
        raw::__NR_dup,
        raw::__NR_poll,
        raw::__NR_pipe,
        raw::__NR_pipe2,
        raw::__NR_dup2,
        raw::__NR_dup3,
        raw::__NR_fcntl,
        raw::__NR_stat,
        raw::__NR_newfstatat,
        raw::__NR_fstat,
        raw::__NR_statfs,
        raw::__NR_access,
        raw::__NR_readlink,
        raw::__NR_getdents64,
        raw::__NR_getcwd,
        raw::__NR_chdir,
        raw::__NR_fchdir,
        raw::__NR_mkdir,
        raw::__NR_mkdir,
        raw::__NR_mkdirat,
        raw::__NR_rmdir,
        raw::__NR_unlink,
        raw::__NR_unlinkat,
        raw::__NR_rename,
        raw::__NR_rename,
        raw::__NR_renameat2,
        raw::__NR_symlink,
        raw::__NR_link,
        raw::__NR_chmod,
        raw::__NR_fchmod,
        raw::__NR_truncate,
        raw::__NR_ftruncate,
        raw::__NR_utimensat,
        raw::__NR_umask,
        raw::__NR_mmap,
        raw::__NR_inotify_init,
        raw::__NR_inotify_init1,
        raw::__NR_inotify_add_watch,
        raw::__NR_inotify_add_watch,
        raw::__NR_inotify_rm_watch,
    ];
    const SOCKET_CALLS: &[u32] = &[
        raw::__NR_close,
        raw::__NR_dup,
        raw::__NR_read,
        raw::__NR_write,
        raw::__NR_poll,
        raw::__NR_unlink,
        raw::__NR_socketpair,
        raw::__NR_socketpair,
        raw::__NR_socket,
        raw::__NR_socket,
        raw::__NR_socket,
        raw::__NR_bind,
        raw::__NR_bind,
        raw::__NR_listen,
        raw::__NR_listen,
        raw::__NR_connect,
        raw::__NR_connect,
        raw::__NR_accept,
        raw::__NR_accept4,
        raw::__NR_getpeername,
        raw::__NR_sendto,
        raw::__NR_recvfrom,
        raw::__NR_sendmsg,
        raw::__NR_recvmsg,
        raw::__NR_shutdown,
        raw::__NR_getsockname,
        raw::__NR_getsockopt,
        raw::__NR_setsockopt,
        raw::__NR_eventfd,
        raw::__NR_eventfd2,
        raw::__NR_timerfd_create,
        raw::__NR_timerfd_settime,
        raw::__NR_timerfd_gettime,
        raw::__NR_select,
        raw::__NR_pselect6,
        raw::__NR_epoll_create,
        raw::__NR_epoll_create1,
        raw::__NR_epoll_ctl,
        raw::__NR_epoll_ctl,
        raw::__NR_epoll_ctl,
        raw::__NR_epoll_wait,
        raw::__NR_epoll_wait,
        raw::__NR_epoll_pwait,
        raw::__NR_epoll_pwait2,
        raw::__NR_ppoll,
    ];
}
