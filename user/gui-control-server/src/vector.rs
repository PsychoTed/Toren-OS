// SPDX-License-Identifier: MIT OR Apache-2.0
//! Smooth outlines at any scale: title bars' text (Noto Sans Bold) and the
//! shapes of the window buttons. The build script turns the font's curves
//! into short straight lines, so only polygons are filled here, with whole
//! numbers and no heap.
//!
//! Pure: the caller gets each pixel's coverage and blends it.
#![forbid(unsafe_code)]

use crate::rect::Rect;

/// A polygon's corners, up is positive. [`BREAK`] ends a contour; the last corner joins the
/// first one. Holes run the other way round.
pub type Outline = [[i16; 2]];
const BREAK: i16 = i16::MIN;

struct Glyph {
    ch: char,
    advance: u16,
    outline: &'static Outline,
}

include!(concat!(env!("OUT_DIR"), "/outlines.rs"));

/// A title's size at 100 %, 15 pixels in 1/256.
pub const TITLE: u32 = 15 * 256;
/// Font units in the size of the text.
const EM: i64 = 1000;
/// Units of the shapes in their box, whose middle is (0, 0).
const BOX: i64 = 260;
/// The widest outline in pixels, at 400 %: a letter is 60 pixels high there.
const WIDEST: usize = 160;
/// Font units that a capital letter is high.
const CAPITAL: i64 = 714;
/// Subpixel positions in a pixel.
const ONE: i32 = 256;

fn glyph(ch: char) -> &'static Glyph {
    let find = |ch: char| GLYPHS.binary_search_by_key(&ch, |glyph| glyph.ch).ok();
    // The build script checks that the font has the question mark.
    &GLYPHS[find(ch).or_else(|| find('?')).unwrap_or(0)]
}

/// How long `text` is, in 1/256 pixels, in letters of `size` pixels (also 1/256).
fn length(text: &str, size: i64) -> i64 {
    let units: i64 = text.chars().map(|ch| i64::from(glyph(ch).advance)).sum();
    units * size / EM
}

/// The physical pixels that `text` takes in a row.
pub fn width(text: &str, size: u32) -> u32 {
    ((length(text, i64::from(size)) + 255) / 256) as u32
}

/// Draw one line of text in `area`, in the middle of its height, `size` in 1/256 pixels. A text
/// that has no room ends with an ellipsis. `put` gets every pixel that is covered at all, inside
/// `area` and `clip` only.
pub fn text(text: &str, size: u32, area: Rect, clip: Rect, mut put: impl FnMut(u32, u32, u8)) {
    let Some(clip) = area.intersect(clip) else {
        return;
    };
    let size = i64::from(size);
    let room = i64::from(area.2) * 256;
    let whole = length(text, size) <= room;
    let end = glyph('…');
    let end_length = i64::from(end.advance) * size / EM;
    if !whole && end_length > room {
        return;
    }
    let capital = CAPITAL * size / EM / 256;
    let baseline = i64::from(area.1) + (i64::from(area.3) + capital) / 2;
    let left = i64::from(area.0) * 256;
    let mut units = 0;
    let mut letter = |glyph: &Glyph, units: i64| {
        let origin = (left + units * size / EM, baseline * 256);
        fill(glyph.outline, (size, EM), origin, clip, &mut put);
    };
    for ch in text.chars() {
        let glyph = glyph(ch);
        let next = units + i64::from(glyph.advance);
        if !whole && next * size / EM + end_length > room {
            letter(end, units);
            return;
        }
        letter(glyph, units);
        units = next;
    }
}

/// Fill a shape whose box is `area`, in physical pixels.
pub fn shape(outline: &Outline, area: Rect, clip: Rect, put: impl FnMut(u32, u32, u8)) {
    let Rect(x, y, w, h) = area;
    let Some(clip) = area.intersect(clip) else {
        return;
    };
    let middle = |start: u32, length: u32| i64::from(start) * 256 + i64::from(length) * 128;
    let scale = (i64::from(w.min(h)) * 256, BOX);
    fill(outline, scale, (middle(x, w), middle(y, h)), clip, put);
}

/// Exact coverage of an outline, row by row: `scale` is 1/256 pixels for so many units, `origin`
/// the place of (0, 0) in 1/256 pixels.
fn fill(
    outline: &Outline,
    scale: (i64, i64),
    origin: (i64, i64),
    clip: Rect,
    mut put: impl FnMut(u32, u32, u8),
) {
    let place = |[x, y]: [i16; 2]| {
        let along = |v: i16| (i64::from(v) * scale.0).div_euclid(scale.1);
        ((origin.0 + along(x)) as i32, (origin.1 - along(y)) as i32)
    };
    let corners = || outline.iter().filter(|p| p[0] != BREAK).map(|&p| place(p));
    let Some(first) = corners().next() else {
        return;
    };
    let (mut low, mut high) = (first, first);
    for (x, y) in corners() {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    let left = low.0.div_euclid(ONE);
    let columns = ((high.0.div_euclid(ONE) - left + 1) as usize).min(WIDEST);
    let Rect(cx, cy, cw, ch) = clip;
    let top = low.1.div_euclid(ONE).max(cy as i32);
    let bottom = (high.1.div_euclid(ONE) + 1).min((cy + ch) as i32);
    for row in top..bottom {
        // How much each column adds to the coverage of itself and of all to its right.
        let mut line = [0i32; WIDEST + 2];
        for contour in outline.split(|p| p[0] == BREAK) {
            let Some(&last) = contour.last() else {
                continue;
            };
            let mut from = place(last);
            for &corner in contour {
                let to = place(corner);
                edge(&mut line, from, to, row * ONE, left * ONE);
                from = to;
            }
        }
        let mut sum = 0;
        for (column, change) in line.iter().take(columns).enumerate() {
            sum += change;
            let alpha = (sum.abs().min(FULL) * 255 / FULL) as u8;
            let x = left + column as i32;
            if alpha != 0 && x >= cx as i32 && x < (cx + cw) as i32 {
                put(x as u32, row as u32, alpha);
            }
        }
    }
}

/// A pixel that is covered whole: 256 rows, times twice 256 columns.
const FULL: i32 = ONE * ONE * 2;

/// Add the part of one edge that lies in the pixel row from `top`.
fn edge(line: &mut [i32], from: (i32, i32), to: (i32, i32), top: i32, left: i32) {
    let (up, down) = if from.1 <= to.1 {
        (from, to)
    } else {
        (to, from)
    };
    let sign = if from.1 <= to.1 { 1 } else { -1 };
    let (start, end) = (up.1.max(top), down.1.min(top + ONE));
    if start >= end {
        return;
    }
    let at = |y: i32| {
        let along = i64::from(down.0 - up.0) * i64::from(y - up.1) / i64::from(down.1 - up.1);
        ((i64::from(up.0) + along) as i32 - left).max(0)
    };
    let (mut x, last) = (at(start), at(end));
    let (height, width) = (end - start, last - x);
    let mut done = 0;
    // Column by column. The last piece takes what is left, so no height is lost to rounding.
    loop {
        let cell = x.div_euclid(ONE).min(line.len() as i32 - 2);
        let next = if width >= 0 {
            ((cell + 1) * ONE).min(last)
        } else if x == cell * ONE && x > last {
            ((cell - 1) * ONE).max(last)
        } else {
            (cell * ONE).max(last)
        };
        let ended = next == last || next == x;
        let until = if ended {
            height
        } else {
            height - (i64::from(height) * i64::from(last - next) / i64::from(width)) as i32
        };
        let piece = (until - done) * sign;
        let cell = if width < 0 && x == cell * ONE && next < x {
            cell - 1
        } else {
            cell
        };
        // Twice how far the piece lies inside the column on average.
        let inside = ((x - cell * ONE) + (next - cell * ONE)).clamp(0, 2 * ONE);
        line[cell as usize] += piece * (2 * ONE - inside);
        line[cell as usize + 1] += piece * inside;
        if ended {
            return;
        }
        done = until;
        x = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u32 = TITLE;

    fn drawn(area: Rect, clip: Rect, line: &str) -> Vec<(u32, u32, u8)> {
        let mut pixels = Vec::new();
        text(line, SIZE, area, clip, |x, y, a| pixels.push((x, y, a)));
        pixels
    }

    #[test]
    fn a_square_covers_exactly_its_area() {
        // From -65 to 65 of a box of 260 units: the middle half of the box, both ways round.
        let square = [[-65, -65], [65, -65], [65, 65], [-65, 65]];
        let mut back = square;
        back.reverse();
        for outline in [square, back] {
            for side in [26, 27, 33, 104] {
                let mut sum = 0u32;
                let all = Rect(0, 0, 400, 400);
                shape(&outline, Rect(100, 50, side, side), all, |x, y, a| {
                    assert!((100..100 + side).contains(&x) && (50..50 + side).contains(&y));
                    sum += u32::from(a);
                });
                let wanted = side * side * 255 / 4;
                assert!(sum.abs_diff(wanted) <= side * 4, "{side}: {sum} {wanted}");
            }
        }
    }

    #[test]
    fn the_buttons_disc_is_round_and_a_ring_has_a_hole() {
        let all = Rect(0, 0, 200, 200);
        for side in [26, 32, 39, 104] {
            let mut sum = 0u32;
            shape(DISC, Rect(0, 0, side, side), all, |_, _, a| {
                sum += u32::from(a)
            });
            let area = f64::from(sum) / 255.0;
            let circle = std::f64::consts::PI * f64::from(side * side) / 4.0;
            assert!(
                (area - circle).abs() < circle * 0.02,
                "{side}: {area} {circle}"
            );
        }
        let mut middle = false;
        shape(MAXIMIZE, Rect(0, 0, 26, 26), all, |x, y, _| {
            middle |= (x, y) == (13, 13)
        });
        assert!(!middle, "the maximize sign is filled");
    }

    #[test]
    fn every_glyph_is_as_wide_as_its_row_allows_and_none_leaves_streaks() {
        assert!(GLYPHS.is_sorted_by_key(|glyph| glyph.ch));
        for percent in [100, 125, 150, 200, 400] {
            let size = i64::from(SIZE) * percent / 100;
            for glyph in GLYPHS {
                let all = Rect(0, 0, 600, 400);
                let (mut pixels, mut right) = (0, 0);
                fill(
                    glyph.outline,
                    (size, EM),
                    (200 * 256, 200 * 256),
                    all,
                    |x, _, _| {
                        pixels += 1;
                        right = right.max(x);
                    },
                );
                assert_eq!(pixels == 0, glyph.outline.is_empty(), "{:?}", glyph.ch);
                // Overhang is small; a row that is not closed runs to the line's end.
                let room = 200 + (i64::from(glyph.advance) * size / EM / 256) as u32;
                assert!(right <= room + 8 * percent as u32 / 100, "{:?}", glyph.ch);
            }
        }
    }

    #[test]
    fn long_titles_end_with_an_ellipsis_inside_their_room() {
        let area = Rect(40, 0, 80, 42);
        let all = Rect(0, 0, 1000, 1000);
        let long = drawn(area, all, "Namnlös – Anteckningar");
        assert!(long.iter().all(|p| (40..120).contains(&p.0) && p.1 < 42));
        // The dots, at the baseline: nothing above them in the last columns.
        let last = long.iter().map(|p| p.0).max().unwrap();
        assert!(last > 105, "{last}");
        assert!(long.iter().filter(|p| p.0 + 6 > last).all(|p| p.1 > 20));
        assert!(drawn(Rect(40, 0, 6, 42), all, "Terminal").is_empty());
        // A clip only leaves pixels out.
        let part = Rect(50, 10, 20, 12);
        let clipped = drawn(area, part, "Terminal");
        let whole = drawn(area, all, "Terminal");
        let kept = |p: &&(u32, u32, u8)| (50..70).contains(&p.0) && (10..22).contains(&p.1);
        assert_eq!(
            clipped,
            whole.iter().filter(kept).copied().collect::<Vec<_>>()
        );
        assert!(!clipped.is_empty());
    }

    #[test]
    fn unknown_letters_are_question_marks_and_known_ones_are_not() {
        assert_eq!(width("日", SIZE), width("?", SIZE));
        for ch in "aåÄöéñßłőžΩλЖя–…€™".chars() {
            assert_eq!(glyph(ch).ch, ch);
        }
        assert!(width("iii", SIZE) < width("mmm", SIZE));
    }
}
