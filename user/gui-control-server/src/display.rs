// SPDX-License-Identifier: MIT OR Apache-2.0

use core::cell::Cell;
#[cfg(target_os = "none")]
use core::sync::atomic::{AtomicU32, Ordering};

use super::enlarge::{self, Axis};
use super::pixels::{BYTES, DAMAGE, MAPPING_START, ROW};
use super::rect::Rect;
use super::scale;
use libtoren::{Error, Handle, display_info, mem_map, mem_map_object, mem_unmap};
use toren_gui_proto::Output;

use crate::trusted_colors::TRUSTED;
#[cfg(target_os = "none")]
use crate::window_style::CORNER_PIXELS;

fn bgrx([r, g, b]: [u8; 3]) -> [u8; 4] {
    [b, g, r, 0]
}

const ADDRESS: u64 = 0x1200_0000;
// Exclusive anonymous staging arena, disjoint from the framebuffer,
// wallpaper, and launcher stack. The process owns the mapping until exit.
const COMPOSITE: u64 = 0x4000_0000;
const MAP_CHUNK: u64 = 16 << 20;
const GAP: usize = 16;
const PAGE_BYTES: u64 = 4096;
// Exclusive virtual window [0x1200_0000, 0x2200_0000). The display
// object maps only the actual framebuffer pages into this window.
const DISPLAY_ARENA_BYTES: u64 = 256 << 20;
const MAX_DISPLAY_PAGES: u64 = DISPLAY_ARENA_BYTES / PAGE_BYTES;
const _: () = assert!(ADDRESS + DISPLAY_ARENA_BYTES <= COMPOSITE);
// The composition frame stays below the pixel arenas up to 256 MiB (8K is
// 133 MB).
const _: () = assert!(COMPOSITE + (256 << 20) <= MAPPING_START);

pub struct Display {
    /// What is drawn, in physical pixels: the screen, or less of it (`display.resolution`).
    output: Cell<Output>,
    /// `output` is this much of the screen.
    resolution: Cell<toren_settings::Resolution>,
    /// The framebuffer's width and height.
    screen: (u32, u32),
    /// Panel size in centimetres from EDID (0 = unknown).
    size_cm: (u8, u8),
    pitch: usize,
    bytes_per_pixel: usize,
    channels: [(u8, u8); 3],
    columns: usize,
    rows: usize,
    clip: Cell<Option<Rect>>,
    staging_pitch: Cell<usize>,
    staging: Cell<bool>,
    /// The one colour below what is drawn now, encoded ([`Self::on`]).
    ground: Cell<Option<u32>>,
}

impl Display {
    pub fn map(handle: Handle, clients: usize) -> Result<Self, Error> {
        let info = display_info(handle)?;
        let read = |offset| match info.get(offset..offset + 4).and_then(|b| b.try_into().ok()) {
            Some(bytes) => u32::from_le_bytes(bytes) as usize,
            None => 0,
        };
        let (width, height, pitch) = (read(0), read(4), read(8));
        let bpp = info[12];
        let bytes_per_pixel = match bpp {
            24 => 3,
            32 => 4,
            _ => return Err(Error::InvalidArgument),
        };
        let columns = width.saturating_sub(GAP) / (DAMAGE.width as usize + GAP);
        let rows = height.saturating_sub(GAP) / (DAMAGE.height as usize + GAP);
        let channels = [
            (info[13], info[14]),
            (info[15], info[16]),
            (info[17], info[18]),
        ];
        let mut used = 0u32;
        for (shift, bits) in channels {
            if !(1..=16).contains(&bits) || u16::from(shift) + u16::from(bits) > u16::from(bpp) {
                return Err(Error::InvalidArgument);
            }
            let mask = ((1u32 << bits) - 1) << shift;
            if mask & used != 0 {
                return Err(Error::InvalidArgument);
            }
            used |= mask;
        }
        let length = pitch.checked_mul(height).ok_or(Error::InvalidArgument)?;
        if columns == 0
            || clients.div_ceil(columns) > rows
            || width
                .checked_mul(bytes_per_pixel)
                .ok_or(Error::InvalidArgument)?
                > pitch
        {
            return Err(Error::InvalidArgument);
        }

        let required = (length as u64).div_ceil(PAGE_BYTES);
        if required == 0 || required > MAX_DISPLAY_PAGES {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: The display ABI maps the pages covering pitch × height.
        // This length fits the exclusive 256 MiB arena at ADDRESS, separate
        // from the ELF, stack and temporary client pixel mapping.
        let pages = unsafe { mem_map_object(handle, libtoren::window(ADDRESS), true) }?;
        if pages < required || pages > MAX_DISPLAY_PAGES {
            let bytes = pages
                .checked_mul(PAGE_BYTES)
                .ok_or(Error::InvalidArgument)?;
            if bytes != 0 {
                // SAFETY: This is the extent just returned by the syscall.
                // No Display or reference to the mapping has been created.
                unsafe { mem_unmap(libtoren::window(ADDRESS), bytes) }?;
            }
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            size_cm: (info[19], info[20]),
            output: Cell::new(Output {
                id: 1,
                x: 0,
                y: 0,
                width: width as u32,
                height: height as u32,
            }),
            resolution: Cell::new(toren_settings::Resolution::FULL),
            screen: (width as u32, height as u32),
            pitch,
            bytes_per_pixel,
            channels,
            columns,
            rows,
            clip: Cell::new(None),
            staging_pitch: Cell::new(0),
            staging: Cell::new(false),
            ground: Cell::new(None),
        })
    }

    /// The output in logical pixels (ADR-0033 section 8): every position
    /// and size the compositor passes to a `Display` method is logical,
    /// except the pixel rows of `present_at`, `present` and `present_title`.
    pub fn output(&self) -> Output {
        Output {
            width: scale::logical(self.drawn().width),
            height: scale::logical(self.drawn().height),
            ..self.drawn()
        }
    }

    /// What is drawn, in physical pixels: "physical" everywhere in the compositor.
    pub fn physical_output(&self) -> Output {
        self.drawn()
    }

    fn drawn(&self) -> Output {
        self.output.get()
    }

    /// The screen's own width and height in pixels.
    pub fn screen(&self) -> (u32, u32) {
        self.screen
    }

    /// The desktop is drawn in fewer pixels than the screen has. Then nothing is drawn on the screen
    /// directly: only [`Self::publish`] writes there.
    fn enlarged(&self) -> bool {
        (self.drawn().width, self.drawn().height) != self.screen
    }

    /// Whether drawing goes to the staged picture.
    fn stages(&self) -> bool {
        self.staging.get() || self.enlarged()
    }

    /// Draw in this much of the screen's resolution from now on. Returns whether that is a change;
    /// everything has to be drawn anew then. Only after [`Self::prepare_composition`].
    pub fn set_resolution(&self, part: toren_settings::Resolution) -> bool {
        let (width, height) = self.screen;
        let part = scale::roomy(part, width, height);
        let old = self.drawn();
        let new = Output {
            width: part.of(width),
            height: part.of(height),
            ..old
        };
        if self.staging_pitch.get() == 0 || new == old {
            return false;
        }
        debug_assert!(self.clip.get().is_none());
        self.output.set(new);
        self.resolution.set(part);
        scale::set_resolution(part);
        self.staging_pitch
            .set(new.width as usize * self.bytes_per_pixel);
        true
    }

    /// The physical rectangle being drawn: the clip, or the whole screen.
    #[cfg(all(target_os = "none", feature = "bundled-wallpaper"))]
    pub fn physical_clip(&self) -> Rect {
        self.clip
            .get()
            .unwrap_or(Rect(0, 0, self.drawn().width, self.drawn().height))
    }

    /// Draw one row of tightly packed BGRA at physical (`x`, `y`), clipped.
    #[cfg(all(target_os = "none", feature = "bundled-wallpaper"))]
    pub fn present_physical(&self, x: u32, y: u32, row: &[u8]) -> Result<(), Error> {
        if row.is_empty()
            || !row.len().is_multiple_of(4)
            || x.checked_add((row.len() / 4) as u32)
                .is_none_or(|right| right > self.drawn().width)
            || y >= self.drawn().height
        {
            return Err(Error::InvalidArgument);
        }
        self.write_rows_with_stride(x as usize, y as usize, row.len(), row);
        Ok(())
    }

    /// The panel's width and height in centimetres from EDID, 0 if unknown.
    pub fn size_cm(&self) -> (u8, u8) {
        self.size_cm
    }

    /// A logical rectangle in physical pixels: both edges are scaled, so
    /// neighbouring rectangles meet without gaps or overlap.
    /// An edge at the logical output's right or bottom maps to the
    /// physical one, so rounding never leaves a strip undrawn.
    pub fn physical(&self, Rect(x, y, width, height): Rect) -> Rect {
        let edge = |logical: u32, logical_end: u32, physical_end: u32| {
            if logical >= logical_end {
                physical_end
            } else {
                scale::physical(logical)
            }
        };
        let Output {
            width: logical_width,
            height: logical_height,
            ..
        } = self.output();
        let left = edge(x, logical_width, self.drawn().width);
        let top = edge(y, logical_height, self.drawn().height);
        let right = edge(x.saturating_add(width), logical_width, self.drawn().width);
        let bottom = edge(
            y.saturating_add(height),
            logical_height,
            self.drawn().height,
        );
        Rect(left, top, right - left, bottom - top)
    }

    /// As [`Self::physical`], but an edge beyond the output stays there, so that a frame gets no corner where the
    /// screen ends (GUI-146).
    #[cfg(target_os = "none")]
    fn physical_beyond(&self, window: Rect) -> Rect {
        let Rect(left, top, mut width, mut height) = self.physical(window);
        let Rect(x, y, w, h) = window;
        let output = self.output();
        if x + w > output.width {
            width = scale::physical(x + w).max(left + width) - left;
        }
        if y + h > output.height {
            height = scale::physical(y + h).max(top + height) - top;
        }
        Rect(left, top, width, height)
    }

    /// Physical rows above the logical row `y`.
    #[cfg(feature = "bundled-wallpaper")]
    pub fn physical_rows(&self, y: u32) -> u32 {
        self.physical(Rect(0, 0, 0, y)).3
    }

    pub fn begin_secure_attention(&self) -> Result<(), Error> {
        // Clear any previous window pixels and marker before drawing the
        // trusted controls.
        self.fill_physical(
            Rect(0, 0, self.drawn().width, self.drawn().height),
            TRUSTED.background,
        );
        Ok(())
    }

    pub fn finish_secure_attention(&self) -> Result<(), Error> {
        const MARKER: [u8; 3] = TRUSTED.accent;
        // The marker stays eight physical rows at every scale: the checks
        // that look for it read physical pixels.
        self.fill_physical(Rect(0, 1, self.drawn().width, 7), MARKER);
        self.fill_physical(Rect(1, 0, self.drawn().width - 1, 1), MARKER);
        // Publish the readiness pixel only after the rest of the trusted
        // screen has reached the framebuffer.
        self.write_pixel(0, 0, &self.encode_rgb(MARKER));
        if self.enlarged() {
            // The controls too: nothing of them was on the screen yet.
            self.publish(Rect(0, 0, self.drawn().width, self.drawn().height));
        }
        Self::flush();
        Ok(())
    }

    pub fn draw_clipped(
        &self,
        rect: Rect,
        draw: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        debug_assert!(self.clip.get().is_none());
        self.clip.set(Some(self.physical(rect)));
        let clip = self.clip.get();
        let result = draw();
        self.clip.set(None);
        if self.enlarged()
            && let Some(rect) = clip
        {
            self.publish(rect);
        }
        Self::flush();
        result
    }

    pub fn prepare_composition(&self) -> Result<(), Error> {
        let pitch = self.drawn().width as usize * self.bytes_per_pixel;
        // And two rows as wide as the screen, for `enlarge`.
        let length = (self.rows_offset() + self.screen.0 as usize * 8) as u64;
        let length = length.div_ceil(PAGE_BYTES) * PAGE_BYTES;
        let mut mapped = 0;
        while mapped < length {
            let chunk = MAP_CHUNK.min(length - mapped);
            // SAFETY: Each chunk is the unused suffix of the private arena,
            // bounded by the validated display extent.
            if let Err(error) = unsafe { mem_map(libtoren::window(COMPOSITE) + mapped, chunk, 1) } {
                while mapped != 0 {
                    mapped -= MAP_CHUNK;
                    // SAFETY: These full chunks were mapped above.
                    let _ = unsafe { mem_unmap(libtoren::window(COMPOSITE) + mapped, MAP_CHUNK) };
                }
                return Err(error);
            }
            mapped += chunk;
        }
        self.staging_pitch.set(pitch);
        Ok(())
    }

    pub fn compose_clipped(
        &self,
        rect: Rect,
        draw: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let logical = self.output();
        let Some(Rect(x, y, width, height)) = rect
            .intersect(Rect(0, 0, logical.width, logical.height))
            .map(|rect| self.physical(rect))
            .filter(|rect| rect.2 != 0 && rect.3 != 0)
        else {
            return Ok(());
        };
        let pitch = self.staging_pitch.get();
        if pitch == 0 {
            return Err(Error::InvalidArgument);
        }
        debug_assert!(self.clip.get().is_none());
        self.staging.set(true);
        self.clip.set(Some(Rect(x, y, width, height)));
        let result = draw();
        self.clip.set(None);
        self.staging.set(false);
        result?;
        self.publish(Rect(x, y, width, height));
        Self::flush();
        Ok(())
    }

    /// Where in the staging arena the two rows for `enlarge` begin.
    fn rows_offset(&self) -> usize {
        let (width, height) = self.screen;
        (width as usize * self.bytes_per_pixel * height as usize).next_multiple_of(8)
    }

    /// Copy this finished part of the staged picture to the screen, in physical pixels.
    fn publish(&self, Rect(x, y, width, height): Rect) {
        if self.enlarged() {
            return self.enlarge(Rect(x, y, width, height));
        }
        let pitch = self.staging_pitch.get();
        let left = x as usize * self.bytes_per_pixel;
        let bytes = width as usize * self.bytes_per_pixel;
        for row in y as usize..(y + height) as usize {
            let from = libtoren::window(COMPOSITE) as usize + row * pitch + left;
            let to = libtoren::window(ADDRESS) as usize + row * self.pitch + left;
            // Publish only the finished rectangle. Scanout can see old or new
            // pixels during the copy, but never an intermediate wallpaper layer.
            if self.bytes_per_pixel == 4 && to.is_multiple_of(4) {
                // Eight bytes a store once the screen side is aligned.
                let head = if to.is_multiple_of(8) {
                    0
                } else {
                    4.min(bytes)
                };
                let wide = (bytes - head) / 8 * 8;
                let pixel = |offset: usize| {
                    // SAFETY: Both spans contain these aligned pixels.
                    unsafe {
                        let pixel = core::ptr::without_provenance::<u32>(from + offset).read();
                        core::ptr::without_provenance_mut::<u32>(to + offset).write_volatile(pixel);
                    }
                };
                if head != 0 {
                    pixel(0);
                }
                for offset in (head..head + wide).step_by(8) {
                    // SAFETY: Both spans contain these pixel pairs, and the
                    // destination is aligned to eight bytes.
                    unsafe {
                        let pair =
                            core::ptr::without_provenance::<u64>(from + offset).read_unaligned();
                        core::ptr::without_provenance_mut::<u64>(to + offset).write_volatile(pair);
                    }
                }
                if head + wide < bytes {
                    pixel(head + wide);
                }
            } else {
                for offset in 0..bytes {
                    // SAFETY: Both scanlines contain this clipped visible span.
                    unsafe {
                        let byte = core::ptr::without_provenance::<u8>(from + offset).read();
                        core::ptr::without_provenance_mut::<u8>(to + offset).write_volatile(byte);
                    }
                }
            }
        }
    }

    /// `publish` when the screen has more pixels than the picture.
    fn enlarge(&self, Rect(x, y, width, height): Rect) {
        // Only whole bytes can be mixed.
        let mix = self
            .channels
            .iter()
            .all(|&(shift, bits)| bits == 8 && shift.is_multiple_of(8));
        let columns = Axis::new(self.resolution.get(), self.screen.0, mix);
        let rows = Axis::new(self.resolution.get(), self.screen.1, mix);
        let (left, right) = columns.shown(x, x + width);
        let (top, bottom) = rows.shown(y, y + height);
        let long = (right - left) as usize;
        let own = libtoren::window(COMPOSITE) as usize + self.rows_offset();
        // SAFETY: `prepare_composition` mapped two rows as wide as the screen here, after the picture,
        // and only this function uses them.
        let wide = unsafe {
            core::slice::from_raw_parts_mut(
                core::ptr::without_provenance_mut::<u32>(own),
                2 * self.screen.0 as usize,
            )
        };
        let (even, odd) = wide.split_at_mut(self.screen.0 as usize);
        let wide = [&mut even[..long], &mut odd[..long]];
        // The drawn row that each holds.
        let mut held = [None; 2];
        for line in top..bottom {
            let (first, part) = rows.source(line);
            for row in first..=first + u32::from(part != 0) {
                let slot = row as usize % 2;
                if held[slot] != Some(row) {
                    self.widen(columns, row, left, wide[slot]);
                    held[slot] = Some(row);
                }
            }
            let slot = first as usize % 2;
            self.write_screen(left, line, wide[slot], wide[1 - slot], part);
        }
    }

    /// One drawn row, enlarged: the screen's pixels from `left` on.
    fn widen(&self, columns: Axis, row: u32, left: u32, out: &mut [u32]) {
        let (width, pitch) = (self.drawn().width as usize, self.staging_pitch.get());
        let from = libtoren::window(COMPOSITE) as usize + row as usize * pitch;
        if self.bytes_per_pixel == 4 {
            // SAFETY: the staged picture holds this row, and nothing writes to it meanwhile.
            let drawn = unsafe {
                core::slice::from_raw_parts(core::ptr::without_provenance::<u32>(from), width)
            };
            return enlarge::row(columns, drawn, left, out);
        }
        for (at, pixel) in (left..).zip(out) {
            let (first, part) = columns.source(at);
            *pixel = match part {
                0 => self.staged(first, row),
                part => {
                    let next = self.staged(first + 1, row);
                    enlarge::mix(self.staged(first, row).into(), next.into(), part) as u32
                }
            };
        }
    }

    /// Write a row on the screen from `left` on: `part` of 256 from `next`, the rest from `first`.
    fn write_screen(&self, left: u32, line: u32, first: &[u32], next: &[u32], part: u32) {
        let mixed = |first: u64, next: u64| match part {
            0 => first,
            part => enlarge::mix(first, next, part),
        };
        let to = libtoren::window(ADDRESS) as usize
            + line as usize * self.pitch
            + left as usize * self.bytes_per_pixel;
        if self.bytes_per_pixel != 4 || !to.is_multiple_of(4) {
            for (at, (&first, &next)) in first.iter().zip(next).enumerate() {
                let pixel = (mixed(first.into(), next.into()) as u32).to_le_bytes();
                for (byte, value) in pixel[..self.bytes_per_pixel].iter().enumerate() {
                    let to = to + at * self.bytes_per_pixel + byte;
                    // SAFETY: `Axis::shown` ends at the screen's edge, and so do the rows.
                    unsafe { core::ptr::without_provenance_mut::<u8>(to).write_volatile(*value) };
                }
            }
            return;
        }
        let single = |at: usize| {
            let pixel = mixed(first[at].into(), next[at].into()) as u32;
            // SAFETY: as above, and aligned.
            unsafe { core::ptr::without_provenance_mut::<u32>(to + at * 4).write_volatile(pixel) };
        };
        // Two pixels a store once the screen side is aligned.
        let head = usize::from(!to.is_multiple_of(8)).min(first.len());
        if head != 0 {
            single(0);
        }
        let pair = |[low, high]: [u32; 2]| u64::from(low) | u64::from(high) << 32;
        let pairs = first[head..].as_chunks().0.iter();
        for (at, (&first, &next)) in pairs.zip(next[head..].as_chunks().0).enumerate() {
            let pixels = mixed(pair(first), pair(next));
            let to = to + (head + at * 2) * 4;
            // SAFETY: as above, aligned to eight bytes.
            unsafe { core::ptr::without_provenance_mut::<u64>(to).write_volatile(pixels) };
        }
        if (first.len() - head) % 2 != 0 {
            single(first.len() - 1);
        }
    }

    fn clipped(&self, rect: Rect) -> Option<Rect> {
        self.clip
            .get()
            .map_or(Some(rect), |clip| rect.intersect(clip))
    }

    fn flush_if_unclipped(&self) {
        if self.clip.get().is_none() {
            Self::flush();
        }
    }

    #[cfg(target_os = "none")]
    pub fn fill_band(&self, y: usize, height: usize, rgb: [u8; 3]) -> Result<(), Error> {
        self.fill_rect(0, y as u32, self.output().width, height as u32, rgb)
    }

    pub fn fill_rect(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        rgb: [u8; 3],
    ) -> Result<(), Error> {
        let output = self.output();
        let right = x
            .checked_add(width)
            .filter(|end| *end <= output.width)
            .ok_or(Error::InvalidArgument)?;
        let bottom = y
            .checked_add(height)
            .filter(|end| *end <= output.height)
            .ok_or(Error::InvalidArgument)?;
        self.fill_physical(self.physical(Rect(x, y, right - x, bottom - y)), rgb);
        Ok(())
    }

    fn fill_physical(&self, rect: Rect, rgb: [u8; 3]) {
        let Some(Rect(x, y, w, h)) = self.clipped(rect) else {
            return;
        };
        let pixel = self.encode_rgb(rgb);
        for row in y..y + h {
            if self.bytes_per_pixel == 4 && self.stages() {
                let start = libtoren::window(COMPOSITE) as usize
                    + row as usize * self.staging_pitch.get()
                    + x as usize * 4;
                // SAFETY: The clipped row lies in the private staging
                // buffer, whose rows are whole pixels from a page boundary,
                // and nothing else refers to it during the fill.
                let span = unsafe {
                    core::slice::from_raw_parts_mut(
                        core::ptr::without_provenance_mut::<u32>(start),
                        w as usize,
                    )
                };
                span.fill(u32::from_ne_bytes(pixel));
                continue;
            }
            for column in x..x + w {
                self.write_pixel(column, row, &pixel);
            }
        }
        self.flush_if_unclipped();
    }

    /// Fill what a frame of `width` by `height` physical pixels, drawn at
    /// the corner of `rect`, leaves uncovered: at a fractional scale the
    /// last row or column of the rectangle. The frame draws the rest, so
    /// filling below it as well would only cost time.
    pub fn fill_beyond(&self, rect: Rect, width: u32, height: u32, rgb: [u8; 3]) {
        let Rect(x, y, w, h) = self.physical(rect);
        let (width, height) = (width.min(w), height.min(h));
        self.fill_physical(Rect(x + width, y, w - width, h), rgb);
        self.fill_physical(Rect(x, y + height, width, h - height), rgb);
    }

    /// Blend only over the already composed lower layers, never scanout.
    #[cfg(target_os = "none")]
    pub fn window_frame(
        &self,
        window: Rect,
        frame: crate::window_style::Frame,
        border: [u8; 3],
        lining: [u8; 3],
    ) -> Result<(), Error> {
        use crate::window_style::Ink;
        let clip = self
            .clip
            .get()
            .filter(|_| self.staging.get())
            .ok_or(Error::InvalidArgument)?;
        let border = self.encode_rgb(border);
        let lining = self.encode_rgb(lining);
        frame.paint(self.physical_beyond(window), clip, |x, y, ink| {
            let pixel = match ink {
                Ink::Lining => lining,
                Ink::Border(255) => border,
                Ink::Border(alpha) | Ink::Shadow(alpha) => {
                    let target = if matches!(ink, Ink::Shadow(_)) {
                        [0; 4]
                    } else {
                        border
                    };
                    self.mix(self.staged(x, y), target, alpha)
                }
            };
            self.write_pixel(x, y, &pixel);
        });
        Ok(())
    }

    /// Draw `window` so that its corners are round: outside `frame`'s arc, what is composed below it
    /// stays (ADR-0070). Only one window at a time is drawn.
    #[cfg(target_os = "none")]
    pub fn cut_corners(
        &self,
        window: Rect,
        frame: crate::window_style::Frame,
        draw: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        static BELOW: [AtomicU32; CORNER_PIXELS] = [const { AtomicU32::new(0) }; CORNER_PIXELS];
        let clip = self
            .clip
            .get()
            .filter(|_| self.staging.get())
            .ok_or(Error::InvalidArgument)?;
        let window = self.physical_beyond(window);
        let mut below = BELOW.iter();
        frame.corners(window, clip, |x, y, _| {
            if let Some(kept) = below.next() {
                kept.store(self.staged(x, y), Ordering::Relaxed);
            }
        });
        draw()?;
        let mut below = BELOW.iter();
        frame.corners(window, clip, |x, y, alpha| {
            if let Some(kept) = below.next() {
                let own = self.staged(x, y).to_le_bytes();
                let pixel = self.mix(kept.load(Ordering::Relaxed), own, alpha);
                self.write_pixel(x, y, &pixel);
            }
        });
        Ok(())
    }

    /// Darken what is composed so far (ADR-0070), inside the clip only and
    /// never on the screen itself.
    #[cfg(target_os = "none")]
    pub fn veil(&self) -> Result<(), Error> {
        let Rect(x, y, width, height) = self
            .clip
            .get()
            .filter(|_| self.staging.get())
            .ok_or(Error::InvalidArgument)?;
        // Whole-byte channels with green in the middle: every usual screen.
        let bytes = self.bytes_per_pixel == 4
            && self.channels[1] == (8, 8)
            && self
                .channels
                .iter()
                .all(|&(shift, bits)| bits == 8 && shift <= 16);
        for row in y..y + height {
            if !bytes {
                for column in x..x + width {
                    let rgb = crate::veil::dim(self.decode_rgb(self.staged(column, row)));
                    self.write_pixel(column, row, &self.encode_rgb(rgb));
                }
                continue;
            }
            let start = libtoren::window(COMPOSITE) as usize
                + row as usize * self.staging_pitch.get()
                + x as usize * 4;
            // SAFETY: As in `fill_physical`: the clipped row lies in the
            // private staging buffer, and nothing else refers to it.
            let span = unsafe {
                core::slice::from_raw_parts_mut(
                    core::ptr::without_provenance_mut::<[u8; 4]>(start),
                    width as usize,
                )
            };
            for pixel in span {
                let [a, b, c, rest] = *pixel;
                let [a, b, c] = crate::veil::dim([a, b, c]);
                *pixel = [a, b, c, rest];
            }
        }
        Ok(())
    }

    /// `target` over `old`, both encoded, with coverage `alpha`.
    #[cfg(target_os = "none")]
    fn mix(&self, old: u32, target: [u8; 4], alpha: u8) -> [u8; 4] {
        let target = u32::from_le_bytes(target);
        let a = u32::from(alpha);
        let mut mixed = 0;
        for (shift, bits) in self.channels {
            let mask = (1u32 << bits) - 1;
            let channel = |v: u32| (v >> shift) & mask;
            mixed |= ((channel(old) * (255 - a) + channel(target) * a + 127) / 255) << shift;
        }
        mixed.to_le_bytes()
    }

    /// Draw the pointer with its hot spot at the logical point (`x`, `y`).
    /// The outline blends with the composed desktop below it. The secure
    /// attention view draws straight to scanout, which is never read back:
    /// there the outline's outer edge is hard.
    #[cfg(target_os = "none")]
    pub fn pointer(
        &self,
        x: u32,
        y: u32,
        shape: crate::cursor::Shape,
        edge: [u8; 3],
        core: [u8; 3],
    ) {
        let Some(clip) = self.clipped(Rect(0, 0, self.drawn().width, self.drawn().height)) else {
            return;
        };
        let (edge, core) = (self.encode_rgb(edge), self.encode_rgb(core));
        let tip = (scale::physical(x), scale::physical(y));
        shape.paint(tip, clip, scale::percent(), |x, y, outline, inside| {
            let below = if outline == 255 {
                edge
            } else if self.stages() {
                self.mix(self.staged(x, y), edge, outline)
            } else if outline >= 128 {
                edge
            } else {
                return;
            };
            let pixel = self.mix(u32::from_le_bytes(below), core, inside);
            self.write_pixel(x, y, &pixel);
        });
        self.flush_if_unclipped();
    }

    fn staged(&self, x: u32, y: u32) -> u32 {
        if let Some(ground) = self.ground.get() {
            return ground;
        }
        assert!(self.stages() && x < self.drawn().width && y < self.drawn().height);
        let address = libtoren::window(COMPOSITE) as usize
            + y as usize * self.staging_pitch.get()
            + x as usize * self.bytes_per_pixel;
        let mut old = [0u8; 4];
        // SAFETY: compose_clipped initialized the staging mapping. The caller
        // visits only the current physical clip. Copy exactly 3 or 4 bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(
                core::ptr::without_provenance::<u8>(address),
                old.as_mut_ptr(),
                self.bytes_per_pixel,
            );
        }
        u32::from_le_bytes(old)
    }

    /// Everything that `draw` draws lies on this one colour, and blends with it. The secure
    /// attention view needs this: it draws straight to scanout, which is never read back.
    #[cfg(target_os = "none")]
    pub fn on(&self, colour: [u8; 3], draw: impl FnOnce()) {
        let before = self
            .ground
            .replace(Some(u32::from_le_bytes(self.encode_rgb(colour))));
        draw();
        self.ground.set(before);
    }

    /// Whether what is below a pixel is known, so that smooth edges can blend with it.
    #[cfg(target_os = "none")]
    fn blends(&self) -> bool {
        self.stages() || self.ground.get().is_some()
    }

    /// A box with round corners; with a `line` only its edge, that wide. While composing or
    /// inside [`Self::on`].
    #[cfg(target_os = "none")]
    pub fn rounded(&self, rect: Rect, radius: u32, line: Option<u32>, colour: [u8; 3]) {
        let screen = Rect(0, 0, self.drawn().width, self.drawn().height);
        let Some(clip) = self.clipped(screen).filter(|_| self.blends()) else {
            return;
        };
        let pixel = self.encode_rgb(colour);
        let (radius, line) = (scale::physical(radius), line.map(scale::physical));
        crate::rounded::paint(self.physical(rect), radius, line, clip, |x, y, a| {
            self.blend(x, y, pixel, a);
        });
    }

    fn write_pixel(&self, x: u32, y: u32, pixel: &[u8; 4]) {
        let offset = x as usize * self.bytes_per_pixel;
        if self.stages() {
            let address = libtoren::window(COMPOSITE) as usize
                + y as usize * self.staging_pitch.get()
                + offset;
            // A store of a known size: a copy of `bytes_per_pixel` bytes is a
            // call to `memcpy`, about 60 times slower for a single pixel.
            // SAFETY: Drawing primitives clip to the validated staging extent.
            unsafe {
                if self.bytes_per_pixel == 4 {
                    core::ptr::without_provenance_mut::<[u8; 4]>(address).write(*pixel);
                } else {
                    let [a, b, c, _] = *pixel;
                    core::ptr::without_provenance_mut::<[u8; 3]>(address).write([a, b, c]);
                }
            }
            return;
        }
        let address = libtoren::window(ADDRESS) as usize + y as usize * self.pitch + offset;
        for (offset, &byte) in pixel[..self.bytes_per_pixel].iter().enumerate() {
            // SAFETY: Callers check that x and y are within the mapped output.
            unsafe {
                core::ptr::without_provenance_mut::<u8>(address + offset).write_volatile(byte)
            };
        }
    }

    #[cfg(target_os = "none")]
    pub fn desktop_text(&self, x: u32, y: u32, width: u32, text: &str) -> Result<(), Error> {
        self.text_in(x, y, width, text, crate::theme::palette().text)
    }

    /// How wide [`Self::text_in`] draws `text`, in logical pixels. Every glyph is as wide.
    #[cfg(target_os = "none")]
    pub fn text_width(&self, text: &str) -> u32 {
        let Rect(.., line) = self.physical(Rect(0, 0, 1, 16));
        let glyph = glyph('0', raster_for(line).0).map_or(0, |glyph| glyph.width() as u32);
        (text.chars().count() as u32 * glyph * 16).div_ceil(line.max(1))
    }

    /// Draw text in a given colour; trusted surfaces pass fixed colours.
    /// `x`, `y` and `width` are logical; one line is 16 logical pixels high
    /// and the glyphs come from the largest bitmap size that fits it.
    #[cfg(target_os = "none")]
    pub fn text_in(
        &self,
        x: u32,
        y: u32,
        width: u32,
        text: &str,
        colour: [u8; 3],
    ) -> Result<(), Error> {
        let output = self.output();
        x.checked_add(width)
            .filter(|end| *end <= output.width)
            .ok_or(Error::InvalidArgument)?;
        if y.checked_add(16).is_none_or(|end| end > output.height) {
            return Err(Error::InvalidArgument);
        }
        let line = self.physical(Rect(x, y, width, 16));
        let Some(Rect(cx, cy, cw, clip_height)) = self.clipped(line) else {
            return Ok(());
        };
        let Rect(mut left, top, line_width, line_height) = line;
        let (raster, glyph_height) = raster_for(line_height);
        let top = top + (line_height - glyph_height) / 2;
        let right = left + line_width;
        let pixel = self.encode_rgb(colour);
        for ch in text.chars() {
            let Some(glyph) = glyph(ch, raster) else {
                return Err(Error::InvalidArgument);
            };
            if left + glyph.width() as u32 > right {
                break;
            }
            for (dy, row) in glyph.rows().take(glyph_height as usize).enumerate() {
                for (dx, &alpha) in row.iter().enumerate() {
                    if alpha >= 128
                        && (cx..cx + cw).contains(&(left + dx as u32))
                        && (cy..cy + clip_height).contains(&(top + dy as u32))
                    {
                        self.write_pixel(left + dx as u32, top + dy as u32, &pixel);
                    }
                }
            }
            left += glyph.width() as u32;
        }
        self.flush_if_unclipped();
        Ok(())
    }

    #[cfg(target_os = "none")]
    /// Copy physical pixel rows `width` pixels wide to the logical point
    /// (`x`, `y`): window buffers and the wallpaper are drawn unscaled.
    pub fn present_at(&self, x: u32, y: u32, width: u32, frame: &[u8]) -> Result<(), Error> {
        let (x, y) = (scale::physical(x), scale::physical(y));
        let row = width as usize * 4;
        if row == 0
            || !frame.len().is_multiple_of(row)
            || x.checked_add(width)
                .is_none_or(|right| right > self.drawn().width)
            || y.checked_add((frame.len() / row) as u32)
                .is_none_or(|bottom| bottom > self.drawn().height)
        {
            return Err(Error::InvalidArgument);
        }
        self.write_rows_with_stride(x as usize, y as usize, row, frame);
        Ok(())
    }

    /// Draw a frame of premultiplied pixels, whose fourth byte is how much of what is composed below they cover.
    #[cfg(target_os = "none")]
    pub fn present_over(&self, x: u32, y: u32, width: u32, frame: &[u8]) -> Result<(), Error> {
        let (x, y) = (scale::physical(x), scale::physical(y));
        let height = (frame.len() as u32 / 4).checked_div(width).unwrap_or(0);
        let inside = |Rect(x, y, width, height): Rect| {
            let Output {
                width: w,
                height: h,
                ..
            } = self.drawn();
            x.checked_add(width).is_some_and(|right| right <= w)
                && y.checked_add(height).is_some_and(|bottom| bottom <= h)
        };
        if frame.len() != width as usize * height as usize * 4 || !inside(Rect(x, y, width, height))
        {
            return Err(Error::InvalidArgument);
        }
        let Some(Rect(left, top, columns, rows)) = self.clipped(Rect(x, y, width, height)) else {
            return Ok(());
        };
        let pixels = frame.as_chunks::<4>().0;
        for row in top..top + rows {
            let start = ((row - y) * width + (left - x)) as usize;
            for (column, &pixel) in (left..).zip(&pixels[start..start + columns as usize]) {
                let [blue, green, red, cover] = pixel;
                let over = match cover {
                    0 => continue,
                    255 => [red, green, blue],
                    _ => {
                        let below = self.decode_rgb(self.staged(column, row));
                        crate::rect::over([red, green, blue], cover, below)
                    }
                };
                self.write_pixel(column, row, &self.encode_rgb(over));
            }
        }
        self.flush_if_unclipped();
        Ok(())
    }

    #[cfg(target_os = "none")]
    /// Draw a frame of `width` x `height` pixels stretched over a logical rectangle: a window whose
    /// app has not drawn for the scale in use yet.
    pub fn present_stretched(
        &self,
        Rect(x, y, columns, rows): Rect,
        (width, height): (u32, u32),
        frame: &[u8],
    ) -> Result<(), Error> {
        let row = width as usize * 4;
        if row == 0 || height == 0 || frame.len() != row * height as usize {
            return Err(Error::InvalidArgument);
        }
        let area = Rect(
            scale::physical(x),
            scale::physical(y),
            scale::buffer(columns),
            scale::buffer(rows),
        );
        let Some(Rect(left, top, columns, rows)) = self
            .clipped(area)
            .and_then(|rect| rect.intersect(Rect(0, 0, self.drawn().width, self.drawn().height)))
        else {
            return Ok(());
        };
        // The frame's pixel under one of the screen's.
        let source = |at: u32, start: u32, long: u32, pixels: u32| {
            (u64::from(at - start) * u64::from(pixels) / u64::from(long)) as usize
        };
        let mut part = [0; 64 * 4];
        for y in top..top + rows {
            let line = &frame[source(y, area.1, area.3, height) * row..][..row];
            for x in (left..left + columns).step_by(64) {
                let count = (left + columns - x).min(64);
                let part = &mut part[..count as usize * 4];
                for (x, pixel) in (x..).zip(part.as_chunks_mut::<4>().0) {
                    pixel.copy_from_slice(&line[source(x, area.0, area.2, width) * 4..][..4]);
                }
                self.write_rows_with_stride(x as usize, y as usize, part.len(), part);
            }
        }
        Ok(())
    }

    /// Draw the foreground only, keeping the underlying panel intact.
    pub fn shape_icon(&self, x: u32, y: u32, shape: &[&[u8; 16]; 16], foreground: [u8; 3]) {
        let area = self.physical(Rect(x, y, 16, 16));
        let Some(Rect(left, top, width, height)) = self
            .clipped(area)
            .and_then(|rect| rect.intersect(Rect(0, 0, self.drawn().width, self.drawn().height)))
        else {
            return;
        };
        let on = self.encode_rgb(foreground);
        // Nearest-neighbour: each physical pixel shows the shape pixel under it.
        let source = |physical: u32, origin: u32, extent: u32| {
            (((physical - origin) * 16) / extent.max(1)).min(15) as usize
        };
        for row in top..top + height {
            for column in left..left + width {
                let set =
                    shape[source(row, area.1, area.3)][source(column, area.0, area.2)] == b'#';
                if set {
                    self.write_pixel(column, row, &on);
                }
            }
        }
    }

    pub fn start_icon(&self, x: u32, y: u32, color: [u8; 3]) {
        self.mask(
            x,
            y,
            color,
            include_bytes!(concat!(env!("OUT_DIR"), "/start.alpha")),
        );
    }

    /// An app's own icon, `size` wide and high.
    #[cfg(target_os = "none")]
    pub fn picture(&self, x: u32, y: u32, size: u32, picture: &crate::picture::Picture) {
        let area = self.physical(Rect(x, y, size, size));
        let Some(Rect(left, top, width, height)) = self
            .clipped(area)
            .and_then(|rect| rect.intersect(Rect(0, 0, self.drawn().width, self.drawn().height)))
        else {
            return;
        };
        for row in top..top + height {
            for column in left..left + width {
                let at = ((column - area.0) as usize, (row - area.1) as usize);
                let background = self.decode_rgb(self.staged(column, row));
                let rgb = crate::picture::over(picture, at, area.2 as usize, background);
                self.write_pixel(column, row, &self.encode_rgb(rgb));
            }
        }
    }

    pub fn mask(&self, x: u32, y: u32, color: [u8; 3], mask: &[u8; 12900]) {
        let area = self.physical(Rect(x, y, 20, 20));
        // Pick the smallest pre-rendered raster covering this fractional scale.
        let mut base = 0;
        let mut size = 80;
        for side in [20u32, 30, 40, 60] {
            if area.2.max(area.3) <= side {
                size = side;
                break;
            }
            base += side * side;
        }
        let Some(Rect(left, top, width, height)) = self
            .clipped(area)
            .and_then(|rect| rect.intersect(Rect(0, 0, self.drawn().width, self.drawn().height)))
        else {
            return;
        };
        for row in top..top + height {
            for column in left..left + width {
                let sy = ((row - area.1) * size / area.3.max(1)).min(size - 1);
                let sx = ((column - area.0) * size / area.2.max(1)).min(size - 1);
                let alpha = u16::from(mask[(base + sy * size + sx) as usize]);
                if alpha == 0 {
                    continue;
                }
                let background = self.decode_rgb(self.staged(column, row));
                let rgb = core::array::from_fn(|i| {
                    ((u16::from(color[i]) * alpha + u16::from(background[i]) * (255 - alpha) + 127)
                        / 255) as u8
                });
                self.write_pixel(column, row, &self.encode_rgb(rgb));
            }
        }
    }

    /// Blend smooth pixels over what is composed already.
    #[cfg(target_os = "none")]
    fn blend(&self, x: u32, y: u32, pixel: [u8; 4], alpha: u8) {
        if alpha == 255 {
            self.write_pixel(x, y, &pixel);
        } else {
            let mixed = self.mix(self.staged(x, y), pixel, alpha);
            self.write_pixel(x, y, &mixed);
        }
    }

    /// One of the shapes of `vector`, in a square of logical pixels. Only while composing or
    /// inside [`Self::on`].
    #[cfg(target_os = "none")]
    pub fn shape(&self, square: Rect, shape: &crate::vector::Outline, colour: [u8; 3]) {
        let area = self.physical(square);
        let Some(clip) = self.clipped(area).filter(|_| self.blends()) else {
            return;
        };
        let pixel = self.encode_rgb(colour);
        crate::vector::shape(shape, area, clip, |x, y, a| self.blend(x, y, pixel, a));
    }

    /// One line of a title bar's text in the middle of `room`'s height. Only while
    /// composing or inside [`Self::on`].
    #[cfg(target_os = "none")]
    pub fn title(&self, room: Rect, text: &str, colour: [u8; 3]) {
        let area = self.physical(room);
        let Some(clip) = self.clipped(area).filter(|_| self.blends()) else {
            return;
        };
        let pixel = self.encode_rgb(colour);
        let size = title_size();
        crate::vector::text(text, size, area, clip, |x, y, a| {
            self.blend(x, y, pixel, a);
        });
    }

    /// How many logical pixels [`title`](Self::title) needs for `text`.
    #[cfg(target_os = "none")]
    pub fn title_width(text: &str) -> u32 {
        scale::from_buffer(crate::vector::width(text, title_size()))
    }

    fn decode_rgb(&self, pixel: u32) -> [u8; 3] {
        self.channels.map(|(shift, bits)| {
            let mask = (1u32 << bits) - 1;
            ((((pixel >> shift) & mask) * 255 + mask / 2) / mask) as u8
        })
    }

    fn encode_rgb(&self, rgb: [u8; 3]) -> [u8; 4] {
        let mut encoded = 0u32;
        for (value, (shift, bits)) in rgb.into_iter().zip(self.channels) {
            let scaled = (u32::from(value) * ((1 << bits) - 1) + 127) / 255;
            encoded |= scaled << shift;
        }
        encoded.to_le_bytes()
    }

    pub fn present(&self, client: usize, snapshot: &[u8; BYTES]) -> Result<(), Error> {
        let (x, y) = self.window_origin(client)?;
        self.write_rows(x, y, snapshot);
        Ok(())
    }

    fn window_origin(&self, client: usize) -> Result<(usize, usize), Error> {
        let row = client / self.columns;
        if row >= self.rows {
            return Err(Error::InvalidArgument);
        }
        Ok((
            GAP + client % self.columns * (DAMAGE.width as usize + GAP),
            GAP + row * (DAMAGE.height as usize + GAP),
        ))
    }

    #[cfg(target_os = "none")]
    pub fn present_title(
        &self,
        client: usize,
        title: Option<&str>,
        scratch: &mut [u8; BYTES],
    ) -> Result<(), Error> {
        use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

        const HEIGHT: usize = 16;
        const _: () = assert!(HEIGHT <= GAP && HEIGHT * ROW <= BYTES);
        let (x, y) = self.window_origin(client)?;
        let pixels = &mut scratch[..HEIGHT * ROW];
        pixels.fill(0);
        if let Some(title) = title {
            // A dedicated compositor-owned text strip, outside client pixels.
            let colours = crate::theme::palette();
            let bg = bgrx(colours.surface_raised);
            let fg = bgrx(colours.text);
            for pixel in pixels.as_chunks_mut::<4>().0 {
                *pixel = bg;
            }
            let mut left = 4;
            for ch in title.chars() {
                let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16)
                    .or_else(|| get_raster('?', FontWeight::Regular, RasterHeight::Size16))
                    .expect("basic Latin includes the fallback glyph");
                if left + glyph.width() > DAMAGE.width as usize - 4 {
                    break;
                }
                for (dy, row) in glyph.rows().enumerate() {
                    for (dx, &alpha) in row.iter().enumerate() {
                        let offset = dy * ROW + (left + dx) * 4;
                        for channel in 0..3 {
                            pixels[offset + channel] = ((u16::from(bg[channel])
                                * u16::from(255 - alpha)
                                + u16::from(fg[channel]) * u16::from(alpha)
                                + 127)
                                / 255) as u8;
                        }
                    }
                }
                left += glyph.width();
            }
        }
        self.write_rows(x, y - HEIGHT, pixels);
        Ok(())
    }

    fn write_rows(&self, x: usize, y: usize, pixels: &[u8]) {
        self.write_rows_with_stride(x, y, ROW, pixels);
    }

    fn write_rows_with_stride(&self, x: usize, y: usize, stride: usize, pixels: &[u8]) {
        let Some(Rect(left, top, width, height)) = self.clipped(Rect(
            x as u32,
            y as u32,
            (stride / 4) as u32,
            (pixels.len() / stride) as u32,
        )) else {
            return;
        };
        let byte_start = (left as usize - x) * 4;
        let byte_end = byte_start + width as usize * 4;
        let direct = self.bytes_per_pixel == 4 && self.channels == [(16, 8), (8, 8), (0, 8)];
        let rows = pixels.chunks_exact(stride).skip(top as usize - y);
        for (row, source) in rows.take(height as usize).enumerate() {
            if direct && self.stages() {
                let destination = libtoren::window(COMPOSITE) as usize
                    + (top as usize + row) * self.staging_pitch.get()
                    + left as usize * 4;
                // SAFETY: Both buffers contain the entire clipped row and are disjoint.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        source[byte_start..byte_end].as_ptr(),
                        core::ptr::without_provenance_mut::<u8>(destination),
                        byte_end - byte_start,
                    );
                }
                continue;
            }
            for (column, pixel) in source[byte_start..byte_end]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
            {
                let x = left + column as u32;
                let y = top + row as u32;
                if direct {
                    self.write_pixel(x, y, pixel);
                } else {
                    self.write_pixel(x, y, &self.encode_rgb([pixel[2], pixel[1], pixel[0]]));
                }
            }
        }
        self.flush_if_unclipped();
    }

    fn flush() {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: Drain write-combining stores before reporting completion.
        unsafe {
            core::arch::x86_64::_mm_sfence()
        };
        #[cfg(target_arch = "aarch64")]
        // SAFETY: as above; a barrier changes nothing.
        unsafe {
            core::arch::asm!("dsb st", options(nostack, preserves_flags))
        };
    }
}

/// The bitmap size for a line `height` physical pixels high, and its height.
#[cfg(target_os = "none")]
fn raster_for(height: u32) -> (noto_sans_mono_bitmap::RasterHeight, u32) {
    use noto_sans_mono_bitmap::RasterHeight;
    match height {
        32.. => (RasterHeight::Size32, 32),
        24..32 => (RasterHeight::Size24, 24),
        20..24 => (RasterHeight::Size20, 20),
        _ => (RasterHeight::Size16, 16),
    }
}

#[cfg(target_os = "none")]
fn glyph(
    ch: char,
    raster: noto_sans_mono_bitmap::RasterHeight,
) -> Option<noto_sans_mono_bitmap::RasterizedChar> {
    use noto_sans_mono_bitmap::{FontWeight, get_raster};
    get_raster(ch, FontWeight::Regular, raster)
        .or_else(|| get_raster('?', FontWeight::Regular, raster))
}

/// Height of a title's letters, 15 logical pixels, in 1/256 physical ones.
#[cfg(target_os = "none")]
fn title_size() -> u32 {
    crate::vector::TITLE * u32::from(scale::percent()) / 100
}

/// The prompt pixels come from trusted compositor code, never from a client.
#[cfg(target_os = "none")]
pub fn draw_close_prompt(snapshot: &mut [u8; BYTES]) {
    use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

    let background = bgrx(TRUSTED.background);
    let foreground: [u8; 4] = bgrx(TRUSTED.accent);
    for pixel in snapshot.as_chunks_mut::<4>().0 {
        *pixel = background;
    }
    for (y, text) in [
        (8, "Not responding"),
        (30, "C: Close anyway"),
        (52, "W: Wait"),
    ] {
        let mut x = 8;
        for ch in text.chars() {
            let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16).unwrap();
            for (dy, line) in glyph.rows().enumerate() {
                for (dx, &alpha) in line.iter().enumerate() {
                    let offset = (y + dy) * ROW + (x + dx) * 4;
                    for channel in 0..3 {
                        snapshot[offset + channel] = ((u16::from(background[channel])
                            * u16::from(255 - alpha)
                            + u16::from(foreground[channel]) * u16::from(alpha)
                            + 127)
                            / 255) as u8;
                    }
                }
            }
            x += glyph.width();
        }
    }
}
