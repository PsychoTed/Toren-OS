// SPDX-License-Identifier: MIT OR Apache-2.0

//! Who watches which file, and the events that wait for them.

use crate::watching::{Watcher, WatcherState, folder_bit};
use crate::{HostError, Node};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// Of one watcher. Linux counts events instead, up to 16,384.
const MOST_BYTES: usize = 1 << 18;
pub const MOST_WATCHERS: usize = 256;
/// Of all watchers.
pub const MOST_WATCHES: usize = 8192;
/// `struct inotify_event` without the name.
const EVENT: usize = 16;
/// What stays of a watch's mask, beside the events.
const OPTIONS: u32 = raw::IN_EXCL_UNLINK | raw::IN_ONESHOT;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Event {
    watch: i32,
    events: u32,
    /// The same for both halves of a move.
    cookie: u32,
    name: Vec<u8>,
}

impl Event {
    /// The length of the name with the zeroes after it, at least one.
    fn name_len(&self) -> usize {
        match self.name.len() {
            0 => 0,
            len => (len + 1).next_multiple_of(EVENT),
        }
    }

    fn len(&self) -> usize {
        EVENT + self.name_len()
    }

    fn put(&self, out: &mut Vec<u8>) {
        let end = out.len() + self.len();
        out.extend(self.watch.to_le_bytes());
        for number in [self.events, self.cookie, self.name_len() as u32] {
            out.extend(number.to_le_bytes());
        }
        out.extend(&self.name);
        out.resize(end, 0);
    }
}

#[derive(Clone, Default)]
struct Queue {
    holders: u32,
    /// The last number of a watch. None is used again.
    last: i32,
    watches: BTreeMap<i32, Node>,
    events: VecDeque<Event>,
    bytes: usize,
    changes: u64,
}

impl Queue {
    fn push(&mut self, event: Event) {
        if self.events.back() == Some(&event) {
            return;
        }
        let lost = Event {
            watch: -1,
            events: raw::IN_Q_OVERFLOW,
            cookie: 0,
            name: Vec::new(),
        };
        let event = if self.bytes + event.len() <= MOST_BYTES {
            event
        } else if self.events.back() != Some(&lost) {
            lost
        } else {
            return;
        };
        self.bytes += event.len();
        self.events.push_back(event);
        self.changes += 1;
    }
}

#[derive(Clone, Copy)]
struct Watch {
    number: i32,
    events: u32,
}

/// It panics when the library breaks the contract of [`Watching`](crate::Watching).
#[derive(Clone, Default)]
pub struct WatchTable {
    queues: BTreeMap<Watcher, Queue>,
    watches: BTreeMap<(Node, Watcher), Watch>,
    last: Watcher,
    last_move: u32,
    /// Something was put in a queue.
    news: bool,
    /// Counts what can make somebody want to hear of more.
    grown: u64,
}

impl WatchTable {
    fn queue(&mut self, watcher: Watcher) -> &mut Queue {
        self.queues.get_mut(&watcher).expect("a watcher")
    }

    /// Whether anybody watches anything.
    pub fn any(&self) -> bool {
        !self.watches.is_empty()
    }

    /// What was not worth telling can be from now on: a new watch, or a file has come to another folder.
    pub fn grow(&mut self) {
        self.grown = self.grown.wrapping_add(1).max(1);
    }

    /// Another number when more can be worth telling than before. 0 while nobody watches anything.
    pub fn wanted(&self) -> u64 {
        if self.any() { self.grown } else { 0 }
    }

    /// The `IN_*` that somebody wants to hear of this node, as [`WatchTable::tell_both`] tells them.
    pub fn wanted_of(&self, node: Node, folder: Option<Node>) -> u32 {
        let watches = self.watches_of(node);
        let all = watches.chain(
            folder
                .into_iter()
                .flat_map(|folder| self.watches_of(folder)),
        );
        all.fold(0, |all, (_, watch)| all | watch.events) & raw::IN_ALL_EVENTS
    }

    /// Whether anybody got an event since the last call.
    pub fn take_news(&mut self) -> bool {
        core::mem::take(&mut self.news)
    }

    /// Whether nobody holds a watcher.
    pub fn is_empty(&self) -> bool {
        self.queues.is_empty()
    }

    pub fn is_watched(&self, node: Node) -> bool {
        self.watches_of(node).next().is_some()
    }

    fn watches_of(&self, node: Node) -> impl Iterator<Item = (Watcher, Watch)> {
        let all = self.watches.range((node, 0)..=(node, Watcher::MAX));
        all.map(|((_, watcher), watch)| (*watcher, *watch))
    }

    pub fn next_move(&mut self) -> u32 {
        self.last_move = self.last_move.wrapping_add(1).max(1);
        self.last_move
    }

    /// Tell those who watch `node`: with a name, it is about that in the folder `node`. `removed`: that is not
    /// its name any more.
    pub fn tell(&mut self, node: Node, name: &[u8], events: u32, cookie: u32, removed: bool) {
        let watches: Vec<_> = self.watches_of(node).collect();
        for (watcher, watch) in watches {
            if watch.events & events & raw::IN_ALL_EVENTS == 0
                || removed && watch.events & raw::IN_EXCL_UNLINK != 0
            {
                continue;
            }
            let event = Event {
                watch: watch.number,
                events,
                cookie,
                name: name.into(),
            };
            self.queue(watcher).push(event);
            self.news = true;
            if watch.events & raw::IN_ONESHOT != 0 {
                self.end(node, watcher, watch.number);
            }
        }
    }

    /// The node is gone, and with it all watches.
    pub fn gone(&mut self, node: Node) {
        self.tell(node, b"", raw::IN_DELETE_SELF, 0, false);
        let watches: Vec<_> = self.watches_of(node).collect();
        for (watcher, watch) in watches {
            self.end(node, watcher, watch.number);
        }
    }

    fn end(&mut self, node: Node, watcher: Watcher, watch: i32) {
        self.watches.remove(&(node, watcher));
        let queue = self.queue(watcher);
        queue.watches.remove(&watch);
        queue.push(Event {
            watch,
            events: raw::IN_IGNORED,
            cookie: 0,
            name: Vec::new(),
        });
        self.news = true;
    }

    pub fn create(&mut self) -> Result<Watcher, HostError> {
        if self.queues.len() >= MOST_WATCHERS {
            return Err(HostError::NoMemory);
        }
        self.last += 1;
        let queue = Queue {
            holders: 1,
            ..Queue::default()
        };
        self.queues.insert(self.last, queue);
        Ok(self.last)
    }

    pub fn watch(&mut self, watcher: Watcher, node: Node, mask: u32) -> Result<i32, HostError> {
        let events = mask & (raw::IN_ALL_EVENTS | OPTIONS);
        self.grow();
        if let Some(watch) = self.watches.get_mut(&(node, watcher)) {
            if mask & raw::IN_MASK_CREATE != 0 {
                return Err(HostError::Exists);
            }
            let old = if mask & raw::IN_MASK_ADD != 0 {
                watch.events
            } else {
                0
            };
            watch.events = old | events;
            return Ok(watch.number);
        }
        if self.watches.len() >= MOST_WATCHES {
            return Err(HostError::NoSpace);
        }
        let queue = self.queue(watcher);
        let number = queue.last.checked_add(1).ok_or(HostError::NoSpace)?;
        queue.last = number;
        queue.watches.insert(number, node);
        self.watches
            .insert((node, watcher), Watch { number, events });
        Ok(number)
    }

    pub fn unwatch(&mut self, watcher: Watcher, watch: i32) -> Result<(), HostError> {
        let node = self.queue(watcher).watches.get(&watch).copied();
        self.end(node.ok_or(HostError::NotFound)?, watcher, watch);
        Ok(())
    }

    pub fn state(&mut self, watcher: Watcher) -> WatcherState {
        let queue = self.queue(watcher);
        WatcherState {
            bytes: queue.bytes,
            changes: queue.changes,
        }
    }

    pub fn read(&mut self, watcher: Watcher, room: usize) -> Vec<u8> {
        let queue = self.queue(watcher);
        let mut out = Vec::new();
        while let Some(event) = queue
            .events
            .pop_front_if(|event| out.len() + event.len() <= room)
        {
            event.put(&mut out);
        }
        queue.bytes -= out.len();
        out
    }

    pub fn hold(&mut self, watcher: Watcher) {
        self.queue(watcher).holders += 1;
    }

    pub fn release(&mut self, watcher: Watcher) {
        let queue = self.queue(watcher);
        queue.holders -= 1;
        if queue.holders == 0 {
            let queue = self.queues.remove(&watcher).unwrap_or_default();
            for node in queue.watches.values() {
                self.watches.remove(&(*node, watcher));
            }
        }
    }

    /// Something in `place` or `node` itself, which has that place.
    pub fn tell_both(
        &mut self,
        node: Node,
        place: Option<(Node, &[u8])>,
        events: u32,
        removed: bool,
    ) {
        if let Some((folder, name)) = place {
            self.tell(folder, name, events, 0, removed);
        }
        self.tell(node, b"", events, 0, false);
    }

    pub fn created(&mut self, (folder, name): (Node, &[u8]), is_folder: bool) {
        let events = raw::IN_CREATE | folder_bit(is_folder);
        self.tell(folder, name, events, 0, false);
    }
}
