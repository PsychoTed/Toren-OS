// SPDX-License-Identifier: MIT OR Apache-2.0

//! Where a menu goes (`xdg_positioner`): next to a part of the window that it belongs to, and inside of the room.

use crate::surface::Area;

/// How a menu is to be placed, in the program's units.
#[derive(Clone, Copy, Default)]
pub struct Positioner {
    pub size: [i32; 2],
    /// The part of the parent that it belongs to, for example a button.
    pub beside: Option<Area>,
    pub anchor: u32,
    pub gravity: u32,
    /// What may be done if it does not fit.
    pub changes: u32,
    pub offset: [i32; 2],
}

// Bits of `changes` for the first axis. The next bit is for the other one.
const SLIDE: u32 = 1;
const FLIP: u32 = 1 << 2;
const RESIZE: u32 = 1 << 4;

/// How many values `anchor` and `gravity` have.
pub const EDGES: u32 = 9;

/// The start, the middle, or the end of each axis: -1, 0 or 1.
fn sides(edge: u32) -> [i64; 2] {
    match edge {
        1 => [0, -1],
        2 => [0, 1],
        3 => [-1, 0],
        4 => [1, 0],
        5 => [-1, -1],
        6 => [-1, 1],
        7 => [1, -1],
        8 => [1, 1],
        _ => [0, 0],
    }
}

/// One axis of a menu.
struct Axis {
    /// What it belongs to: from where, and how long.
    beside: [i64; 2],
    anchor: i64,
    gravity: i64,
    offset: i64,
    len: i64,
}

impl Axis {
    /// Where it starts. `side` is 1, or -1 for the other side of what it belongs to.
    fn start(&self, side: i64) -> i64 {
        // How much of `len` is before its start, middle or end.
        let before = |len: i64, edge: i64| len.saturating_mul(edge.saturating_add(1)) / 2;
        let anchor = self.anchor.saturating_mul(side);
        let gravity = self.gravity.saturating_mul(side);
        let point = self.beside[0].saturating_add(before(self.beside[1], anchor));
        let point = point.saturating_add(self.offset);
        point.saturating_sub(before(self.len, gravity.saturating_neg()))
    }

    /// From where, and how long, so that it is between 0 and `room` if that can be.
    fn place(&self, changes: u32, room: i64) -> [i64; 2] {
        let end = |start: i64| start.saturating_add(self.len);
        let fits = |start: &i64| *start >= 0 && end(*start) <= room;
        let sides = [Some(1), (changes & FLIP != 0).then_some(-1)];
        let mut starts = sides.into_iter().flatten().map(|side| self.start(side));
        if let Some(start) = starts.find(fits) {
            return [start, self.len];
        }
        let mut start = self.start(1);
        if changes & SLIDE != 0 {
            // If it is too long, the end next to what it belongs to is seen.
            let last = room.saturating_sub(self.len);
            start = if self.gravity < 0 {
                start.max(0).min(last)
            } else {
                start.min(last).max(0)
            };
        }
        if changes & RESIZE != 0 {
            let (first, end) = (start.max(0), end(start).min(room));
            if end > first {
                return [first, end.saturating_sub(first)];
            }
        }
        [start, self.len]
    }
}

impl Positioner {
    /// `x`, `y`, `width` and `height` from the corner of the parent, which is at `parent` in a room of this size.
    /// `None` if the program has not said enough.
    pub fn place(&self, parent: [i32; 2], room: [i32; 2]) -> Option<Area> {
        let [x, y, width, height] = self.beside?;
        let beside = [[x, width], [y, height]];
        let (anchor, gravity) = (sides(self.anchor), sides(self.gravity));
        let axis = |i: usize| {
            let parent = i64::from(parent[i]);
            let axis = Axis {
                beside: [
                    parent.saturating_add(beside[i][0].into()),
                    beside[i][1].into(),
                ],
                anchor: anchor[i],
                gravity: gravity[i],
                offset: self.offset[i].into(),
                len: self.size[i].into(),
            };
            let [start, len] = axis.place(self.changes >> i, room[i].into());
            let clamp = |n: i64| n.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
            [clamp(start.saturating_sub(parent)), clamp(len)]
        };
        let ([x, width], [y, height]) = (axis(0), axis(1));
        (width > 0 && height > 0).then_some([x, y, width, height])
    }
}
