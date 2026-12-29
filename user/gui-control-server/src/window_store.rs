// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pixel storage for windows of any size (ADR-0033 section 8). Each window
//! gets private anonymous memory sized to its extent, mapped when it shows
//! its first frame or changes size and unmapped when it closes, instead of
//! fixed-size static buffers. A staging buffer, grown to the largest
//! frame seen, holds a frame between its copy and its present.
//!
//! How many windows there are is up to the user and the computer (ADR-0074).
//! The programs' windows are in the memory that the programs share, and a
//! frame that there is none for is refused. The system's own dialogs, with a
//! staging buffer of their own, are in the compositor's budget, which nothing
//! else fills: they show also when the programs have taken all of theirs.

use super::slots::{NoRoom, Slots};
use libtoren::{Error, MAP_FOR_APPS, mem_map, mem_unmap};
use toren_gui_proto::Damage;

/// Exclusive virtual window from here to the end of the program's own
/// mappings: a span for each window and the two staging spans, each as large as
/// a whole 4K screen (GUI-123). There are more than there can be windows.
pub const BASE: u64 = 0x20_0000_0000;
const SPAN: u64 = 48 << 20;
const PAGE: u64 = 4096;
/// The most one `mem_map` takes (16 MiB): a larger span maps in steps.
const MAP_STEP: u64 = 16 << 20;
/// `mem_map`: to read and write.
const WRITE: u64 = 1;
/// The staging spans, before those of the windows: for programs, and for the system's dialogs.
const STAGING: [usize; 2] = [0, 1];
/// For each of the two, what a window gets whose frame has another size than its last one.
const NEXT: [usize; 2] = [2, 3];
const FIRST: usize = 4;
const _: () = assert!(super::pixels::MAPPING_END <= BASE);
const _: () = assert!(
    BASE + (super::MOST_WINDOWS + FIRST) as u64 * SPAN <= libtoren::WINDOW_SPAN,
    "a span for every window"
);
const _: () = assert!(super::placement::MAX_WINDOW_BYTES as u64 <= SPAN);
const _: () = assert!(super::pixels::MAX_LENGTH as u64 <= SPAN);

#[derive(Clone, Copy)]
struct Buffer {
    /// Which span it has: a whole new frame trades places with the window's
    /// old one instead of being copied again.
    span: usize,
    /// Mapped bytes (whole pages).
    mapped: u64,
    /// Bytes in use.
    length: usize,
    /// Of a system dialog.
    system: bool,
}

pub struct WindowStore(Slots<Buffer>);

/// The whole pages that hold `length` bytes.
fn pages(length: usize) -> u64 {
    (length as u64).div_ceil(PAGE) * PAGE
}

impl WindowStore {
    pub const fn new() -> Self {
        Self(Slots::new())
    }

    /// Have a place for `windows` windows.
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        let mut span = self.0.len();
        self.0.make_room_with(FIRST + windows, || {
            span += 1;
            Buffer {
                span: span - 1,
                mapped: 0,
                length: 0,
                system: span - 1 == STAGING[1] || span - 1 == NEXT[1],
            }
        })
    }

    /// Before its first frame: the window in `slot` is a system dialog, until it closes.
    pub fn set_system(&mut self, slot: usize) {
        self.0[FIRST + slot].system = true;
    }

    fn address(&self, index: usize) -> u64 {
        libtoren::window(BASE + self.0[index].span as u64 * SPAN)
    }

    fn staging_of(&self, slot: usize) -> usize {
        STAGING[usize::from(self.0[FIRST + slot].system)]
    }

    /// Make room for `length` bytes, keeping the mapping when it already
    /// has that many pages. A new mapping reads as zero.
    fn ensure(&mut self, index: usize, length: usize) -> Result<(), Error> {
        let pages = pages(length);
        if length == 0 || pages > SPAN {
            return Err(Error::InvalidArgument);
        }
        if self.0[index].mapped != pages {
            self.release(index)?;
            self.map(index, 0, pages)?;
            self.0[index].mapped = pages;
        }
        self.0[index].length = length;
        Ok(())
    }

    fn release(&mut self, index: usize) -> Result<(), Error> {
        if self.0[index].mapped != 0 {
            // SAFETY: No slice into the span outlives the `&mut self` borrow.
            unsafe { mem_unmap(self.address(index), self.0[index].mapped) }?;
            self.0[index].mapped = 0;
            self.0[index].length = 0;
        }
        Ok(())
    }

    /// The staging buffer, for `part` bytes of a frame of `whole` bytes of the window in `slot`, and before it all the
    /// memory that showing the frame takes. The staging buffer only grows, so it always has room for a frame of the size
    /// that a window has: one that is open can be drawn also when there is no memory left (ADR-0074).
    pub fn staging(&mut self, slot: usize, whole: usize, part: usize) -> Result<&mut [u8], Error> {
        let (staging, own) = (self.staging_of(slot), FIRST + slot);
        let next = NEXT[usize::from(self.0[own].system)];
        // Until the frame is there, nothing is to be presented.
        self.0[staging].length = 0;
        self.release(next)?;
        self.grow(staging, whole.max(part))?;
        if self.0[own].mapped != pages(whole) {
            self.ensure(next, whole)?;
        }
        self.0[staging].length = part;
        // SAFETY: `part` bytes and more are mapped, private, and borrowed only
        // through `&mut self`.
        Ok(unsafe { core::slice::from_raw_parts_mut(self.address(staging) as *mut u8, part) })
    }

    /// Have at least `length` bytes there. What is there stays, also when there is no memory for more.
    fn grow(&mut self, index: usize, length: usize) -> Result<(), Error> {
        let have = self.0[index].mapped;
        if length == 0 || pages(length) > SPAN {
            return Err(Error::InvalidArgument);
        }
        if pages(length) > have {
            self.map(index, have, pages(length))?;
            self.0[index].mapped = pages(length);
        }
        Ok(())
    }

    /// New pages in the span, between two places in it. All or none.
    fn map(&self, index: usize, from: u64, to: u64) -> Result<(), Error> {
        let flags = if self.0[index].system {
            WRITE
        } else {
            WRITE | MAP_FOR_APPS
        };
        let mut done = from;
        while done < to {
            let step = MAP_STEP.min(to - done);
            // SAFETY: The span belongs to this store alone and is
            // unmapped past `done`.
            if let Err(error) = unsafe { mem_map(self.address(index) + done, step, flags) } {
                if done != from {
                    // SAFETY: only the steps mapped just above.
                    let _ = unsafe { mem_unmap(self.address(index) + from, done - from) };
                }
                return Err(error);
            }
            done += step;
        }
        Ok(())
    }

    /// Move the staged frame of `length` bytes into the window's own buffer. It takes no memory, so a frame that was staged
    /// can always be shown.
    pub fn present(&mut self, slot: usize, length: usize) -> Result<(), Error> {
        let (staging, own) = (self.staging_of(slot), FIRST + slot);
        if self.0[staging].length < length {
            return Err(Error::InvalidArgument);
        }
        if self.0[own].mapped == pages(length) && self.0[staging].mapped == pages(length) {
            // The two are of the same size and kind: no copy.
            self.0.swap(staging, own);
            return Ok(());
        }
        let next = NEXT[usize::from(self.0[own].system)];
        let resized = self.0[own].mapped != pages(length);
        if resized {
            if self.0[next].mapped != pages(length) {
                return Err(Error::InvalidArgument);
            }
            self.0.swap(next, own);
        }
        self.0[own].length = length;
        // SAFETY: Both spans are mapped for at least `length` bytes and are
        // disjoint.
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.address(staging) as *const u8,
                self.address(own) as *mut u8,
                length,
            );
        }
        if resized {
            self.release(next)?;
        }
        Ok(())
    }

    /// What a frame of the size `area`, of which `damage` is new, brings that the window does not show: all of it when the
    /// last frame that is here had another size.
    pub fn missing(&self, slot: usize, area: Damage, damage: Damage) -> Damage {
        let length = area.width as usize * area.height as usize * 4;
        if self.0[FIRST + slot].length == length {
            damage
        } else {
            area
        }
    }

    /// Copy the staged rows of `part` into the window's frame, `area` in
    /// size, which it must already hold.
    pub fn present_part(&mut self, slot: usize, area: Damage, part: Damage) -> Result<(), Error> {
        let (staging, own) = (self.staging_of(slot), FIRST + slot);
        let row = area.width as usize * 4;
        let width = part.width as usize * 4;
        if !part.within(area)
            || part.is_empty()
            || self.0[own].length != row * area.height as usize
            || self.0[staging].length != width * part.height as usize
        {
            return Err(Error::InvalidArgument);
        }
        for y in 0..part.height as usize {
            let to = (part.y as usize + y) * row + part.x as usize * 4;
            // SAFETY: The two spans are disjoint and mapped for their length
            // in use; `part` lies within `area`, so both rows do too.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (self.address(staging) as *const u8).add(y * width),
                    (self.address(own) as *mut u8).add(to),
                    width,
                );
            }
        }
        Ok(())
    }

    /// Whether the staged frame is what the window already shows.
    #[cfg(feature = "test-latency")]
    pub fn unchanged(&self, slot: usize, length: usize) -> bool {
        let staging = self.staging_of(slot);
        // SAFETY: as in `staging`, shared through `&self`; the staging span
        // is mapped for at least its length in use.
        let staged = unsafe {
            core::slice::from_raw_parts(
                self.address(staging) as *const u8,
                self.0[staging].length.min(length),
            )
        };
        self.frame(slot) == Some(staged)
    }

    /// The window's last presented frame, or nothing before its first one.
    pub fn frame(&self, slot: usize) -> Option<&[u8]> {
        let length = self.0.get(FIRST + slot)?.length;
        // SAFETY: as in `staging`, shared through `&self`.
        (length != 0).then(|| unsafe {
            core::slice::from_raw_parts(self.address(FIRST + slot) as *const u8, length)
        })
    }

    /// Free a closed window's memory.
    pub fn close(&mut self, slot: usize) -> Result<(), Error> {
        self.release(FIRST + slot)?;
        self.0[FIRST + slot].system = false;
        Ok(())
    }

    /// Whether a system dialog that fills the screen could be shown now: there is room in the compositor's own budget
    /// for its frame and the staging buffer. Nothing is filled, so asking costs little.
    pub fn has_room_for_dialog(&self, screen: usize) -> bool {
        const ON_DEMAND: u64 = 4;
        let have = self.0.iter().filter(|buffer| buffer.system);
        let have: u64 = have.map(|buffer| buffer.mapped).sum();
        let wanted = (2 * (screen as u64).div_ceil(PAGE) * PAGE).saturating_sub(have);
        if wanted == 0 {
            return true;
        }
        let at = libtoren::window(PROBE);
        // SAFETY: a place of its own, unmapped again before anything could refer to it.
        unsafe { mem_map(at, wanted, WRITE | ON_DEMAND).is_ok() && mem_unmap(at, wanted).is_ok() }
    }
}

/// Where [`WindowStore::has_room_for_dialog`] tries: after the tables (`heap`).
const PROBE: u64 = super::heap::END;
const _: () = assert!(PROBE + 2 * SPAN <= BASE);
