// SPDX-License-Identifier: MIT OR Apache-2.0

//! The desktop drawn in fewer pixels than the screen has (`display.resolution`), enlarged to all of
//! it. No access to the screen here: only which pixel comes from where, and how two are mixed.

use toren_settings::Resolution;

/// One direction: `drawn` columns or rows, shown on `screen` of them.
///
/// A pixel of the screen gets the colour of the drawn one that it lies in, and where it lies over the
/// edge between two, a mix of both. So most pixels keep their exact colour, which keeps text sharp,
/// and at half the resolution all of them do.
#[derive(Clone, Copy)]
pub struct Axis {
    /// How many columns or rows the screen has.
    screen: u32,
    drawn: u32,
    /// So many drawn pixels become `of` of the screen's, over and over.
    part: u32,
    of: u32,
    /// For each of those `of`: its drawn pixel among the `part`, and how much of the next one is
    /// mixed in, of 256.
    group: [(u32, u32); MOST],
}

/// The largest `of`.
const MOST: usize = 3;

impl Axis {
    /// Without `mix` a pixel over an edge gets the colour of the first.
    pub fn new(resolution: Resolution, screen: u32, mix: bool) -> Self {
        let (part, of) = resolution.ratio();
        let group = core::array::from_fn(|at| {
            let start = at as u32 * part;
            // This much of it, in `of`ths of a drawn pixel, lies beyond the first one's edge.
            let over = (start % of + part).saturating_sub(of);
            let next = if mix { over * 256 / part } else { 0 };
            (start / of, next)
        });
        Self {
            screen,
            drawn: resolution.of(screen),
            part,
            of,
            group,
        }
    }

    /// The drawn pixel for the screen's pixel `at`, and how much of the next one is mixed in, of 256.
    pub fn source(self, at: u32) -> (u32, u32) {
        let (first, part) = self.group[(at % self.of) as usize];
        let first = at / self.of * self.part + first;
        // Beside the last one there is nothing.
        (first, if first + 1 < self.drawn { part } else { 0 })
    }

    /// The screen's pixels that change with the drawn ones from `start` up to `end`, as start and end.
    pub fn shown(self, start: u32, end: u32) -> (u32, u32) {
        let [start, end, part, of] = [start, end, self.part, self.of].map(u64::from);
        let to = (end * of).div_ceil(part).min(self.screen.into());
        ((start * of / part) as u32, to as u32)
    }
}

/// Two pixels, or two pairs of them, with four channels of 8 bits: `part` of 256 is `next`.
pub fn mix(first: u64, next: u64, part: u32) -> u64 {
    const EVEN: u64 = 0x00ff_00ff_00ff_00ff;
    let (rest, part) = (u64::from(256 - part), u64::from(part));
    let low = (first & EVEN) * rest + (next & EVEN) * part;
    let high = ((first >> 8) & EVEN) * rest + ((next >> 8) & EVEN) * part;
    ((low >> 8) & EVEN) | (high & !EVEN)
}

/// The screen's pixels from `start` on, of one drawn row.
pub fn row(axis: Axis, drawn: &[u32], start: u32, out: &mut [u32]) {
    let one = |at: u32, pixel: &mut u32| {
        let (first, part) = axis.source(at);
        let first = first as usize;
        *pixel = match part {
            0 => drawn[first],
            part => mix(drawn[first].into(), drawn[first + 1].into(), part) as u32,
        };
    };
    // Up to where a group begins, then whole groups, then the rest.
    let head = (start.next_multiple_of(axis.of) - start) as usize;
    let (head, body) = out.split_at_mut(head.min(out.len()));
    for (at, pixel) in (start..).zip(&mut *head) {
        one(at, pixel);
    }
    let start = start + head.len() as u32;
    let groups = &drawn[((start / axis.of * axis.part) as usize).min(drawn.len())..];
    let mixed =
        |first: u32, next: u32, at: usize| mix(first.into(), next.into(), axis.group[at].1) as u32;
    let done = match (axis.part, axis.of) {
        (1, 2) => {
            let pairs = body.as_chunks_mut::<2>().0.iter_mut().zip(groups);
            pairs.map(|(out, &a)| *out = [a, a]).count() * 2
        }
        (2, 3) => {
            let groups = groups.as_chunks::<2>().0;
            let groups = body.as_chunks_mut::<3>().0.iter_mut().zip(groups);
            groups
                .map(|(out, &[a, b])| *out = [a, mixed(a, b, 1), b])
                .count()
                * 3
        }
        _ => 0,
    };
    for (at, pixel) in (start + done as u32..).zip(&mut body[done..]) {
        one(at, pixel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LENGTHS: [u32; 8] = [800, 1050, 1080, 1366, 1367, 1920, 2160, 3840];

    fn part(percent: u16) -> Resolution {
        Resolution::percent(percent).unwrap()
    }

    fn axes() -> impl Iterator<Item = Axis> {
        LENGTHS.into_iter().flat_map(|screen| {
            let parts = Resolution::STEPS.into_iter().map(part);
            parts.flat_map(move |part| [true, false].map(|mix| Axis::new(part, screen, mix)))
        })
    }

    #[test]
    fn every_drawn_pixel_is_shown_and_only_where_it_is_said_to_be() {
        for axis in axes() {
            let mut seen = vec![false; axis.drawn as usize];
            for at in 0..axis.screen {
                let (first, part) = axis.source(at);
                for used in first..=first + u32::from(part != 0) {
                    seen[used as usize] = true;
                    let (from, to) = axis.shown(used, used + 1);
                    assert!((from..to).contains(&at), "{used} at {at}");
                }
            }
            let of = (axis.drawn, axis.screen);
            // Without mixing, the last can lie wholly behind the edge.
            let hidden = seen.iter().filter(|seen| !**seen).count();
            assert!(hidden <= usize::from(axis.group[1].1 == 0), "{of:?}");
            assert_eq!(axis.shown(0, axis.drawn), (0, axis.screen), "{of:?}");
        }
    }

    #[test]
    fn half_the_resolution_repeats_each_pixel() {
        for screen in [800, 1366, 1367, 2160] {
            let axis = Axis::new(part(50), screen, true);
            for at in 0..screen {
                assert_eq!(axis.source(at), (at / 2, 0), "{screen}");
            }
        }
    }

    #[test]
    fn only_pixels_over_an_edge_are_mixed() {
        let shown = |percent| {
            let axis = Axis::new(part(percent), 2160, true);
            (0..4).map(|at| axis.source(at)).collect::<Vec<_>>()
        };
        assert_eq!(shown(67), [(0, 0), (0, 128), (1, 0), (2, 0)]);
        for axis in axes() {
            let drawn: Vec<u32> = (0..axis.drawn).map(|n| n * 0x0101).collect();
            for start in [0, 1, axis.screen / 2, axis.screen - 3] {
                let mut out = vec![0; (axis.screen - start) as usize];
                row(axis, &drawn, start, &mut out);
                for (at, pixel) in (start..).zip(out) {
                    let (first, part) = axis.source(at);
                    let next = drawn[(first + 1).min(axis.drawn - 1) as usize];
                    let wanted = mix(drawn[first as usize].into(), next.into(), part);
                    assert_eq!(pixel, wanted as u32, "{at}");
                }
            }
        }
    }

    #[test]
    fn mixing_keeps_the_channels_apart() {
        let [black, white] = [0, 0xffff_ffff_ffff_ffff];
        assert_eq!(mix(black, white, 0), black);
        assert_eq!(mix(white, black, 0), white);
        assert_eq!(mix(white, white, 100), white);
        assert_eq!(mix(black, white, 128), 0x7f7f_7f7f_7f7f_7f7f);
        assert_eq!(mix(0x00ff_0000, 0x0000_00ff, 64), 0x00bf_003f);
        // An area of one colour stays that colour.
        let axis = Axis::new(part(67), 2160, true);
        let mut out = [0; 90];
        row(axis, &[0x0012_3456; 1440], 1000, &mut out);
        assert_eq!(out, [0x0012_3456; 90]);
    }
}
