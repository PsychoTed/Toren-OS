// SPDX-License-Identifier: MIT OR Apache-2.0

//! Open files, their locks and who watches them, for hosts whose files know nothing of these.

use super::{LockTable, WatchTable};
use crate::watching::{FileEvent, Opened, Watcher, WatcherState, Watching, folder_bit};
use crate::{HostError, LockOwner, Node, OpenFile, OpenState};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

#[derive(Clone)]
struct Open {
    state: OpenState,
    /// How many hold it.
    held: u32,
    file: Option<Opened>,
    /// The file does not have the name any more with which it was opened.
    removed: bool,
}

/// It panics when the library breaks the contract of [`Files`](crate::Files).
#[derive(Clone, Default)]
pub struct OpenFiles {
    opens: BTreeMap<OpenFile, Open>,
    last: OpenFile,
    pub locks: LockTable,
    pub watches: WatchTable,
    /// Watched files without a name that are still open.
    nameless: BTreeSet<Node>,
}

impl OpenFiles {
    fn get(&mut self, open: OpenFile) -> &mut Open {
        self.opens.get_mut(&open).expect("an open file")
    }

    pub fn open(&mut self, flags: u32, file: Option<Opened>) -> OpenFile {
        self.last += 1;
        let open = Open {
            state: OpenState { position: 0, flags },
            held: 1,
            file,
            removed: false,
        };
        self.opens.insert(self.last, open);
        self.tell(self.last, raw::IN_OPEN);
        self.last
    }

    pub fn state(&mut self, open: OpenFile) -> &mut OpenState {
        &mut self.get(open).state
    }

    pub fn hold(&mut self, open: OpenFile) {
        self.get(open).held += 1;
    }

    /// How often it is held.
    pub fn held(&self, open: OpenFile) -> u32 {
        self.opens.get(&open).map_or(0, |open| open.held)
    }

    pub fn release(&mut self, open: OpenFile) {
        let own = self.get(open);
        own.held -= 1;
        if own.held > 0 {
            return;
        }
        let writable = own.file.as_ref().is_some_and(|file| file.writable);
        self.tell(
            open,
            if writable {
                raw::IN_CLOSE_WRITE
            } else {
                raw::IN_CLOSE_NOWRITE
            },
        );
        let file = self.opens.remove(&open).and_then(|open| open.file);
        self.locks
            .release(|_, owner| owner == LockOwner::Open(open) || owner == LockOwner::Whole(open));
        if let Some(file) = file
            && self.nameless.contains(&file.node)
        {
            self.without_name(file.node);
        }
    }

    /// Whether nobody holds an open file, has a lock or watches.
    pub fn is_empty(&self) -> bool {
        self.opens.is_empty()
            && self.locks.is_empty()
            && self.watches.is_empty()
            && self.nameless.is_empty()
    }

    /// Something was done with this open file.
    fn tell(&mut self, open: OpenFile, events: u32) {
        if !self.watches.any() {
            return;
        }
        let Some(open) = self.opens.get(&open) else {
            return;
        };
        if let Some(file) = &open.file {
            let place = file.place.as_ref();
            self.watches.tell_both(
                file.node,
                place.map(|(folder, name)| (*folder, name.as_slice())),
                events | folder_bit(file.is_folder),
                open.removed,
            );
        }
    }

    /// The `IN_*` that somebody wants to hear of what is done with this open file.
    pub fn wanted_of(&self, open: OpenFile) -> u32 {
        let file = self.opens.get(&open).and_then(|open| open.file.as_ref());
        file.map_or(0, |file| {
            let folder = file.place.as_ref().map(|(folder, _)| *folder);
            self.watches.wanted_of(file.node, folder)
        })
    }

    /// The node has lost its last name. It is gone when nobody has it open.
    fn without_name(&mut self, node: Node) {
        if !self.watches.is_watched(node) {
            self.nameless.remove(&node);
            return;
        }
        let mut files = self.opens.values().filter_map(|open| open.file.as_ref());
        if files.any(|file| file.node == node) {
            self.nameless.insert(node);
        } else {
            self.nameless.remove(&node);
            self.watches.gone(node);
        }
    }

    /// The files that were opened with this name, if it is still theirs.
    fn opened_as(&mut self, node: Node, place: (Node, &[u8])) -> impl Iterator<Item = &mut Open> {
        self.opens.values_mut().filter(move |open| {
            let file = open.file.as_ref().filter(|file| file.node == node);
            let own = file.and_then(|file| file.place.as_ref());
            !open.removed && own.is_some_and(|(folder, name)| (*folder, name.as_slice()) == place)
        })
    }
}

impl Watching for OpenFiles {
    fn happened(&mut self, event: FileEvent<'_>) {
        match event {
            FileEvent::Open { open, events } => self.tell(open, events),
            FileEvent::Node {
                node,
                place,
                events,
            } => self.watches.tell_both(node, place, events, false),
            FileEvent::Created { place, is_folder } => self.watches.created(place, is_folder),
            FileEvent::Removed {
                node,
                place,
                is_folder,
                last,
            } => {
                self.opened_as(node, place)
                    .for_each(|open| open.removed = true);
                if !is_folder {
                    // The number of its names.
                    self.watches.tell(node, b"", raw::IN_ATTRIB, 0, false);
                }
                if last {
                    self.without_name(node);
                }
                let events = raw::IN_DELETE | folder_bit(is_folder);
                self.watches.tell(place.0, place.1, events, 0, false);
            }
            FileEvent::Moved {
                node,
                from,
                to,
                is_folder,
                replaced,
            } => {
                if let Some((old, _)) = replaced {
                    self.opened_as(old, to).for_each(|open| open.removed = true);
                }
                for open in self.opened_as(node, from) {
                    if let Some(file) = &mut open.file {
                        file.place = Some((to.0, to.1.into()));
                    }
                }
                if from.0 != to.0 {
                    self.watches.grow();
                }
                let cookie = self.watches.next_move();
                for (place, events) in [(from, raw::IN_MOVED_FROM), (to, raw::IN_MOVED_TO)] {
                    let events = events | folder_bit(is_folder);
                    self.watches.tell(place.0, place.1, events, cookie, false);
                }
                if let Some((old, _)) = replaced.filter(|_| !is_folder) {
                    self.watches.tell(old, b"", raw::IN_ATTRIB, 0, false);
                }
                self.watches.tell(node, b"", raw::IN_MOVE_SELF, 0, false);
                if let Some((old, true)) = replaced {
                    self.without_name(old);
                }
            }
        }
    }

    fn create_watcher(&mut self) -> Result<Watcher, HostError> {
        self.watches.create()
    }

    fn watch(&mut self, watcher: Watcher, node: Node, events: u32) -> Result<i32, HostError> {
        self.watches.watch(watcher, node, events)
    }

    fn unwatch(&mut self, watcher: Watcher, watch: i32) -> Result<(), HostError> {
        self.watches.unwatch(watcher, watch)
    }

    fn watcher(&mut self, watcher: Watcher) -> WatcherState {
        self.watches.state(watcher)
    }

    fn read_events(&mut self, watcher: Watcher, room: usize) -> Vec<u8> {
        self.watches.read(watcher, room)
    }

    fn hold_watcher(&mut self, watcher: Watcher) {
        self.watches.hold(watcher);
    }

    fn release_watcher(&mut self, watcher: Watcher) {
        self.watches.release(watcher);
    }
}
