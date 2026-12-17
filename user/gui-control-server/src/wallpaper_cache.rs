// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    display::Display,
    wallpaper::{Anchor, Image, Overlay, Theme, compose},
};
use libtoren::{Error, mem_map, mem_unmap};

const THEME: Theme<'static> = include!(concat!(env!("OUT_DIR"), "/wallpaper.rs"));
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
    pub fn prepare(&mut self, width: u32, height: u32, visible: u32) -> Result<(), Error> {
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
        compose(&THEME, width, height, visible, pixels);
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn paint(&self, display: &Display, rows: u32) -> Result<bool, Error> {
        let output = display.output();
        if self.mapped == 0 || (self.width, self.height) != (output.width, output.height) {
            return Ok(false);
        }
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
