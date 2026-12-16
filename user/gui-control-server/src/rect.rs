// SPDX-License-Identifier: MIT OR Apache-2.0

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect(pub u32, pub u32, pub u32, pub u32);

impl Rect {
    pub fn intersect(self, other: Self) -> Option<Self> {
        let Self(x, y, w, h) = self;
        let Self(a, b, c, d) = other;
        let left = x.max(a);
        let top = y.max(b);
        let right = (x + w).min(a + c);
        let bottom = (y + h).min(b + d);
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
}
