// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a program draws on, and the arithmetic of its rectangles.

use crate::{Picture, Rect};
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

/// The changes that the next `commit` brings.
pub struct Next<M> {
    /// The new picture with its number, or none.
    pub attached: Option<Option<(u32, Rc<Buffer<M>>)>>,
    pub scale: Option<u32>,
    pub geometry: Option<Area>,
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
            damage: Vec::new(),
            pixel_damage: Vec::new(),
            frames: Vec::new(),
        }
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

pub struct Surface<M> {
    /// Its `xdg_surface`.
    pub xdg: Option<u32>,
    pub shell: Option<Shell>,
    /// The program wants the mouse to look like it.
    pub is_cursor: bool,
    pub next: Next<M>,
    pub scale: u32,
    pub geometry: Option<Area>,
    /// The part of the last picture that the window shows, and the whole picture's size.
    pub view: Option<(Rect, (u32, u32))>,
    pub frames: Vec<u32>,
}

impl<M> Default for Surface<M> {
    fn default() -> Self {
        Surface {
            xdg: None,
            shell: None,
            is_cursor: false,
            next: Next::default(),
            scale: 1,
            geometry: None,
            view: None,
            frames: Vec::new(),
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

impl<M> Buffer<M> {
    /// The part that a window shows: programs that draw their own shadows say where the window itself is.
    pub fn view(&self, geometry: Option<Area>, scale: u32) -> Rect {
        let whole = Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        };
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
