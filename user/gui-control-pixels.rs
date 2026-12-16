// SPDX-License-Identifier: MIT OR Apache-2.0
//! Raw shared pixel access for the single-threaded GUI IPC demo.

use libtoren::{Error, Handle, mem_map_object, mem_unmap};
use toren_gui_proto::Damage;

pub const DAMAGE: Damage = Damage {
    x: 0,
    y: 0,
    width: 192,
    height: 80,
};

pub const ROW: usize = DAMAGE.width as usize * 4;
const PAGE: u64 = 4096;
const ADDRESS: u64 = 0x1000_0000;
#[allow(dead_code)] // Only the compositor has a second window to check.
pub const MAPPING_END: u64 = ADDRESS + 4096 * PAGE;
const LENGTH: u64 = (ROW * DAMAGE.height as usize) as u64;
pub const BYTES: usize = LENGTH as usize;
pub const TERMINAL_WIDTH: u32 = 640;
pub const TERMINAL_HEIGHT: u32 = 400;
pub const TERMINAL_BYTES: usize = TERMINAL_WIDTH as usize * TERMINAL_HEIGHT as usize * 4;
#[allow(dead_code)] // The server validates a geometry-specific extent.
pub const PAGES: u64 = LENGTH.div_ceil(PAGE);

pub struct Pixels {
    writable: bool,
    length: usize,
}

impl Pixels {
    /// # Safety
    /// The process must reserve the fixed arena from ADDRESS to MAPPING_END
    /// and keep it reserved until the mapping is closed.
    #[allow(dead_code)] // The server uses map_length for variable geometry.
    pub unsafe fn map(handle: Handle, writable: bool) -> Result<Self, Error> {
        // SAFETY: Same range ownership as this method.
        unsafe { Self::map_length(handle, writable, BYTES) }
    }

    /// # Safety
    /// Same arena reservation as `map`. The checked length bounds every pixel access.
    pub unsafe fn map_length(handle: Handle, writable: bool, length: usize) -> Result<Self, Error> {
        if length == 0 || length > TERMINAL_BYTES {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: The caller reserves the entire possible mapping range.
        let pages = unsafe { mem_map_object(handle, ADDRESS, writable) }?;
        if pages != (length as u64).div_ceil(PAGE) {
            // SAFETY: The successful map returned the actual range to remove.
            unsafe { mem_unmap(ADDRESS, pages * PAGE) }?;
            return Err(Error::InvalidArgument);
        }
        Ok(Self { writable, length })
    }

    pub fn close(self) -> Result<(), Error> {
        // SAFETY: This consumes the mapping and no shared references exist.
        let pages = (self.length as u64).div_ceil(PAGE);
        let removed = unsafe { mem_unmap(ADDRESS, pages * PAGE) }?;
        if removed != pages {
            return Err(Error::InvalidArgument);
        }
        Ok(())
    }

    #[allow(dead_code)] // Only the client writes.
    pub fn fill(&mut self, frame: u64) -> Result<(), Error> {
        if !self.writable {
            return Err(Error::CapDenied);
        }
        for offset in 0..self.length {
            // SAFETY: The address is within the live, writable mapping,
            // outside Rust allocations. No reference to shared bytes is formed.
            unsafe {
                core::ptr::without_provenance_mut::<u8>(ADDRESS as usize + offset)
                    .write_volatile(pattern(frame, offset))
            };
        }
        Ok(())
    }

    #[allow(dead_code)] // Demo clients generate their pixels in fill().
    pub fn upload(&mut self, pixels: &[u8]) -> Result<(), Error> {
        if !self.writable || pixels.len() != self.length {
            return Err(Error::InvalidArgument);
        }
        for (offset, &byte) in pixels.iter().enumerate() {
            // SAFETY: Each byte is in the writable mapping, outside Rust allocations.
            unsafe {
                core::ptr::without_provenance_mut::<u8>(ADDRESS as usize + offset)
                    .write_volatile(byte)
            };
        }
        Ok(())
    }

    #[allow(dead_code)] // Only the server reads.
    pub fn copy_and_check(&self, frame: u64, snapshot: &mut [u8]) -> bool {
        self.copy(snapshot)
            && snapshot
                .iter()
                .enumerate()
                .all(|(offset, &byte)| byte == pattern(frame, offset))
    }

    pub fn copy(&self, snapshot: &mut [u8]) -> bool {
        if snapshot.len() != self.length {
            return false;
        }
        for (offset, byte) in snapshot.iter_mut().enumerate() {
            // SAFETY: Each byte is in the live mapping. The snapshot is
            // private, so further writes by the client cannot affect it.
            *byte = unsafe {
                core::ptr::without_provenance::<u8>(ADDRESS as usize + offset).read_volatile()
            };
        }
        true
    }
}

fn pattern(frame: u64, offset: usize) -> u8 {
    (offset as u8)
        .wrapping_add((offset / PAGE as usize) as u8)
        .wrapping_add(frame as u8)
}
