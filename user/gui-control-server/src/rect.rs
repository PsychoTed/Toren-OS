// SPDX-License-Identifier: MIT OR Apache-2.0

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect(pub u32, pub u32, pub u32, pub u32);

impl Rect {
    pub fn intersect(self, other: Self) -> Option<Self> {
        let Self(x, y, w, h) = self;
        let Self(a, b, c, d) = other;
        let left = x.max(a);
        let top = y.max(b);
        // Saturate: an edge past u32::MAX clips at u32::MAX instead of wrapping to a wrong rect.
        let right = x.saturating_add(w).min(a.saturating_add(c));
        let bottom = y.saturating_add(h).min(b.saturating_add(d));
        (left < right && top < bottom).then(|| Self(left, top, right - left, bottom - top))
    }
}

/// A premultiplied colour that covers `cover` of 255 parts, over `below`.
#[cfg_attr(test, allow(dead_code))]
pub fn over(colour: [u8; 3], cover: u8, below: [u8; 3]) -> [u8; 3] {
    let left = 255 - u16::from(cover);
    core::array::from_fn(|channel| {
        let through = (u16::from(below[channel]) * left + 127) / 255;
        // Whoever drew it may have got it wrong.
        colour[channel].saturating_add(through as u8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_premultiplied_colour_lies_over_another() {
        assert_eq!(over([1, 2, 3], 255, [200; 3]), [1, 2, 3]);
        assert_eq!(over([0; 3], 0, [200, 0, 255]), [200, 0, 255]);
        assert_eq!(over([100; 3], 128, [200, 0, 255]), [200, 100, 227]);
        // Brighter than what it covers: wrong, but it does not wrap.
        assert_eq!(over([255; 3], 0, [200; 3]), [255; 3]);
    }

    #[test]
    fn clips_overlap_and_skips_empty_edges() {
        let damage = Rect(6, 8, 4, 4);
        assert_eq!(
            damage.intersect(Rect(8, 10, 100, 100)),
            Some(Rect(8, 10, 2, 2))
        );
        assert_eq!(damage.intersect(Rect(10, 8, 2, 4)), None);
        assert_eq!(damage.intersect(Rect(7, 9, 0, 0)), None);
    }

    #[test]
    fn edges_past_u32_max_saturate_instead_of_wrapping() {
        let max = u32::MAX;
        assert_eq!(
            Rect(max - 4, max - 4, 100, 100).intersect(Rect(0, 0, max, max)),
            Some(Rect(max - 4, max - 4, 4, 4))
        );
        assert_eq!(
            Rect(10, 10, max, max).intersect(Rect(0, 0, 20, 20)),
            Some(Rect(10, 10, 10, 10))
        );
        assert_eq!(Rect(max, 0, 1, 1).intersect(Rect(0, 0, max, max)), None);
    }
}
