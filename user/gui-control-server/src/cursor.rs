// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pointer's shapes. Only the compositor draws them, above everything
//! else: no app and no theme can replace a shape (ADR-0043).
//!
//! A shape is an outline polygon with a smaller core polygon on top, scaled
//! straight to physical pixels so its edges stay sharp at every scale.
use crate::rect::Rect;
use toren_gui_proto::PointerShape;

/// Vertices in sixteenths of a logical pixel from the hot spot.
type Polygon = [(i32, i32)];

const UNIT: i32 = 16;
/// Sample rows in each pixel row. Coverage along a row is exact.
const SAMPLES: i32 = 8;
/// More crossings than any row through a shape below has.
const CROSSINGS: usize = 10;

// The core's tip, not the outline's, lies in the pixel that a click hits.
const ARROW_EDGE: [(i32, i32); 7] = [
    (-16, -46),
    (-16, 250),
    (52, 184),
    (96, 290),
    (158, 264),
    (115, 165),
    (195, 165),
];
const ARROW_CORE: [(i32, i32); 7] = [
    (0, -4),
    (0, 209),
    (56, 154),
    (103, 267),
    (133, 254),
    (86, 148),
    (151, 148),
];
// Centred on the middle of the pixel that a click hits.
const RESIZE_EDGE: [(i32, i32); 10] = [
    (-176, 0),
    (-80, -96),
    (-80, -36),
    (80, -36),
    (80, -96),
    (176, 0),
    (80, 96),
    (80, 36),
    (-80, 36),
    (-80, 96),
];
// A beam with a serif at both ends, as wide as a pixel, centred like the arrows above.
const TEXT_EDGE: [(i32, i32); 12] = [
    (-72, -136),
    (72, -136),
    (72, -88),
    (24, -88),
    (24, 88),
    (72, 88),
    (72, 136),
    (-72, 136),
    (-72, 88),
    (-24, 88),
    (-24, -88),
    (-72, -88),
];
const TEXT_CORE: [(i32, i32); 12] = [
    (-56, -120),
    (56, -120),
    (56, -104),
    (8, -104),
    (8, 104),
    (56, 104),
    (56, 120),
    (-56, 120),
    (-56, 104),
    (-8, 104),
    (-8, -104),
    (-56, -104),
];
// A hand with one finger up; the finger's tip is the pixel that a click hits.
const HAND_EDGE: [(i32, i32); 16] = [
    (-16, -24),
    (32, -24),
    (52, -4),
    (52, 88),
    (150, 104),
    (176, 130),
    (176, 200),
    (152, 264),
    (152, 312),
    (-4, 312),
    (-4, 272),
    (-84, 176),
    (-84, 140),
    (-52, 128),
    (-36, 136),
    (-36, -4),
];
const HAND_CORE: [(i32, i32); 16] = [
    (-9, -8),
    (25, -8),
    (36, 3),
    (36, 102),
    (143, 119),
    (160, 136),
    (160, 197),
    (136, 261),
    (136, 296),
    (12, 296),
    (12, 266),
    (-68, 171),
    (-68, 151),
    (-55, 146),
    (-20, 164),
    (-20, 3),
];
const RESIZE_CORE: [(i32, i32); 10] = [
    (-151, 0),
    (-98, -54),
    (-98, -18),
    (98, -18),
    (98, -54),
    (151, 0),
    (98, 54),
    (98, 18),
    (-98, 18),
    (-98, 54),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shape {
    Arrow,
    /// Left and right.
    Horizontal,
    /// Up and down.
    Vertical,
    /// Top left and bottom right.
    Falling,
    /// Bottom left and top right.
    Rising,
    /// A beam, over text.
    Text,
    /// A hand, over a link.
    Hand,
}

impl From<PointerShape> for Shape {
    fn from(shape: PointerShape) -> Self {
        match shape {
            PointerShape::Arrow => Self::Arrow,
            PointerShape::Text => Self::Text,
            PointerShape::Hand => Self::Hand,
            PointerShape::Horizontal => Self::Horizontal,
            PointerShape::Vertical => Self::Vertical,
            PointerShape::Falling => Self::Falling,
            PointerShape::Rising => Self::Rising,
        }
    }
}

impl Shape {
    /// The shape for the window edges a drag would move
    /// (`Placement::resize_cursor`).
    pub fn new(resize: Option<(i32, i32)>) -> Self {
        match resize {
            None | Some((0, 0)) => Self::Arrow,
            Some((_, 0)) => Self::Horizontal,
            Some((0, _)) => Self::Vertical,
            Some((x, y)) if x == y => Self::Falling,
            Some(_) => Self::Rising,
        }
    }

    fn polygons(self) -> (&'static Polygon, &'static Polygon) {
        match self {
            Self::Arrow => (&ARROW_EDGE, &ARROW_CORE),
            Self::Text => (&TEXT_EDGE, &TEXT_CORE),
            Self::Hand => (&HAND_EDGE, &HAND_CORE),
            _ => (&RESIZE_EDGE, &RESIZE_CORE),
        }
    }

    /// Turn a vertex of the horizontal arrow into this shape's direction.
    fn turn(self, (x, y): (i32, i32)) -> (i32, i32) {
        // 181 / 256 is the sine and cosine of 45 degrees.
        let half = UNIT / 2;
        let diagonal = |v: i32| v * 181 / 256 + half;
        match self {
            Self::Arrow | Self::Hand => (x, y),
            Self::Horizontal | Self::Text => (x + half, y + half),
            Self::Vertical => (y + half, x + half),
            Self::Falling => (diagonal(x - y), diagonal(x + y)),
            Self::Rising => (diagonal(x + y), diagonal(y - x)),
        }
    }

    /// Logical pixels the shape reaches left of, above, right of and below
    /// the hot spot's top left corner.
    fn reach(self) -> ((u32, u32), (u32, u32)) {
        match self {
            Self::Arrow => ((1, 3), (13, 19)),
            Self::Text => ((5, 9), (6, 10)),
            Self::Hand => ((6, 2), (12, 20)),
            _ => ((11, 11), (12, 12)),
        }
    }

    /// The logical rectangle to repaint for a pointer at (`x`, `y`).
    pub fn bounds(self, x: u32, y: u32) -> Rect {
        let ((left, up), (right, down)) = self.reach();
        // One more pixel for the rounding of fractional scales.
        let (l, t) = (x.saturating_sub(left + 1), y.saturating_sub(up + 1));
        Rect(l, t, x + right + 1 - l, y + down + 1 - t)
    }

    /// Visit the pixels of `clip` that the shape touches with the coverage
    /// (0-255) of its outline and its core. `tip` and `clip` are physical.
    pub fn paint(
        self,
        tip: (u32, u32),
        clip: Rect,
        percent: u16,
        mut pixel: impl FnMut(u32, u32, u8, u8),
    ) {
        let percent = i32::from(percent.clamp(100, 400));
        let extent = |logical: u32| (logical as i32 * percent + 99) / 100 + 1;
        let ((left, up), (right, down)) = self.reach();
        let (left, up) = (extent(left), extent(up));
        let (right, down) = (extent(right), extent(down));
        let Rect(cx, cy, cw, ch) = clip;
        let (x0, y0) = (tip.0 as i32, tip.1 as i32);
        let columns = (x0 - left).max(cx as i32)..(x0 + right).min((cx + cw) as i32);
        let rows = (y0 - up).max(cy as i32)..(y0 + down).min((cy + ch) as i32);
        let (edge, core) = self.polygons();
        for y in rows {
            let edge = self.spans(edge, y - y0, percent);
            let core = self.spans(core, y - y0, percent);
            for x in columns.clone() {
                let outline = covered(&edge, x - x0);
                if outline != 0 {
                    pixel(x as u32, y as u32, outline, covered(&core, x - x0));
                }
            }
        }
    }

    /// Where the sample rows of pixel row `y` cross the polygon, in order and
    /// in 1/256 physical pixels; unused entries are `i32::MAX`.
    fn spans(self, polygon: &Polygon, y: i32, percent: i32) -> Spans {
        let physical = |v: i32| v * UNIT * percent / 100;
        core::array::from_fn(|sample| {
            let mut crossings = [i32::MAX; CROSSINGS];
            let mut count = 0;
            let at = y * 256 + (2 * sample as i32 + 1) * 128 / SAMPLES;
            let mut from = self.turn(polygon[polygon.len() - 1]);
            for &vertex in polygon {
                let to = self.turn(vertex);
                let (y0, y1) = (physical(from.1), physical(to.1));
                if (y0 <= at) != (y1 <= at) {
                    let (x0, x1) = (physical(from.0), physical(to.0));
                    crossings[count] = x0 + (x1 - x0) * (at - y0) / (y1 - y0);
                    count += 1;
                }
                from = to;
            }
            crossings.sort_unstable();
            crossings
        })
    }
}

type Spans = [[i32; CROSSINGS]; SAMPLES as usize];

fn covered(spans: &Spans, x: i32) -> u8 {
    let (left, right) = (x * 256, x * 256 + 256);
    let mut area = 0;
    for row in spans {
        for &[from, to] in row.as_chunks::<2>().0 {
            area += to.clamp(left, right) - from.clamp(left, right);
        }
    }
    (area * 255 / (256 * SAMPLES)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: [Shape; 7] = [
        Shape::Arrow,
        Shape::Horizontal,
        Shape::Vertical,
        Shape::Falling,
        Shape::Rising,
        Shape::Text,
        Shape::Hand,
    ];
    const SCREEN: Rect = Rect(0, 0, 400, 400);

    fn pixels(shape: Shape, tip: (u32, u32), clip: Rect, percent: u16) -> Vec<(u32, u32, u8, u8)> {
        let mut out = Vec::new();
        shape.paint(tip, clip, percent, |x, y, edge, core| {
            out.push((x, y, edge, core));
        });
        out
    }

    #[test]
    fn directions_follow_the_dragged_edges() {
        for (resize, shape) in [
            (None, Shape::Arrow),
            (Some((-1, 0)), Shape::Horizontal),
            (Some((0, 1)), Shape::Vertical),
            (Some((-1, -1)), Shape::Falling),
            (Some((1, 1)), Shape::Falling),
            (Some((1, -1)), Shape::Rising),
        ] {
            assert_eq!(Shape::new(resize), shape);
        }
    }

    #[test]
    fn the_arrows_tip_is_the_pixel_a_click_hits() {
        for percent in [100, 125, 150, 175, 200, 400] {
            let all = pixels(Shape::Arrow, (100, 100), SCREEN, percent);
            // The hot spot's logical pixel, in physical pixels.
            let size = u32::from(percent).div_ceil(100);
            let core = || all.iter().filter(|p| p.3 >= 128);
            assert!(
                core().any(|p| p.0 < 100 + size && p.1 < 100 + size),
                "{percent}"
            );
            // The bright core does not stand out left of or above it.
            assert!(core().all(|p| p.0 >= 100 && p.1 >= 100), "{percent}");
        }
    }

    #[test]
    fn resize_arrows_and_the_beam_are_centred_on_the_hot_spot() {
        for shape in &SHAPES[1..6] {
            let all = pixels(*shape, (100, 100), SCREEN, 100);
            assert!(all.contains(&(100, 100, 255, 255)), "{shape:?}");
            for &(x, y, ..) in &all {
                assert!(
                    all.iter().any(|p| (p.0, p.1) == (200 - x, 200 - y)),
                    "{shape:?} {x},{y}"
                );
            }
        }
    }

    #[test]
    fn an_outline_surrounds_the_core() {
        for shape in SHAPES {
            for percent in [100, 125, 200] {
                let all = pixels(shape, (100, 100), SCREEN, percent);
                for &(x, y, edge, core) in &all {
                    assert!(core <= edge);
                    if core != 0 {
                        for (dx, dy) in [(0, 1), (2, 1), (1, 0), (1, 2)] {
                            assert!(
                                all.iter().any(|p| (p.0 + 1, p.1 + 1) == (x + dx, y + dy)),
                                "{shape:?} at {percent}: {x},{y}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_pixel_lies_within_the_repainted_bounds_and_the_clip() {
        for shape in SHAPES {
            for percent in [100u16, 125, 150, 175, 200, 400] {
                let scale = |v: u32| v * u32::from(percent) / 100;
                for at in 60..64 {
                    let Rect(l, t, w, h) = shape.bounds(at, at);
                    let tip = (scale(at), scale(at));
                    let all = pixels(shape, tip, SCREEN, percent);
                    for &(x, y, ..) in &all {
                        assert!((scale(l)..scale(l + w)).contains(&x), "{shape:?} {percent}");
                        assert!((scale(t)..scale(t + h)).contains(&y), "{shape:?} {percent}");
                    }
                    let clip = Rect(tip.0, tip.1, 3, 2);
                    let inside: Vec<_> = all
                        .into_iter()
                        .filter(|p| clip.intersect(Rect(p.0, p.1, 1, 1)).is_some())
                        .collect();
                    assert_eq!(pixels(shape, tip, clip, percent), inside);
                }
            }
            // At the screen's corner the part outside is left out.
            assert!(!pixels(shape, (0, 0), SCREEN, 100).is_empty());
            assert_eq!(shape.bounds(0, 0).0, 0);
        }
    }
}
