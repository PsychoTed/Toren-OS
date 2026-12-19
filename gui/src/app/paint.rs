// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drawing widgets into the window buffer: flat rectangles and text shaped
//! and rasterized by Cosmic Text with Swash.

use super::layout::{Placed, Rect, Widget};
use super::theme::{Palette, Role};
use super::view::Align;
use crate::Size;
use alloc::vec::Vec;
use cosmic_text::{Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, fontdb};

#[cfg(feature = "bundled-font")]
const BUNDLED: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");

pub(crate) struct Canvas<'a> {
    pixels: &'a mut [[u8; 4]],
    width: usize,
    height: usize,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [[u8; 4]], size: Size) -> Self {
        // Never index past the buffer, whatever size the caller claims.
        let height = pixels
            .len()
            .checked_div(size.width)
            .map_or(0, |rows| size.height.min(rows));
        Self {
            pixels,
            width: size.width,
            height,
        }
    }

    fn rows(&self, rect: Rect) -> (usize, usize, usize, usize) {
        let x0 = (rect.x as usize).min(self.width);
        let y0 = (rect.y as usize).min(self.height);
        let x1 = (rect.x as usize)
            .saturating_add(rect.width as usize)
            .min(self.width);
        let y1 = (rect.y as usize)
            .saturating_add(rect.height as usize)
            .min(self.height);
        (x0, y0, x1, y1)
    }

    pub fn fill(&mut self, rect: Rect, rgb: [u8; 3]) {
        let (x0, y0, x1, y1) = self.rows(rect);
        for y in y0..y1 {
            self.pixels[y * self.width + x0..y * self.width + x1]
                .fill([rgb[0], rgb[1], rgb[2], 255]);
        }
    }

    /// A `thickness`-pixel frame just inside `rect`.
    pub fn border(&mut self, rect: Rect, thickness: u32, rgb: [u8; 3]) {
        let t = thickness.min(rect.width / 2).min(rect.height / 2);
        for edge in [
            Rect { height: t, ..rect },
            Rect {
                y: rect.y + rect.height - t,
                height: t,
                ..rect
            },
            Rect { width: t, ..rect },
            Rect {
                x: rect.x + rect.width - t,
                width: t,
                ..rect
            },
        ] {
            self.fill(edge, rgb);
        }
    }

    /// Blend a coverage value of `rgb` over the opaque pixel at (x, y).
    fn blend(&mut self, x: i32, y: i32, rgb: [u8; 3], alpha: u8) {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        if x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        let pixel = &mut self.pixels[y * self.width + x];
        let a = u16::from(alpha);
        for channel in 0..3 {
            let under = u16::from(pixel[channel]);
            let over = u16::from(rgb[channel]);
            pixel[channel] = ((over * a + under * (255 - a) + 127) / 255) as u8;
        }
        pixel[3] = 255;
    }
}

pub(crate) struct TextEngine {
    fonts: FontSystem,
    cache: SwashCache,
}

impl TextEngine {
    pub fn new(fonts: Vec<Vec<u8>>) -> Self {
        let mut db = fontdb::Database::new();
        #[cfg(feature = "bundled-font")]
        if fonts.is_empty() {
            db.load_font_data(Vec::from(BUNDLED));
        }
        for font in fonts {
            db.load_font_data(font);
        }
        let family = db
            .faces()
            .next()
            .and_then(|f| f.families.first())
            .map(|f| f.0.clone());
        if let Some(family) = family {
            db.set_sans_serif_family(family);
        }
        Self {
            fonts: FontSystem::new_with_locale_and_db("en-US".into(), db),
            cache: SwashCache::new(),
        }
    }

    /// Draw one line of `text` inside `rect`, vertically centred.
    fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: Rect,
        text: &str,
        metrics: (f32, f32),
        align: Align,
        rgb: [u8; 3],
    ) {
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(metrics.0, metrics.1));
        buffer.set_size(Some(rect.width as f32), Some(rect.height as f32));
        buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let (mut width, mut lines) = (0.0f32, 0u32);
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            lines += 1;
        }
        let free = (rect.width as f32 - width).max(0.0);
        let dx = match align {
            Align::Start => 0.0,
            Align::Center => free / 2.0,
            Align::End => free,
        } as i32;
        let used = lines as f32 * metrics.1;
        let dy = ((rect.height as f32 - used) / 2.0).max(0.0) as i32;
        let (x0, y0) = (rect.x as i32 + dx, rect.y as i32 + dy);
        buffer.draw(
            &mut self.fonts,
            &mut self.cache,
            Color::rgb(rgb[0], rgb[1], rgb[2]),
            |x, y, w, h, color| {
                let alpha = color.a();
                for py in 0..h as i32 {
                    for px in 0..w as i32 {
                        canvas.blend(x0 + x + px, y0 + y + py, rgb, alpha);
                    }
                }
            },
        );
    }
}

/// A logical length or edge in physical pixels at `scale` percent.
pub(crate) fn scaled(length: u32, scale: u32) -> u32 {
    (u64::from(length) * u64::from(scale) / 100).min(u64::from(u32::MAX)) as u32
}

/// A logical rectangle in physical pixels: both edges are scaled, so
/// neighbouring widgets keep meeting without gaps.
pub(crate) fn scaled_rect(rect: Rect, scale: u32) -> Rect {
    let (x, y) = (scaled(rect.x, scale), scaled(rect.y, scale));
    Rect {
        x,
        y,
        width: scaled(rect.x.saturating_add(rect.width), scale) - x,
        height: scaled(rect.y.saturating_add(rect.height), scale) - y,
    }
}

/// Paint one placed widget; `placed` is logical, the canvas physical.
#[allow(clippy::too_many_arguments)]
pub(crate) fn widget<M>(
    scale: u32,
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    palette: &Palette,
    placed: &Placed<M>,
    content: &str,
    focused: bool,
    pressed: bool,
) {
    let inner = scaled_rect(
        Rect {
            x: placed.rect.x + placed.padding,
            y: placed.rect.y,
            width: placed.rect.width.saturating_sub(placed.padding * 2),
            height: placed.rect.height,
        },
        scale,
    );
    let (size, line) = placed.size.metrics();
    let factor = scale as f32 / 100.0;
    let metrics = (size * factor, line * factor);
    let rect = scaled_rect(placed.rect, scale);
    // At least one physical pixel apart, more at higher scales.
    let gap = scaled(1, scale).max(1);
    match &placed.widget {
        Widget::Label { .. } => {
            text.draw(
                canvas,
                inner,
                content,
                metrics,
                placed.align,
                palette.color(placed.color),
            );
        }
        Widget::Button { on_press } => {
            let (face, ink) = match (on_press.is_some(), pressed) {
                (false, _) => (Role::Surface, Role::TextDim),
                (true, true) => (Role::Accent, Role::Background),
                (true, false) => (Role::SurfaceRaised, Role::TextBright),
            };
            // One pixel of the background between neighbouring buttons.
            let face_rect = Rect {
                x: rect.x + gap,
                y: rect.y + gap,
                width: rect.width.saturating_sub(2 * gap),
                height: rect.height.saturating_sub(2 * gap),
            };
            canvas.fill(face_rect, palette.color(face));
            if focused {
                canvas.border(face_rect, scaled(2, scale).max(2), palette.accent);
            }
            text.draw(
                canvas,
                inner,
                content,
                metrics,
                placed.align,
                palette.color(ink),
            );
        }
    }
}
