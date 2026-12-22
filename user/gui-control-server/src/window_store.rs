// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pixel storage for windows of any size (ADR-0033 section 8). Each window
//! gets private anonymous memory sized to its extent, mapped when it shows
//! its first frame or changes size and unmapped when it closes, instead of
//! fixed-size static buffers. One staging buffer, grown to the largest
//! frame seen, holds a frame between its copy and its present.

use libtoren::{Error, mem_map, mem_unmap};
use toren_gui_proto::Damage;

/// Exclusive virtual window [0x6000_0000, 0x7b00_0000): eight window
/// spans and the staging span, each as large as a whole 4K screen
/// (GUI-123), above the pixel arenas.
const BASE: u64 = 0x6000_0000;
const SPAN: u64 = 48 << 20;
const SLOTS: usize = 8;
const PAGE: u64 = 4096;
/// The most one `mem_map` takes (16 MiB): a larger span maps in steps.
const MAP_STEP: u64 = 16 << 20;
const _: () = assert!(super::pixels::MAPPING_END <= BASE);
const _: () = assert!(BASE + (SLOTS as u64 + 1) * SPAN <= 0x8000_0000);
const _: () = assert!(super::placement::MAX_WINDOW_BYTES as u64 <= SPAN);
const _: () = assert!(super::pixels::MAX_LENGTH as u64 <= SPAN);

pub struct WindowStore {
    /// The span of each window, then of staging: a whole new frame trades
    /// places with the window's old one instead of being copied again.
    spans: [u8; SLOTS + 1],
    /// Mapped bytes (whole pages) per window, then for staging.
    mapped: [u64; SLOTS + 1],
    /// Bytes in use per window, then for staging.
    length: [usize; SLOTS + 1],
}

impl Default for WindowStore {
    fn default() -> Self {
        Self {
            spans: core::array::from_fn(|index| index as u8),
            mapped: Default::default(),
            length: Default::default(),
        }
    }
}

impl WindowStore {
    fn address(&self, index: usize) -> u64 {
        libtoren::window(BASE) + u64::from(self.spans[index]) * SPAN
    }

    /// Make room for `length` bytes, keeping the mapping when it already
    /// has that many pages. A new mapping reads as zero.
    fn ensure(&mut self, index: usize, length: usize) -> Result<&mut [u8], Error> {
        let pages = (length as u64).div_ceil(PAGE) * PAGE;
        if length == 0 || pages > SPAN {
            return Err(Error::InvalidArgument);
        }
        if self.mapped[index] != pages {
            self.release(index)?;
            let mut done = 0;
            while done < pages {
                let step = MAP_STEP.min(pages - done);
                // SAFETY: The span belongs to this store alone and is
                // unmapped past `done`.
                if let Err(error) = unsafe { mem_map(self.address(index) + done, step, 1) } {
                    if done != 0 {
                        // SAFETY: only the steps mapped just above.
                        let _ = unsafe { mem_unmap(self.address(index), done) };
                    }
                    return Err(error);
                }
                done += step;
            }
            self.mapped[index] = pages;
        }
        self.length[index] = length;
        // SAFETY: `length` bytes are mapped, private, and borrowed only
        // through `&mut self`.
        Ok(unsafe { core::slice::from_raw_parts_mut(self.address(index) as *mut u8, length) })
    }

    fn release(&mut self, index: usize) -> Result<(), Error> {
        if self.mapped[index] != 0 {
            // SAFETY: No slice into the span outlives the `&mut self` borrow.
            unsafe { mem_unmap(self.address(index), self.mapped[index]) }?;
            self.mapped[index] = 0;
            self.length[index] = 0;
        }
        Ok(())
    }

    /// The staging buffer, for a frame of `length` bytes. It only grows,
    /// so a stream of frames maps it once.
    pub fn staging(&mut self, length: usize) -> Result<&mut [u8], Error> {
        let pages = (length as u64).div_ceil(PAGE) * PAGE;
        if pages < self.mapped[SLOTS] {
            self.length[SLOTS] = length;
            // SAFETY: as in `ensure`; the mapping is larger than `length`.
            return Ok(unsafe {
                core::slice::from_raw_parts_mut(self.address(SLOTS) as *mut u8, length)
            });
        }
        self.ensure(SLOTS, length)
    }

    /// Move the staged frame of `length` bytes into the window's own buffer.
    pub fn present(&mut self, slot: usize, length: usize) -> Result<(), Error> {
        if slot >= SLOTS || self.length[SLOTS] < length {
            return Err(Error::InvalidArgument);
        }
        let pages = (length as u64).div_ceil(PAGE) * PAGE;
        if self.mapped[slot] == pages && self.mapped[SLOTS] == pages {
            self.spans.swap(slot, SLOTS);
            self.length[slot] = length;
            return Ok(());
        }
        self.ensure(slot, length)?;
        // SAFETY: Both spans are mapped for at least `length` bytes and are
        // disjoint.
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.address(SLOTS) as *const u8,
                self.address(slot) as *mut u8,
                length,
            );
        }
        Ok(())
    }

    /// Copy the staged rows of `part` into the window's frame, `area` in
    /// size, which it must already hold.
    pub fn present_part(&mut self, slot: usize, area: Damage, part: Damage) -> Result<(), Error> {
        let row = area.width as usize * 4;
        let width = part.width as usize * 4;
        if slot >= SLOTS
            || !part.within(area)
            || part.is_empty()
            || self.length[slot] != row * area.height as usize
            || self.length[SLOTS] != width * part.height as usize
        {
            return Err(Error::InvalidArgument);
        }
        for y in 0..part.height as usize {
            let to = (part.y as usize + y) * row + part.x as usize * 4;
            // SAFETY: The two spans are disjoint and mapped for their length
            // in use; `part` lies within `area`, so both rows do too.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (self.address(SLOTS) as *const u8).add(y * width),
                    (self.address(slot) as *mut u8).add(to),
                    width,
                );
            }
        }
        Ok(())
    }

    /// Whether the staged frame is what the window already shows.
    #[cfg(feature = "test-latency")]
    pub fn unchanged(&self, slot: usize, length: usize) -> bool {
        // SAFETY: as in `ensure`, shared through `&self`; the staging span
        // is mapped for at least its length in use.
        let staged = unsafe {
            core::slice::from_raw_parts(
                self.address(SLOTS) as *const u8,
                self.length[SLOTS].min(length),
            )
        };
        self.frame(slot) == Some(staged)
    }

    /// The window's last presented frame, or nothing before its first one.
    pub fn frame(&self, slot: usize) -> Option<&[u8]> {
        let length = *self.length.get(slot)?;
        // SAFETY: as in `ensure`, shared through `&self`.
        (slot < SLOTS && length != 0).then(|| unsafe {
            core::slice::from_raw_parts(self.address(slot) as *const u8, length)
        })
    }

    /// Free a closed window's memory.
    pub fn close(&mut self, slot: usize) -> Result<(), Error> {
        if slot < SLOTS {
            self.release(slot)?;
        }
        Ok(())
    }
}
