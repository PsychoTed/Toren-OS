// SPDX-License-Identifier: MIT OR Apache-2.0
//! Memory that two programs' processes share for a pipe between them, or that one has for a pipe to itself, so that the service has nothing to do with what they
//! say there (ADR-0069). The service has it too, and can take it back at any time.

use super::PAGE;
use super::link::DIRECT_NEWS;
use core::sync::atomic::{AtomicU64, Ordering};
use libtoren::{Error, Handle, Notification, OwnedHandle, flags, mem_create, rights, window};
use toren_linux::shared::ring::{WORDS, Words};
use toren_linux::shared::{Direct, MAX_DIRECT};

/// Where it is in the mapping window, in the service and in the programs' processes.
const PLACES: u64 = 0x3A00_0000;
const LEN: u64 = (WORDS * size_of::<u64>()) as u64;
const PAGES: u64 = LEN / PAGE;
const _: () = assert!(LEN.is_multiple_of(PAGE));

/// A bit for each place that is taken.
static TAKEN: [AtomicU64; MAX_DIRECT / 64] = [const { AtomicU64::new(0) }; MAX_DIRECT / 64];

/// Addresses with the memory of one pipe.
struct Place(usize);

impl Place {
    /// Map `memory` in a free place. The caller unmaps it, unless the whole process goes.
    fn map(memory: Handle) -> Option<Place> {
        let first = |taken: u64| {
            let number = taken.trailing_ones();
            (number < u64::BITS).then(|| taken | 1 << number)
        };
        let place = TAKEN.iter().enumerate().find_map(|(i, word)| {
            let before = word.try_update(Ordering::Relaxed, Ordering::Relaxed, first);
            Some(Place(i * 64 + before.ok()?.trailing_ones() as usize))
        })?;
        // SAFETY: nothing else uses these addresses while the place is taken. Everybody reads and writes there only
        // atomically (`words`).
        let mapped =
            unsafe { libtoren::mem_map_object_part(memory, place.start(), true, 0, PAGES as u32) };
        if mapped.is_err() {
            place.free();
            return None;
        }
        Some(place)
    }

    fn start(&self) -> u64 {
        window(PLACES) + self.0 as u64 * LEN
    }

    fn words(&self) -> &[AtomicU64; WORDS] {
        // SAFETY: `map` put all of it there, writable and aligned to a page, and it stays until `unmap`, which nobody calls
        // while there is a reference. Others change it only atomically. The memory is never revoked.
        unsafe { &*(self.start() as *const [AtomicU64; WORDS]) }
    }

    fn unmap(&self) {
        // SAFETY: from `map`, and the callers have no references.
        if unsafe { libtoren::mem_unmap(self.start(), LEN) }.is_ok() {
            self.free();
        }
    }

    fn free(&self) {
        if let Some(word) = TAKEN.get(self.0 / 64) {
            word.fetch_and(!(1 << (self.0 % 64)), Ordering::Relaxed);
        }
    }
}

/// In a copy of a process, which has nothing of what is mapped here.
pub fn forget_all() {
    TAKEN
        .iter()
        .for_each(|word| word.store(0, Ordering::Relaxed));
}

/// The service's side.
pub struct Memory {
    memory: OwnedHandle,
    place: Place,
}

impl Memory {
    pub fn new() -> Option<Memory> {
        let memory = mem_create(PAGES).ok()?;
        let place = Place::map(memory.handle())?;
        Some(Memory { memory, place })
    }

    /// The capability for a program.
    pub fn share(&self) -> Result<OwnedHandle, Error> {
        let may = rights::READ | rights::WRITE | rights::MAP;
        self.memory.handle().derive(may, flags::TRANSFERABLE)
    }
}

impl Words for Memory {
    fn words(&self) -> &[AtomicU64; WORDS] {
        self.place.words()
    }
}

impl Drop for Memory {
    /// The programs keep it until they have seen that it is closed.
    fn drop(&mut self) {
        self.place.unmap();
    }
}

/// A program's side.
pub struct Shared {
    place: Place,
    /// Of the process at the other end, if that is another one.
    other: Option<Notification>,
}

impl Shared {
    /// With the capabilities from the service.
    pub fn new(memory: OwnedHandle, other: Option<OwnedHandle>) -> Option<Shared> {
        let place = Place::map(memory.handle())?;
        let other = other.map(|other| Notification(core::mem::ManuallyDrop::new(other).handle()));
        Some(Shared { place, other })
    }
}

impl Words for Shared {
    fn words(&self) -> &[AtomicU64; WORDS] {
        self.place.words()
    }
}

impl Direct for Shared {
    fn wake(&self) {
        // If it is gone, the service closes the pipe.
        if let Some(other) = self.other {
            let _ = other.signal(DIRECT_NEWS);
        }
    }

    fn leave(self) {
        self.place.unmap();
        if let Some(other) = self.other {
            let _ = other.0.close();
        }
    }
}
