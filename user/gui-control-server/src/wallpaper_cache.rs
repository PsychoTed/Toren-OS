// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    display::Display,
    wallpaper::{Anchor, Theme, compose, from_decoded},
};
use libtoren::{Error, Handle, OwnedHandle, mem_map, mem_map_object, mem_unmap};

const OVERLAY: (Anchor, u32) = include!(concat!(env!("OUT_DIR"), "/wallpaper.rs"));
const DECODED: u64 = 0x2800_0000;
const DECODED_BYTES: u64 = 8 << 20;
const PAGE: u64 = 4096;
const CHUNK: u64 = 4096 * PAGE;
// Private to the display thread. Above the framebuffer and launcher stack.
const BASE: u64 = 0x2400_0000;
const LIMIT: u64 = 3 * CHUNK;

#[derive(Default)]
pub struct Cache {
    width: u32,
    height: u32,
    mapped: u64,
}

impl Cache {
    pub fn load(
        &mut self,
        handle: Handle,
        width: u32,
        height: u32,
        visible: u32,
    ) -> Result<(), Error> {
        let decoded = Decoded::map(handle)?;
        let (anchor, scale) = OVERLAY;
        let theme = from_decoded(decoded.bytes(), anchor, scale).ok_or(Error::InvalidArgument)?;
        self.prepare(&theme, width, height, visible)
    }

    fn prepare(
        &mut self,
        theme: &Theme<'_>,
        width: u32,
        height: u32,
        visible: u32,
    ) -> Result<(), Error> {
        if (self.width, self.height) == (width, height) {
            return Ok(());
        }
        self.clear();
        let length = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|length| *length != 0 && *length <= LIMIT)
            .ok_or(Error::NoMemory)?;
        let total = length.div_ceil(PAGE) * PAGE;
        while self.mapped < total {
            let size = CHUNK.min(total - self.mapped);
            // SAFETY: This is the unmapped suffix of the cache's exclusive arena.
            if let Err(error) = unsafe { mem_map(BASE + self.mapped, size, 1) } {
                self.clear();
                return Err(error);
            }
            self.mapped += size;
        }
        // SAFETY: The anonymous mappings cover every byte of the frame
        // in one contiguous virtual range and only this thread accesses it.
        let pixels = unsafe { core::slice::from_raw_parts_mut(BASE as *mut u8, length as usize) };
        compose(theme, width, height, visible, pixels);
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn paint(&self, display: &Display, rows: u32) -> Result<bool, Error> {
        // `rows` is logical; the cached frame is physical.
        let output = display.physical_output();
        if self.mapped == 0 || (self.width, self.height) != (output.width, output.height) {
            return Ok(false);
        }
        let rows = display.physical_rows(rows);
        let length = self.width as usize * rows.min(self.height) as usize * 4;
        // SAFETY: A prepared cache owns the full mapped frame until dropped
        // or reconfigured; the shared borrow prevents either while blitting.
        let pixels = unsafe { core::slice::from_raw_parts(BASE as *const u8, length) };
        display.present_at(0, 0, self.width, pixels)?;
        Ok(true)
    }

    fn clear(&mut self) {
        while self.mapped != 0 {
            let length = (self.mapped - 1) % CHUNK + 1;
            self.mapped -= length;
            // SAFETY: No references survive prepare/paint and this is an
            // existing anonymous mapping within the private arena.
            let _ = unsafe { mem_unmap(BASE + self.mapped, length) };
        }
        self.width = 0;
        self.height = 0;
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        self.clear();
    }
}

struct Decoded {
    pages: u64,
    _handle: OwnedHandle,
}

impl Decoded {
    fn map(handle: Handle) -> Result<Self, Error> {
        let owned = OwnedHandle::from_received(handle);
        // SAFETY: This display thread exclusively owns the decoded-pixels
        // arena. The kernel grants this handle only after the writer exits.
        let pages = unsafe { mem_map_object(handle, DECODED, false) }?;
        let mapping = Self {
            pages,
            _handle: owned,
        };
        if pages != DECODED_BYTES / PAGE {
            return Err(Error::InvalidArgument);
        }
        Ok(mapping)
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: The mapping is read-only, its size has been checked and
        // no writable handles or mappings survive the decoder's exit.
        unsafe { core::slice::from_raw_parts(DECODED as *const u8, DECODED_BYTES as usize) }
    }
}

impl Drop for Decoded {
    fn drop(&mut self) {
        // SAFETY: The borrow from bytes cannot outlive the mapping.
        let _ = unsafe { mem_unmap(DECODED, self.pages * PAGE) };
    }
}
