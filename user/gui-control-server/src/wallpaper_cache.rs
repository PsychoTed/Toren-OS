// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    display::Display,
    rect::Rect,
    wallpaper::{Anchor, Plan, Theme, from_decoded},
};
use libtoren::{Error, Handle, OwnedHandle, mem_map, mem_map_object, mem_unmap};

const OVERLAY: (Anchor, u32) = include!(concat!(env!("OUT_DIR"), "/wallpaper.rs"));
const DECODED: u64 = 0x2800_0000;
/// Room for the largest picture and logo. The memory is as large as they are.
const DECODED_MAX: u64 = 50 << 20;
const _: () = {
    let logo = crate::wallpaper::MAX_OVERLAY as u64;
    assert!(DECODED_MAX > (crate::wallpaper::MAX_PIXELS as u64 + logo * logo) * 4 + PAGE);
};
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
    blurred: Option<Blurred>,
    applied: Option<(toren_settings::Style, toren_settings::Palette)>,
    washes: [Option<crate::glass::Wash>; 5],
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
        self.place(Decoded::map(handle)?, width, height, visible)
    }

    /// The screen is drawn in `width` x `height` pixels now. Without memory for that the background
    /// has one colour.
    pub fn fit(&mut self, width: u32, height: u32) {
        let same = |plan: &Plan| (plan.width, plan.height) == (width, height);
        if self.plan.as_ref().is_some_and(same) {
            return;
        }
        if let Some(decoded) = self.decoded.take() {
            self.clear();
            if self.place(decoded, width, height, height).is_err() {
                let _ = libtoren::debug_write(
                    "gui-desktop: wallpaper unavailable; using solid background\n",
                );
            }
        }
    }

    /// Show it in `width` x `height` pixels, with nothing mapped yet.
    fn place(
        &mut self,
        decoded: Decoded,
        width: u32,
        height: u32,
        visible: u32,
    ) -> Result<(), Error> {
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
        unsafe { mem_map(libtoren::window(BASE), total, 1) }?;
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
            let columns =
                core::slice::from_raw_parts_mut(libtoren::window(BASE) as *mut u32, width);
            let layer = core::slice::from_raw_parts_mut(
                (libtoren::window(BASE) as *mut u32).add(width),
                overlay,
            );
            let row = core::slice::from_raw_parts_mut(
                (libtoren::window(BASE) as *mut u8).add((width + overlay) * 4),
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
        self.applied = None;
        self.washes = [None; 5];
        self.blurred = None;
        if self.mapped != 0 {
            // SAFETY: No references survive load/paint and this is the
            // existing anonymous mapping of the private arena.
            let _ = unsafe { mem_unmap(libtoren::window(BASE), self.mapped) };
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
        let pages = unsafe { mem_map_object(handle, libtoren::window(DECODED), false) }?;
        let mapping = Self {
            pages,
            _handle: owned,
        };
        if pages > DECODED_MAX / PAGE {
            return Err(Error::InvalidArgument);
        }
        Ok(mapping)
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: The mapping is read-only, its size has been checked and
        // no writable handles or mappings survive the decoder's exit.
        unsafe {
            core::slice::from_raw_parts(
                libtoren::window(DECODED) as *const u8,
                (self.pages * PAGE) as usize,
            )
        }
    }
}

impl Drop for Decoded {
    fn drop(&mut self) {
        // SAFETY: The borrow from bytes cannot outlive the mapping.
        let _ = unsafe { mem_unmap(libtoren::window(DECODED), self.pages * PAGE) };
    }
}
// Display-thread-only mapping, between the decoder and composition arenas.
const GLASS: u64 = DECODED + DECODED_MAX;
struct Blurred {
    bytes: u64,
    width: usize,
    count: usize,
    strength: u8,
    bounds: ([u8; 3], [u8; 3]),
}

impl Drop for Blurred {
    fn drop(&mut self) {
        // SAFETY: all samples borrow this mapping, so none survive Drop.
        let _ = unsafe { mem_unmap(libtoren::window(GLASS), self.bytes) };
    }
}

impl Blurred {
    fn pixels(&self) -> &[crate::glass::Pixel] {
        // SAFETY: build initialized count pixels and no writer survives it.
        unsafe {
            core::slice::from_raw_parts(
                libtoren::window(GLASS) as *const crate::glass::Pixel,
                self.count,
            )
        }
    }
}

impl Cache {
    fn build(&self, strength: u8) -> Result<Blurred, Error> {
        let decoded = self.decoded.as_ref().ok_or(Error::InvalidArgument)?;
        let theme = Self::theme(decoded).ok_or(Error::InvalidArgument)?;
        let full = self.plan.as_ref().ok_or(Error::InvalidArgument)?;
        let (w, h) = (full.width.div_ceil(4), full.height.div_ceil(4));
        let plan = Plan::new(&theme, w, h, h);
        let width = w as usize;
        let count = width.checked_mul(h as usize).ok_or(Error::NoMemory)?;
        let scratch = width.max(h as usize);
        let bytes = ((count + scratch) as u64 * 4).div_ceil(PAGE) * PAGE;
        if bytes > 16 << 20 {
            return Err(Error::NoMemory);
        }
        // SAFETY: exclusive display arena. The previous cache was dropped
        // before mapping, and this whole span ends below COMPOSITE.
        unsafe { mem_map(libtoren::window(GLASS), bytes, 1) }?;
        // SAFETY: exactly count + scratch pixels fit in the mapping above.
        let buffer = unsafe {
            core::slice::from_raw_parts_mut(
                libtoren::window(GLASS) as *mut crate::glass::Pixel,
                count + scratch,
            )
        };
        let (data, tmp) = buffer.split_at_mut(count);
        // Reuse the full-size column arena only while initializing. Restore
        // the original plan before any subsequent wallpaper paint.
        let (columns, overlay, _) = self.tables(full);

        plan.columns(&theme, columns, overlay);
        for (y, row) in data.chunks_mut(width).enumerate() {
            plan.compose_span(
                &theme,
                columns,
                overlay,
                y as u32,
                0,
                row.as_flattened_mut(),
            );
        }
        full.columns(&theme, columns, overlay);
        let bounds = crate::glass::blur(data, width, tmp, strength);
        Ok(Blurred {
            bytes,
            width,
            count,
            strength,
            bounds,
        })
    }

    pub fn refresh(&mut self, style: toren_settings::Style) {
        let palette = crate::theme::palette();
        if self.applied == Some((style, palette)) {
            return;
        }
        // Also remember a failed allocation. Do not retry on every pointer event.
        self.applied = Some((style, palette));
        self.washes = [None; 5];
        self.prepare(style);
        if let Some(b) = &self.blurred {
            self.washes = core::array::from_fn(|i| {
                crate::glass::Wash::choose(style, palette, 1 << i, b.bounds)
            });
        }
    }

    fn prepare(&mut self, style: toren_settings::Style) {
        if !style.wallpaper_glass || style.surfaces == 0 || self.plan.is_none() {
            self.blurred = None;
            return;
        }
        if self
            .blurred
            .as_ref()
            .is_some_and(|b| b.strength == style.strength)
        {
            return;
        }
        self.blurred = None;
        #[cfg(feature = "test-glass")]
        let start = libtoren::clock_get().unwrap_or_default();
        match self.build(style.strength) {
            Ok(blurred) => {
                #[cfg(feature = "test-glass")]
                crate::theme::timing("blur", blurred.bytes, start);
                self.blurred = Some(blurred);
            }
            Err(_) => {
                let _ =
                    libtoren::debug_write("gui-desktop: glass unavailable, using opaque panels\n");
            }
        }
    }

    pub fn tray_ink(&self) -> Option<[u8; 3]> {
        self.washes[crate::desktop::TOP.trailing_zeros() as usize].map(|wash| wash.tray_ink)
    }

    pub fn paint_glass(&self, display: &Display, rect: Rect, bit: u8) -> Result<bool, Error> {
        let (Some(b), Some(plan)) = (&self.blurred, &self.plan) else {
            return Ok(false);
        };
        let Some(Rect(x, y, w, h)) = display.physical(rect).intersect(display.physical_clip())
        else {
            return Ok(true);
        };
        let Some(wash) = self.washes[bit.trailing_zeros() as usize] else {
            return Ok(false);
        };
        let (_, _, row) = self.tables(plan);
        let row = &mut row[..w as usize * 4];
        let data = b.pixels();
        for line in y..y + h {
            for (i, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let [r, g, blue] = wash.sample(data, b.width, x + i as u32, line);
                *pixel = [blue, g, r, 0];
            }
            display.present_physical(x, line, row)?;
        }
        Ok(true)
    }
}
