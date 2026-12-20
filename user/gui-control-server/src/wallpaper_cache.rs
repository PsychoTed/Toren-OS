// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    display::Display,
    rect::Rect,
    wallpaper::{Anchor, Plan, Theme, from_decoded},
};
use libtoren::{Error, Handle, OwnedHandle, mem_map, mem_map_object, mem_unmap};

const OVERLAY: (Anchor, u32) = include!(concat!(env!("OUT_DIR"), "/wallpaper.rs"));
const DECODED: u64 = 0x2800_0000;
const DECODED_BYTES: u64 = 8 << 20;
const PAGE: u64 = 4096;
// Private to the display thread. Above the framebuffer and launcher stack,
// below the decoded pixels: the column tables and one row of pixels.
const BASE: u64 = 0x2400_0000;
const LIMIT: u64 = DECODED - BASE;

/// The decoded wallpaper, kept mapped, and where it lands on screen. It is
/// scaled while painting, into the damaged rows only: no full-screen copy
/// (GUI-097), so its memory does not grow with the screen (a few bytes per
/// column).
#[derive(Default)]
pub struct Cache {
    decoded: Option<Decoded>,
    plan: Option<Plan>,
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
        self.clear();
        let decoded = Decoded::map(handle)?;
        let theme = Self::theme(&decoded).ok_or(Error::InvalidArgument)?;
        if width == 0 || height == 0 {
            return Err(Error::InvalidArgument);
        }
        let plan = Plan::new(&theme, width, height, visible);
        // Columns, overlay columns, then one row of BGRA pixels.
        let length = (u64::from(width) * 2 + u64::from(plan.overlay_width())) * 4;
        let total = length.div_ceil(PAGE) * PAGE;
        if total > LIMIT {
            return Err(Error::NoMemory);
        }
        // SAFETY: This is the cache's exclusive arena, unmapped here.
        unsafe { mem_map(BASE, total, 1) }?;
        self.mapped = total;
        let (columns, overlay, _) = self.tables(&plan);
        plan.columns(&theme, columns, overlay);
        self.decoded = Some(decoded);
        self.plan = Some(plan);
        Ok(())
    }

    fn theme(decoded: &Decoded) -> Option<Theme<'_>> {
        let (anchor, scale) = OVERLAY;
        from_decoded(decoded.bytes(), anchor, scale)
    }

    /// The column tables and the row buffer inside the mapped arena.
    #[allow(clippy::mut_from_ref)]
    fn tables(&self, plan: &Plan) -> (&mut [u32], &mut [u32], &mut [u8]) {
        let width = plan.width as usize;
        let overlay = plan.overlay_width() as usize;
        // SAFETY: `load` mapped `(2 * width + overlay) * 4` bytes at BASE;
        // only the display thread uses them, one paint or load at a time,
        // and the three slices are disjoint.
        unsafe {
            let columns = core::slice::from_raw_parts_mut(BASE as *mut u32, width);
            let layer = core::slice::from_raw_parts_mut((BASE as *mut u32).add(width), overlay);
            let row = core::slice::from_raw_parts_mut(
                (BASE as *mut u8).add((width + overlay) * 4),
                width * 4,
            );
            (columns, layer, row)
        }
    }

    pub fn paint(&self, display: &Display, rows: u32) -> Result<bool, Error> {
        // `rows` is logical; the plan and the clip are physical.
        let (Some(decoded), Some(plan)) = (&self.decoded, &self.plan) else {
            return Ok(false);
        };
        let output = display.physical_output();
        if (plan.width, plan.height) != (output.width, output.height) {
            return Ok(false);
        }
        let Some(theme) = Self::theme(decoded) else {
            return Ok(false);
        };
        let rows = display.physical_rows(rows).min(plan.height);
        let Some(Rect(x, y, width, height)) = display
            .physical_clip()
            .intersect(Rect(0, 0, plan.width, rows))
        else {
            return Ok(true);
        };
        let (columns, overlay, row) = self.tables(plan);
        let row = &mut row[..width as usize * 4];
        for line in y..y + height {
            plan.compose_span(&theme, columns, overlay, line, x, row);
            display.present_physical(x, line, row)?;
        }
        Ok(true)
    }

    fn clear(&mut self) {
        if self.mapped != 0 {
            // SAFETY: No references survive load/paint and this is the
            // existing anonymous mapping of the private arena.
            let _ = unsafe { mem_unmap(BASE, self.mapped) };
            self.mapped = 0;
        }
        self.plan = None;
        self.decoded = None;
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
