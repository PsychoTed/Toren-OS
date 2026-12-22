// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network link protocol (protocol 9, version 1) between `net-service` and whatever has a
//! network card: a driver, or the monitor of the Linux driver VM. `net-service` does not know
//! which. See docs/NETWORK.md, "How the parts fit".
//!
//! The device's side calls `ATTACH` once on the `net-link` endpoint. After that no frame needs a
//! call: each side owns one shared memory object that only it can write, and signals the other's
//! notification.
//!
//! **Neither side can crash the other.** Each maps its own object, which it created, so nobody
//! can take that mapping away, and the other's read-only, so a revoked mapping reads as zeros
//! instead of faulting (docs/ABI.md, "Revocation"). Everything read from the other side is
//! checked, and a frame is copied out before anyone looks at it.
//!
//! One object, `PAGES` pages, all numbers little-endian and naturally aligned:
//!
//! | Offset | |
//! |---|---|
//! | 0 | `u32` frames the owner has published (free-running) |
//! | 64 | `u32` frames of the *other* object the owner has taken (free-running) |
//! | 128 | `u32` 1 while the owner waits for a free slot |
//! | 192 | `u32` flags, device's side only: [`CARRIER`] |
//! | 256 | `u16` length per slot |
//! | 4096 | `SLOTS` slots of `SLOT_BYTES` |

use core::sync::atomic::{
    AtomicU16, AtomicU32,
    Ordering::{Acquire, Relaxed, Release, SeqCst},
};

pub const PROTOCOL: u16 = 9;
pub const VERSION: u16 = 1;

/// `ATTACH_BYTES`: the MAC address (6 bytes), `u16` framing ([`ETHERNET`]), `u32` MTU
/// (`MTU_MIN..=MTU_MAX`). Capabilities: the device's object (READ | MAP), its notification
/// (SEND). Reply: empty, with `net-service`'s object and notification. A second `ATTACH` through
/// a capability with the same badge replaces the link (a restarted driver).
pub const ATTACH: u32 = 1;
/// Empty: the device is gone. Reply: empty.
pub const DETACH: u32 = 2;
pub const ATTACH_BYTES: usize = 12;

/// Slots hold Ethernet frames without the checksum at the end.
pub const ETHERNET: u16 = 1;
pub const MTU_MIN: u32 = 576;
pub const MTU_MAX: u32 = 1500;
/// Ethernet header: two addresses and the type.
pub const HEADER: usize = 14;
pub const FRAME_MAX: usize = MTU_MAX as usize + HEADER;

pub const OK: u32 = 0;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
/// Another device is attached (one link in this version).
pub const ERR_BUSY: u32 = 2;
pub const ERR_NO_MEMORY: u32 = 3;

/// The bit each side raises in the other's notification after publishing frames, freeing a slot
/// that the other waits for, or changing the flags.
pub const SIGNAL: u64 = 1 << 32;

/// The cable is in, or the wireless network is joined.
pub const CARRIER: u32 = 1;

pub const SLOTS: u32 = 64;
pub const SLOT_BYTES: usize = 2048;
pub const BYTES: usize = 4096 + SLOTS as usize * SLOT_BYTES;
pub const PAGES: u64 = (BYTES / 4096) as u64;
const PUBLISHED: usize = 0;
const TAKEN: usize = 64;
const WAITING: usize = 128;
const FLAGS: usize = 192;
const LENGTHS: usize = 256;
const DATA: usize = 4096;

const _: () = assert!(LENGTHS + SLOTS as usize * 2 <= DATA);
const _: () = assert!(FRAME_MAX <= SLOT_BYTES);
const _: () = assert!(SLOTS.is_power_of_two());

/// The other side broke the protocol. The link is unusable: detach.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Broken;

/// One side's view of the two objects. The counters that matter are private copies: nothing the
/// other side writes can make this side read or write outside a slot.
pub struct Ring {
    mine: *mut u8,
    theirs: *const u8,
    published: u32,
    taken: u32,
    /// Something the other side should hear about since the last [`Ring::take_signal`].
    signal: bool,
}

impl Ring {
    /// # Safety
    /// `mine` is `BYTES` bytes of zeroed memory that this process may read and write, `theirs`
    /// `BYTES` bytes that it may read. Both are page-aligned and stay mapped as long as the ring
    /// exists. In this process only this ring touches them.
    pub unsafe fn new(mine: *mut u8, theirs: *const u8) -> Self {
        Self {
            mine,
            theirs,
            published: 0,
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

    /// Copies the next frame to `out` and frees its slot. `None`: nothing waits.
    pub fn receive(&mut self, out: &mut [u8; FRAME_MAX]) -> Result<Option<usize>, Broken> {
        let waiting = self.other(PUBLISHED).load(Acquire).wrapping_sub(self.taken);
        if waiting == 0 {
            return Ok(None);
        }
        if waiting > SLOTS {
            return Err(Broken);
        }
        let slot = (self.taken % SLOTS) as usize;
        // SAFETY: `slot < SLOTS`, so the length lies before `DATA`, aligned, inside `theirs`.
        let length =
            unsafe { AtomicU16::from_ptr(self.theirs.add(LENGTHS + slot * 2).cast_mut().cast()) }
                .load(Relaxed);
        let length = usize::from(length);
        if !(HEADER..=FRAME_MAX).contains(&length) {
            return Err(Broken);
        }
        // SAFETY: `slot < SLOTS` and `length <= FRAME_MAX <= SLOT_BYTES`: inside `theirs`, and
        // `out` is `FRAME_MAX` long. The other side may still write there against the protocol;
        // then the copy is garbage, which every frame may be anyway.
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.theirs.add(DATA + slot * SLOT_BYTES),
                out.as_mut_ptr(),
                length,
            );
        }
        self.taken = self.taken.wrapping_add(1);
        // SeqCst here and in `can_send`: either the other side sees the free slot, or this side
        // sees that it waits.
        self.own(TAKEN).store(self.taken, SeqCst);
        if self.other(WAITING).load(SeqCst) != 0 {
            self.signal = true;
        }
        Ok(Some(length))
    }

    /// Whether a slot is free. If not, the other side signals when one is.
    pub fn can_send(&mut self) -> Result<bool, Broken> {
        if self.free()? {
            return Ok(true);
        }
        self.own(WAITING).store(1, SeqCst);
        let free = self.free()?;
        if free {
            self.own(WAITING).store(0, Relaxed);
        }
        Ok(free)
    }

    fn free(&self) -> Result<bool, Broken> {
        let used = self.published.wrapping_sub(self.other(TAKEN).load(SeqCst));
        if used > SLOTS {
            return Err(Broken);
        }
        Ok(used < SLOTS)
    }

    /// Publishes one frame of `HEADER..=FRAME_MAX` bytes. `false`: no slot is free, or the
    /// length is wrong, and nothing was sent.
    pub fn send(&mut self, frame: &[u8]) -> Result<bool, Broken> {
        if !(HEADER..=FRAME_MAX).contains(&frame.len()) || !self.can_send()? {
            return Ok(false);
        }
        self.own(WAITING).store(0, Relaxed);
        let slot = (self.published % SLOTS) as usize;
        // SAFETY: `slot < SLOTS` and the frame fits a slot: inside `mine`, which only this ring
        // writes. The other side reads the slot only after `PUBLISHED` says so.
        unsafe {
            core::ptr::copy_nonoverlapping(
                frame.as_ptr(),
                self.mine.add(DATA + slot * SLOT_BYTES),
                frame.len(),
            );
            AtomicU16::from_ptr(self.mine.add(LENGTHS + slot * 2).cast())
                .store(frame.len() as u16, Relaxed);
        }
        self.published = self.published.wrapping_add(1);
        self.own(PUBLISHED).store(self.published, Release);
        self.signal = true;
        Ok(true)
    }

    /// How many frames the other side has taken, while it has not taken all of them: a count that
    /// stands still for long is a side that is gone.
    pub fn untaken(&self) -> Option<u32> {
        let taken = self.other(TAKEN).load(Acquire);
        (taken != self.published).then_some(taken)
    }

    /// Whether to signal the other side's notification now. Ask once after a batch of frames.
    pub fn take_signal(&mut self) -> bool {
        core::mem::take(&mut self.signal)
    }

    /// The device's side: say whether there is a connection.
    pub fn set_carrier(&mut self, up: bool) {
        self.own(FLAGS).store(if up { CARRIER } else { 0 }, Release);
        self.signal = true;
    }

    /// `net-service`'s side: whether the device has a connection.
    pub fn carrier(&self) -> bool {
        self.other(FLAGS).load(Acquire) & CARRIER != 0
    }
}
