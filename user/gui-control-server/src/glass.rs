// SPDX-License-Identifier: MIT OR Apache-2.0
//! Quarter-size wallpaper filter. Pixels use the compositor's BGRX order.
use toren_settings::{Palette, Style, meets_contrast_range};
type Rgb = [u8; 3];
pub type Pixel = [u8; 4];

use crate::desktop::{DOCK, MENU, TITLE, TOP};

/// Reciprocal division is exact here. The largest rounded numerator is
/// 17*255+8, so the error is below 1/17 even for the widest filter.
fn reciprocal(divisor: u32) -> u32 {
    (1u32 << 18).div_ceil(divisor)
}

/// One scratch line for both axes. Extend the first/last pixel at each end.
pub fn blur(data: &mut [Pixel], width: usize, tmp: &mut [Pixel], strength: u8) -> (Rgb, Rgb) {
    let height = data.len() / width;
    let radius = [2usize, 4, 8][usize::from(strength.min(2))];
    let divisor = (2 * radius + 1) as u32;
    let inv = reciprocal(divisor);
    for _ in 0..3 {
        for (lines, len, step, stride) in [(height, width, width, 1), (width, height, 1, width)] {
            for i in 0..lines {
                let base = i * step;
                let mut sums = [0u32; 3];
                for (j, p) in tmp[..len].iter_mut().enumerate() {
                    *p = data[base + j * stride];
                }
                for j in 0..=2 * radius {
                    let p = tmp[j.saturating_sub(radius).min(len - 1)];
                    for c in 0..3 {
                        sums[c] += u32::from(p[c]);
                    }
                }
                for j in 0..len {
                    let leaving = tmp[j.saturating_sub(radius)];
                    let entering = tmp[(j + radius + 1).min(len - 1)];
                    let p = &mut data[base + j * stride];
                    for c in 0..3 {
                        p[c] = (((sums[c] + divisor / 2) * inv) >> 18) as u8;
                        sums[c] += u32::from(entering[c]);
                        sums[c] -= u32::from(leaving[c]);
                    }
                }
            }
        }
    }
    // Channel extrema bound every bilinear sample, even for saturated images.
    let mut lo = [u8::MAX; 3];
    let mut hi = [0; 3];
    for p in data {
        for c in 0..3 {
            lo[c] = lo[c].min(p[2 - c]);
            hi[c] = hi[c].max(p[2 - c]);
        }
    }
    (lo, hi)
}

fn mix(bg: Rgb, tint: Rgb, opacity: u8) -> Rgb {
    let a = u16::from(opacity);
    core::array::from_fn(|i| {
        ((u16::from(bg[i]) * (100 - a) + u16::from(tint[i]) * a + 50) / 100) as u8
    })
}

#[derive(Clone, Copy)]
pub struct Wash {
    tint: Rgb,
    opacity: u8,
    pub tray_ink: Rgb,
}
impl Wash {
    pub fn choose(style: Style, p: Palette, bit: u8, (lo, hi): (Rgb, Rgb)) -> Option<Self> {
        if !style.wallpaper_glass || style.surfaces & bit == 0 {
            return None;
        }
        let tint = style.tint;
        (style.opacity..=90).find_map(|opacity| {
            let dark = mix(lo, tint, opacity);
            let light = mix(hi, tint, opacity);
            let readable = |ink, minimum| meets_contrast_range(ink, dark, light, minimum);
            // The menu uses accent as text. Elsewhere it marks the start
            // outline, the active dock slot or the focused title.
            if !readable(p.text, 45)
                || !match bit {
                    MENU => [p.text_bright, p.accent, p.menu_hint()]
                        .into_iter()
                        .all(|ink| readable(ink, 45)),
                    TOP | DOCK | TITLE => readable(p.accent, 30),
                    _ => true,
                }
            {
                return None;
            }
            // A dim placeholder must not force all top-bar pieces opaque.
            let tray_ink = if bit == TOP && readable(p.text_dim, 30) {
                p.text_dim
            } else {
                p.text
            };
            Some(Self {
                tint,
                opacity,
                tray_ink,
            })
        })
    }

    pub fn sample(self, data: &[Pixel], width: usize, x: u32, y: u32) -> Rgb {
        let (i, j) = ((x / 4) as usize, (y / 4) as usize);
        let right = (i + 1).min(width - 1);
        let bottom = (j + 1).min(data.len() / width - 1);
        let a = data[j * width + i];
        let b = data[j * width + right];
        let c = data[bottom * width + i];
        let d = data[bottom * width + right];
        let (u, v) = (x % 4, y % 4);
        let rgb = core::array::from_fn(|k| {
            let k = 2 - k;
            let h = |l: u8, r: u8| u32::from(l) * (4 - u) + u32::from(r) * u;
            ((h(a[k], b[k]) * (4 - v) + h(c[k], d[k]) * v + 8) / 16) as u8
        });
        mix(rgb, self.tint, self.opacity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn integer_means_match_reference() {
        for d in [5, 9, 17] {
            for n in 0..=255 * d + d / 2 {
                assert_eq!((n * reciprocal(d)) >> 18, n / d);
            }
        }
    }

    #[test]
    fn edges_tiny_images_and_three_pass_golden() {
        let mut line = [[0; 4]; 5];
        line[2][0] = 250;
        let mut tmp = [[0; 4]; 5];
        let bounds = blur(&mut line, 5, &mut tmp, 0);
        assert_eq!(line.map(|p| p[0]), [50; 5]);
        assert_eq!(bounds, ([0, 0, 50], [0, 0, 50]));
        let mut one = [[3, 7, 9, 0]];
        blur(&mut one, 1, &mut tmp, 2);
        assert_eq!(one, [[3, 7, 9, 0]]);
        let mut edge = [[0; 4]; 5];
        edge[0][1] = 250;
        blur(&mut edge, 1, &mut tmp, 0);
        assert_eq!(edge.map(|p| p[1]), [102, 84, 62, 40, 24]);
    }
    #[test]
    fn bilinear_and_edge_clamping() {
        let wash = Wash {
            opacity: 0,
            tray_ink: [0; 3],
            tint: [0; 3],
        };
        let p = [[0; 4], [0, 0, 100, 0], [0, 0, 200, 0], [0, 0, 100, 0]];
        assert_eq!(wash.sample(&p, 2, 2, 2), [100, 0, 0]);
        assert_eq!(wash.sample(&p, 2, 7, 7), [100, 0, 0]);
    }
    #[test]
    fn graphical_roles_use_three_to_one_without_weakening_menu_text() {
        let mut style = toren_settings::Appearance::resolve(&toren_settings::defaults())
            .unwrap()
            .style();
        style.surfaces = TOP | MENU | DOCK | TITLE;
        let mut p = toren_settings::NIGHT;
        style.tint = p.surface;
        let bounds = (p.surface, p.surface);
        p.accent = p.surface;
        for bit in [TOP, DOCK, TITLE] {
            assert!(Wash::choose(style, p, bit, bounds).is_none());
        }
        p.accent = p.text_dim;
        assert!(toren_settings::meets_contrast(p.accent, p.surface, 30));
        assert!(!toren_settings::meets_contrast(p.accent, p.surface, 45));
        assert!(Wash::choose(style, p, MENU, bounds).is_none());
        assert_eq!(
            Wash::choose(style, p, TOP, bounds).unwrap().tray_ink,
            p.text_dim
        );
        p.text_dim = p.surface;
        assert_eq!(
            Wash::choose(style, p, TOP, bounds).unwrap().tray_ink,
            p.text
        );
    }

    #[test]
    fn readability_and_surface_selection() {
        let mut style = toren_settings::Appearance::resolve(&toren_settings::defaults())
            .unwrap()
            .style();
        style.opacity = 55;
        let bounds = ([0; 3], [255; 3]);
        let p = toren_settings::NIGHT;
        for bit in [TOP, DOCK, MENU] {
            let wash = Wash::choose(style, p, bit, bounds).unwrap();
            assert!(wash.opacity > 55);
            assert!(toren_settings::meets_contrast(
                p.text,
                mix([255; 3], wash.tint, wash.opacity),
                45
            ));
        }
        assert!(Wash::choose(style, p, TITLE, bounds).is_none());
        style.tint = p.text;
        assert!(Wash::choose(style, p, TOP, bounds).is_none());
        style.wallpaper_glass = false;
        assert!(Wash::choose(style, p, TOP, bounds).is_none());
    }
}
