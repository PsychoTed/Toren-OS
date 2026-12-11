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

const ROW: usize = DAMAGE.width as usize * 4;
const PAGE: u64 = 4096;
const ADDRESS: u64 = 0x1000_0000;
const LENGTH: u64 = (ROW * DAMAGE.height as usize) as u64;
pub const PAGES: u64 = LENGTH.div_ceil(PAGE);

pub struct Pixels {
    writable: bool,
}

impl Pixels {
    /// # Safety
    /// The process must reserve the fixed arena at ADDRESS for mappings of up
    /// to 4096 pages, and keep it reserved until the mapping is closed.
    pub unsafe fn map(handle: Handle, writable: bool) -> Result<Self, Error> {
        // SAFETY: The caller reserves the entire possible mapping range.
        let pages = unsafe { mem_map_object(handle, ADDRESS, writable) }?;
        if pages != PAGES {
            // SAFETY: The successful map returned the actual range to remove.
            unsafe { mem_unmap(ADDRESS, pages * PAGE) }?;
            return Err(Error::InvalidArgument);
        }
        Ok(Self { writable })
    }

    pub fn close(self) -> Result<(), Error> {
        // SAFETY: This consumes the mapping and no shared references exist.
        let removed = unsafe { mem_unmap(ADDRESS, PAGES * PAGE) }?;
        if removed != PAGES {
            return Err(Error::InvalidArgument);
        }
        Ok(())
    }

    #[allow(dead_code)] // Only the client writes.
    pub fn fill(&mut self, frame: u64) -> Result<(), Error> {
        if !self.writable {
            return Err(Error::CapDenied);
        }
        for offset in 0..LENGTH as usize {
            // SAFETY: The address is within the live, writable mapping,
            // outside Rust allocations. No reference to shared bytes is formed.
            unsafe {
                core::ptr::without_provenance_mut::<u8>(ADDRESS as usize + offset)
                    .write_volatile(pattern(frame, offset))
            };
        }
        Ok(())
    }

    #[allow(dead_code)] // Only the server reads.
    pub fn check(&self, frame: u64) -> bool {
        let mut row = [0; ROW];
        for base in (0..LENGTH as usize).step_by(ROW) {
            for (index, byte) in row.iter_mut().enumerate() {
                // SAFETY: The address is within the live, readable mapping,
                // outside Rust allocations. Only the local copy is referenced.
                *byte = unsafe {
                    core::ptr::without_provenance::<u8>(ADDRESS as usize + base + index)
                        .read_volatile()
                };
            }
            if row
                .iter()
                .enumerate()
                .any(|(i, &byte)| byte != pattern(frame, base + i))
            {
                return false;
            }
        }
        true
    }
}

fn pattern(frame: u64, offset: usize) -> u8 {
    (offset as u8)
        .wrapping_add((offset / PAGE as usize) as u8)
        .wrapping_add(frame as u8)
}
