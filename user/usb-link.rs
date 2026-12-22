// SPDX-License-Identifier: MIT OR Apache-2.0
//! The USB link protocol (protocol 10, version 1): the USB driver hands one device to the driver VM
//! (docs/DRIVER_VM.md, "USB devices"). Between them run two streams of bytes, one each way: USB/IP messages, which
//! the USB driver reads and checks (`xhci-driver/src/forward.rs`). The driver VM's monitor only carries them.
//!
//! The driver calls `ATTACH` once on the `usb-link` endpoint. After that nothing needs a call: each side owns one
//! shared memory object that only it can write, maps the other's read-only, and signals the other's notification,
//! as in `net-link.rs`, where it says why neither side can crash the other.
//!
//! One object, `PAGES` pages, little-endian:
//!
//! | Offset | |
//! |---|---|
//! | 0 | `u32` bytes the owner has written (free-running) |
//! | 64 | `u32` bytes of the *other* object the owner has taken (free-running) |
//! | 128 | `u32` 1 while the owner waits for room |
//! | 4096 | `ROOM` bytes, a ring |

use core::sync::atomic::{
    AtomicU32,
    Ordering::{Acquire, Relaxed, Release, SeqCst},
};

pub const PROTOCOL: u16 = 10;
pub const VERSION: u16 = 1;

/// `ATTACH_BYTES`: `u32` speed as Linux counts them (`enum usb_device_speed`), and a `u32` number for the device,
/// not 0. Capabilities: the driver's object (READ | MAP), its notification (SEND). Reply: empty, with the
/// monitor's object and notification. A second one through the same capability, or one with its badge, replaces the
/// first: the driver was started again.
pub const ATTACH: u32 = 1;
/// Empty: the device is gone. Only from the driver whose `ATTACH` succeeded. Reply: empty.
pub const DETACH: u32 = 2;
pub const ATTACH_BYTES: usize = 8;

pub const OK: u32 = 0;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
/// Another driver's device is attached (one in this version).
pub const ERR_BUSY: u32 = 2;
pub const ERR_NO_MEMORY: u32 = 3;

/// The bit each side raises in the other's notification after writing, or after making room that the other
/// waits for.
pub const SIGNAL: u64 = 1 << 33;

pub const ROOM: usize = 64 * 1024;
const DATA: usize = 4096;
pub const BYTES: usize = DATA + ROOM;
pub const PAGES: u64 = (BYTES / 4096) as u64;
const WRITTEN: usize = 0;
const TAKEN: usize = 64;
const WAITING: usize = 128;
const _: () = assert!(ROOM.is_power_of_two());

/// The other side broke the protocol. The link is unusable: detach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Broken;

/// One side's view of the two objects. The counters that matter are private copies: nothing the other side writes
/// can make this side read or write outside the rings.
pub struct Stream {
    mine: *mut u8,
    theirs: *const u8,
    written: u32,
    taken: u32,
    signal: bool,
}

impl Stream {
    /// # Safety
    /// `mine` is `BYTES` bytes of zeroed memory that this process may read and write, `theirs` `BYTES` bytes that
    /// it may read. Both are page-aligned and stay mapped as long as the stream exists. In this process only it
    /// touches them.
    pub unsafe fn new(mine: *mut u8, theirs: *const u8) -> Self {
        Self {
            mine,
            theirs,
            written: 0,
            taken: 0,
            signal: false,
        }
    }

    fn own(&self, offset: usize) -> &AtomicU32 {
        // SAFETY: `offset` is one of the constants above: aligned, and inside `mine`.
        unsafe { AtomicU32::from_ptr(self.mine.add(offset).cast()) }
    }

    fn other(&self, offset: usize) -> &AtomicU32 {
        // SAFETY: as in `own`, for `theirs`, which is only loaded from (it is mapped read-only).
        unsafe { AtomicU32::from_ptr(self.theirs.add(offset).cast_mut().cast()) }
    }

    /// Copies the next bytes to `out`, without taking them. Answers how many, 0 when nothing waits.
    pub fn peek(&self, out: &mut [u8]) -> Result<usize, Broken> {
        let waiting = self.other(WRITTEN).load(Acquire).wrapping_sub(self.taken) as usize;
        if waiting > ROOM {
            return Err(Broken);
        }
        let length = waiting.min(out.len());
        let start = self.taken as usize % ROOM;
        let first = length.min(ROOM - start);
        // SAFETY: both parts are inside the ring of `theirs`, and `out` has room for them. The other side may
        // still write there against the protocol; then the copy is garbage, which it may be anyway.
        unsafe {
            let ring = self.theirs.add(DATA);
            ring.add(start)
                .copy_to_nonoverlapping(out.as_mut_ptr(), first);
            ring.copy_to_nonoverlapping(out.as_mut_ptr().add(first), length - first);
        }
        Ok(length)
    }

    /// Takes `length` bytes, no more than [`peek`](Self::peek) has shown.
    pub fn take(&mut self, length: usize) {
        if length == 0 {
            return;
        }
        self.taken = self.taken.wrapping_add(length as u32);
        // SeqCst here and in `room`: either the other side sees the room, or this side sees that it waits.
        self.own(TAKEN).store(self.taken, SeqCst);
        if self.other(WAITING).load(SeqCst) != 0 {
            self.signal = true;
        }
    }

    /// How many bytes can be written. If fewer than `wanted`, the other side signals when there are more.
    pub fn room(&mut self, wanted: usize) -> Result<usize, Broken> {
        let room = self.free()?;
        if room >= wanted {
            self.own(WAITING).store(0, Relaxed);
            return Ok(room);
        }
        self.own(WAITING).store(1, SeqCst);
        self.free()
    }

    fn free(&self) -> Result<usize, Broken> {
        let used = self.written.wrapping_sub(self.other(TAKEN).load(SeqCst)) as usize;
        ROOM.checked_sub(used).ok_or(Broken)
    }

    /// Writes all of `data`, or nothing if there is no room.
    pub fn write(&mut self, data: &[u8]) -> Result<bool, Broken> {
        if data.len() > self.free()? {
            return Ok(false);
        }
        if data.is_empty() {
            return Ok(true);
        }
        let start = self.written as usize % ROOM;
        let (first, second) = data.split_at(data.len().min(ROOM - start));
        // SAFETY: both parts are inside the ring of `mine`, which only this stream writes, where the other side has
        // taken what was there. It reads them only after `WRITTEN` says so.
        unsafe {
            let ring = self.mine.add(DATA);
            ring.add(start)
                .copy_from_nonoverlapping(first.as_ptr(), first.len());
            ring.copy_from_nonoverlapping(second.as_ptr(), second.len());
        }
        self.written = self.written.wrapping_add(data.len() as u32);
        self.own(WRITTEN).store(self.written, Release);
        self.signal = true;
        Ok(true)
    }

    /// Whether to signal the other side's notification now. Ask once after a batch.
    pub fn take_signal(&mut self) -> bool {
        core::mem::take(&mut self.signal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(4096))]
    struct Object([u8; BYTES]);

    fn object() -> *mut Object {
        // Lives as long as the test program.
        Box::into_raw(vec![Object([0; BYTES])].into_boxed_slice()).cast()
    }

    fn pair() -> (Stream, Stream, [*mut u8; 2]) {
        let [a, b] = [object(), object()].map(|object| object.cast::<u8>());
        // SAFETY: both are zeroed, aligned and never freed. The tests use one thread.
        unsafe { (Stream::new(a, b), Stream::new(b, a), [a, b]) }
    }

    #[test]
    fn bytes_arrive_in_order_across_the_end_of_the_ring() {
        let (mut from, mut to, _) = pair();
        let mut next = (0u8, 0u8);
        for round in 0..200 {
            let data: Vec<u8> = (0..977 + round)
                .map(|i| next.0.wrapping_add(i as u8))
                .collect();
            assert_eq!(from.write(&data), Ok(true));
            next.0 = next.0.wrapping_add(data.len() as u8);
            assert!(from.take_signal() && !from.take_signal());
            let mut out = vec![0; 2000];
            let length = to.peek(&mut out).unwrap();
            assert_eq!(length, data.len());
            assert_eq!(out[..length], data);
            // Half first: the rest is still there.
            to.take(length / 2);
            assert_eq!(to.peek(&mut out), Ok(length - length / 2));
            assert_eq!(out[0], data[length / 2]);
            to.take(length - length / 2);
        }
        assert_eq!(to.peek(&mut [0; 9]), Ok(0));
        assert!(!to.take_signal(), "nobody waited");
    }

    #[test]
    fn a_full_ring_is_signalled_when_it_has_room() {
        let (mut from, mut to, _) = pair();
        assert_eq!(from.write(&vec![1; ROOM]), Ok(true));
        assert_eq!(from.write(&[1]), Ok(false));
        assert_eq!(from.room(1), Ok(0));
        to.take(5);
        assert!(to.take_signal());
        assert_eq!(from.room(5), Ok(5));
        to.take(5);
        assert!(!to.take_signal());
        assert_eq!(from.room(1), Ok(10));
    }

    #[test]
    fn wrong_counters_break_the_link() {
        let (mut from, mut to, [a, b]) = pair();
        let set = |object: *mut u8, offset: usize, value: u32| {
            // SAFETY: inside the object, which is never freed.
            unsafe { object.add(offset).cast::<u32>().write_volatile(value) };
        };
        set(a, WRITTEN, ROOM as u32 + 1);
        assert_eq!(to.peek(&mut [0; 9]), Err(Broken));
        set(b, TAKEN, 1);
        assert_eq!(from.room(1), Err(Broken));
        assert_eq!(from.write(&[1]), Err(Broken));
        assert_eq!(to.write(&[1]), Ok(true));
    }
}
