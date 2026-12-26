// SPDX-License-Identifier: MIT OR Apache-2.0
//! Exterior decoration only. No client pixel participates in a corner mask.
use crate::rect::Rect;

const MAX_RADIUS: usize = 16 * 4;
const SHADOW: u32 = 8;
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
            scale(8)
        } else {
            scale(u32::from(radius.min(16)))
        };
        let thickness = scale(if trusted { 3 } else { 1 });
        // ceil((1-1/sqrt(2))*inner radius), conservatively rounded up.
        // Leave the entire rectangular client inside the inner arc.
        let outset = thickness + ((radius - thickness).max(0) * 293 + 999) / 1000;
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

    /// Four clipped bands. The centre is never visited, even on a full repaint.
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
    }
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
                    assert_eq!(frame.ink(d, d), Some(Ink::Lining));
                    assert_eq!(frame.ink(0, frame.radius), Some(Ink::Border(255)));
                    if trusted {
                        assert_eq!(frame.shadow, 0);
                        assert_eq!(frame.radius, i32::from(percent) * 8 / 100);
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
        frame.paint(window, clip, |x, y, ink| {
            assert_eq!(window.intersect(Rect(x, y, 1, 1)), None);
            assert!(pixels[y as usize][x as usize].replace(ink).is_none());
        });
        assert_eq!(pixels[15][45], Some(Ink::Border(255)));
        assert_eq!(pixels[15][46], Some(Ink::Shadow(72)));
        assert_eq!(pixels[46][45], Some(Ink::Shadow(46)));
    }
}
