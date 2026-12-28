// SPDX-License-Identifier: MIT OR Apache-2.0
//! A window's edge: the border, the shadow and the round corners. An ordinary window's own pixels
//! end at the arc too (ADR-0070). A system dialog's do not: its frame lies outside all of them.
use crate::rect::Rect;

const MAX_RADIUS: usize = 16 * 4;
const SHADOW: u32 = 8;
/// A system dialog's, whatever the theme says.
const TRUSTED_RADIUS: u32 = 12;
/// At most so many pixels lie outside a window's arcs, at the largest radius and scale.
pub const CORNER_PIXELS: usize = 4096;
pub const DAMAGE_MARGIN: u32 = crate::placement::FRAME + SHADOW;

// A row is a Q8 boundary instead of a run of transparent pixels, a partial
// pixel and a run of solid ones. Even at 400% a mask takes at most 128 bytes.
// Index by physical radius, sharing equal radii across scale settings.
static MASKS: [u16; MAX_RADIUS * (MAX_RADIUS + 1) / 2] = {
    let mut masks = [0; MAX_RADIUS * (MAX_RADIUS + 1) / 2];
    let mut r = 1;
    while r <= MAX_RADIUS {
        let radius = r as u32 * 256;
        let mut y = 0;
        while y < r {
            let dy = radius - y as u32 * 256 - 128;
            let edge = radius - (radius * radius - dy * dy).isqrt();
            masks[r * (r - 1) / 2 + y] = edge as u16;
            y += 1;
        }
        r += 1;
    }
    masks
};

#[cfg(target_os = "none")]
pub fn inset(radius: u32, depth: u32) -> u32 {
    let mut dx = 0;
    while dx < radius && coverage(radius as i32, dx as i32, depth as i32) < 128 {
        dx += 1;
    }
    dx
}

fn coverage(r: i32, x: i32, y: i32) -> u8 {
    if x < 0 || y < 0 {
        return 0;
    }
    if x >= r || y >= r {
        return 255;
    }
    // Read the shallower half of the arc, reflected about the diagonal.
    let r = r as usize;
    let edge = MASKS[r * (r - 1) / 2 + x.max(y) as usize];
    ((x.min(y) + 1) * 256 - i32::from(edge)).clamp(0, 255) as u8
}

// Nine-slice shadow: empty centre, four stretched strips and four radial
// corners. Precompute distances from the centre of the arc to pixel centres.
// Store one octant, shared by every physical radius and scale.
const REACH: usize = MAX_RADIUS + SHADOW as usize * 4;
static DISTANCE: [u8; REACH * (REACH + 1) / 2] = {
    let mut table = [0; REACH * (REACH + 1) / 2];
    let mut y = 0;
    while y < REACH {
        let mut x = 0;
        while x <= y {
            let a = 2 * x + 1;
            let b = 2 * y + 1;
            table[y * (y + 1) / 2 + x] = ((a * a + b * b).isqrt() / 2) as u8;
            x += 1;
        }
        y += 1;
    }
    table
};
const FALL_OFF: [u8; 8] = [72, 59, 46, 34, 23, 14, 7, 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Shadow(u8),
    Border(u8),
    Lining,
}

#[derive(Clone, Copy)]
pub struct Frame {
    radius: i32,
    thickness: i32,
    trusted: bool,
    outset: i32,
    shadow: i32,
}

impl Frame {
    pub fn new(radius: u8, shadow: bool, trusted: bool, floating: bool, percent: u16) -> Self {
        let scale = |v: u32| (v * u32::from(percent.clamp(100, 400)) / 100) as i32;
        let radius = if !floating {
            0
        } else if trusted {
            scale(TRUSTED_RADIUS)
        } else {
            scale(u32::from(radius).min(MAX_RADIUS as u32 / 4))
        };
        let thickness = scale(if trusted { 3 } else { 1 });
        let outset = if trusted {
            // ceil((1-1/sqrt(2))*inner radius), conservatively rounded up.
            // Leave the entire rectangular client inside the inner arc.
            thickness + ((radius - thickness).max(0) * 293 + 999) / 1000
        } else {
            // The border lies at the client's edge, and the inner arc cuts the client's corners.
            thickness
        };
        let shadow = if floating && shadow && !trusted {
            scale(SHADOW)
        } else {
            0
        };
        Self {
            radius,
            thickness,
            trusted,
            outset,
            shadow,
        }
    }

    fn ink(self, x: i32, y: i32) -> Option<Ink> {
        let a = coverage(self.radius, x, y);
        // The fixed trusted outline is binary: no backdrop colour may
        // enter a pixel of the trust marker, including its curved edge.
        let a = if self.trusted {
            if a < 128 { 0 } else { 255 }
        } else {
            a
        };
        if a == 0 {
            if self.shadow == 0 || x < -self.shadow || y < -self.shadow {
                return None;
            }
            let d = if x.max(y) >= self.radius {
                -x.min(y) - 1
            } else {
                let row = (self.radius - x.min(y) - 1) as usize;
                let col = (self.radius - x.max(y) - 1) as usize;
                (i32::from(DISTANCE[row * (row + 1) / 2 + col]) - self.radius).max(0)
            };
            return FALL_OFF
                .get((d * 8 / self.shadow) as usize)
                .copied()
                .map(Ink::Shadow);
        }
        let t = self.thickness;
        if coverage(self.radius - t, x - t, y - t) == 255 {
            Some(Ink::Lining)
        } else {
            Some(Ink::Border(a))
        }
    }

    /// The physical radius that cuts the window's own pixels.
    fn cut(self) -> u32 {
        if self.trusted {
            0
        } else {
            (self.radius - self.thickness).max(0) as u32
        }
    }

    /// The pixels of `window` that lie at least partly outside its round corners, and how much of
    /// each is the window's own. Always in the same order.
    pub fn corners(self, window: Rect, clip: Rect, mut each: impl FnMut(u32, u32, u8)) {
        let Rect(x, y, w, h) = window;
        for corner in corners(window, self.cut()) {
            let Some(Rect(a, b, width, height)) = corner.intersect(clip) else {
                continue;
            };
            for row in b..b + height {
                let v = (row - y).min(y + h - 1 - row);
                for col in a..a + width {
                    let u = (col - x).min(x + w - 1 - col);
                    let alpha = coverage(self.cut() as i32, u as i32, v as i32);
                    if alpha != 255 {
                        each(col, row, alpha);
                    }
                }
            }
        }
    }

    /// Four clipped bands, and what lies outside the arc in the corners. The centre is never
    /// visited, even on a full repaint.
    pub fn paint(self, Rect(x, y, w, h): Rect, clip: Rect, mut put: impl FnMut(u32, u32, Ink)) {
        let margin = (self.outset + self.shadow) as u32;
        let left = x.saturating_sub(margin);
        let top = y.saturating_sub(margin);
        let right = x + w + margin;
        for band in [
            Rect(left, top, right - left, y - top),
            Rect(left, y + h, right - left, margin),
            Rect(left, y, x - left, h),
            Rect(x + w, y, margin, h),
        ] {
            let Some(Rect(a, b, width, height)) = band.intersect(clip) else {
                continue;
            };
            for row in b..b + height {
                let v = (row as i32 - y as i32).min((y + h) as i32 - 1 - row as i32) + self.outset;
                for col in a..a + width {
                    let u =
                        (col as i32 - x as i32).min((x + w) as i32 - 1 - col as i32) + self.outset;
                    if let Some(ink) = self.ink(u, v) {
                        put(col, row, ink);
                    }
                }
            }
        }
        self.corners(Rect(x, y, w, h), clip, |col, row, _| {
            let u = (col - x).min(x + w - 1 - col) as i32 + self.outset;
            let v = (row - y).min(y + h - 1 - row) as i32 + self.outset;
            if let Some(ink) = self.ink(u, v) {
                put(col, row, ink);
            }
        });
    }
}

/// The squares in `window`'s corners that a `radius` reaches. They never overlap.
fn corners(Rect(x, y, w, h): Rect, radius: u32) -> [Rect; 4] {
    let (wide, high) = (radius.min(w / 2), radius.min(h / 2));
    let (right, bottom) = (x + w - wide, y + h - high);
    [(x, y), (right, y), (x, bottom), (right, bottom)].map(|(x, y)| Rect(x, y, wide, high))
}

/// Whether `damage` touches a round corner of `window`, where what is below it shows.
pub fn at_corner(window: Rect, radius: u32, damage: Rect) -> bool {
    corners(window, radius)
        .into_iter()
        .any(|corner| corner.intersect(damage).is_some())
}

/// `damage` inside `window`, cut so that its corners are pieces of their own: only for those does
/// anything below the window have to be drawn.
pub fn around_corners(window: Rect, radius: u32, damage: Rect) -> impl Iterator<Item = Rect> {
    let Rect(x, y, w, h) = window;
    let [a, b, c, d] = corners(window, radius);
    let Rect(_, _, wide, high) = a;
    [
        a,
        Rect(x + wide, y, w - 2 * wide, high),
        b,
        Rect(x, y + high, w, h - 2 * high),
        c,
        Rect(x + wide, y + h - high, w - 2 * wide, high),
        d,
    ]
    .into_iter()
    .filter_map(move |piece| piece.intersect(damage))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_quarter_and_symmetric_coverage() {
        let mask: [[u8; 4]; 4] =
            core::array::from_fn(|y| core::array::from_fn(|x| coverage(4, x as i32, y as i32)));
        assert_eq!(
            mask,
            [
                [0, 31, 181, 247],
                [31, 255, 255, 255],
                [181, 255, 255, 255],
                [247, 255, 255, 255]
            ]
        );
        for r in 0..=64 {
            for y in 0..r {
                for x in 0..r {
                    assert_eq!(coverage(r, x, y), coverage(r, y, x));
                    assert!(coverage(r, x, y) <= coverage(r, x + 1, y));
                }
            }
        }
    }

    #[test]
    fn margins_enclose_client_and_all_damage() {
        for percent in (100..=400).step_by(25) {
            for r in 0..=16 {
                for trusted in [true, false] {
                    let frame = Frame::new(r, true, trusted, true, percent);
                    let d = frame.outset;
                    assert!(d + frame.shadow <= (DAMAGE_MARGIN * u32::from(percent) / 100) as i32);
                    if trusted {
                        assert_eq!(frame.ink(d, d), Some(Ink::Lining));
                    }
                    assert_eq!(frame.ink(0, frame.radius), Some(Ink::Border(255)));
                    if trusted {
                        assert_eq!(frame.shadow, 0);
                        assert_eq!(frame.radius, i32::from(percent) * 12 / 100);
                        for y in 0..frame.radius {
                            assert!(
                                (0..=frame.radius)
                                    .any(|x| frame.ink(x, y) == Some(Ink::Border(255)))
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn trusted_outline_is_opaque_and_independent_of_style() {
        for percent in (100..=400).step_by(25) {
            let frame = Frame::new(0, false, true, true, percent);
            let other = Frame::new(16, true, true, true, percent);
            for y in -1..=frame.radius {
                for x in -1..=frame.radius {
                    let ink = frame.ink(x, y);
                    assert_eq!(ink, other.ink(x, y));
                    assert!(matches!(ink, None | Some(Ink::Border(255) | Ink::Lining)));
                }
            }
        }
    }

    #[test]
    fn shadow_toggle_square_tiles_and_clipped_damage() {
        let square = Frame::new(0, true, false, true, 100);
        assert_eq!(square.ink(-1, 5), Some(Ink::Shadow(72)));
        assert_eq!(square.ink(-1, -1), Some(Ink::Shadow(72)));
        assert_eq!(square.ink(-9, 0), None);
        assert_eq!(Frame::new(8, false, false, true, 100).ink(-1, 9), None);
        let tile = Frame::new(16, true, false, false, 100);
        assert_eq!(tile.ink(0, 0), Some(Ink::Border(255)));
        assert_eq!(tile.ink(-1, 0), None);
        let frame = Frame::new(8, true, false, true, 100);
        let window = Rect(2, 3, 40, 40);
        let clip = Rect(0, 0, 50, 48);
        let mut pixels = [[None; 50]; 48];
        let mut cut = [[255; 50]; 48];
        frame.corners(window, clip, |x, y, alpha| {
            assert!(window.intersect(Rect(x, y, 1, 1)).is_some());
            cut[y as usize][x as usize] = alpha;
        });
        frame.paint(window, clip, |x, y, ink| {
            let inside = window.intersect(Rect(x, y, 1, 1)).is_some();
            assert!(!inside || cut[y as usize][x as usize] != 255);
            assert!(pixels[y as usize][x as usize].replace(ink).is_none());
        });
        assert_eq!(pixels[15][42], Some(Ink::Border(255)));
        assert_eq!(pixels[15][43], Some(Ink::Shadow(72)));
        assert_eq!(pixels[43][42], Some(Ink::Shadow(46)));
        // The corner of the window itself is the desktop's, and its middle the client's.
        assert_eq!((cut[42][41], pixels[42][41]), (0, Some(Ink::Shadow(59))));
        assert_eq!((cut[33][41], pixels[33][41]), (255, None));
    }

    #[test]
    fn a_window_is_cut_at_the_arc_and_a_system_dialog_is_not() {
        for percent in (100..=400).step_by(25) {
            let window = Rect(5, 6, 900, 700);
            let mut most = 0;
            for r in 0..=16 {
                Frame::new(r, true, true, true, percent)
                    .corners(window, window, |_, _, _| panic!("the system's pixels"));
                Frame::new(r, true, false, false, percent)
                    .corners(window, window, |_, _, _| panic!("a maximized window"));
                let mut count = 0;
                let frame = Frame::new(r, true, false, true, percent);
                frame.corners(window, window, |x, y, _| {
                    // The pieces that `around_corners` cuts out hold all of them.
                    assert!(at_corner(window, frame.radius as u32, Rect(x, y, 1, 1)));
                    count += 1;
                });
                most = most.max(count);
            }
            assert!(most <= CORNER_PIXELS, "{percent}: {most}");
        }
        // One that is smaller than its corners.
        let mut seen = std::collections::HashSet::new();
        let small = Rect(0, 0, 9, 7);
        Frame::new(16, true, false, true, 100)
            .corners(small, small, |x, y, _| assert!(seen.insert((x, y))));
    }

    #[test]
    fn the_pieces_around_the_corners_are_the_damage() {
        let window = Rect(10, 20, 100, 60);
        for damage in [
            window,
            Rect(12, 40, 98, 40),
            Rect(50, 50, 9, 9),
            Rect(98, 68, 12, 12),
        ] {
            for radius in [0, 12, 40] {
                let mut times = std::collections::HashMap::new();
                for Rect(x, y, w, h) in around_corners(window, radius, damage) {
                    for at in (x..x + w).flat_map(|x| (y..y + h).map(move |y| (x, y))) {
                        *times.entry(at).or_insert(0) += 1;
                    }
                }
                assert_eq!(times.len() as u32, damage.2 * damage.3);
                assert!(times.values().all(|&n| n == 1));
            }
        }
        assert!(at_corner(window, 12, window) && !at_corner(window, 0, window));
        assert!(!at_corner(window, 12, Rect(22, 20, 76, 60)));
    }
}
