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

#[cfg(test)]
mod tests {
    use super::*;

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
