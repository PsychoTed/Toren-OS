// SPDX-License-Identifier: MIT OR Apache-2.0
//! Rectangles with round corners, filled or as an outline.
//!
//! Pure: the caller gets each pixel's coverage and blends it.
#![forbid(unsafe_code)]

use crate::rect::Rect;

/// Samples along each side of a corner's pixel.
const SAMPLES: u32 = 8;

/// How much of the pixel (`x`, `y`) lies in a box of `w` x `h` whose corners have `radius`. All in
/// physical pixels, from the box's corner.
fn cover((w, h): (u32, u32), radius: u32, (x, y): (u32, u32)) -> u8 {
    if x >= w || y >= h {
        return 0;
    }
    let radius = radius.min(w / 2).min(h / 2);
    // As in the corner at the top left.
    let (x, y) = (x.min(w - 1 - x), y.min(h - 1 - y));
    if x >= radius || y >= radius {
        return 255;
    }
    // In halves of a sample, so that a sample's middle is a whole number.
    let reach = u64::from(radius * SAMPLES * 2);
    let along = |at: u32, sample: u32| reach - u64::from((at * SAMPLES + sample) * 2 + 1);
    let mut inside = 0;
    for row in 0..SAMPLES {
        for column in 0..SAMPLES {
            let (dx, dy) = (along(x, column), along(y, row));
            inside += u32::from(dx * dx + dy * dy <= reach * reach);
        }
    }
    (inside * 255 / (SAMPLES * SAMPLES)) as u8
}

/// Draw the box `area`; with a `line` only its edge, that wide. `put` gets every pixel that is
/// covered at all, inside `clip` only.
pub fn paint(
    area: Rect,
    radius: u32,
    line: Option<u32>,
    clip: Rect,
    mut put: impl FnMut(u32, u32, u8),
) {
    let Some(Rect(left, top, columns, rows)) = area.intersect(clip) else {
        return;
    };
    let Rect(ax, ay, w, h) = area;
    for y in top..top + rows {
        for x in left..left + columns {
            let (dx, dy) = (x - ax, y - ay);
            let hole = line.map_or(0, |line| {
                if dx < line || dy < line {
                    return 0;
                }
                let size = (w.saturating_sub(2 * line), h.saturating_sub(2 * line));
                cover(size, radius.saturating_sub(line), (dx - line, dy - line))
            });
            if hole == 255 {
                continue;
            }
            let alpha = cover((w, h), radius, (dx, dy)).saturating_sub(hole);
            if alpha != 0 {
                put(x, y, alpha);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = Rect(0, 0, 1000, 1000);

    fn drawn(area: Rect, radius: u32, line: Option<u32>, clip: Rect) -> Vec<(u32, u32, u8)> {
        let mut pixels = Vec::new();
        paint(area, radius, line, clip, |x, y, a| pixels.push((x, y, a)));
        pixels
    }

    fn sum(pixels: &[(u32, u32, u8)]) -> f64 {
        pixels.iter().map(|p| f64::from(p.2) / 255.0).sum()
    }

    #[test]
    fn the_corners_are_quarter_circles_and_symmetric() {
        for radius in [0, 1, 8, 12, 15, 48] {
            let area = Rect(10, 20, 120, 100);
            let pixels = drawn(area, radius, None, ALL);
            let square = f64::from(radius * radius);
            let wanted = 12000.0 - square * (4.0 - std::f64::consts::PI);
            assert!((sum(&pixels) - wanted).abs() < 4.0 + square / 50.0);
            for &(x, y, a) in &pixels {
                assert!(area.intersect(Rect(x, y, 1, 1)).is_some());
                assert!(pixels.binary_search_by_key(&(y, x), |p| (p.1, p.0)).is_ok());
                assert_eq!(cover((120, 100), radius, (129 - x, y - 20)), a);
                assert_eq!(cover((120, 100), radius, (x - 10, 119 - y)), a);
            }
        }
    }

    #[test]
    fn an_outline_and_what_is_inside_it_make_the_whole_box() {
        let area = Rect(0, 0, 60, 40);
        let edge = drawn(area, 12, Some(2), ALL);
        let inside = drawn(Rect(2, 2, 56, 36), 10, None, ALL);
        let whole = drawn(area, 12, None, ALL);
        assert!((sum(&edge) + sum(&inside) - sum(&whole)).abs() < 0.1);
        assert!(!edge.iter().any(|p| (p.0, p.1) == (30, 20)));
        assert!(edge.contains(&(30, 1, 255)) && !edge.iter().any(|p| (p.0, p.1) == (30, 2)));
    }

    #[test]
    fn a_clip_only_leaves_pixels_out() {
        let area = Rect(5, 5, 60, 40);
        let clip = Rect(0, 0, 12, 12);
        let mut whole = drawn(area, 12, Some(2), ALL);
        whole.retain(|p| p.0 < 12 && p.1 < 12);
        assert_eq!(drawn(area, 12, Some(2), clip), whole);
        assert!(!whole.is_empty());
        assert!(drawn(area, 12, None, Rect(200, 0, 5, 5)).is_empty());
    }
}
