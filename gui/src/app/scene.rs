// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a frame draws, piece by piece, to repaint only where two frames
//! differ (GUI-133). A piece is a widget, a shape of a canvas, a focus ring
//! or a background. The pixels in a place follow from the pieces that cover
//! it and their order, so where both frames have the same ones in the same
//! order, nothing needs drawing.

use super::canvas::{Image, Mapping, Segment, Shape};
use super::layout::{Placed, Rect, Widget};
use super::menu::Open;
use super::paint::{LIST_PIECES, list_mark, scaled, scaled_rect};
use super::theme::Palette;
use super::view::Align;
use alloc::string::String;
use alloc::vec::Vec;
use toren_i18n::Localizer;

/// One piece of a frame, in the order they are drawn.
pub(crate) struct Piece {
    /// Everything that decides its pixels.
    key: Key,
    /// Buffer pixels it stays inside. `None` until it is drawn once: only
    /// drawing tells how far text reaches.
    pub bounds: Option<Rect>,
    /// The canvas's or the window's edge cuts it off at `bounds`.
    pub cut: bool,
    /// The resolved text of a canvas's text shape.
    pub text: String,
    /// Keeps the picture, so that the address in `key` stays its own.
    _image: Option<Image>,
}

/// A 64-bit fingerprint (FNV-1a over words, then mixed).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key(u64);

impl Key {
    fn new(kind: u32) -> Self {
        Self(0xcbf2_9ce4_8422_2325).word(kind)
    }

    fn word(self, word: u32) -> Self {
        let mixed = (self.0 ^ u64::from(word)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Self(mixed ^ (mixed >> 29))
    }

    fn floats(self, floats: &[f32]) -> Self {
        floats.iter().fold(self, |key, f| key.word(f.to_bits()))
    }

    fn rect(self, r: Rect) -> Self {
        self.word(r.x).word(r.y).word(r.width).word(r.height)
    }

    fn rgba(self, rgba: [u8; 4]) -> Self {
        self.word(u32::from_ne_bytes(rgba))
    }

    fn text(self, text: &str) -> Self {
        text.bytes()
            .fold(self, |key, byte| key.word(u32::from(byte)))
            .word(text.len() as u32)
    }

    fn align(self, align: Align) -> Self {
        self.word(match align {
            Align::Start => 0,
            Align::Center => 1,
            Align::End => 2,
        })
    }
}

impl Piece {
    fn new(key: Key, bounds: Option<Rect>) -> Self {
        Self {
            key,
            bounds,
            cut: false,
            text: String::new(),
            _image: None,
        }
    }

    /// Whether it may draw inside `clip`.
    pub fn touches(&self, clip: Rect) -> bool {
        self.bounds
            .is_none_or(|bounds| intersect(bounds, clip).is_some())
    }
}

/// What the painter draws besides the placed widgets themselves.
pub(crate) struct Look<'a> {
    pub scale: u32,
    pub palette: &'a Palette,
    pub localizer: &'a Localizer,
    /// The whole buffer.
    pub window: Rect,
    /// The window is the desktop itself.
    pub see_through: bool,
}

/// The window's background, the first piece of a frame.
pub(crate) fn background(look: &Look<'_>) -> Piece {
    let [r, g, b] = look.palette.background;
    let key = Key::new(0).rgba([r, g, b, 255]);
    Piece::new(key, Some(look.window))
}

/// A label, a button or a panel's face: one piece.
pub(crate) fn widget<M>(
    look: &Look<'_>,
    placed: &Placed<M>,
    text: &str,
    focused: bool,
    pressed: bool,
) -> Piece {
    let p = look.palette;
    let mut key = Key::new(1)
        .rect(placed.rect)
        .word(look.scale)
        .word(placed.padding)
        .align(placed.align)
        .word(u32::from(placed.truncate) | u32::from(placed.bold) << 1)
        .text(text);
    let (size, line) = placed.size.metrics();
    key = key.floats(&[size, line]);
    let state = match &placed.widget {
        Widget::Label { .. } => {
            let [r, g, b] = p.color(placed.color);
            key = key.rgba([r, g, b, 255]);
            0
        }
        Widget::Button {
            selected,
            checked,
            detail,
            ..
        } => {
            for [r, g, b] in [
                p.background,
                p.surface,
                p.surface_raised,
                p.text_bright,
                p.text_dim,
                p.accent,
                p.color(placed.color),
            ] {
                key = key.rgba([r, g, b, 255]);
            }
            1 | u32::from(*selected) << 1
                | u32::from(checked.is_some()) << 2
                | u32::from(*checked == Some(true)) << 3
                | u32::from(placed.focusable()) << 4
                | u32::from(focused) << 5
                | u32::from(pressed) << 6
                | u32::from(placed.flat) << 8
                | u32::from(*detail) << 10
        }
        Widget::Panel => {
            for [r, g, b] in [p.background, p.color(placed.color), p.text_dim] {
                key = key.rgba([r, g, b, 255]);
            }
            1 << 9
        }
        Widget::Canvas(_) | Widget::List(_) => 1 << 7,
    };
    Piece::new(key.word(state), None)
}

/// A list behind its rows, as `paint::list` draws it: its face with the
/// scroll bar, then the selected row's mark, or the focus ring when no
/// selected row is in view.
pub(crate) fn list<M>(look: &Look<'_>, placed: &Placed<M>, focused: bool) -> [Piece; LIST_PIECES] {
    let p = look.palette;
    let rgb = |key: Key, [r, g, b]: [u8; 3]| key.rgba([r, g, b, 255]);
    let rect = scaled_rect(placed.rect, look.scale);
    let handle = placed
        .list()
        .and_then(|list| list.view.handle(placed.rect))
        .map(|handle| scaled_rect(handle, look.scale))
        .unwrap_or_default();
    let face = rgb(rgb(Key::new(14), p.surface), p.text_dim)
        .rect(rect)
        .rect(handle)
        .word(u32::from(placed.flat));
    let row = list_mark(placed).map(|row| scaled_rect(row, look.scale));
    let place = row.or(focused.then_some(rect)).unwrap_or_default();
    let mark = rgb(rgb(Key::new(15), p.surface_raised), p.accent)
        .rect(place)
        .word(look.scale)
        .word(u32::from(row.is_some()) | u32::from(focused) << 1);
    [Piece::new(face, Some(rect)), Piece::new(mark, Some(place))]
}

/// The open menu: its face, then one piece for each line. All stay inside
/// known bounds, so opening and closing it repaints no more than it covers.
pub(crate) fn menu(look: &Look<'_>, menu: &Open, pieces: &mut Vec<Piece>) {
    let p = look.palette;
    let look_of = |kind| {
        let colours = [p.background, p.surface, p.text_bright, p.text_dim, p.accent];
        colours
            .iter()
            .fold(Key::new(kind).word(look.scale), |key, [r, g, b]| {
                key.rgba([*r, *g, *b, 255])
            })
    };
    let place = |rect| intersect(scaled_rect(rect, look.scale), look.window).unwrap_or_default();
    let face = place(menu.rect);
    pieces.push(Piece::new(look_of(16).rect(face), Some(face)));
    for (at, line) in menu.lines.iter().enumerate() {
        let rect = place(line.rect);
        let state = u32::from(line.enabled)
            | u32::from(line.separator) << 1
            | u32::from(menu.is_active(at)) << 2;
        let key = look_of(17)
            .rect(rect)
            .word(state)
            .text(&line.text)
            .text(&line.keys);
        pieces.push(Piece::new(key, Some(rect)));
    }
}

/// A canvas: its background, its shapes in order, then the focus ring.
/// `focus` as for `paint::canvas`.
pub(crate) fn canvas<M>(
    look: &Look<'_>,
    placed: &Placed<M>,
    focus: Option<Option<u32>>,
    pieces: &mut Vec<Piece>,
) {
    let Widget::Canvas(canvas) = &placed.widget else {
        return;
    };
    let rect = scaled_rect(placed.rect, look.scale);
    let local = Rect { x: 0, y: 0, ..rect };
    let map = Mapping::new(canvas, local);
    let at = |kind| {
        Key::new(kind)
            .rect(rect)
            .floats(&[map.sx, map.sy, map.ox, map.oy])
    };
    // Shapes never draw outside their canvas or the window.
    let visible = intersect(rect, look.window).unwrap_or_default();
    let place = |r: Rect| {
        let moved = Rect {
            x: r.x + rect.x,
            y: r.y + rect.y,
            ..r
        };
        intersect(moved, visible).unwrap_or_default()
    };
    let [r, g, b] = look.palette.background;
    let mut base = at(2)
        .rgba([r, g, b, 255])
        .floats(&[canvas.width, canvas.height]);
    if let Some(paint) = canvas.background {
        base = base.rgba(paint.resolve(look.palette));
    }
    pieces.push(Piece {
        cut: visible != rect,
        ..Piece::new(base, Some(visible))
    });
    for shape in &canvas.shapes {
        pieces.push(piece(look, shape, at, |hull| {
            let (bounds, cut) = pixels(hull, map, local);
            (place(bounds), cut || visible != rect)
        }));
    }
    // On the desktop itself only a part shows the focus: a ring around all of it says nothing.
    if let Some(focus) = focus.filter(|focus| focus.is_some() || !look.see_through) {
        let ring = match focus.and_then(|id| canvas.find(id)) {
            Some(region) => map.to_pixels(region.area, local),
            None => local,
        };
        let [r, g, b] = look.palette.accent;
        let key = at(13)
            .rect(ring)
            .word(scaled(2, look.scale))
            .rgba([r, g, b, 255]);
        pieces.push(Piece::new(key, Some(place(ring))));
    }
}

/// The corners of a shape's hull in canvas units, and how far its line
/// reaches beyond.
struct Hull {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    line: f32,
}

impl Hull {
    fn around(points: impl IntoIterator<Item = (f32, f32)>, line: f32) -> Self {
        let empty = Self {
            x0: f32::INFINITY,
            y0: f32::INFINITY,
            x1: f32::NEG_INFINITY,
            y1: f32::NEG_INFINITY,
            line,
        };
        points.into_iter().fold(empty, |h, (x, y)| Self {
            x0: h.x0.min(x),
            y0: h.y0.min(y),
            x1: h.x1.max(x),
            y1: h.y1.max(y),
            line,
        })
    }
}

/// Buffer pixels, relative to the canvas, that a shape stays inside, and
/// whether the canvas's edge cuts it. Two more on each side cover
/// antialiasing, and lines thinner than a pixel, which are drawn a pixel
/// wide.
fn pixels(hull: Hull, map: Mapping, local: Rect) -> (Rect, bool) {
    if hull.x0 > hull.x1 || hull.y0 > hull.y1 {
        return (Rect::default(), false); // no points
    }
    let low = |v: f32, line: f32| ((v - line) as i64).saturating_sub(2);
    let high = |v: f32, line: f32| ((v + line) as i64).saturating_add(3);
    let line = (hull.line * map.sx, hull.line * map.sy);
    let left = low(map.ox + hull.x0 * map.sx, line.0);
    let top = low(map.oy + hull.y0 * map.sy, line.1);
    let right = high(map.ox + hull.x1 * map.sx, line.0);
    let bottom = high(map.oy + hull.y1 * map.sy, line.1);
    let (width, height) = (i64::from(local.width), i64::from(local.height));
    let x = left.clamp(0, width) as u32;
    let y = top.clamp(0, height) as u32;
    let bounds = Rect {
        x,
        y,
        width: (right.clamp(0, width) as u32).saturating_sub(x),
        height: (bottom.clamp(0, height) as u32).saturating_sub(y),
    };
    (
        bounds,
        left < 0 || top < 0 || right > width || bottom > height,
    )
}

fn piece(
    look: &Look<'_>,
    shape: &Shape,
    at: impl Fn(u32) -> Key,
    place: impl Fn(Hull) -> (Rect, bool),
) -> Piece {
    let color = |paint: &super::canvas::Paint| paint.resolve(look.palette);
    let corners = |a: &super::canvas::Area| [(a.x, a.y), (a.x + a.width, a.y + a.height)];
    let floats = |a: &super::canvas::Area| [a.x, a.y, a.width, a.height];
    let round = |x: f32, y: f32, r: f32| [(x - r, y - r), (x + r, y + r)];
    let (key, hull) = match shape {
        Shape::FillRect(a, p) => (
            at(3).floats(&floats(a)).rgba(color(p)),
            Hull::around(corners(a), 0.0),
        ),
        Shape::StrokeRect(a, line, p) => (
            at(4).floats(&floats(a)).floats(&[*line]).rgba(color(p)),
            Hull::around(corners(a), line / 2.0),
        ),
        Shape::RoundedRect(a, radius, p) => (
            at(5).floats(&floats(a)).floats(&[*radius]).rgba(color(p)),
            Hull::around(corners(a), 0.0),
        ),
        Shape::Line(x1, y1, x2, y2, line, p) => (
            at(6).floats(&[*x1, *y1, *x2, *y2, *line]).rgba(color(p)),
            Hull::around([(*x1, *y1), (*x2, *y2)], line / 2.0),
        ),
        Shape::Circle(x, y, r, p) => (
            at(7).floats(&[*x, *y, *r]).rgba(color(p)),
            Hull::around(round(*x, *y, *r), 0.0),
        ),
        Shape::StrokeCircle(x, y, r, line, p) => (
            at(8).floats(&[*x, *y, *r, *line]).rgba(color(p)),
            Hull::around(round(*x, *y, *r), line / 2.0),
        ),
        Shape::FillPath(path, p) => (
            segments(at(9), &path.0).rgba(color(p)),
            Hull::around(points(&path.0), 0.0),
        ),
        Shape::StrokePath(path, line, p) => (
            segments(at(10), &path.0).floats(&[*line]).rgba(color(p)),
            Hull::around(points(&path.0), line / 2.0),
        ),
        Shape::Text(a, text, style) => {
            let text = text.resolve(look.localizer);
            let key = at(11)
                .floats(&floats(a))
                .floats(&[style.size])
                .align(style.align)
                .rgba(color(&style.paint))
                .text(&text);
            return Piece {
                text,
                ..Piece::new(key, None)
            };
        }
        Shape::Image(a, image) => {
            let address = alloc::sync::Arc::as_ptr(&image.0) as usize as u64;
            let key = at(12)
                .floats(&floats(a))
                .word(address as u32)
                .word((address >> 32) as u32);
            let (bounds, cut) = place(Hull::around(corners(a), 0.0));
            return Piece {
                cut,
                _image: Some(image.clone()),
                ..Piece::new(key, Some(bounds))
            };
        }
    };
    let (bounds, cut) = place(hull);
    Piece {
        cut,
        ..Piece::new(key, Some(bounds))
    }
}

fn segments(key: Key, segments: &[Segment]) -> Key {
    segments.iter().fold(key, |key, segment| match *segment {
        Segment::Move(x, y) => key.word(0).floats(&[x, y]),
        Segment::Line(x, y) => key.word(1).floats(&[x, y]),
        Segment::Quad(x1, y1, x, y) => key.word(2).floats(&[x1, y1, x, y]),
        Segment::Cubic(x1, y1, x2, y2, x, y) => key.word(3).floats(&[x1, y1, x2, y2, x, y]),
        Segment::Close => key.word(4),
    })
}

/// Every point of a path, control points too: curves stay inside them.
fn points(segments: &[Segment]) -> impl Iterator<Item = (f32, f32)> {
    segments.iter().flat_map(|segment| {
        match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => [Some((x, y)), None, None],
            Segment::Quad(x1, y1, x, y) => [Some((x1, y1)), Some((x, y)), None],
            Segment::Cubic(x1, y1, x2, y2, x, y) => [Some((x1, y1)), Some((x2, y2)), Some((x, y))],
            Segment::Close => [None; 3],
        }
        .into_iter()
        .flatten()
    })
}

pub(crate) fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let right = a.x.saturating_add(a.width).min(b.x.saturating_add(b.width));
    let bottom =
        a.y.saturating_add(a.height)
            .min(b.y.saturating_add(b.height));
    (x < right && y < bottom).then(|| Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// The rectangle around both; an empty one does not count.
pub(crate) fn union(a: Rect, b: Rect) -> Rect {
    if a.width == 0 || a.height == 0 {
        return b;
    }
    if b.width == 0 || b.height == 0 {
        return a;
    }
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// Pair the pieces two frames share, in an order both have; `new` takes
/// over the bounds of its partners. Returns what is left: true for each
/// piece of `old`, then of `new`, without a partner.
pub(crate) fn differ(old: &[Piece], new: &mut [Piece]) -> (Vec<bool>, Vec<bool>) {
    let sorted = |pieces: &[Piece]| {
        let mut keys: Vec<(Key, usize)> =
            pieces.iter().enumerate().map(|(i, p)| (p.key, i)).collect();
        keys.sort_unstable();
        keys
    };
    // The k-th of equal pieces in one frame goes with the k-th in the other.
    let (before, after) = (sorted(old), sorted(new));
    let (mut i, mut j) = (0, 0);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    while let (Some(&(a, at)), Some(&(b, to))) = (before.get(i), after.get(j)) {
        if a == b {
            pairs.push((to, at));
        }
        i += usize::from(a <= b);
        j += usize::from(b <= a);
    }
    pairs.sort_unstable();
    // The longest run of pairs that rises in both frames (patience
    // sorting): the others changed places.
    let mut ends: Vec<usize> = Vec::new();
    let mut previous: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (index, &(_, at)) in pairs.iter().enumerate() {
        let length = ends.partition_point(|&end| pairs[end].1 < at);
        previous.push(length.checked_sub(1).map(|last| ends[last]));
        if length == ends.len() {
            ends.push(index);
        } else {
            ends[length] = index;
        }
    }
    let mut gone = alloc::vec![true; old.len()];
    let mut fresh = alloc::vec![true; new.len()];
    let mut next = ends.last().copied();
    while let Some(index) = next {
        let (to, at) = pairs[index];
        new[to].bounds = old[at].bounds;
        gone[at] = false;
        fresh[to] = false;
        next = previous[index];
    }
    (gone, fresh)
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::*;

    fn frame(keys: &[u32]) -> Vec<Piece> {
        keys.iter()
            .map(|&k| Piece::new(Key::new(k), None))
            .collect()
    }

    fn left(old: &[u32], new: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let (gone, fresh) = differ(&frame(old), &mut frame(new));
        let pick = |keys: &[u32], flags: Vec<bool>| {
            keys.iter()
                .zip(flags)
                .filter_map(|(&k, flag)| flag.then_some(k))
                .collect()
        };
        (pick(old, gone), pick(new, fresh))
    }

    #[test]
    fn frames_differ_in_what_came_went_and_changed_places() {
        assert_eq!(left(&[1, 2, 3], &[1, 2, 3]), (vec![], vec![]));
        assert_eq!(left(&[1, 2, 3], &[1, 4, 3]), (vec![2], vec![4]));
        assert_eq!(left(&[], &[1]), (vec![], vec![1]));
        // A card picked up is drawn last: only it moved.
        assert_eq!(left(&[1, 2, 3, 4], &[1, 3, 4, 2]), (vec![2], vec![2]));
        assert_eq!(left(&[1, 3, 4, 2], &[1, 2, 3, 4]), (vec![2], vec![2]));
        // Equal pieces.
        assert_eq!(left(&[1, 1, 1], &[1, 1]), (vec![1], vec![]));
        assert_eq!(left(&[1, 2, 1], &[1, 1, 2]).0.len(), 1);
    }
}
