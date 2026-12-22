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
/// Two pixel arenas, each one window buffer of a whole 4K screen (the
/// kernel's largest memory object, 48 MiB; GUI-123), at
/// [0x5000_0000, 0x5600_0000): clear of an app's heap (0x4000_0000..) and
/// of the compositor's composition frame (0x4000_0000..) and window store
/// (0x6000_0000..).
const ADDRESS: u64 = 0x5000_0000;
const ARENA_BYTES: u64 = 12 * 1024 * PAGE;
#[allow(dead_code)] // Only the compositor checks the arenas against its own ranges.
pub const MAPPING_START: u64 = ADDRESS;
#[allow(dead_code)] // Only the compositor checks the arenas against its own ranges.
pub const MAPPING_END: u64 = ADDRESS + 2 * ARENA_BYTES;
/// The largest mapping: one arena.
#[allow(dead_code)] // Only the compositor checks window sizes against it.
pub const MAX_LENGTH: usize = ARENA_BYTES as usize;
const LENGTH: u64 = (ROW * DAMAGE.height as usize) as u64;
pub const BYTES: usize = LENGTH as usize;
#[allow(dead_code)] // The server validates a geometry-specific extent.
pub const PAGES: u64 = LENGTH.div_ceil(PAGE);

pub struct Pixels {
    address: u64,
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
        // SAFETY: the caller owns the primary arena.
        unsafe { Self::map_slot(handle, writable, length, false) }
    }

    /// # Safety
    /// The caller reserves the selected pixel arena until the mapping closes.
    /// The second arena lets a resize stage a new buffer beside the active one.
    pub unsafe fn map_slot(
        handle: Handle,
        writable: bool,
        length: usize,
        alternate: bool,
    ) -> Result<Self, Error> {
        let address = if alternate {
            libtoren::window(ADDRESS) + ARENA_BYTES
        } else {
            libtoren::window(ADDRESS)
        };
        if length == 0 || length as u64 > ARENA_BYTES {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: The caller reserves the entire possible mapping range.
        let pages = unsafe { mem_map_object(handle, address, writable) }?;
        if pages != (length as u64).div_ceil(PAGE) {
            // SAFETY: The successful map returned the actual range to remove.
            unsafe { mem_unmap(address, pages * PAGE) }?;
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            address,
            writable,
            length,
        })
    }

    pub fn close(self) -> Result<(), Error> {
        // SAFETY: This consumes the mapping and no shared references exist.
        let pages = (self.length as u64).div_ceil(PAGE);
        let removed = unsafe { mem_unmap(self.address, pages * PAGE) }?;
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
                core::ptr::without_provenance_mut::<u8>(self.address as usize + offset)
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
                core::ptr::without_provenance_mut::<u8>(self.address as usize + offset)
                    .write_volatile(byte)
            };
        }
        Ok(())
    }

    /// The whole writable mapping as pixels, to paint in place: no frame
    /// of the app's own on the heap and no copy (GUI-123: 33 MB at 4K).
    ///
    /// # Safety
    /// No other process may be able to write the object: the caller created
    /// it and passed on only read rights (ADR-0020 forbids references to
    /// memory another process can change). Readers such as the compositor
    /// may see a frame half painted, which is harmless to this process.
    #[allow(dead_code)] // Only toren-app paints in place.
    pub unsafe fn pixels_mut(&mut self) -> Result<&mut [[u8; 4]], Error> {
        if !self.writable {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: `length` bytes are mapped writable at the page-aligned
        // `address` for as long as `self` lives (`close` consumes it), only
        // this process writes them (the caller's promise), and the borrow
        // of `self` keeps any other access in this process out.
        Ok(unsafe {
            core::slice::from_raw_parts_mut(self.address as *mut [u8; 4], self.length / 4)
        })
    }

    /// Write one pixel (four bytes) at pixel `index`.
    #[allow(dead_code)] // Only the terminal draws pixel by pixel.
    pub fn put(&mut self, index: usize, pixel: [u8; 4]) -> Result<(), Error> {
        if !self.writable || index >= self.length / 4 {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: The four bytes are in the writable, page-aligned mapping,
        // outside Rust allocations, so the u32 is aligned. No reference to
        // shared bytes is formed.
        unsafe {
            core::ptr::without_provenance_mut::<u32>(self.address as usize + index * 4)
                .write_volatile(u32::from_ne_bytes(pixel))
        };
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
                core::ptr::without_provenance::<u8>(self.address as usize + offset).read_volatile()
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
