// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a program draws on, and the arithmetic of its rectangles.

use crate::positioner::Positioner;
use crate::{Layer, PIXEL, Picture, Rect, Stretch};
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

/// More changed parts than this in one picture count as one large one.
const MAX_PARTS: usize = 32;
/// The widest and highest picture, in pixels.
pub const MAX_SIDE: i32 = 1 << 14;

pub struct Pool<M> {
    pub memory: M,
    pub len: u32,
}

/// A picture in a pool. All of it was inside when it was made, and pools only grow.
pub struct Buffer<M> {
    pub pool: Rc<RefCell<Pool<M>>>,
    pub offset: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub opaque: bool,
}

impl<M> Buffer<M> {
    /// Where the picture ends in its memory. `size`: its width, its height, and the bytes from one row to the next. `None` if it
    /// cannot be one.
    pub fn end(offset: u32, (width, height, stride): (i32, i32, u32)) -> Option<u32> {
        let sides = 1..=MAX_SIDE;
        let row = u32::try_from(width).ok()?.checked_mul(4)?;
        if !sides.contains(&width) || !sides.contains(&height) || stride < row {
            return None;
        }
        // The last row can be shorter than the others, but no program relies on it, and Weston refuses it.
        stride.checked_mul(height as u32)?.checked_add(offset)
    }

    /// All of it has to be inside.
    pub fn new(
        pool: Rc<RefCell<Pool<M>>>,
        offset: u32,
        (width, height, stride): (i32, i32, u32),
        opaque: bool,
    ) -> Buffer<M> {
        Buffer {
            pool,
            offset,
            width: width as u32,
            height: height as u32,
            stride,
            opaque,
        }
    }
}

/// `x`, `y`, `width` and `height` as the program wrote them.
pub type Area = [i32; 4];
/// A picture and its number.
pub type Numbered<M> = (u32, Rc<Buffer<M>>);

/// More pieces than this make a region everything.
const MAX_PIECES: usize = 64;

/// A part of a surface: where it takes the mouse.
#[derive(Clone, Default)]
pub struct Region {
    /// Added, or taken away again, in this order.
    pieces: Vec<(bool, Area)>,
    is_everything: bool,
}

impl Region {
    pub fn change(&mut self, added: bool, area: Area) {
        if self.pieces.len() >= MAX_PIECES {
            self.is_everything = true;
        } else {
            self.pieces.push((added, area));
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        let inside =
            |at: i32, start: i32, len: i32| (start..start.saturating_add(len)).contains(&at);
        let mut pieces = self.pieces.iter().rev();
        let last = pieces.find(|(_, [left, top, width, height])| {
            inside(x, *left, *width) && inside(y, *top, *height)
        });
        self.is_everything || last.is_some_and(|(added, _)| *added)
    }
}

/// The changes that the next `commit` brings.
pub struct Next<M> {
    /// The new picture with its number, or none.
    pub attached: Option<Option<Numbered<M>>>,
    pub scale: Option<u32>,
    /// As in [`Surface`]. `None` inside to go back to the whole picture, or to its own size.
    pub crop: Option<Option<[u32; 4]>>,
    pub size: Option<Option<[u32; 2]>>,
    pub geometry: Option<Area>,
    /// Where it takes the mouse. `None` inside for everywhere.
    pub input: Option<Option<Rc<Region>>>,
    /// What changed, in the program's units, and in pixels.
    pub damage: Vec<Area>,
    pub pixel_damage: Vec<Area>,
    /// `wl_callback`s that want to hear when to draw again.
    pub frames: Vec<u32>,
}

impl<M> Default for Next<M> {
    fn default() -> Self {
        Next {
            attached: None,
            scale: None,
            crop: None,
            size: None,
            geometry: None,
            input: None,
            damage: Vec::new(),
            pixel_damage: Vec::new(),
            frames: Vec::new(),
        }
    }
}

impl<M> Next<M> {
    /// These changes come after the ones that are here. Returns a picture that was never shown.
    pub fn add_later(&mut self, later: Next<M>) -> Option<Numbered<M>> {
        let unused = if later.attached.is_some() {
            core::mem::replace(&mut self.attached, later.attached).flatten()
        } else {
            None
        };
        self.scale = later.scale.or(self.scale);
        self.crop = later.crop.or(self.crop);
        self.size = later.size.or(self.size);
        self.geometry = later.geometry.or(self.geometry);
        self.input = later.input.or(self.input.take());
        for area in later.damage {
            add(&mut self.damage, area);
        }
        for area in later.pixel_damage {
            add(&mut self.pixel_damage, area);
        }
        self.frames.extend(later.frames);
        unused
    }
}

/// Add an area. What nobody has counted any more is all of the picture.
pub fn add(damage: &mut Vec<Area>, area: Area) {
    if damage.len() >= MAX_PARTS {
        damage.clear();
        damage.push([0, 0, i32::MAX, i32::MAX]);
    }
    damage.push(area);
}

/// What a surface is when it is a window (`xdg_toplevel`).
pub struct Shell {
    pub toplevel: u32,
    pub version: u32,
    pub decoration: Option<u32>,
    pub state: State,
    /// The numbers of what the program was told and has not said that it heard, in order.
    pub told: VecDeque<u32>,
    pub title: String,
    pub program: String,
    pub limits: ShellLimits,
}

#[derive(Default)]
pub struct ShellLimits {
    pub now: Limits,
    /// In use from the next `commit` on.
    pub next: Option<Limits>,
}

/// For the size, in the program's units. 0 for none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Limits {
    pub least: (u32, u32),
    pub most: (u32, u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// The host does not know of it yet.
    New,
    /// The program has not heard how large it is to be.
    Waiting,
    Ready,
    /// It shows a picture.
    Shown,
}

/// What a surface is when it is a part of another one (`wl_subsurface`).
pub struct Sub<M> {
    /// The `wl_subsurface`.
    pub object: u32,
    pub parent: u32,
    /// From the parent's corner, in units.
    pub at: [i32; 2],
    /// From the parent's next `commit` on.
    pub next_at: Option<[i32; 2]>,
    /// Its own `commit`s wait for the parent's.
    pub waits: bool,
    /// What waits.
    pub cached: Option<Next<M>>,
}

impl<M> Sub<M> {
    pub fn new(object: u32, parent: u32) -> Sub<M> {
        Sub {
            object,
            parent,
            at: [0, 0],
            next_at: None,
            waits: true,
            cached: None,
        }
    }
}

/// What a surface is when it is a menu (`xdg_popup`).
pub struct Popup {
    /// The `xdg_popup`.
    pub object: u32,
    /// The surface that it belongs to. 0 if it is dismissed.
    pub parent: u32,
    pub positioner: Positioner,
    pub state: State,
    /// As in [`Shell`], with the place for each.
    pub told: VecDeque<(u32, [i32; 2])>,
    /// Without its shadow, from the corner of the parent without its own.
    pub at: [i32; 2],
    /// From its next `commit` on.
    pub next_at: Option<[i32; 2]>,
    /// It gets the keys, and closes when the user goes elsewhere.
    pub takes_keys: bool,
    /// The program knows that it is closed, and only has to take it away.
    pub is_dismissed: bool,
}

impl Popup {
    pub fn new(object: u32, parent: u32, positioner: Positioner) -> Popup {
        Popup {
            object,
            parent,
            positioner,
            state: State::New,
            told: VecDeque::new(),
            at: [0, 0],
            next_at: None,
            takes_keys: false,
            is_dismissed: false,
        }
    }
}

/// A surface in its window, and where: from the corner of the window's own surface, in units.
#[derive(Clone, Copy)]
pub struct Place {
    pub surface: u32,
    pub at: [i32; 2],
}

pub struct Surface<M> {
    /// Its `xdg_surface`.
    pub xdg: Option<u32>,
    pub shell: Option<Shell>,
    pub sub: Option<Sub<M>>,
    pub popup: Option<Popup>,
    /// The program draws the window's title bar itself.
    pub own_bar: bool,
    /// The program wants the mouse to look like it.
    pub is_cursor: bool,
    /// The program wants the mouse to be held there.
    pub hold: Option<u32>,
    pub next: Next<M>,
    /// Its `wp_viewport`.
    pub viewport: Option<u32>,
    /// Its `wp_fractional_scale_v1`.
    pub fraction: Option<u32>,
    /// Pixels of its pictures for each of the program's units, as the program says.
    pub buffer_scale: u32,
    /// The part of its pictures that it shows, in 256ths of a unit.
    pub crop: Option<[u32; 4]>,
    /// The size in which it shows that, in units.
    pub size: Option<[u32; 2]>,
    /// Parts of a pixel for each unit, as [`Fit`] has them. All that counts in pixels here and in a window counts in those.
    pub scale: u32,
    pub geometry: Option<Area>,
    /// The part of the last picture that the window shows, and how it shows the picture.
    pub view: Option<(Rect, Fit)>,
    pub frames: Vec<u32>,
    pub input: Option<Rc<Region>>,
    /// The picture that it shows. Its number is 0 if the program has it back.
    pub held: Option<Numbered<M>>,
    /// What changed in the picture since it was last on the screen, in its pixels.
    pub damage: Vec<Rect>,
    /// Its parts from the lowest, and itself among them. Empty if it never had one.
    pub order: Vec<u32>,
    /// From its next `commit` on.
    pub next_order: Option<Vec<u32>>,
    /// For a window: its menus that are shown, in the order in which they opened.
    pub popups: Vec<u32>,
    /// For a window: what it showed the last time, from the lowest, and where in its pixels.
    pub shown: Vec<(Place, Area)>,
}

impl<M> Surface<M> {
    /// The order of the parts, to change it. `number` is the surface's own.
    pub fn coming_order(&mut self, number: u32) -> &mut Vec<u32> {
        let order = &self.order;
        self.next_order.get_or_insert_with(|| {
            if order.is_empty() {
                [number].into()
            } else {
                order.clone()
            }
        })
    }

    /// Remember that `part` changed.
    pub fn damage(&mut self, part: Rect) {
        if self.damage.len() >= 2 * MAX_PARTS {
            let whole = self.view.map(|(_, fit)| fit.whole());
            self.damage.clear();
            self.damage.extend(whole);
        } else {
            self.damage.push(part);
        }
    }
}

impl<M> Default for Surface<M> {
    fn default() -> Self {
        Surface {
            xdg: None,
            shell: None,
            sub: None,
            popup: None,
            own_bar: false,
            is_cursor: false,
            hold: None,
            next: Next::default(),
            viewport: None,
            fraction: None,
            buffer_scale: 1,
            crop: None,
            size: None,
            scale: PIXEL,
            geometry: None,
            view: None,
            frames: Vec::new(),
            input: None,
            held: None,
            damage: Vec::new(),
            order: Vec::new(),
            next_order: None,
            popups: Vec::new(),
            shown: Vec::new(),
        }
    }
}

/// So many units in pixels of this `scale`, to the nearest one.
pub fn pixels(units: i32, scale: u32) -> i64 {
    let parts = i64::from(units).saturating_mul(scale.into());
    let half = i64::from(PIXEL / 2);
    parts.saturating_add(half).div_euclid(i64::from(PIXEL))
}

/// So many pixels of this `scale` in units, to the nearest one.
pub fn units(pixels: u32, scale: u32) -> i32 {
    let parts = u64::from(pixels).saturating_mul(PIXEL.into());
    let half = u64::from(scale >> 1);
    let units = parts.saturating_add(half).checked_div(scale.into());
    units.map_or(0, |n| i32::try_from(n).unwrap_or(i32::MAX))
}

/// The pixels that show some of `area`, whose units have `scale` parts of one, and that are inside `view`. They count
/// from its corner.
pub fn clip(area: Area, scale: u32, view: Rect) -> Option<Rect> {
    let [x, y, width, height] = area.map(|n| i64::from(n).saturating_mul(scale.into()));
    let whole = i64::from(PIXEL);
    let cut = |start: i64, len: i64, from: u32, room: u32| {
        let end = start.saturating_add(len);
        let end = end
            .saturating_add(whole)
            .saturating_sub(1)
            .div_euclid(whole);
        let start = start.div_euclid(whole);
        let [start, end] = [start, end].map(|n| n.saturating_sub(from.into()));
        let end = end.clamp(0, room.into());
        let start = start.clamp(0, room.into());
        (start as u32, end.saturating_sub(start).max(0) as u32)
    };
    let (x, width) = cut(x, width, view.x, view.width);
    let (y, height) = cut(y, height, view.y, view.height);
    (width > 0 && height > 0).then_some(Rect {
        x,
        y,
        width,
        height,
    })
}

/// Where so many pixels from `start` on begin and end in others: `of` of them are as wide as `to` of the others.
pub fn both_ends(start: u32, len: u32, of: u32, to: u32) -> (i64, i64) {
    let end = u64::from(start).saturating_add(len.into());
    let [start, end] = [start.into(), end].map(|n: u64| n.saturating_mul(to.into()));
    let of = u64::from(of.max(1));
    let first = start.checked_div(of).unwrap_or(0);
    let clamp = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    (clamp(first), clamp(end.div_ceil(of)))
}

impl<M> Layer<'_, M> {
    /// The window's pixels that show some of `part`, which is in the picture's.
    pub(crate) fn shown(&self, part: Rect, scale: u32, window: Rect) -> Option<Rect> {
        let ends = |start, len, at: i32| {
            let (first, end) = both_ends(start, len, self.picture.scale, scale);
            (
                first.saturating_add(at.into()),
                end.saturating_add(at.into()),
            )
        };
        let cut = |(start, end): (i64, i64), room: u32| {
            let [start, end] = [start, end].map(|n| n.clamp(0, room.into()) as u32);
            (start, end.saturating_sub(start))
        };
        let (x, width) = cut(ends(part.x, part.width, self.x), window.width);
        let (y, height) = cut(ends(part.y, part.height, self.y), window.height);
        (width > 0 && height > 0).then_some(Rect {
            x,
            y,
            width,
            height,
        })
    }
}

/// How a surface shows its picture. Its pixels are the picture's own, if the program asks for nothing else
/// (`wp_viewport`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fit {
    pub width: u32,
    pub height: u32,
    /// Parts of a pixel for each of the program's units.
    pub scale: u32,
    /// The picture's pixel that is the first one here.
    corner: [u32; 2],
    /// If they are not the picture's own.
    stretch: Option<Stretch>,
}

impl Fit {
    /// `scale` is the picture's in whole pixels, `crop` in 256ths of a unit, `size` in units. `screen` is the scale
    /// that the program was told for this surface, if it can draw for any. The error is one of `wp_viewport`.
    pub fn new<M>(
        buffer: &Buffer<M>,
        scale: u32,
        crop: Option<[u32; 4]>,
        size: Option<[u32; 2]>,
        screen: Option<u32>,
    ) -> Result<Fit, (u32, &'static str)> {
        let whole = [buffer.width, buffer.height];
        if crop.is_none() && size.is_none() {
            return Ok(Fit {
                width: buffer.width,
                height: buffer.height,
                scale: scale.saturating_mul(PIXEL),
                corner: [0, 0],
                stretch: None,
            });
        }
        // In 256ths of the picture's pixels, whose sides are at most `MAX_SIDE`.
        let ends = whole.map(|side| side.saturating_mul(256));
        let (start, len) = match crop {
            Some(crop) => {
                let [x, y, width, height] = crop.map(|n| n.saturating_mul(scale));
                ([x, y], [width, height])
            }
            None => ([0, 0], ends),
        };
        let is_inside = |axis: usize| start[axis].saturating_add(len[axis]) <= ends[axis];
        if !is_inside(0) || !is_inside(1) {
            return Err((2, "a part that is not in the picture"));
        }
        let size = match (size, crop) {
            (Some(size), _) => size,
            (None, Some([_, _, width, height])) if width % 256 == 0 && height % 256 == 0 => {
                [width >> 8, height >> 8]
            }
            _ => return Err((1, "a part whose size is no whole number")),
        };
        let most = MAX_SIDE.unsigned_abs();
        if size.iter().any(|side| *side > most) {
            return Err((0, "a size that is too large"));
        }
        // Drawn for the screen: its pixels are the picture's. The program had to round the size, and how is its choice.
        let is_drawn_for = |screen: u32| {
            (0..2).all(|axis| {
                let parts = (len[axis] >> 8).saturating_mul(PIXEL);
                let meant = size[axis].saturating_mul(screen);
                let is_whole = start[axis].is_multiple_of(256) && len[axis].is_multiple_of(256);
                is_whole && parts.abs_diff(meant) < PIXEL
            })
        };
        if let Some(scale) = screen.filter(|screen| is_drawn_for(*screen)) {
            return Ok(Fit {
                width: len[0] >> 8,
                height: len[1] >> 8,
                scale,
                corner: start.map(|n| n >> 8),
                stretch: None,
            });
        }
        // As many pixels as it takes to show all that the picture has.
        let needed = |axis: usize| len[axis].div_ceil(size[axis].saturating_mul(256).max(1));
        let room = |axis: usize| most.checked_div(size[axis]).unwrap_or(1);
        let scale = needed(0).max(needed(1)).clamp(1, 8);
        let scale = scale.min(room(0)).min(room(1));
        let shown = size.map(|side| side.saturating_mul(scale));
        let is_same = |axis: usize| {
            start[axis].is_multiple_of(256) && len[axis] == shown[axis].saturating_mul(256)
        };
        let is_same = is_same(0) && is_same(1);
        Ok(Fit {
            width: shown[0],
            height: shown[1],
            scale: scale.saturating_mul(PIXEL),
            corner: if is_same {
                start.map(|n| n >> 8)
            } else {
                [0, 0]
            },
            stretch: (!is_same).then_some(Stretch {
                start,
                len,
                shown,
                first: [0, 0],
            }),
        })
    }

    pub fn whole(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// The part that a window shows: programs that draw their own shadows say where the window itself is.
    pub fn view(&self, geometry: Option<Area>) -> Rect {
        let whole = self.whole();
        let clamp = |n: i64| n.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        let area = geometry.map(|[x, y, width, height]| {
            let side = |start: i32, len: i32| {
                let first = pixels(start, self.scale);
                let end = pixels(start.saturating_add(len), self.scale);
                (clamp(first), clamp(end.saturating_sub(first)))
            };
            let ((x, width), (y, height)) = (side(x, width), side(y, height));
            [x, y, width, height]
        });
        area.and_then(|area| clip(area, PIXEL, whole))
            .unwrap_or(whole)
    }

    /// Where the picture's pixels `area` are here, with what is only partly in it.
    pub fn shows(&self, area: Area) -> Area {
        let [x, y, width, height] = area.map(i64::from);
        let axis = |axis: usize, at: i64, len: i64| {
            let end = at.saturating_add(len.max(0));
            let (first, end) = match &self.stretch {
                None => {
                    let corner = i64::from(self.corner[axis]);
                    (at.saturating_sub(corner), end.saturating_sub(corner))
                }
                Some(stretch) => (stretch.shows(axis, at), {
                    // The pixel after the last one that shows some of it.
                    let last = stretch.shows(axis, end);
                    last.saturating_add(1)
                }),
            };
            let clamp = |n: i64| n.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
            (clamp(first), clamp(end.saturating_sub(first)))
        };
        let ((x, width), (y, height)) = (axis(0, x, width), axis(1, y, height));
        [x, y, width, height]
    }

    /// The part `view` of the picture. `None` if it is not in the memory, which [`Fit::new`] made impossible.
    pub fn picture<'a, M>(
        &self,
        buffer: &Buffer<M>,
        memory: &'a M,
        view: Rect,
    ) -> Option<Picture<'a, M>> {
        let (column, row) = if self.stretch.is_some() {
            (0, 0)
        } else {
            let [x, y] = self.corner;
            (view.x.checked_add(x)?, view.y.checked_add(y)?)
        };
        let row = row.checked_mul(buffer.stride)?;
        let column = column.checked_mul(4)?;
        Some(Picture {
            memory,
            offset: buffer.offset.checked_add(row)?.checked_add(column)?,
            stride: buffer.stride,
            width: view.width,
            height: view.height,
            opaque: buffer.opaque,
            scale: self.scale,
            stretch: self.stretch.map(|stretch| Stretch {
                first: [view.x, view.y],
                ..stretch
            }),
        })
    }
}
