// SPDX-License-Identifier: MIT OR Apache-2.0

//! The program's file descriptors, and the open files they stand for.

use crate::inet::Inet;
use crate::paths::Location;
use crate::ready::Epoll;
use crate::sockets::Socket;
use crate::{
    Card, Counter, End, Entry, Errno, Files, Host, Listener, LockOwner, Node, OpenFile, Opened,
    PairNumber, Passed, Pipe, Pipes, Side, Stream, Watcher,
};
use crate::{NetSocket, SentSocket};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The flags that `fcntl(F_SETFL)` can change.
pub const CHANGEABLE: u32 = raw::O_APPEND | raw::O_NONBLOCK;

/// Something of the host's that a program holds.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Hold {
    Node(Node),
    Open(OpenFile),
    End(Pipe, End),
    Listener(Listener),
    Counter(Counter),
    Pair(PairNumber, Side),
    Watcher(Watcher),
    Card(Card),
    /// A socket for the network on its way to another program.
    Sent(SentSocket),
}

impl Hold {
    /// Hold it once more.
    fn add(self, host: &mut impl Host) {
        match self {
            Hold::Node(node) => host.files().hold(node),
            Hold::Open(open) => host.files().hold_open(open),
            Hold::End(pipe, end) => host.pipes().hold(pipe, end),
            Hold::Listener(listener) => host.pipes().hold_listener(listener),
            Hold::Counter(counter) => host.pipes().hold_counter(counter),
            Hold::Pair(pair, side) => host.pipes().hold_pair(pair, side),
            Hold::Watcher(watcher) => host.watching().hold_watcher(watcher),
            Hold::Card(card) => drop(host.cards().map(|cards| cards.hold_card(card))),
            Hold::Sent(sent) => host.hold_sent(sent),
        }
    }

    pub(crate) fn release(self, host: &mut impl Host) {
        match self {
            Hold::Node(node) => host.files().release(node),
            Hold::Open(open) => host.files().release_open(open),
            Hold::End(pipe, end) => host.pipes().release(pipe, end),
            Hold::Listener(listener) => host.pipes().release_listener(listener),
            Hold::Counter(counter) => host.pipes().release_counter(counter),
            Hold::Pair(pair, side) => host.pipes().release_pair(pair, side),
            Hold::Watcher(watcher) => host.watching().release_watcher(watcher),
            Hold::Card(card) => drop(host.cards().map(|cards| cards.release_card(card))),
            Hold::Sent(sent) => host.release_sent(sent),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Null,
    Zero,
    Random,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Object {
    /// The console: which directions work, and where output goes.
    Console {
        input: bool,
        output: Option<Stream>,
    },
    /// One side of a pseudoterminal.
    Pair(PairNumber, Side),
    Device(Device),
    Pipe(Pipe, End),
    Socket(Socket),
    /// A socket for the network.
    Inet(Inet),
    /// `eventfd`. Reading takes all of the value, or one at a time.
    Counter {
        counter: Counter,
        one_by_one: bool,
    },
    /// `timerfd`: the timer of this counter, whose times are on the clock of the day if `real`.
    Timer {
        counter: Counter,
        real: bool,
    },
    Epoll(Epoll),
    /// `inotify`.
    Watcher(Watcher),
    /// The graphics card (`/dev/dri/renderD128`).
    Card(Card),
    /// `sync_file`: something that the card is doing. It is over when this counter is not 0.
    Fence(Counter),
    File(Node),
    Folder(Location),
}

impl Object {
    /// The pipe that has this end here.
    pub fn pipe(&self, end: End) -> Option<Pipe> {
        match self {
            Object::Pipe(pipe, own) if *own == end => Some(*pipe),
            Object::Socket(socket) => socket.pipe(end),
            _ => None,
        }
    }

    /// Of this process: not one on its way.
    fn inet_socket(&self) -> Option<NetSocket> {
        match self {
            Object::Inet(inet) if inet.sent.is_none() => Some(inet.socket),
            _ => None,
        }
    }

    /// What it holds of the host's.
    pub(crate) fn holds(&self) -> impl Iterator<Item = Hold> {
        let (one, socket) = match self {
            Object::File(node) => (Some(Hold::Node(*node)), None),
            Object::Folder(location) => (Some(Hold::Node(location.node())), None),
            Object::Pipe(pipe, end) => (Some(Hold::End(*pipe, *end)), None),
            Object::Pair(pair, side) => (Some(Hold::Pair(*pair, *side)), None),
            Object::Watcher(watcher) => (Some(Hold::Watcher(*watcher)), None),
            Object::Socket(socket) => (None, Some(socket)),
            Object::Card(card) => (Some(Hold::Card(*card)), None),
            Object::Counter { counter, .. }
            | Object::Timer { counter, .. }
            | Object::Fence(counter) => (Some(Hold::Counter(*counter)), None),
            Object::Inet(inet) => (inet.sent.map(Hold::Sent), None),
            Object::Console { .. } | Object::Device(_) | Object::Epoll(_) => (None, None),
        };
        one.into_iter()
            .chain(socket.into_iter().flat_map(Socket::holds))
    }

    /// Hold the host's things once more.
    pub fn hold(&self, host: &mut impl Host) {
        self.holds().for_each(|hold| hold.add(host));
        if let Some(socket) = self.inet_socket()
            && let Some(network) = host.network()
        {
            network.hold(socket);
        }
    }

    /// Give them back.
    fn release(&self, host: &mut impl Host) {
        self.release_own(host);
        if matches!(self, Object::Pipe(..) | Object::Socket(_)) {
            // Those can be sockets too, with more on the way.
            loop {
                let lost = host.pipes().lost();
                if lost.is_empty() {
                    break;
                }
                for Passed(open) in lost {
                    host.files().release_open(open.shared);
                    open.object.release_own(host);
                }
            }
        }
    }

    fn release_own(&self, host: &mut impl Host) {
        self.holds().for_each(|hold| hold.release(host));
        if let Some(socket) = self.inet_socket()
            && let Some(network) = host.network()
        {
            network.release(socket);
        }
    }
}

/// An open file. `dup` gives two descriptors for the same one, `fork` a copy with the same
/// [`OpenFile`].
#[derive(Clone, Debug)]
pub struct Open {
    pub object: Object,
    /// The access mode and other `O_*` flags that never change.
    pub flags: u32,
    /// The position, and the flags that can change.
    pub shared: OpenFile,
    /// The folder's contents, read when the program starts to list it, so that removing files
    /// while listing never skips one.
    pub listing: Option<Vec<Entry>>,
    /// Where it was when this program opened it. Empty if it had no name, or if another program did.
    pub path: Vec<u8>,
}

impl Open {
    pub fn new(host: &mut impl Host, object: Object, flags: u32) -> Open {
        Open::with_file(host, object, flags, None)
    }

    /// With what those who watch the file see.
    pub fn with_file(
        host: &mut impl Host,
        object: Object,
        flags: u32,
        file: Option<Opened>,
    ) -> Open {
        let shared = host.files().open(flags & CHANGEABLE, file);
        Open {
            object,
            flags: flags & !CHANGEABLE,
            shared,
            listing: None,
            path: Vec::new(),
        }
    }

    /// Give the host's things back.
    pub fn release(self, host: &mut impl Host) {
        host.files().release_open(self.shared);
        self.object.release(host);
    }

    /// The same open file for another program, held once more.
    pub fn pass(&self, host: &mut impl Host) -> Result<Passed, Errno> {
        let object = match &self.object {
            Object::Inet(inet) => Object::Inet(inet.send(host)?),
            object => {
                object.hold(host);
                object.clone()
            }
        };
        host.files().hold_open(self.shared);
        Ok(Passed(Open {
            object,
            flags: self.flags,
            shared: self.shared,
            listing: None,
            path: Vec::new(),
        }))
    }

    /// One that came from another program is this one's now.
    pub(crate) fn received(&mut self, host: &mut impl Host) -> Result<(), Errno> {
        if let Object::Inet(inet) = &mut self.object {
            inet.receive(host)?;
        }
        Ok(())
    }

    /// What it holds of the host's.
    pub(crate) fn holds(&self) -> impl Iterator<Item = Hold> {
        core::iter::once(Hold::Open(self.shared)).chain(self.object.holds())
    }

    /// The same, for one more program.
    fn hold(&self, host: &mut impl Host) {
        host.files().hold_open(self.shared);
        self.object.hold(host);
    }

    pub fn readable(&self) -> bool {
        self.flags & raw::O_PATH == 0 && self.flags & raw::O_ACCMODE != raw::O_WRONLY
    }

    pub fn writable(&self) -> bool {
        self.flags & raw::O_PATH == 0 && self.flags & raw::O_ACCMODE != raw::O_RDONLY
    }
}

#[derive(Clone, Copy, Debug)]
struct Descriptor {
    open: usize,
    close_on_exec: bool,
}

#[derive(Clone, Debug)]
pub struct Descriptors {
    table: Vec<Option<Descriptor>>,
    /// Open files with the number of descriptors for each, and of calls that wait with it.
    opens: Vec<Option<(Open, usize)>>,
    /// The open files that the threads' calls wait with, by the thread. They keep them when another thread closes the
    /// descriptor, or gives its number to another file.
    waiting: BTreeMap<u32, Kept>,
    /// Those of the call that is made again now.
    kept: Kept,
}

/// A call has at most two: descriptors, and the places of what they stood for in [`Descriptors::opens`].
type Kept = [Option<(u64, usize)>; 2];

/// Closing any descriptor for a file ends all locks that the program has on it with `fcntl`, also when
/// it has the file open in another way (POSIX).
pub fn drop_locks(host: &mut impl Host, file: Node) {
    // Without the file nothing is locked.
    let _ = host.files().unlock(file, LockOwner::Program, 0, u64::MAX);
}

/// The index of a file descriptor argument: an `int`, so the upper half does not count.
fn index(fd: u64) -> Result<usize, Errno> {
    usize::try_from(fd as u32 as i32).map_err(|_| Errno::EBADF)
}

/// The first empty place in `table` from `lowest`, which may be past its end.
fn free_slot<T>(table: &[Option<T>], lowest: usize) -> usize {
    (lowest..table.len())
        .find(|i| matches!(table.get(*i), Some(None)))
        .unwrap_or(table.len().max(lowest))
}

fn put<T: Clone>(table: &mut Vec<Option<T>>, at: usize, value: T) {
    if at >= table.len() {
        table.resize(at.saturating_add(1), None);
    }
    if let Some(slot) = table.get_mut(at) {
        *slot = Some(value);
    }
}

impl Descriptors {
    /// Input, output and errors on the console. On a terminal all three go both ways.
    pub fn new(host: &mut impl Host) -> Descriptors {
        let terminal = host.console_size().is_some();
        let mut files = Descriptors {
            table: Vec::new(),
            opens: Vec::new(),
            waiting: BTreeMap::new(),
            kept: Kept::default(),
        };
        for output in [None, Some(Stream::Output), Some(Stream::Error)] {
            let (file, flags) = if terminal {
                (
                    Object::Console {
                        input: true,
                        output: output.or(Some(Stream::Output)),
                    },
                    raw::O_RDWR,
                )
            } else {
                let flags = if output.is_some() {
                    raw::O_WRONLY
                } else {
                    raw::O_RDONLY
                };
                (
                    Object::Console {
                        input: output.is_none(),
                        output,
                    },
                    flags,
                )
            };
            // Three descriptors always fit.
            let open = Open::new(host, file, flags);
            let _ = files.open(open, usize::MAX, false);
        }
        files
    }

    /// Whether `count` more files can be opened.
    pub fn check_room(&self, count: usize, limit: usize) -> Result<(), Errno> {
        let used = self.table.iter().take(limit).flatten().count();
        if used.saturating_add(count) <= limit {
            Ok(())
        } else {
            Err(Errno::EMFILE)
        }
    }

    /// The folders that are open.
    pub fn folders_mut(&mut self) -> impl Iterator<Item = &mut Location> {
        self.opens
            .iter_mut()
            .flatten()
            .filter_map(|(open, _)| match &mut open.object {
                Object::Folder(location) => Some(location),
                _ => None,
            })
    }

    /// The sockets for the network, one for each open file.
    pub(crate) fn inet_sockets_mut(&mut self) -> impl Iterator<Item = &mut Inet> {
        let opens = self.opens.iter_mut().flatten();
        opens.filter_map(|(open, _)| match &mut open.object {
            Object::Inet(inet) => Some(inet),
            _ => None,
        })
    }

    /// Whether a netlink socket has this number.
    pub(crate) fn has_netlink(&self, port: u32) -> bool {
        let mut opens = self.opens.iter().flatten();
        opens.any(|(open, _)| match &open.object {
            Object::Socket(socket) => socket.netlink.is_some_and(|link| link.port == port),
            _ => false,
        })
    }

    /// The program's sockets for the network, each as often as it holds them.
    pub(crate) fn inet_sockets(&self) -> impl Iterator<Item = NetSocket> {
        let opens = self.opens.iter().flatten();
        opens.filter_map(|(open, _)| open.object.inet_socket())
    }

    /// Those that `execve` leaves open.
    pub(crate) fn kept_inet_sockets(&self) -> impl Iterator<Item = NetSocket> {
        let kept = (0..self.end()).filter(|fd| self.close_on_exec(*fd) == Ok(false));
        kept.filter_map(|fd| self.get(fd).ok()?.object.inet_socket())
    }

    /// Give those back that were held for a copy of the table in another process, which has its own.
    pub(crate) fn release_inet(&self, host: &mut impl Host) {
        for (open, _) in self.opens.iter().flatten() {
            if let Some(socket) = open.object.inet_socket()
                && let Some(network) = host.network()
            {
                network.release(socket);
            }
        }
    }

    /// The descriptors in use, from the lowest.
    pub fn numbers(&self) -> impl Iterator<Item = u64> {
        let table = (0..).zip(&self.table);
        table.filter_map(|(number, descriptor)| descriptor.map(|_| number))
    }

    /// Each open file once, however many descriptors it has.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Open> {
        self.opens.iter().flatten().map(|(open, _)| open)
    }

    /// What all of them hold of the host's.
    pub(crate) fn holds(&self) -> impl Iterator<Item = Hold> {
        self.all().flat_map(Open::holds)
    }

    /// Hold every open file once more, for a copy of the table.
    pub fn hold(&self, host: &mut impl Host) {
        self.opens
            .iter()
            .flatten()
            .for_each(|(open, _)| open.hold(host));
    }

    /// Close everything.
    pub fn close_all(&mut self, host: &mut impl Host) {
        self.table.clear();
        self.waiting.clear();
        self.opens
            .drain(..)
            .flatten()
            .for_each(|(open, _)| open.release(host));
    }

    /// All descriptors are below this.
    pub fn end(&self) -> u64 {
        self.table.len() as u64
    }

    /// `execve` closes these.
    pub fn close_marked(&mut self, host: &mut impl Host) {
        for fd in 0..self.end() {
            if self.close_on_exec(fd) != Ok(true) {
                continue;
            }
            if let Some(file) = self.file(fd) {
                drop_locks(host, file);
            }
            if let Ok(Some(open)) = self.close(fd) {
                open.release(host);
            }
        }
    }

    /// A call of `thread` is made, perhaps again after it waited.
    pub(crate) fn begin(&mut self, thread: u32) {
        self.kept = self.waiting.get(&thread).copied().unwrap_or_default();
    }

    /// The call of `thread` waits, with these descriptors. It keeps what they stood for when it was made.
    pub(crate) fn keep(&mut self, thread: u32, descriptors: [Option<u64>; 2]) {
        self.kept = Kept::default();
        if self.waiting.contains_key(&thread) {
            return;
        }
        let kept = descriptors.map(|fd| Some((fd?, self.descriptor(fd?).ok()?.open)));
        if kept == Kept::default() {
            return;
        }
        for (_, place) in kept.into_iter().flatten() {
            if let Some(Some((_, count))) = self.opens.get_mut(place) {
                *count = count.saturating_add(1);
            }
        }
        self.waiting.insert(thread, kept);
    }

    /// The call of `thread` is over.
    pub(crate) fn end_wait(&mut self, host: &mut impl Host, thread: u32) {
        self.kept = Kept::default();
        let kept = self.waiting.remove(&thread).unwrap_or_default();
        for (_, place) in kept.into_iter().flatten() {
            if let Some(open) = self.let_go(place) {
                open.release(host);
            }
        }
    }

    /// No other thread than `thread` is there any more.
    pub(crate) fn end_other_waits(&mut self, host: &mut impl Host, thread: u32) {
        let others = self
            .waiting
            .keys()
            .copied()
            .filter(|other| *other != thread);
        for other in others.collect::<Vec<_>>() {
            self.end_wait(host, other);
        }
    }

    fn descriptor(&self, fd: u64) -> Result<Descriptor, Errno> {
        if let Some((_, open)) = self.kept.iter().flatten().find(|(kept, _)| *kept == fd) {
            return Ok(Descriptor {
                open: *open,
                close_on_exec: false,
            });
        }
        self.table
            .get(index(fd)?)
            .copied()
            .flatten()
            .ok_or(Errno::EBADF)
    }

    pub fn get(&self, fd: u64) -> Result<&Open, Errno> {
        let open = self.descriptor(fd)?.open;
        self.opens
            .get(open)
            .and_then(Option::as_ref)
            .map(|(open, _)| open)
            .ok_or(Errno::EBADF)
    }

    /// The file, if `fd` is for one.
    pub fn file(&self, fd: u64) -> Option<Node> {
        match self.get(fd).ok()?.object {
            Object::File(node) => Some(node),
            Object::Folder(ref location) => Some(location.node()),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, fd: u64) -> Result<&mut Open, Errno> {
        let open = self.descriptor(fd)?.open;
        self.opens
            .get_mut(open)
            .and_then(Option::as_mut)
            .map(|(open, _)| open)
            .ok_or(Errno::EBADF)
    }

    /// The lowest free descriptor below `limit` for a newly opened file.
    pub fn open(&mut self, open: Open, limit: usize, close_on_exec: bool) -> Result<u64, Errno> {
        let fd = free_slot(&self.table, 0);
        if fd >= limit {
            return Err(Errno::EMFILE);
        }
        let place = free_slot(&self.opens, 0);
        put(&mut self.opens, place, (open, 1));
        put(
            &mut self.table,
            fd,
            Descriptor {
                open: place,
                close_on_exec,
            },
        );
        Ok(fd as u64)
    }

    /// Close `fd`. Returns the open file when that was its last descriptor.
    pub fn close(&mut self, fd: u64) -> Result<Option<Open>, Errno> {
        let place = self.descriptor(fd)?.open;
        if let Some(slot) = self.table.get_mut(index(fd)?) {
            *slot = None;
        }
        Ok(self.let_go(place))
    }

    /// One descriptor less, or a call less that waits. Returns the open file when that was the last.
    fn let_go(&mut self, place: usize) -> Option<Open> {
        let slot = self.opens.get_mut(place)?;
        match slot {
            Some((_, count)) if *count > 1 => {
                *count = count.saturating_sub(1);
                None
            }
            _ => {
                let (closed, _) = slot.take()?;
                self.forget(closed.shared);
                Some(closed)
            }
        }
    }

    /// Nobody watches an open file that is gone.
    fn forget(&mut self, shared: OpenFile) {
        for (open, _) in self.opens.iter_mut().flatten() {
            if let Object::Epoll(epoll) = &mut open.object {
                epoll.forget(shared);
            }
        }
    }

    /// Every `epoll` that watches one of these has to look at it.
    pub(crate) fn look_at(&mut self, changed: &[OpenFile]) {
        for (open, _) in self.opens.iter_mut().flatten() {
            if let Object::Epoll(epoll) = &mut open.object {
                epoll.look_at(changed);
            }
        }
    }

    /// This open file, which `fd` stood for, if another number still does.
    pub fn with_shared(&self, fd: u64, shared: OpenFile) -> Option<&Open> {
        let same = |open: &&Open| open.shared == shared;
        self.get(fd).ok().filter(same).or_else(|| {
            let mut opens = self.opens.iter().flatten().map(|(open, _)| open);
            opens.find(same)
        })
    }

    pub fn close_on_exec(&self, fd: u64) -> Result<bool, Errno> {
        Ok(self.descriptor(fd)?.close_on_exec)
    }

    pub fn set_close_on_exec(&mut self, fd: u64, on: bool) -> Result<(), Errno> {
        let slot = self
            .table
            .get_mut(index(fd)?)
            .and_then(Option::as_mut)
            .ok_or(Errno::EBADF)?;
        slot.close_on_exec = on;
        Ok(())
    }

    /// A copy of `fd` in the lowest free place from `lowest`, below `limit`.
    pub fn duplicate(
        &mut self,
        fd: u64,
        lowest: usize,
        limit: usize,
        close_on_exec: bool,
    ) -> Result<u64, Errno> {
        let open = self.descriptor(fd)?.open;
        let to = free_slot(&self.table, lowest);
        if to >= limit {
            return Err(Errno::EMFILE);
        }
        self.share(open, to, close_on_exec);
        Ok(to as u64)
    }

    /// A copy of `fd` at `to`, another number, which is closed first if it was open. Returns what
    /// [`Descriptors::close`] does.
    pub fn duplicate_to(
        &mut self,
        fd: u64,
        to: u64,
        limit: usize,
        close_on_exec: bool,
    ) -> Result<Option<Open>, Errno> {
        let open = self.descriptor(fd)?.open;
        let place = index(to)
            .ok()
            .filter(|to| *to < limit)
            .ok_or(Errno::EBADF)?;
        let closed = self.close(to).unwrap_or(None);
        self.share(open, place, close_on_exec);
        Ok(closed)
    }

    fn share(&mut self, open: usize, to: usize, close_on_exec: bool) {
        if let Some(Some((_, count))) = self.opens.get_mut(open) {
            *count = count.saturating_add(1);
        }
        put(
            &mut self.table,
            to,
            Descriptor {
                open,
                close_on_exec,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::testing::TestHost;

    #[test]
    fn descriptors_take_the_lowest_free_number() {
        let mut host = TestHost::default();
        let mut f = Descriptors::new(&mut host);
        assert_eq!(f.duplicate(1, 0, 8, true), Ok(3));
        assert!(f.close(0).unwrap().is_some());
        assert_eq!(f.duplicate(3, 0, 8, false), Ok(0));
        assert_eq!(
            f.get(0).unwrap().object,
            Object::Console {
                input: false,
                output: Some(Stream::Output)
            }
        );
        assert_eq!(
            (f.close_on_exec(3), f.close_on_exec(0)),
            (Ok(true), Ok(false))
        );
        assert_eq!(f.duplicate(1, 6, 8, false), Ok(6));
        assert_eq!(f.duplicate(1, 6, 8, false), Ok(7));
        assert_eq!(f.duplicate(1, 6, 8, false), Err(Errno::EMFILE));
        assert!(f.duplicate_to(2, 8, 8, false).is_err());
    }

    #[test]
    fn copies_share_one_open_file_until_the_last_is_closed() {
        let mut host = TestHost::default();
        let mut f = Descriptors::new(&mut host);
        assert_eq!(
            f.open(
                Open::new(&mut host, Object::Device(Device::Zero), 0),
                8,
                false
            ),
            Ok(3)
        );
        assert!(f.duplicate_to(3, 1, 8, false).unwrap().is_some());
        assert_eq!(f.get(3).unwrap().shared, f.get(1).unwrap().shared);
        assert!(f.close(3).unwrap().is_none());
        assert_eq!(
            f.close(1).unwrap().unwrap().object,
            Object::Device(Device::Zero)
        );
        // The place of the open file is used again.
        assert_eq!(
            f.open(
                Open::new(&mut host, Object::Device(Device::Null), 0),
                8,
                false
            ),
            Ok(1)
        );
        assert_eq!(f.get(3).err(), Some(Errno::EBADF));
    }

    #[test]
    fn only_the_lower_half_of_the_register_counts() {
        let mut host = TestHost::default();
        let mut f = Descriptors::new(&mut host);
        assert!(f.get(0xFFFF_FFFF_0000_0001).is_ok());
        for bad in [3, u64::MAX, 0x8000_0000] {
            assert_eq!(f.close(bad).err(), Some(Errno::EBADF));
        }
    }
}
