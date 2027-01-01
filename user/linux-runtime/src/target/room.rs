// SPDX-License-Identifier: MIT OR Apache-2.0
//! Memory that a process has together with the service for the programs, for requests and answers that do not fit in a message
//! (ADR-0084). The service makes it, for that process alone, and both copy everything out before they look at it.

use super::PAGE;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use libtoren::{Error, Handle, OwnedHandle, flags, mem_create, rights, window};

/// In the mapping window of the service. A process has the first place only.
const PLACES: u64 = 0x3C00_0000;
/// The most that is written at once, and what is said about it.
pub const LEN: usize = (64 << 10) + 2 * PAGE as usize;
const PAGES: u64 = LEN as u64 / PAGE;
/// More processes than this send theirs in pieces.
const MAX_ROOMS: usize = 256;

/// A bit for each place that the service has taken.
static TAKEN: [AtomicU64; MAX_ROOMS / 64] = [const { AtomicU64::new(0) }; MAX_ROOMS / 64];

pub struct Room {
    place: usize,
}

impl Room {
    /// In the service: a new one, and the capability for the process.
    pub fn new() -> Option<(Room, OwnedHandle)> {
        let first = |taken: u64| {
            let number = taken.trailing_ones();
            (number < u64::BITS).then(|| taken | 1 << number)
        };
        let place = TAKEN.iter().enumerate().find_map(|(i, word)| {
            let before = word.try_update(Ordering::Relaxed, Ordering::Relaxed, first);
            Some(i * 64 + before.ok()?.trailing_ones() as usize)
        })?;
        let made = || {
            let memory = mem_create(PAGES)?;
            let may = rights::READ | rights::WRITE | rights::MAP;
            let theirs = memory.handle().derive(may, flags::TRANSFERABLE)?;
            Ok::<_, Error>((Room::map(memory.handle(), place)?, theirs))
        };
        let made = made();
        if made.is_err() {
            free(place);
        }
        made.ok()
    }

    /// In a process, which has none yet: what it got from the service.
    pub fn from_service(memory: OwnedHandle) -> Option<Room> {
        Room::map(memory.handle(), 0).ok()
    }

    /// The memory stays as long as it is mapped, without a capability.
    fn map(memory: Handle, place: usize) -> Result<Room, Error> {
        let room = Room { place };
        // SAFETY: nothing else uses these addresses: the service takes each place once, and a process maps only the first one,
        // once.
        unsafe { libtoren::mem_map_object_part(memory, room.start(), true, 0, PAGES as u32)? };
        Ok(room)
    }

    fn start(&self) -> u64 {
        window(PLACES) + (self.place * LEN) as u64
    }

    /// Whether all of `data` fitted.
    pub fn put(&mut self, data: &[u8]) -> bool {
        if data.len() > LEN {
            return false;
        }
        // SAFETY: `map` mapped `LEN` bytes there, writable, and they stay until `Room::close`. There are never references to them,
        // as the other side can write there at any time: then it gets some mixture of its own making.
        unsafe { core::ptr::copy(data.as_ptr(), self.start() as *mut u8, data.len()) };
        true
    }

    /// Add the first `len` bytes to `to`. `None` if there are not so many.
    pub fn take(&self, len: usize, to: &mut Vec<u8>) -> Option<()> {
        if len > LEN {
            return None;
        }
        let old = to.len();
        to.resize(old + len, 0);
        let to = to.get_mut(old..)?;
        // SAFETY: as in `put`. `to` has `len` bytes.
        unsafe { core::ptr::copy(self.start() as *const u8, to.as_mut_ptr(), len) };
        Some(())
    }

    /// In the service: the process is gone.
    pub fn close(self) {
        // SAFETY: from `map`, and there are no references.
        if unsafe { libtoren::mem_unmap(self.start(), LEN as u64) }.is_ok() {
            free(self.place);
        }
    }
}

fn free(place: usize) {
    if let Some(word) = TAKEN.get(place / 64) {
        word.fetch_and(!(1 << (place % 64)), Ordering::Relaxed);
    }
}
