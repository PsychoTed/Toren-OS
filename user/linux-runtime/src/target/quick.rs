// SPDX-License-Identifier: MIT OR Apache-2.0
//! The few calls that a thread answers without the library's lock ([`Quick`]). The rest of the runtime sees it in the program
//! meanwhile, where it is stopped and woken as ever.
//!
//! Such a call uses the program's memory only where the thread has seen before, with the lock, that there is some. Whoever
//! takes memory away, which needs the lock, first makes all threads forget about it and waits for those that are just using it
//! ([`take_away`]).

use super::host::monotonic;
use super::threads::{PLACES, places_used};
use crate::parts::{pack, unpack};
use core::cell::UnsafeCell;
use core::ops::Range;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use toren_linux::{CounterClock, Done, Process, Quick, Registers, SteadyMemory};

/// For the stack, and what a program or its libraries keep signal sets in.
const PARTS: usize = 4;

/// What belongs to the thread itself.
struct Own {
    quick: Option<Quick>,
    clock: Option<CounterClock>,
    /// The part that the next one replaces.
    next: usize,
}

/// What one thread needs for its quick calls.
pub struct Desk {
    own: UnsafeCell<Own>,
    /// The thread uses `parts` now.
    is_busy: AtomicBool,
    /// A signal waits for the thread, so that each call that could let it through needs the lock.
    has_signal: AtomicBool,
    parts: [AtomicU64; PARTS],
}

// SAFETY: `own` is only touched by the thread that has the place.
unsafe impl Sync for Desk {}

impl Desk {
    pub const fn new() -> Desk {
        Desk {
            own: UnsafeCell::new(Own {
                quick: None,
                clock: None,
                next: 0,
            }),
            is_busy: AtomicBool::new(false),
            has_signal: AtomicBool::new(false),
            parts: [const { AtomicU64::new(0) }; PARTS],
        }
    }

    /// In a copy of the process, in which the thread is not, or has other memory.
    pub fn clear(&self) {
        self.is_busy.store(false, Ordering::SeqCst);
        self.parts
            .iter()
            .for_each(|part| part.store(0, Ordering::SeqCst));
    }

    /// Before whoever has the lock looks whether the signal is one that the thread lets through. So either it sees what the
    /// thread allows, or the thread sees this.
    pub fn say_signal(&self, waits: bool) {
        self.has_signal.store(waits, Ordering::SeqCst);
    }

    pub fn has_signal(&self) -> bool {
        self.has_signal.load(Ordering::SeqCst)
    }

    /// The thread of this place goes on in the program.
    ///
    /// # Safety
    /// Only that thread calls this, with the lock.
    pub unsafe fn keep(&self, process: &Process, clock: Option<CounterClock>) {
        // SAFETY: from the contract.
        let own = unsafe { &mut *self.own.get() };
        process.keep_quick(&mut own.quick);
        own.clock = clock;
    }

    /// The thread of this place has used the memory at `addresses` for a call that could have been quick. 0 for none.
    ///
    /// # Safety
    /// As for [`Desk::keep`].
    pub unsafe fn learn(&self, process: &Process, addresses: [u64; 2]) {
        for addr in addresses.into_iter().filter(|addr| *addr != 0) {
            let Some((range, writable)) = process.steady(addr) else {
                continue;
            };
            let part = pack(&range, writable);
            let is_known = |known: &AtomicU64| known.load(Ordering::Relaxed) == part;
            if part == 0 || self.parts.iter().any(is_known) {
                continue;
            }
            // SAFETY: from the contract.
            let own = unsafe { &mut *self.own.get() };
            self.parts[own.next].store(part, Ordering::SeqCst);
            own.next = (own.next + 1) % PARTS;
        }
    }

    /// Make the call without the lock. `None` if that cannot be, and nothing has happened then.
    ///
    /// # Safety
    /// Only the thread of this place calls this, without the lock, on its way from the program and back.
    pub unsafe fn answer(&self, registers: &mut Registers) -> Option<Done> {
        // SAFETY: from the contract.
        let own = unsafe { &*self.own.get() };
        let quick = own.quick.as_ref()?;
        if self.has_signal() {
            return None;
        }
        self.is_busy.store(true, Ordering::SeqCst);
        let done = quick.answer(&mut Steady(self, own.clock), registers);
        self.is_busy.store(false, Ordering::SeqCst);
        done
    }
}

/// While the thread says that it is busy.
struct Steady<'a>(&'a Desk, Option<CounterClock>);

impl Steady<'_> {
    fn has(&self, addr: u64, len: u64, to_write: bool) -> bool {
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        self.0.parts.iter().any(|part| {
            let (range, writable) = unpack(part.load(Ordering::SeqCst));
            range.start <= addr && end <= range.end && (writable || !to_write)
        })
    }
}

impl SteadyMemory for Steady<'_> {
    fn read(&mut self, addr: u64) -> Option<u64> {
        let mut bytes = [0; 8];
        if !self.has(addr, 8, false) {
            return None;
        }
        // SAFETY: the program can read there, and nobody takes the memory away while this thread is busy. Others can write
        // there meanwhile: then the program gets some mixture, as it would from Linux.
        unsafe { core::ptr::copy(addr as *const u8, bytes.as_mut_ptr(), bytes.len()) };
        Some(u64::from_le_bytes(bytes))
    }

    fn write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        if !self.has(addr, data.len() as u64, true) {
            return None;
        }
        // SAFETY: as in `read`, for writing. The runtime's own memory is not the program's, so it is in no part.
        unsafe { core::ptr::copy(data.as_ptr(), addr as *mut u8, data.len()) };
        Some(())
    }

    fn now(&mut self) -> u64 {
        monotonic(self.1.as_ref())
    }
}

/// Before the pages in `range` go, or cannot be written any more. Only with the lock, so no thread learns of them again until
/// that is done.
pub fn take_away(range: &Range<u64>) {
    for place in &PLACES[..places_used()] {
        let desk = &place.desk;
        let mut knew = false;
        for part in &desk.parts {
            let (known, _) = unpack(part.load(Ordering::Relaxed));
            if known.start < range.end && range.start < known.end {
                part.store(0, Ordering::SeqCst);
                knew = true;
            }
        }
        while knew && desk.is_busy.load(Ordering::SeqCst) {
            let _ = libtoren::yield_now();
        }
    }
}
