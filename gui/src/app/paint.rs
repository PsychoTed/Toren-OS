// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drawing widgets into the window buffer: flat rectangles and text shaped
//! and rasterized by Cosmic Text with Swash; canvases rasterized by
//! tiny-skia (no tiny-skia type leaves this module), pictures by `stretch`.

use super::canvas::{Area, Mapping, Paint, Segment, Shape};
use super::layout::{Placed, Rect, Widget, first_line};
use super::menu::Open;
use super::scene::{Piece, intersect, union};
use super::stretch;
use super::theme::{Palette, Role};
use super::view::{Align, TextSize};
use crate::Size;
use alloc::borrow::Cow;
use alloc::sync::Arc;
use alloc::vec::Vec;
use cosmic_text::{
    Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, FontSystem, Metrics, Shaping,
    SwashCache, Weight, Wrap, fontdb,
};

#[cfg(feature = "bundled-font")]
const BUNDLED: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf");
#[cfg(feature = "bundled-font")]
const BUNDLED_BOLD: &[u8] = include_bytes!("../../../assets/fonts/NotoSans-Bold.ttf");

pub(crate) struct Canvas<'a> {
    pixels: &'a mut [[u8; 4]],
    width: usize,
    height: usize,
    /// Drawing stays inside this rectangle (the whole buffer unless
    /// [`Canvas::clipped`] narrowed it): `(x0, y0, x1, y1)`.
    clip: (usize, usize, usize, usize),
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
            clip: (0, 0, size.width, height),
        }
    }

    /// The same buffer, with drawing kept inside `rect` (and the current
    /// clip).
    pub fn clipped(&mut self, rect: Rect) -> Canvas<'_> {
        let clip = self.rows(rect);
        Canvas {
            pixels: self.pixels,
            width: self.width,
            height: self.height,
            clip,
        }
    }

    /// Where drawing lands.
    pub fn clip(&self) -> Rect {
        let (x0, y0, x1, y1) = self.clip;
        Rect {
            x: x0 as u32,
            y: y0 as u32,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        }
    }

    fn rows(&self, rect: Rect) -> (usize, usize, usize, usize) {
        let (cx0, cy0, cx1, cy1) = self.clip;
        let x0 = (rect.x as usize).clamp(cx0, cx1);
        let y0 = (rect.y as usize).clamp(cy0, cy1);
        let x1 = (rect.x as usize)
            .saturating_add(rect.width as usize)
            .clamp(x0, cx1);
        let y1 = (rect.y as usize)
            .saturating_add(rect.height as usize)
            .clamp(y0, cy1);
        (x0, y0, x1, y1)
    }

    pub fn fill(&mut self, rect: Rect, [r, g, b]: [u8; 3]) {
        self.set(rect, [r, g, b, 255]);
    }

    /// Nothing but what is below the window shows in `rect`.
    pub fn clear(&mut self, rect: Rect) {
        self.set(rect, [0; 4]);
    }

    fn set(&mut self, rect: Rect, pixel: [u8; 4]) {
        let (x0, y0, x1, y1) = self.rows(rect);
        for y in y0..y1 {
            self.pixels[y * self.width + x0..y * self.width + x1].fill(pixel);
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

    /// A filled rectangle with round corners.
    pub fn round(&mut self, rect: Rect, radius: u32, rgb: [u8; 3]) {
        let radius = radius.min(rect.width / 2).min(rect.height / 2);
        let straight = rect.height - 2 * radius;
        self.fill(
            Rect {
                y: rect.y + radius,
                height: straight,
                ..rect
            },
            rgb,
        );
        for y in [rect.y, rect.y + radius + straight] {
            let ends = Rect {
                y,
                height: radius,
                ..rect
            };
            self.fill(
                Rect {
                    x: rect.x + radius,
                    width: rect.width - 2 * radius,
                    ..ends
                },
                rgb,
            );
            for x in [rect.x, rect.x + rect.width - radius] {
                let corner = Rect {
                    x,
                    width: radius,
                    ..ends
                };
                self.cover(corner, rgb, |x, y| coverage(rect, radius, x, y));
            }
        }
    }

    /// A `thickness`-pixel frame with round corners just inside `rect`.
    pub fn ring(&mut self, rect: Rect, radius: u32, thickness: u32, rgb: [u8; 3]) {
        let radius = radius.min(rect.width / 2).min(rect.height / 2);
        let t = thickness.min(rect.width / 2).min(rect.height / 2);
        let end = radius.max(t);
        let inner = Rect {
            x: rect.x + t,
            y: rect.y + t,
            width: rect.width - 2 * t,
            height: rect.height - 2 * t,
        };
        let hole = radius.saturating_sub(t);
        for y in [rect.y, (rect.y + rect.height).saturating_sub(end)] {
            let band = Rect {
                y,
                height: end,
                ..rect
            };
            self.cover(band, rgb, |x, y| {
                let inside = coverage(inner, hole, x, y);
                coverage(rect, radius, x, y).saturating_sub(inside)
            });
        }
        for x in [rect.x, rect.x + rect.width - t] {
            let side = Rect {
                x,
                y: rect.y + end,
                width: t,
                height: rect.height.saturating_sub(2 * end),
            };
            self.fill(side, rgb);
        }
    }

    fn cover(&mut self, rect: Rect, rgb: [u8; 3], alpha: impl Fn(u32, u32) -> u8) {
        let (x0, y0, x1, y1) = self.rows(rect);
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend(x as i32, y as i32, rgb, alpha(x as u32, y as u32));
            }
        }
    }

    /// Blend a coverage value of `rgb` over the (premultiplied) pixel at (x, y).
    fn blend(&mut self, x: i32, y: i32, rgb: [u8; 3], alpha: u8) {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return;
        };
        let (x0, y0, x1, y1) = self.clip;
        if !(x0..x1).contains(&x) || !(y0..y1).contains(&y) || alpha == 0 {
            return;
        }
        let pixel = &mut self.pixels[y * self.width + x];
        let a = u16::from(alpha);
        for channel in 0..3 {
            let under = u16::from(pixel[channel]);
            let over = u16::from(rgb[channel]);
            pixel[channel] = ((over * a + under * (255 - a) + 127) / 255) as u8;
        }
        pixel[3] = (a + (u16::from(pixel[3]) * (255 - a) + 127) / 255) as u8;
    }
}

/// How much of pixel (x, y) a rectangle with round corners covers, 0 to 255:
/// how many of 16 points in the pixel are inside.
fn coverage(rect: Rect, radius: u32, x: u32, y: u32) -> u8 {
    let outside = |at: u32, start: u32, length: u32| at < start || at >= start + length;
    if outside(x, rect.x, rect.width) || outside(y, rect.y, rect.height) {
        return 0;
    }
    // From the nearer edge, in eighths of a pixel.
    let depth = |at: u32, start: u32, length: u32| (at - start).min(start + length - 1 - at) * 8;
    let (dx, dy) = (depth(x, rect.x, rect.width), depth(y, rect.y, rect.height));
    let r = radius * 8;
    if dx >= r || dy >= r {
        return 255;
    }
    let mut inside = 0u32;
    for py in (1..8).step_by(2) {
        for px in (1..8).step_by(2) {
            let (ex, ey) = (r.saturating_sub(dx + px), r.saturating_sub(dy + py));
            inside += u32::from(ex * ex + ey * ey <= r * r);
        }
    }
    (inside * 255 / 16) as u8
}

/// The round corners of buttons and rows, and of menus, in logical pixels.
const ROUND: u32 = 6;
const MENU_ROUND: u32 = 8;

pub(crate) struct TextEngine {
    fonts: FontSystem,
    cache: SwashCache,
}

impl TextEngine {
    pub fn new(fonts: Vec<Cow<'static, [u8]>>) -> Self {
        let mut db = fontdb::Database::new();
        #[cfg(feature = "bundled-font")]
        if fonts.is_empty() {
            db.load_font_source(fontdb::Source::Binary(Arc::new(BUNDLED)));
            db.load_font_source(fontdb::Source::Binary(Arc::new(BUNDLED_BOLD)));
        }
        for font in fonts {
            // Read where it lies: a system font is one that every app shares.
            db.load_font_source(fontdb::Source::Binary(Arc::new(font)));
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

    /// How wide one line of `text` is, in whole pixels, with room for what
    /// rounding adds at another scale.
    pub fn width(&mut self, text: &str, metrics: (f32, f32), bold: bool) -> u32 {
        if text.is_empty() {
            return 0;
        }
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(metrics.0, metrics.1));
        buffer.set_wrap(Wrap::None);
        buffer.set_text(text, &attrs(bold), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let widest = buffer.layout_runs().map(|run| run.line_w);
        widest.fold(0.0, f32::max) as u32 + 3
    }

    /// Draw one line of `text` inside `rect`, vertically centred, at
    /// `opacity` (255 opaque). Returns the rectangle around its pixels,
    /// also those that the canvas's clip leaves out.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: Rect,
        text: &str,
        metrics: (f32, f32),
        align: Align,
        rgb: [u8; 3],
        opacity: u8,
        truncate: bool,
        bold: bool,
    ) -> Rect {
        // Edges, as left, top, right and bottom; negative ones never show.
        let mut ink = (i32::MAX, i32::MAX, 0, 0);
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(metrics.0, metrics.1));
        buffer.set_size(Some(rect.width as f32), Some(rect.height as f32));
        if truncate {
            buffer.set_wrap(Wrap::None);
            buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        }
        buffer.set_text(text, &attrs(bold), Shaping::Advanced, None);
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
                ink.0 = ink.0.min(x0 + x).max(0);
                ink.1 = ink.1.min(y0 + y).max(0);
                ink.2 = ink.2.max(x0 + x + w as i32);
                ink.3 = ink.3.max(y0 + y + h as i32);
                let alpha = ((u16::from(color.a()) * u16::from(opacity) + 127) / 255) as u8;
                for py in 0..h as i32 {
                    for px in 0..w as i32 {
                        canvas.blend(x0 + x + px, y0 + y + py, rgb, alpha);
                    }
                }
            },
        );
        Rect {
            x: ink.0 as u32,
            y: ink.1 as u32,
            width: ink.2.saturating_sub(ink.0).max(0) as u32,
            height: ink.3.saturating_sub(ink.1).max(0) as u32,
        }
    }
}

/// Of the system's one family. Without a bold font this gives the ordinary one.
fn attrs(bold: bool) -> Attrs<'static> {
    Attrs::new().weight(if bold { Weight::BOLD } else { Weight::NORMAL })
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
/// Returns the rectangle it stays inside.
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
) -> Rect {
    let inner = match &placed.widget {
        Widget::Button { detail: true, .. } => first_line(placed.rect, placed.padding, placed.size),
        _ => Rect {
            x: placed.rect.x + placed.padding,
            y: placed.rect.y,
            width: placed.rect.width.saturating_sub(placed.padding * 2),
            height: placed.rect.height,
        },
    };
    let inner = scaled_rect(inner, scale);
    let (size, line) = placed.size.metrics();
    let factor = scale as f32 / 100.0;
    let metrics = (size * factor, line * factor);
    let rect = scaled_rect(placed.rect, scale);
    // At least one physical pixel apart, more at higher scales.
    let gap = scaled(1, scale).max(1);
    let round = scaled(ROUND, scale);
    match &placed.widget {
        Widget::Label { .. } => text.draw(
            canvas,
            inner,
            content,
            metrics,
            placed.align,
            palette.color(placed.color),
            255,
            placed.truncate,
            placed.bold,
        ),
        Widget::Panel => {
            canvas.round(rect, round, palette.color(placed.color));
            // High Contrast has one colour for both: a line shows it there.
            if palette.surface == palette.background {
                canvas.ring(rect, round, gap, palette.text_dim);
            }
            rect
        }
        // Ui::draw uses `canvas` and `list` for these.
        Widget::Canvas(_) | Widget::List(_) => Rect::default(),
        Widget::Button {
            checked: Some(checked),
            ..
        } => {
            let (face, ink) = if placed.focusable() {
                (Role::SurfaceRaised, Role::TextBright)
            } else {
                (Role::Surface, Role::TextDim)
            };
            let face_rect = Rect {
                x: rect.x + gap,
                y: rect.y + gap,
                width: rect.width.saturating_sub(2 * gap),
                height: rect.height.saturating_sub(2 * gap),
            };
            canvas.round(face_rect, round, palette.color(face));
            if focused || pressed {
                canvas.ring(face_rect, round, scaled(2, scale).max(2), palette.accent);
            }
            // The box: a line high, at the start of the text, ticked by a
            // filled square in the accent (shape, not colour alone).
            let side = (metrics.1 + 0.5).max(1.0) as u32;
            let side = side.min(inner.height);
            let mark = Rect {
                x: inner.x,
                y: inner.y + (inner.height.saturating_sub(side)) / 2,
                width: side,
                height: side,
            };
            let corner = scaled(4, scale);
            canvas.round(mark, corner, palette.color(Role::Background));
            canvas.ring(mark, corner, scaled(2, scale).max(1), palette.color(ink));
            if *checked {
                let inset = side / 4;
                canvas.fill(
                    Rect {
                        x: mark.x + inset,
                        y: mark.y + inset,
                        width: side.saturating_sub(2 * inset),
                        height: side.saturating_sub(2 * inset),
                    },
                    palette.accent,
                );
            }
            let shift = side + scaled(8, scale);
            let label = Rect {
                x: inner.x + shift,
                width: inner.width.saturating_sub(shift),
                ..inner
            };
            let ink = text.draw(
                canvas,
                label,
                content,
                metrics,
                placed.align,
                palette.color(ink),
                255,
                placed.truncate,
                placed.bold,
            );
            union(face_rect, ink)
        }
        Widget::Button { selected, .. } => {
            let on = pressed || *selected;
            let (face, ink) = match (placed.focusable(), on, placed.flat) {
                (false, _, true) => (None, Role::TextDim),
                (false, _, false) => (Some(Role::Surface), Role::TextDim),
                (true, true, true) => (Some(Role::SurfaceRaised), Role::TextBright),
                (true, false, true) => (None, placed.color),
                (true, true, false) => (Some(Role::Accent), Role::Background),
                (true, false, false) => (Some(Role::SurfaceRaised), Role::TextBright),
            };
            // One pixel of the background between neighbouring buttons.
            let face_rect = Rect {
                x: rect.x + gap,
                y: rect.y + gap,
                width: rect.width.saturating_sub(2 * gap),
                height: rect.height.saturating_sub(2 * gap),
            };
            if let Some(face) = face {
                canvas.round(face_rect, round, palette.color(face));
            }
            if focused {
                canvas.ring(face_rect, round, scaled(2, scale).max(2), palette.accent);
            }
            let ink = text.draw(
                canvas,
                inner,
                content,
                metrics,
                placed.align,
                palette.color(ink),
                255,
                placed.truncate,
                placed.bold,
            );
            union(face_rect, ink)
        }
    }
}

/// Paint a canvas: its shapes into a buffer of its own (so nothing draws
/// outside it), then the focus ring, then the buffer into the window.
/// `focus` is `None` without keyboard focus, `Some(None)` for the canvas
/// itself, `Some(Some(id))` for one of its regions. `pieces` are the
/// canvas's own (`scene::canvas`): one that does not reach the window's clip
/// is left out, and one whose bounds are not known gets them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn canvas<M>(
    scale: u32,
    window: &mut Canvas<'_>,
    text: &mut TextEngine,
    palette: &Palette,
    placed: &Placed<M>,
    focus: Option<Option<u32>>,
    see_through: bool,
    pieces: &mut [Piece],
) {
    let Widget::Canvas(canvas) = &placed.widget else {
        return;
    };
    let rect = scaled_rect(placed.rect, scale);
    // Painted straight into the window frame, clipped to the canvas, with
    // no buffer of its own (GUI-123: a maximized 4K canvas would need
    // another 33 MB). The rows a shape covers are one stretch of the frame,
    // so tiny-skia draws into them; one that the clip cuts goes aside first.
    let clip = window.clip();
    let [r, g, b] = palette.background;
    // A picture in a list row, the title bar or a panel stands on that.
    if placed.row.is_none() && !placed.clear {
        window.fill(rect, [r, g, b]);
    }
    let local = Rect {
        x: 0,
        y: 0,
        width: rect.width,
        height: rect.height,
    };
    let mapping = Mapping::new(canvas, local);
    let mut scratch: Vec<[u8; 4]> = Vec::new();
    // Rasterizes one shape. A curve's edge depends a little on the rows it
    // is given, so a shape always gets all it covers (`bounds`), whatever
    // part of it the clip lets through: a repaint then matches the pixels
    // around it.
    let mut draw = |window: &mut Canvas<'_>, shape: &Shape, bounds: Rect, cut: bool| {
        let Some(part) = intersect(bounds, clip) else {
            return;
        };
        let transform = |x: u32, y: u32| {
            tiny_skia::Transform::from_row(
                mapping.sx,
                0.0,
                0.0,
                mapping.sy,
                mapping.ox + rect.x as f32 - x as f32,
                mapping.oy + rect.y as f32 - y as f32,
            )
        };
        let stride = window.width;
        let rows = |r: Rect| r.y as usize * stride..(r.y + r.height) as usize * stride;
        if part == bounds && !cut {
            let band = Band {
                width: stride as u32,
                height: part.height,
                mask: None,
            };
            let pixels = &mut window.pixels[rows(part)];
            draw_shape(pixels, &band, transform(0, part.y), palette, shape);
            return;
        }
        let straight = matches!(shape, Shape::FillRect(..) | Shape::Image(..));
        let area = if straight { part } else { bounds };
        let (width, height) = (area.width as usize, area.height as usize);
        if width * height <= MAX_SCRATCH {
            // Aside, then back what the clip lets through: a mask makes
            // tiny-skia several times slower.
            // What an earlier shape left outside `part` is not copied back.
            if scratch.len() < width * height {
                scratch.resize(width * height, [0; 4]);
            }
            let scratch = &mut scratch[..width * height];
            let left = (part.x - area.x) as usize;
            let top = (part.y - area.y) as usize;
            let columns = part.x as usize..(part.x + part.width) as usize;
            for (aside, row) in scratch
                .chunks_exact_mut(width)
                .skip(top)
                .zip(window.pixels[rows(part)].chunks_exact(stride))
            {
                aside[left..left + columns.len()].copy_from_slice(&row[columns.clone()]);
            }
            let band = Band {
                width: area.width,
                height: area.height,
                mask: None,
            };
            draw_shape(scratch, &band, transform(area.x, area.y), palette, shape);
            for (aside, row) in scratch
                .chunks_exact(width)
                .skip(top)
                .zip(window.pixels[rows(part)].chunks_exact_mut(stride))
            {
                row[columns.clone()].copy_from_slice(&aside[left..left + columns.len()]);
            }
            return;
        }
        let Some(mut mask) = tiny_skia::Mask::new(stride as u32, area.height) else {
            return;
        };
        for y in part.y - area.y..part.y - area.y + part.height {
            let row = y as usize * stride;
            mask.data_mut()[row + part.x as usize..row + (part.x + part.width) as usize].fill(255);
        }
        let band = Band {
            width: stride as u32,
            height: area.height,
            mask: Some(mask),
        };
        let pixels = &mut window.pixels[rows(area)];
        draw_shape(pixels, &band, transform(0, area.y), palette, shape);
    };
    let whole = Area {
        x: 0.0,
        y: 0.0,
        width: canvas.width,
        height: canvas.height,
    };
    if let (Some(paint), Some(base)) = (canvas.background, pieces.first())
        && let Some(bounds) = base.bounds
    {
        draw(window, &Shape::FillRect(whole, paint), bounds, base.cut);
    }
    // Text in canvas units: the smaller axis scale keeps letters upright
    // under `Fit::Stretch`.
    let text_scale = mapping.sx.min(mapping.sy);
    // The first piece is the background, a last one the focus ring.
    for (shape, piece) in canvas.shapes.iter().zip(pieces.iter_mut().skip(1)) {
        if !piece.touches(clip) {
            continue;
        }
        if let Shape::Text(area, _, style) = shape {
            let [r, g, b, a] = style.paint.resolve(palette);
            let size = style.size * text_scale;
            // Too small to read, or NaN.
            if size.is_nan() || size < 1.0 {
                piece.bounds = Some(Rect::default());
                continue;
            }
            let at = mapping.to_pixels(*area, local);
            let ink = text.draw(
                &mut window.clipped(rect),
                Rect {
                    x: at.x + rect.x,
                    y: at.y + rect.y,
                    ..at
                },
                &piece.text,
                (size, size * 1.3),
                style.align,
                [r, g, b],
                a,
                false,
                false,
            );
            piece.bounds = Some(intersect(ink, rect).unwrap_or_default());
        } else if let Some(bounds) = piece.bounds {
            draw(window, shape, bounds, piece.cut);
        }
    }
    // On the desktop itself only a part shows the focus: a ring around all of it says nothing.
    if let Some(focus) = focus.filter(|focus| focus.is_some() || !see_through) {
        let ring = match focus.and_then(|id| canvas.find(id)) {
            Some(region) => mapping.to_pixels(region.area, local),
            None => local,
        };
        let thickness = scaled(2, scale).max(2);
        let ring = Rect {
            x: ring.x + rect.x,
            y: ring.y + rect.y,
            ..ring
        };
        window.clipped(rect).border(ring, thickness, palette.accent);
    }
}

/// Paint a list behind its rows: its face and scroll bar, then the mark of
/// the selected row or the focus. `pieces` are its own (`scene::list`), and
/// decide where each of them is.
pub(crate) fn list<M>(
    scale: u32,
    window: &mut Canvas<'_>,
    palette: &Palette,
    placed: &Placed<M>,
    focused: bool,
    pieces: &[Piece; LIST_PIECES],
) {
    let Some(list) = placed.list() else {
        return;
    };
    let [face, mark] = pieces;
    let round = scaled(ROUND, scale);
    if let (Some(rect), false) = (face.bounds, placed.flat) {
        window.round(rect, round, palette.surface);
    }
    if let Some(handle) = list.view.handle(placed.rect) {
        window.round(scaled_rect(handle, scale), round, palette.text_dim);
    }
    let Some(rect) = mark.bounds else {
        return;
    };
    let line = scaled(2, scale).max(2);
    if list_mark(placed).is_some() {
        window.round(rect, round, palette.surface_raised);
        // A bar at the start of the row too, not colour alone.
        let bar = Rect {
            y: rect.y + rect.height / 4,
            width: scaled(3, scale).max(2).min(rect.width),
            height: rect.height - 2 * (rect.height / 4),
            ..rect
        };
        window.round(bar, round, palette.accent);
    }
    if focused {
        window.ring(rect, round, line, palette.accent);
    }
}

/// Paint the open menu above everything else: its face, then its lines.
/// `pieces` are its own (`scene::menu`), and decide where each of them is.
pub(crate) fn menu(
    scale: u32,
    window: &mut Canvas<'_>,
    text: &mut TextEngine,
    palette: &Palette,
    menu: &Open,
    pieces: &[Piece],
) {
    let Some((face, lines)) = pieces.split_first() else {
        return;
    };
    let clip = window.clip();
    if let Some(rect) = face.bounds {
        let round = scaled(MENU_ROUND, scale);
        window.round(rect, round, palette.surface);
        window.ring(rect, round, scaled(1, scale).max(1), palette.text_dim);
    }
    let (size, line_height) = TextSize::Body.metrics();
    let factor = scale as f32 / 100.0;
    let metrics = (size * factor, line_height * factor);
    for (at, (line, piece)) in menu.lines.iter().zip(lines).enumerate() {
        let (Some(rect), true) = (piece.bounds, piece.touches(clip)) else {
            continue;
        };
        if line.separator {
            let thick = scaled(1, scale).max(1);
            let middle = Rect {
                y: rect.y + rect.height / 2,
                height: thick,
                ..rect
            };
            window.fill(middle, palette.text_dim);
            continue;
        }
        let (ink, keys) = match (line.enabled, menu.is_active(at)) {
            (false, _) => (palette.text_dim, palette.text_dim),
            (true, true) => (palette.background, palette.background),
            (true, false) => (palette.text_bright, palette.text_dim),
        };
        if menu.is_active(at) {
            window.round(rect, scaled(ROUND, scale), palette.accent);
        }
        let inner = scaled_rect(line.inner(), scale);
        let mut window = window.clipped(rect);
        for (words, align, ink) in [
            (&line.text, Align::Start, ink),
            (&line.keys, Align::End, keys),
        ] {
            text.draw(
                &mut window,
                inner,
                words,
                metrics,
                align,
                ink,
                255,
                true,
                false,
            );
        }
    }
}

/// How many pieces [`list`] draws.
pub(crate) const LIST_PIECES: usize = 2;

/// The selected row of a list, if it is in view. Logical pixels.
pub(crate) fn list_mark<M>(placed: &Placed<M>) -> Option<Rect> {
    let list = placed.list()?;
    list.view.row_rect(placed.rect, list.state.selected?)
}

/// The most pixels a shape is drawn aside with (8 MB): larger ones that the
/// clip cuts take a mask, one byte a pixel.
const MAX_SCRATCH: usize = 2 << 20;

/// The rows a shape is drawn into, as tiny-skia sees them.
struct Band {
    width: u32,
    height: u32,
    /// 255 where the shape may draw, 0 elsewhere; none when it stays inside
    /// the clip by itself.
    mask: Option<tiny_skia::Mask>,
}

/// Rasterize one shape (not text) into `pixels`, `local` large.
fn draw_shape(
    pixels: &mut [[u8; 4]],
    band: &Band,
    transform: tiny_skia::Transform,
    palette: &Palette,
    shape: &Shape,
) {
    if let Shape::Image(area, image) = shape {
        let place = stretch::Place {
            x: transform.tx + area.x * transform.sx,
            y: transform.ty + area.y * transform.sy,
            width: area.width * transform.sx,
            height: area.height * transform.sy,
        };
        let mask = band.mask.as_ref().map(tiny_skia::Mask::data);
        stretch::draw(pixels, band.width as usize, mask, &image.0, &place);
        return;
    }
    let Some(mut pixmap) =
        tiny_skia::PixmapMut::from_bytes(pixels.as_flattened_mut(), band.width, band.height)
    else {
        return;
    };
    let mask = band.mask.as_ref();
    let paint = |p: &Paint| {
        let [r, g, b, a] = p.resolve(palette);
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(r, g, b, a);
        paint.anti_alias = true;
        paint
    };
    let stroke = |width: f32| tiny_skia::Stroke {
        width,
        line_join: tiny_skia::LineJoin::Round,
        ..tiny_skia::Stroke::default()
    };
    let rect = |a: &Area| tiny_skia::Rect::from_xywh(a.x, a.y, a.width, a.height);
    match shape {
        Shape::FillRect(area, p) => {
            if let Some(r) = rect(area) {
                pixmap.fill_rect(r, &paint(p), transform, mask);
            }
        }
        Shape::StrokeRect(area, line, p) => {
            if let Some(r) = rect(area) {
                let path = tiny_skia::PathBuilder::from_rect(r);
                pixmap.stroke_path(&path, &paint(p), &stroke(*line), transform, mask);
            }
        }
        Shape::RoundedRect(area, radius, p) => {
            if let Some(path) = rounded(area, *radius) {
                let rule = tiny_skia::FillRule::Winding;
                pixmap.fill_path(&path, &paint(p), rule, transform, mask);
            }
        }
        Shape::Line(x1, y1, x2, y2, width, p) => {
            let mut builder = tiny_skia::PathBuilder::new();
            builder.move_to(*x1, *y1);
            builder.line_to(*x2, *y2);
            if let Some(path) = builder.finish() {
                pixmap.stroke_path(&path, &paint(p), &stroke(*width), transform, mask);
            }
        }
        Shape::Circle(cx, cy, radius, p) => {
            if let Some(path) = tiny_skia::PathBuilder::from_circle(*cx, *cy, *radius) {
                let rule = tiny_skia::FillRule::Winding;
                pixmap.fill_path(&path, &paint(p), rule, transform, mask);
            }
        }
        Shape::StrokeCircle(cx, cy, radius, line, p) => {
            if let Some(path) = tiny_skia::PathBuilder::from_circle(*cx, *cy, *radius) {
                pixmap.stroke_path(&path, &paint(p), &stroke(*line), transform, mask);
            }
        }
        Shape::FillPath(segments, p) => {
            if let Some(path) = build(&segments.0) {
                let rule = tiny_skia::FillRule::Winding;
                pixmap.fill_path(&path, &paint(p), rule, transform, mask);
            }
        }
        Shape::StrokePath(segments, line, p) => {
            if let Some(path) = build(&segments.0) {
                pixmap.stroke_path(&path, &paint(p), &stroke(*line), transform, mask);
            }
        }
        Shape::Image(..) | Shape::Text(..) => {}
    }
}

fn build(segments: &[Segment]) -> Option<tiny_skia::Path> {
    let mut builder = tiny_skia::PathBuilder::new();
    for segment in segments {
        match *segment {
            Segment::Move(x, y) => builder.move_to(x, y),
            Segment::Line(x, y) => builder.line_to(x, y),
            Segment::Quad(x1, y1, x, y) => builder.quad_to(x1, y1, x, y),
            Segment::Cubic(x1, y1, x2, y2, x, y) => builder.cubic_to(x1, y1, x2, y2, x, y),
            Segment::Close => builder.close(),
        }
    }
    builder.finish()
}

/// A rectangle with corners rounded by quarter circles (cubic curves).
fn rounded(area: &Area, radius: f32) -> Option<tiny_skia::Path> {
    let r = radius.max(0.0).min(area.width / 2.0).min(area.height / 2.0);
    // The control point distance that makes a cubic close to a quarter circle.
    let k = r * 0.552_284_7;
    let (x0, y0) = (area.x, area.y);
    let (x1, y1) = (area.x + area.width, area.y + area.height);
    let mut b = tiny_skia::PathBuilder::new();
    b.move_to(x0 + r, y0);
    b.line_to(x1 - r, y0);
    b.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    b.line_to(x1, y1 - r);
    b.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    b.line_to(x0 + r, y1);
    b.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    b.line_to(x0, y0 + r);
    b.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    b.close();
    b.finish()
}
