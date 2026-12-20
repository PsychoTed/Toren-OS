// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drawing widgets into the window buffer: flat rectangles and text shaped
//! and rasterized by Cosmic Text with Swash; canvases rasterized by
//! tiny-skia (no tiny-skia type leaves this module).

use super::canvas::{Area, Mapping, Paint, Segment, Shape};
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

    /// Draw one line of `text` inside `rect`, vertically centred, at
    /// `opacity` (255 opaque).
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
                let alpha = ((u16::from(color.a()) * u16::from(opacity) + 127) / 255) as u8;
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
                255,
            );
        }
        // Ui::paint draws canvases with `canvas`.
        Widget::Canvas(_) => {}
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
            canvas.fill(face_rect, palette.color(face));
            if focused || pressed {
                canvas.border(face_rect, scaled(2, scale).max(2), palette.accent);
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
            canvas.fill(mark, palette.color(Role::Background));
            canvas.border(mark, scaled(2, scale).max(1), palette.color(ink));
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
            text.draw(
                canvas,
                label,
                content,
                metrics,
                placed.align,
                palette.color(ink),
                255,
            );
        }
        Widget::Button { selected, .. } => {
            let (face, ink) = match (placed.focusable(), pressed || *selected) {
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
                255,
            );
        }
    }
}

/// Paint a canvas: its shapes into a buffer of its own (so nothing draws
/// outside it), then the focus ring, then the buffer into the window.
/// `focus` is `None` without keyboard focus, `Some(None)` for the canvas
/// itself, `Some(Some(id))` for one of its regions.
#[allow(clippy::too_many_arguments)]
pub(crate) fn canvas<M>(
    scale: u32,
    window: &mut Canvas<'_>,
    text: &mut TextEngine,
    palette: &Palette,
    localizer: &toren_i18n::Localizer,
    placed: &Placed<M>,
    focus: Option<Option<u32>>,
) {
    let Widget::Canvas(canvas) = &placed.widget else {
        return;
    };
    let rect = scaled_rect(placed.rect, scale);
    // Painted straight into the window frame, clipped to the canvas, with
    // no buffer of its own (GUI-123: a maximized 4K canvas would need
    // another 33 MB). The rows the canvas covers are one stretch of the
    // frame, so tiny-skia draws into them, shifted right by the canvas's
    // left edge; a mask keeps its pixels inside the canvas when it does
    // not span the window.
    let (x0, y0, x1, y1) = window.rows(rect);
    if x0 == x1 || y0 == y1 {
        return;
    }
    let [r, g, b] = palette.background;
    window.fill(rect, [r, g, b]);
    let local = Rect {
        x: 0,
        y: 0,
        width: rect.width,
        height: rect.height,
    };
    let mapping = Mapping::new(canvas, local);
    let shift = rect.x as f32;
    let transform = tiny_skia::Transform::from_row(
        mapping.sx,
        0.0,
        0.0,
        mapping.sy,
        mapping.ox + shift,
        mapping.oy - (y0 as f32 - rect.y as f32),
    );
    let band_width = window.width;
    let band = Band {
        width: band_width as u32,
        height: (y1 - y0) as u32,
        mask: (x0 > 0 || x1 < band_width)
            .then(|| band_mask(band_width as u32, (y1 - y0) as u32, x0 as u32, x1 as u32))
            .flatten(),
    };
    let whole = Area {
        x: 0.0,
        y: 0.0,
        width: canvas.width,
        height: canvas.height,
    };
    let pixels = &mut window.pixels[y0 * band_width..y1 * band_width];
    if let Some(paint) = canvas.background {
        let shape = Shape::FillRect(whole, paint);
        draw_shape(pixels, &band, transform, palette, &shape);
    }
    // Text in canvas units: the smaller axis scale keeps letters upright
    // under `Fit::Stretch`.
    let text_scale = mapping.sx.min(mapping.sy);
    for shape in &canvas.shapes {
        if let Shape::Text(area, content, style) = shape {
            let [r, g, b, a] = style.paint.resolve(palette);
            let size = style.size * text_scale;
            // Too small to read, or NaN.
            if size.is_nan() || size < 1.0 {
                continue;
            }
            let content = content.resolve(localizer);
            let at = mapping.to_pixels(*area, local);
            text.draw(
                &mut window.clipped(rect),
                Rect {
                    x: at.x + rect.x,
                    y: at.y + rect.y,
                    ..at
                },
                &content,
                (size, size * 1.3),
                style.align,
                [r, g, b],
                a,
            );
        } else {
            let pixels = &mut window.pixels[y0 * band_width..y1 * band_width];
            draw_shape(pixels, &band, transform, palette, shape);
        }
    }
    if let Some(focus) = focus {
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

/// The window rows a canvas covers, as tiny-skia sees them.
struct Band {
    width: u32,
    height: u32,
    /// Coverage 255 inside the canvas's columns, 0 outside; none when the
    /// canvas spans the whole width.
    mask: Option<tiny_skia::Mask>,
}

fn band_mask(width: u32, height: u32, x0: u32, x1: u32) -> Option<tiny_skia::Mask> {
    let mut mask = tiny_skia::Mask::new(width, height)?;
    let rect = tiny_skia::Rect::from_ltrb(x0 as f32, 0.0, x1 as f32, height as f32)?;
    let path = tiny_skia::PathBuilder::from_rect(rect);
    mask.fill_path(
        &path,
        tiny_skia::FillRule::Winding,
        false,
        tiny_skia::Transform::identity(),
    );
    Some(mask)
}

/// Rasterize one shape (not text) into `pixels`, `local` large.
fn draw_shape(
    pixels: &mut [[u8; 4]],
    band: &Band,
    transform: tiny_skia::Transform,
    palette: &Palette,
    shape: &Shape,
) {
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
        Shape::Image(area, image) => {
            let data = &image.0;
            let (Some(source), true) = (
                tiny_skia::PixmapRef::from_bytes(&data.pixels, data.width, data.height),
                area.width > 0.0 && area.height > 0.0,
            ) else {
                return;
            };
            let placed = transform.pre_translate(area.x, area.y).pre_scale(
                area.width / data.width as f32,
                area.height / data.height as f32,
            );
            let quality = tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..tiny_skia::PixmapPaint::default()
            };
            pixmap.draw_pixmap(0, 0, source, &quality, placed, mask);
        }
        Shape::Text(..) => {}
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
