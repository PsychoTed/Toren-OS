// SPDX-License-Identifier: MIT OR Apache-2.0
//! How sound goes from one program to another: from a program that plays to `sound-service`, and from there to what has
//! the sound controller (docs/SOUND.md). Each side owns one shared object that only it can write, and signals the other's
//! notification.
//!
//! **Neither side can crash the other.** Each maps its own object, which it created, and the other's read-only, so a
//! revoked mapping reads as zeros instead of faulting (docs/ABI.md, "Revocation"). Everything read is checked.
//!
//! Sound is 48000 frames a second, a signed 16-bit sample for the left and one for the right. Both objects have
//! `PAGES` pages, all numbers little-endian:
//!
//! | Offset | The one that writes sound | The one that reads it |
//! |---|---|---|
//! | 0 | `u32` frames published (free-running) | `u32` frames taken (free-running) |
//! | 64 | `u32` flags: [`PLAYING`], [`ENDED`] | 0 |
//! | 4096 | `FRAMES` frames of 4 bytes | unused |

use core::sync::atomic::{
    AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};

pub const RATE: u32 = 48_000;
/// Left and right.
pub type Frame = [i16; 2];
/// What fits: 171 ms.
pub const FRAMES: u32 = 8192;
pub const BYTES: usize = DATA + FRAMES as usize * 4;
pub const PAGES: u64 = (BYTES / 4096) as u64;

/// To the controller: keep it running. Without it the controller can rest.
pub const PLAYING: u32 = 1;
/// From a program: nothing comes after what is published.
pub const ENDED: u32 = 2;
/// The bit each side raises in the other's notification: sound was published or taken, or the flags are different.
pub const SIGNAL: u64 = 1 << 32;

const COUNT: usize = 0;
const FLAGS: usize = 64;
const DATA: usize = 4096;
const _: () = assert!(FRAMES.is_power_of_two());

/// The other side broke the protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Broken;

/// One side's view of the two objects. Its own count is a private copy: nothing that the other side writes can make this
/// side touch memory outside.
struct Side {
    mine: *mut u8,
    theirs: *const u8,
    count: u32,
}

impl Side {
    fn own(&self, offset: usize) -> &AtomicU32 {
        debug_assert!(offset + 4 <= BYTES && offset.is_multiple_of(4));
        // SAFETY: every caller stays inside the `BYTES` of `mine`, at a multiple of 4.
        unsafe { AtomicU32::from_ptr(self.mine.add(offset).cast()) }
    }

    fn other(&self, offset: usize) -> &AtomicU32 {
        debug_assert!(offset + 4 <= BYTES && offset.is_multiple_of(4));
        // SAFETY: as in `own`, for `theirs`, which is only loaded from (it is mapped read-only).
        unsafe { AtomicU32::from_ptr(self.theirs.add(offset).cast_mut().cast()) }
    }

    fn publish(&mut self, frames: u32) {
        self.count = self.count.wrapping_add(frames);
        self.own(COUNT).store(self.count, Release);
    }

    fn place(&self, ahead: u32) -> usize {
        DATA + (self.count.wrapping_add(ahead) % FRAMES) as usize * 4
    }
}

/// The side that has the sound.
pub struct Writer(Side);

impl Writer {
    /// # Safety
    /// `mine` is `BYTES` bytes of zeroed memory that this process may read and write, `theirs` `BYTES` bytes that it may
    /// read. Both are page-aligned and stay mapped as long as this exists. In this process only this touches them.
    pub unsafe fn new(mine: *mut u8, theirs: *const u8) -> Self {
        Self(Side {
            mine,
            theirs,
            count: 0,
        })
    }

    /// Frames that the other side has not taken yet.
    pub fn queued(&self) -> Result<u32, Broken> {
        let queued = self.0.count.wrapping_sub(self.0.other(COUNT).load(Acquire));
        if queued > FRAMES {
            return Err(Broken);
        }
        Ok(queued)
    }

    /// Publishes as much as there is room for, and answers how much that was.
    pub fn write(&mut self, sound: &[Frame]) -> Result<usize, Broken> {
        let room = FRAMES - self.queued()?;
        let count = sound.len().min(room as usize);
        for (at, [left, right]) in sound[..count].iter().enumerate() {
            let ([l0, l1], [r0, r1]) = (left.to_le_bytes(), right.to_le_bytes());
            let frame = u32::from_le_bytes([l0, l1, r0, r1]);
            self.0.own(self.0.place(at as u32)).store(frame, Relaxed);
        }
        self.0.publish(count as u32);
        Ok(count)
    }

    pub fn set_flags(&self, flags: u32) {
        self.0.own(FLAGS).store(flags, Release);
    }
}

/// The side that plays it.
pub struct Reader(Side);

impl Reader {
    /// # Safety
    /// As [`Writer::new`].
    pub unsafe fn new(mine: *mut u8, theirs: *const u8) -> Self {
        Self(Side {
            mine,
            theirs,
            count: 0,
        })
    }

    /// Frames that can be read now.
    pub fn waiting(&self) -> Result<u32, Broken> {
        let waiting = self.0.other(COUNT).load(Acquire).wrapping_sub(self.0.count);
        if waiting > FRAMES {
            return Err(Broken);
        }
        Ok(waiting)
    }

    /// Takes as much as there is, and answers how much that was.
    pub fn read(&mut self, sound: &mut [Frame]) -> Result<usize, Broken> {
        let count = sound.len().min(self.waiting()? as usize);
        for (at, frame) in sound[..count].iter_mut().enumerate() {
            let place = self.0.place(at as u32);
            let [l0, l1, r0, r1] = self.0.other(place).load(Relaxed).to_le_bytes();
            *frame = [i16::from_le_bytes([l0, l1]), i16::from_le_bytes([r0, r1])];
        }
        self.0.publish(count as u32);
        Ok(count)
    }

    pub fn flags(&self) -> u32 {
        self.0.other(FLAGS).load(Acquire)
    }
}
