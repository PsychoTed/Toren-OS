// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a program draws on, and the arithmetic of its rectangles.

use crate::positioner::Positioner;
use crate::{Layer, Picture, Rect};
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
    /// The program wants the mouse to look like it.
    pub is_cursor: bool,
    /// The program wants the mouse to be held there.
    pub hold: Option<u32>,
    pub next: Next<M>,
    pub scale: u32,
    pub geometry: Option<Area>,
    /// The part of the last picture that the window shows, and the whole picture's size.
    pub view: Option<(Rect, (u32, u32))>,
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
            let whole = self.held.as_ref().map(|(_, buffer)| buffer.whole());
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
            is_cursor: false,
            hold: None,
            next: Next::default(),
            scale: 1,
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

/// The pixels of `area`, whose units have `scale` pixels, that are inside `view`. They count from its corner.
pub fn clip(area: Area, scale: u32, view: Rect) -> Option<Rect> {
    let [x, y, width, height] = area.map(|n| i64::from(n).saturating_mul(scale.into()));
    let cut = |start: i64, len: i64, from: u32, room: u32| {
        let start = start.saturating_sub(from.into());
        let end = start.saturating_add(len).clamp(0, room.into());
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

impl<M> Buffer<M> {
    pub fn whole(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// The part that a window shows: programs that draw their own shadows say where the window itself is.
    pub fn view(&self, geometry: Option<Area>, scale: u32) -> Rect {
        let whole = self.whole();
        geometry
            .and_then(|area| clip(area, scale, whole))
            .unwrap_or(whole)
    }

    /// The part of the picture. `None` if it is not in the memory, which `create_buffer` made impossible.
    pub fn picture<'a>(&self, memory: &'a M, view: Rect, scale: u32) -> Option<Picture<'a, M>> {
        let row = view.y.checked_mul(self.stride)?;
        let column = view.x.checked_mul(4)?;
        Some(Picture {
            memory,
            offset: self.offset.checked_add(row)?.checked_add(column)?,
            stride: self.stride,
            width: view.width,
            height: view.height,
            opaque: self.opaque,
            scale,
        })
    }
}
