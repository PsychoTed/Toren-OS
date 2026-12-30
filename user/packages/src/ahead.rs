// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fetches the next file while the last one is written: a thread of its own with a connection of its own, and a queue
//! between the two. On a USB stick writing takes most of the time, and nothing was fetched meanwhile.

extern crate alloc;

use crate::lock::Lock;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::{Deadline, Endpoint, Handle, Notification, clock_get};
use toren_net::SECOND;
use toren_net::web::Page;
use toren_packages::{Error, Result};

/// So much waits at most to be written. A part of a delta has about 10 MB.
const ROOM: usize = 16 << 20;
/// The heap gives a range of this size back to the system when it is free.
const BLOCK: usize = 1 << 20;

struct Queue {
    /// Goes up with each file, and when nobody wants the last one any more.
    turn: u64,
    /// What is or was fetched. Empty: nothing.
    path: String,
    most: u64,
    /// The thread has not seen it yet.
    is_new: bool,
    blocks: VecDeque<Vec<u8>>,
    bytes: usize,
    end: Option<Result<()>>,
    /// Nothing more is fetched soon, so the connection can go.
    is_over: bool,
}

static QUEUE: Lock<Queue> = Lock::new(Queue {
    turn: 0,
    path: String::new(),
    most: 0,
    is_new: false,
    blocks: VecDeque::new(),
    bytes: 0,
    end: None,
    is_over: false,
});
/// Wakes the thread, and the one that reads. 0 until they are there.
static WORK: AtomicU32 = AtomicU32::new(0);
static NEWS: AtomicU32 = AtomicU32::new(0);
static NET: AtomicU32 = AtomicU32::new(0);

fn bell(raw: &AtomicU32) -> Option<Notification> {
    let handle = Handle::from_raw(raw.load(Ordering::Acquire)).ok()?;
    Some(Notification(handle))
}

fn ring(raw: &AtomicU32) {
    let _ = bell(raw).map(|bell| bell.signal(1));
}

impl Queue {
    /// Forgets the file. What came of it is the caller's to drop, after the lock.
    #[must_use]
    fn turn_to(&mut self, path: String, most: u64) -> VecDeque<Vec<u8>> {
        self.turn = self.turn.wrapping_add(1);
        (self.is_new, self.path, self.most) = (!path.is_empty(), path, most);
        (self.bytes, self.end, self.is_over) = (0, None, false);
        core::mem::take(&mut self.blocks)
    }

    /// `false`: there is no room now.
    fn push(&mut self, piece: &[u8]) -> Result<bool> {
        let bytes = self.bytes.saturating_add(piece.len());
        if bytes > ROOM && self.bytes > 0 {
            return Ok(false);
        }
        let has_room = |block: &&mut Vec<u8>| block.capacity() - block.len() >= piece.len();
        match self.blocks.back_mut().filter(has_room) {
            Some(block) => block.extend_from_slice(piece),
            None => {
                // The first is probably waited for, and taken at once.
                let size = if self.bytes == 0 { 0 } else { BLOCK };
                let mut block = Vec::new();
                let more = block.try_reserve_exact(size.max(piece.len()));
                more.map_err(|_| Error::NoMemory)?;
                block.extend_from_slice(piece);
                self.blocks.push_back(block);
            }
        }
        self.bytes = bytes;
        Ok(true)
    }
}

/// Begins to fetch a file that is asked for next. Without the thread it is fetched when it is asked for.
pub fn begin(net: Endpoint, path: &str, most: u64) {
    if !has_thread(net) {
        return;
    }
    let old = QUEUE.with(|queue| {
        let is_other = queue.path != path;
        is_other.then(|| queue.turn_to(path.into(), most))
    });
    if old.is_some() {
        ring(&WORK);
    }
}

fn has_thread(net: Endpoint) -> bool {
    if bell(&WORK).is_some() {
        return true;
    }
    // Only one thread comes here, the one that does the work.
    let (Ok(work), Ok(news)) = (Notification::create(), Notification::create()) else {
        return false;
    };
    NET.store(net.0.raw(), Ordering::Release);
    WORK.store(work.handle().raw(), Ordering::Release);
    NEWS.store(news.handle().raw(), Ordering::Release);
    if crate::target::start_fetcher().is_err() {
        WORK.store(0, Ordering::Release);
        NEWS.store(0, Ordering::Release);
        return false;
    }
    // As long as the process.
    core::mem::forget((work, news));
    true
}

/// The command is done, or nobody wants more of it.
pub fn end() {
    forget(true);
}

fn forget(is_over: bool) {
    let old = QUEUE.with(|queue| {
        let old = queue.turn_to(String::new(), 0);
        queue.is_over = is_over;
        old
    });
    drop(old);
    ring(&WORK);
}

/// Hands out the file at `path` as it comes, if it is the one that was begun.
pub fn get(path: &str, give: &mut dyn FnMut(&[u8]) -> Result<()>) -> Option<Result<()>> {
    if !QUEUE.with(|queue| !path.is_empty() && queue.path == path) {
        return None;
    }
    let result = loop {
        let (block, end) = QUEUE.with(|queue| {
            let block = queue.blocks.pop_front();
            queue.bytes -= block.as_ref().map_or(0, Vec::len);
            let end = if block.is_none() { queue.end } else { None };
            (block, end)
        });
        if let Some(block) = block {
            ring(&WORK);
            if let Err(error) = give(&block) {
                break Err(error);
            }
        } else if let Some(end) = end {
            break end;
        } else if crate::service::is_stopped() {
            break Err(Error::Stopped);
        } else if let Some(news) = bell(&NEWS) {
            // Now and then it looks whether the user wants no more.
            let soon = clock_get().map_or(Deadline::Never, |now| {
                Deadline::At(now.saturating_add(SECOND))
            });
            let _ = news.wait(soon);
        }
    };
    forget(false);
    Some(result)
}

/// The thread.
pub fn work(page: Option<Page<'static>>) -> ! {
    let net = Handle::from_raw(NET.load(Ordering::Acquire)).map(Endpoint);
    let (Ok(net), Some(page)) = (net, page) else {
        libtoren::exit(1)
    };
    let mut server = toren_web::Server::new(net, page);
    loop {
        let (new, is_over) = QUEUE.with(|queue| {
            let new = core::mem::take(&mut queue.is_new);
            let new = new.then(|| (queue.turn, queue.path.clone(), queue.most));
            (new, core::mem::take(&mut queue.is_over))
        });
        let Some((turn, path, most)) = new else {
            if is_over {
                server.hang_up();
            }
            wait();
            continue;
        };
        let mut give = |piece: &[u8]| {
            loop {
                let pushed = QUEUE.with(|queue| match queue.turn == turn {
                    true => queue.push(piece),
                    false => Err(Error::Stopped),
                });
                if pushed? {
                    ring(&NEWS);
                    return Ok(());
                }
                wait();
            }
        };
        let end = server.get(&path, most, &mut give).map_err(Error::Server);
        let end = end.and_then(|given| given);
        QUEUE.with(|queue| {
            if queue.turn == turn {
                queue.end = Some(end);
            }
        });
        ring(&NEWS);
    }
}

fn wait() {
    if bell(&WORK).map(|bell| bell.wait(Deadline::Never)) != Some(Ok(1)) {
        libtoren::exit(1);
    }
}
