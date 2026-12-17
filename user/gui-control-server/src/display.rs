// SPDX-License-Identifier: MIT OR Apache-2.0

use core::cell::Cell;

use super::pixels::{BYTES, DAMAGE, MAPPING_END, ROW};
use super::rect::Rect;
use libtoren::{Error, Handle, display_info, mem_map_object, mem_unmap};
use toren_gui_proto::Output;

const ADDRESS: usize = 0x1200_0000;
const GAP: usize = 16;
const PAGE_BYTES: u64 = 4096;
// Exclusive virtual window [0x1200_0000, 0x2200_0000). The display
// object maps only the actual framebuffer pages into this window.
const DISPLAY_ARENA_BYTES: u64 = 256 << 20;
const MAX_DISPLAY_PAGES: u64 = DISPLAY_ARENA_BYTES / PAGE_BYTES;
const _: () = assert!(MAPPING_END <= ADDRESS as u64);

pub struct Display {
    output: Output,
    pitch: usize,
    bytes_per_pixel: usize,
    channels: [(u8, u8); 3],
    columns: usize,
    rows: usize,
    clip: Cell<Option<Rect>>,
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
        let pages = unsafe { mem_map_object(handle, ADDRESS as u64, true) }?;
        if pages < required || pages > MAX_DISPLAY_PAGES {
            let bytes = pages
                .checked_mul(PAGE_BYTES)
                .ok_or(Error::InvalidArgument)?;
            if bytes != 0 {
                // SAFETY: This is the extent just returned by the syscall.
                // No Display or reference to the mapping has been created.
                unsafe { mem_unmap(ADDRESS as u64, bytes) }?;
            }
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            output: Output {
                id: 1,
                x: 0,
                y: 0,
                width: width as u32,
                height: height as u32,
            },
            pitch,
            bytes_per_pixel,
            channels,
            columns,
            rows,
            clip: Cell::new(None),
        })
    }

    pub fn output(&self) -> Output {
        self.output
    }

    /// Paint the trusted view. The background and `contents` are drawn
    /// first and the cyan trust marker last, so the marker never appears
    /// above pixels that are not yet system-owned.
    pub fn present_secure_attention(
        &self,
        contents: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        // ADR-0016 background and cyan. Entire output is system-owned until
        // a real trusted view implements an explicit return to the desktop.
        let height = self.output.height as usize;
        self.secure_rows(8.min(height)..height, [0x10, 0x14, 0x1c]);
        let result = contents();
        self.secure_rows(0..8.min(height), [0x56, 0xc8, 0xe8]);
        Self::flush();
        result
    }

    fn secure_rows(&self, rows: core::ops::Range<usize>, rgb: [u8; 3]) {
        let color = self.encode_rgb(rgb);
        for row in rows {
            let start = ADDRESS + row * self.pitch;
            for x in 0..self.output.width as usize {
                let destination = start + x * self.bytes_per_pixel;
                for (offset, value) in color[..self.bytes_per_pixel].iter().enumerate() {
                    // SAFETY: Display::map checked pitch, width and mapped
                    // extent. This writes only visible pixel bytes.
                    unsafe {
                        core::ptr::without_provenance_mut::<u8>(destination + offset)
                            .write_volatile(*value)
                    };
                }
            }
        }
    }

    pub fn draw_clipped(
        &self,
        rect: Rect,
        draw: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        debug_assert!(self.clip.get().is_none());
        self.clip.set(Some(rect));
        let result = draw();
        self.clip.set(None);
        Self::flush();
        result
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
        self.fill_rect(0, y as u32, self.output.width, height as u32, rgb)
    }

    #[cfg(target_os = "none")]
    pub fn fill_rect(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        rgb: [u8; 3],
    ) -> Result<(), Error> {
        let right = x
            .checked_add(width)
            .filter(|end| *end <= self.output.width)
            .ok_or(Error::InvalidArgument)?;
        let bottom = y
            .checked_add(height)
            .filter(|end| *end <= self.output.height)
            .ok_or(Error::InvalidArgument)?;
        let Some(Rect(x, y, w, h)) = self.clipped(Rect(x, y, right - x, bottom - y)) else {
            return Ok(());
        };
        let pixel = self.encode_rgb(rgb);
        for row in y..y + h {
            for column in x..x + w {
                self.write_pixel(column, row, &pixel);
            }
        }
        self.flush_if_unclipped();
        Ok(())
    }

    fn write_pixel(&self, x: u32, y: u32, pixel: &[u8; 4]) {
        let address = ADDRESS + y as usize * self.pitch + x as usize * self.bytes_per_pixel;
        for (offset, &byte) in pixel[..self.bytes_per_pixel].iter().enumerate() {
            // SAFETY: Callers check that x and y are within the mapped output.
            unsafe {
                core::ptr::without_provenance_mut::<u8>(address + offset).write_volatile(byte)
            };
        }
    }

    #[cfg(target_os = "none")]
    pub fn desktop_text(&self, x: u32, y: u32, width: u32, text: &str) -> Result<(), Error> {
        use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};
        let right = x
            .checked_add(width)
            .filter(|end| *end <= self.output.width)
            .ok_or(Error::InvalidArgument)?;
        if y.checked_add(16).is_none_or(|end| end > self.output.height) {
            return Err(Error::InvalidArgument);
        }
        let Some(Rect(cx, cy, cw, clip_height)) = self.clipped(Rect(x, y, width, 16)) else {
            return Ok(());
        };
        let mut left = x;
        for ch in text.chars() {
            let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16)
                .or_else(|| get_raster('?', FontWeight::Regular, RasterHeight::Size16))
                .ok_or(Error::InvalidArgument)?;
            if left + glyph.width() as u32 > right {
                break;
            }
            for (dy, row) in glyph.rows().take(16).enumerate() {
                for (dx, &alpha) in row.iter().enumerate() {
                    if alpha >= 128
                        && (cx..cx + cw).contains(&(left + dx as u32))
                        && (cy..cy + clip_height).contains(&(y + dy as u32))
                    {
                        self.write_pixel(
                            left + dx as u32,
                            y + dy as u32,
                            &self.encode_rgb([0xc8, 0xcc, 0xd4]),
                        );
                    }
                }
            }
            left += glyph.width() as u32;
        }
        self.flush_if_unclipped();
        Ok(())
    }

    #[cfg(target_os = "none")]
    pub fn present_at(&self, x: u32, y: u32, width: u32, frame: &[u8]) -> Result<(), Error> {
        let row = width as usize * 4;
        if row == 0
            || !frame.len().is_multiple_of(row)
            || x.checked_add(width)
                .is_none_or(|right| right > self.output.width)
            || y.checked_add((frame.len() / row) as u32)
                .is_none_or(|bottom| bottom > self.output.height)
        {
            return Err(Error::InvalidArgument);
        }
        self.write_rows_with_stride(x as usize, y as usize, row, frame);
        Ok(())
    }

    #[cfg(target_os = "none")]
    pub fn present_panel_label(
        &self,
        y: usize,
        label: &str,
        background: [u8; 3],
        foreground: [u8; 3],
        scratch: &mut [u8; BYTES],
    ) -> Result<(), Error> {
        use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

        const HEIGHT: usize = 16;
        let x = (self.output.width as usize)
            .checked_sub(ROW / 4)
            .ok_or(Error::InvalidArgument)?;
        if y.checked_add(HEIGHT)
            .is_none_or(|end| end > self.output.height as usize)
        {
            return Err(Error::InvalidArgument);
        }
        let [red, green, blue] = background;
        let bg = [blue, green, red, 0];
        let pixels = &mut scratch[..HEIGHT * ROW];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            *pixel = bg;
        }
        let mut left = 4;
        for ch in label.chars() {
            let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16)
                .ok_or(Error::InvalidArgument)?;
            if left + glyph.width() > ROW / 4 {
                return Err(Error::InvalidArgument);
            }
            for (dy, scanline) in glyph.rows().take(HEIGHT).enumerate() {
                for (dx, &alpha) in scanline.iter().enumerate() {
                    let offset = dy * ROW + (left + dx) * 4;
                    for (channel, &front) in foreground.iter().rev().enumerate() {
                        pixels[offset + channel] = ((u16::from(bg[channel])
                            * u16::from(255 - alpha)
                            + u16::from(front) * u16::from(alpha)
                            + 127)
                            / 255) as u8;
                    }
                }
            }
            left += glyph.width();
        }
        self.write_rows(x, y, pixels);
        Ok(())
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
            const BG: [u8; 4] = [0x30, 0x24, 0x1c, 0];
            for pixel in pixels.as_chunks_mut::<4>().0 {
                *pixel = BG;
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
                            pixels[offset + channel] = ((u16::from(BG[channel])
                                * u16::from(255 - alpha)
                                + 235 * u16::from(alpha)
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
            let start = ADDRESS + (top as usize + row) * self.pitch;
            if direct && stride == ROW && width as usize * 4 == ROW {
                // SAFETY: The validated scanline segment lies within the output.
                unsafe {
                    core::ptr::without_provenance_mut::<[u8; ROW]>(start + x * 4)
                        .write_volatile(*source.first_chunk::<ROW>().unwrap())
                };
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
    }
}

/// The prompt pixels come from trusted compositor code, never from a client.
#[cfg(target_os = "none")]
pub fn draw_close_prompt(snapshot: &mut [u8; BYTES]) {
    use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};

    let background = [0x1c, 0x14, 0x10, 0];
    let foreground: [u8; 4] = [0xe8, 0xc8, 0x56, 0];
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
