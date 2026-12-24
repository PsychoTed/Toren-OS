// SPDX-License-Identifier: MIT OR Apache-2.0

//! Programs that want to hear when files change (`inotify`).
//!
//! The library tells the host what its program does with files, and the host keeps the events for those who
//! watch. So a program hears of every Linux program that the host brings together, and not of what others do
//! with the same files.

use crate::calls::{Reply, int};
use crate::file_calls::HERE;
use crate::files::{Object, Open};
use crate::memory::check_user;
use crate::{Errno, Host, HostError, Kind, Node, OpenFile, Process, Source};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The host's name for what `inotify_init` makes.
pub type Watcher = u64;

/// A folder, and the name of something in it.
pub type Place<'a> = (Node, &'a [u8]);

/// What an open file stands for, for those who watch it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Opened {
    pub node: Node,
    /// The folder and the name with which it was opened. The host follows it when it moves.
    pub place: Option<(Node, Vec<u8>)>,
    pub is_folder: bool,
    pub writable: bool,
}

/// Something that a program did with a file. `events` are Linux `IN_*`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileEvent<'a> {
    /// Through an open file. The host knows itself when one is opened, and closed by the last program.
    Open { open: OpenFile, events: u32 },
    /// By its name.
    Node {
        node: Node,
        place: Option<Place<'a>>,
        events: u32,
    },
    /// A new name in a folder.
    Created { place: Place<'a>, is_folder: bool },
    /// A name less. After the `last` one the file is gone when nobody has it open.
    Removed {
        node: Node,
        place: Place<'a>,
        is_folder: bool,
        last: bool,
    },
    /// A name moved, perhaps to one that something else had: that node, and whether it was its last name.
    Moved {
        node: Node,
        from: Place<'a>,
        to: Place<'a>,
        is_folder: bool,
        replaced: Option<(Node, bool)>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WatcherState {
    /// Of events that nobody has read.
    pub bytes: usize,
    /// Counts new events.
    pub changes: u64,
}

/// The part of the host that knows who watches which file.
pub trait Watching {
    fn happened(&mut self, event: FileEvent<'_>);
    /// A new one, held once.
    fn create_watcher(&mut self) -> Result<Watcher, HostError>;
    /// Watch a node for `events`, which can also have the options of `inotify_add_watch` that are not about
    /// the path. Returns the number of the watch, the same one for the same node. `Exists` if there is one
    /// and `IN_MASK_CREATE` forbids that, `NoSpace` if there are too many. The host does not hold the node.
    fn watch(&mut self, watcher: Watcher, node: Node, events: u32) -> Result<i32, HostError>;
    /// `NotFound` when there is no such watch.
    fn unwatch(&mut self, watcher: Watcher, watch: i32) -> Result<(), HostError>;
    fn watcher(&mut self, watcher: Watcher) -> WatcherState;
    /// Take the oldest events, as many as fit in `room` bytes: `struct inotify_event`, each with its name.
    fn read_events(&mut self, watcher: Watcher, room: usize) -> Vec<u8>;
    fn hold_watcher(&mut self, watcher: Watcher);
    fn release_watcher(&mut self, watcher: Watcher);
}

/// More than that is not read at once.
const MOST: u64 = 1 << 16;
/// The bits that `inotify_add_watch` knows.
const KNOWN: u32 = raw::IN_ALL_EVENTS
    | raw::IN_UNMOUNT
    | raw::IN_Q_OVERFLOW
    | raw::IN_IGNORED
    | raw::IN_ONLYDIR
    | raw::IN_DONT_FOLLOW
    | raw::IN_EXCL_UNLINK
    | raw::IN_MASK_CREATE
    | raw::IN_MASK_ADD
    | raw::IN_ISDIR
    | raw::IN_ONESHOT;

/// The bit for a folder, which comes with the events.
pub fn folder_bit(is_folder: bool) -> u32 {
    if is_folder { raw::IN_ISDIR } else { 0 }
}

impl Process {
    pub(crate) fn inotify_init(&mut self, host: &mut impl Host, flags: u64) -> Reply {
        let flags = int(flags);
        if flags & !(raw::IN_CLOEXEC | raw::IN_NONBLOCK) != 0 {
            return Err(Errno::EINVAL);
        }
        let limit = self.open_files();
        self.files.check_room(1, limit)?;
        let object = Object::Watcher(host.watching().create_watcher()?);
        let open = Open::new(host, object, raw::O_RDONLY | flags & raw::IN_NONBLOCK);
        self.files.open(open, limit, flags & raw::IN_CLOEXEC != 0)
    }

    fn watcher(&self, fd: u64) -> Result<Watcher, Errno> {
        match self.files.get(fd)?.object {
            Object::Watcher(watcher) => Ok(watcher),
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn inotify_add_watch(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        path: u64,
        events: u64,
    ) -> Reply {
        let events = int(events);
        let both = raw::IN_MASK_ADD | raw::IN_MASK_CREATE;
        if events & KNOWN == 0 {
            return Err(Errno::EINVAL);
        }
        self.files.get(fd)?;
        if events & both == both {
            return Err(Errno::EINVAL);
        }
        let watcher = self.watcher(fd)?;
        let path = self.path(host, path)?;
        let found = self.find(host, HERE, &path, events & raw::IN_DONT_FOLLOW == 0)?;
        let (node, metadata) = found.existing()?;
        if events & raw::IN_ONLYDIR != 0 && metadata.kind != Kind::Folder {
            return Err(Errno::ENOTDIR);
        }
        self.allowed(&metadata, raw::R_OK)?;
        let watch = host.watching().watch(watcher, node, events)?;
        Ok(watch as u64)
    }

    pub(crate) fn inotify_rm_watch(&mut self, host: &mut impl Host, fd: u64, watch: u64) -> Reply {
        let watcher = self.watcher(fd)?;
        let removed = host.watching().unwatch(watcher, int(watch) as i32);
        removed.map_err(|_| Errno::EINVAL)?;
        Ok(0)
    }

    pub(crate) fn read_watcher(
        &mut self,
        host: &mut impl Host,
        watcher: Watcher,
        flags: u32,
        [addr, len]: [u64; 2],
    ) -> Reply {
        check_user(addr, len)?;
        let deadline = if flags & raw::O_NONBLOCK != 0 {
            0
        } else {
            u64::MAX
        };
        loop {
            let state = host.watching().watcher(watcher);
            if state.bytes > 0 {
                break;
            }
            let source = Source::WatcherChanged(watcher, state.changes);
            if !self.wait(host, &[source], deadline)? {
                return Err(Errno::EAGAIN);
            }
        }
        let events = host.watching().read_events(watcher, len.min(MOST) as usize);
        if events.is_empty() {
            // The first one does not fit.
            return Err(Errno::EINVAL);
        }
        self.memory.write(host, addr, &events)?;
        Ok(events.len() as u64)
    }

    /// Tell those who watch the file that `fd` stands for.
    pub(crate) fn tell(&self, host: &mut impl Host, fd: u64, events: u32) {
        if let Ok(open) = self.files.get(fd)
            && matches!(open.object, Object::File(_) | Object::Folder(_))
        {
            host.watching().happened(FileEvent::Open {
                open: open.shared,
                events,
            });
        }
    }
}

/// What `object` is for those who watch, if anybody can.
pub(crate) fn opened(
    object: &Object,
    place: Option<(Node, Vec<u8>)>,
    flags: u32,
) -> Option<Opened> {
    let (node, is_folder) = match object {
        _ if flags & raw::O_PATH != 0 => return None,
        Object::File(node) => (*node, false),
        Object::Folder(location) => (location.node(), true),
        _ => return None,
    };
    Some(Opened {
        node,
        place,
        is_folder,
        writable: flags & raw::O_ACCMODE != raw::O_RDONLY,
    })
}
