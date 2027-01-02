// SPDX-License-Identifier: MIT OR Apache-2.0

//! The window server's side of the Wayland protocol, for Linux programs whose windows are Toren windows
//! (docs/COMPATIBILITY.md, milestone 10).
//!
//! A [`Client`] is one connection of a program. It takes the bytes and the open files that the program sent,
//! keeps the program's objects, and has the bytes of the answers. What a window is, and how the program's
//! memory is reached, is up to the [`Host`]. So the same code runs on Toren and, for the tests, with real
//! programs on an ordinary Linux machine.
//!
//! Everything that a program sends is untrusted. One that breaks the protocol gets the error that the protocol has
//! for it, and its connection ends.
//!
//! Written from the protocol's descriptions, `wayland.xml`, `xdg-shell.xml`, `viewporter.xml`,
//! `linux-dmabuf-v1.xml` and `xdg-decoration-unstable-v1.xml`.
//! The older `org_kde_kwin_server_decoration` has only three requests and two events, and is written from its interface.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

extern crate alloc;

mod client;
pub mod keymap;
mod positioner;
mod surface;
#[cfg(test)]
mod tests;
mod wire;

use core::ops::BitOr;

pub use client::{Button, Client, Ended, PointerEvent, Types};

/// The name of a window, until [`Host::close`].
pub type Window = u32;

/// The keyboard layout.
pub use toren_keymap::Layout;

/// All scales here are in so many parts of a pixel for each unit of the program's sizes, as in `wp_fractional_scale_v1`:
/// a screen can have one and a quarter pixels for each.
pub const PIXEL: u32 = 120;

/// The screen that the program is told about.
#[derive(Clone, Copy, Debug)]
pub struct Screen {
    /// In pixels.
    pub width: i32,
    pub height: i32,
    /// In millimetres, 0 if that is not known.
    pub millimetres: (i32, i32),
    /// In thousandths of a hertz.
    pub refresh: i32,
    /// How many pixels a unit of the program's sizes should have, in parts ([`PIXEL`]).
    pub scale: u32,
    /// The number of the graphics card (`st_rdev`), if programs have one.
    pub card: Option<u64>,
}

/// Pixels of a picture. `x` and `y` are inside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The pixels are 32 bits each, blue in the lowest, in the program's memory.
/// The program can change them at any time.
#[derive(Debug)]
pub struct Picture<'a, M> {
    pub memory: &'a M,
    /// Where the first row starts, in bytes.
    pub offset: u32,
    /// Bytes from one row to the next, at least four for each pixel.
    pub stride: u32,
    /// In pixels. All rows are inside the memory.
    pub width: u32,
    pub height: u32,
    /// Without a meaning for the highest 8 bits. With them they are alpha, and the colours are already
    /// multiplied by it.
    pub opaque: bool,
    /// Pixels for each unit of the program's sizes, in parts ([`PIXEL`]).
    pub scale: u32,
    /// If its pixels are not the ones in the memory, one for one. [`Layer::source`] finds those.
    pub stretch: Option<Stretch>,
}

/// How a picture that is shown in another size than its own lies in the memory. In both directions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stretch {
    /// The part of the memory's picture that is shown, in 256ths of its pixels.
    pub(crate) start: [u32; 2],
    pub(crate) len: [u32; 2],
    /// In so many pixels.
    pub(crate) shown: [u32; 2],
    /// The one of them that is the [`Picture`]'s first.
    pub(crate) first: [u32; 2],
}

impl Stretch {
    /// The memory's pixel that is in the middle of pixel `at`. For all `at` it is one that is there.
    fn source(&self, axis: usize, at: u32) -> u32 {
        let [start, len, shown, first] =
            [self.start, self.len, self.shown, self.first].map(|pair| u64::from(pair[axis]));
        let halves = u64::from(at)
            .saturating_add(first)
            .saturating_mul(2)
            .saturating_add(1);
        let place = halves.saturating_mul(len);
        let place = place.checked_div(shown.saturating_mul(2)).unwrap_or(0);
        let place = start.saturating_add(place.min(len.saturating_sub(1)));
        (place >> 8) as u32
    }

    /// The shown pixel where the memory's pixel `at` starts. It can be outside.
    pub(crate) fn shows(&self, axis: usize, at: i64) -> i64 {
        let [start, len, shown] =
            [self.start, self.len, self.shown].map(|pair| i64::from(pair[axis]));
        let place = at.saturating_mul(256).saturating_sub(start);
        let place = place.saturating_mul(shown);
        place.checked_div_euclid(len).unwrap_or(0)
    }
}

/// A picture in a window.
#[derive(Debug)]
pub struct Layer<'a, M> {
    pub picture: Picture<'a, M>,
    /// Where its corner is, in the window's pixels. It can be outside, and the picture can reach over the edges.
    pub x: i32,
    pub y: i32,
}

/// What a window shows: its pictures from the lowest to the highest. Where there is none it is black.
#[derive(Debug)]
pub struct Content<'a, M> {
    /// In the window's pixels.
    pub width: u32,
    pub height: u32,
    /// The window's pixels for each unit of the program's sizes, in parts ([`PIXEL`]). A picture can have others.
    pub scale: u32,
    pub layers: &'a [Layer<'a, M>],
}

impl<M> Layer<'_, M> {
    /// The pixels of `part` of the window that the picture covers. `scale` is the window's.
    pub fn covers(&self, part: Rect, scale: u32) -> Option<Rect> {
        let Picture { width, height, .. } = self.picture;
        let whole = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let window = Rect {
            x: 0,
            y: 0,
            width: part.x.saturating_add(part.width),
            height: part.y.saturating_add(part.height),
        };
        let shown = self.shown(whole, scale, window)?;
        let cut = |start: u32, end: u32, from: u32| {
            (start.max(from), end.saturating_sub(start.max(from)))
        };
        let (x, width) = cut(shown.x, shown.x.saturating_add(shown.width), part.x);
        let (y, height) = cut(shown.y, shown.y.saturating_add(shown.height), part.y);
        (width > 0 && height > 0).then_some(Rect {
            x,
            y,
            width,
            height,
        })
    }

    /// The pixel of the picture that a pixel of the window shows, which has to be one that it covers.
    pub fn source(&self, x: u32, y: u32, scale: u32) -> (u32, u32) {
        let find = |at: u32, start: i32| {
            let inside = i64::from(at).saturating_sub(start.into()).max(0);
            let pixel = inside.saturating_mul(self.picture.scale.into());
            pixel.checked_div(scale.into()).unwrap_or(0) as u32
        };
        let (x, y) = (find(x, self.x), find(y, self.y));
        match &self.picture.stretch {
            Some(stretch) => (stretch.source(0, x), stretch.source(1, y)),
            None => (x, y),
        }
    }
}

/// How a window is. Combine them with `|`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct States(u32);

impl States {
    pub const MAXIMIZED: States = States(1 << 1);
    pub const FULLSCREEN: States = States(1 << 2);
    /// The user is changing the size.
    pub const RESIZING: States = States(1 << 3);
    /// It gets the keys.
    pub const ACTIVE: States = States(1 << 4);
}

impl BitOr for States {
    type Output = States;

    fn bitor(self, other: States) -> States {
        States(self.0 | other.0)
    }
}

/// What the mouse looks like over a window. The host draws it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PointerShape {
    Arrow,
    /// A beam, over text.
    Text,
    /// A hand, over a link.
    Hand,
    /// Something that is dragged to the left and right.
    Horizontal,
    /// Up and down.
    Vertical,
    /// Top left and bottom right.
    Falling,
    /// Bottom left and top right.
    Rising,
}

/// What a program asks for a window of its own. The host is free to do nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    Maximize(bool),
    Fullscreen(bool),
    Minimize,
    /// The user drags the window, or its edges, with a control of the program's own.
    Move,
    Resize,
}

/// Where the program's windows and memory are.
pub trait Host {
    /// An open file that came with a message.
    type File;
    /// Memory that the program shares.
    type Memory;

    /// The first `len` bytes of the file, to read them. `None` if the file is no memory or not that long: a
    /// program must not be able to make it shorter later.
    fn map(&mut self, file: Self::File, len: u32) -> Option<Self::Memory>;
    /// A new file with this in it, which the program can read and map, but not change for others.
    /// It gets it with [`Client::output_files`]. `None` without memory.
    fn new_file(&mut self, data: &[u8]) -> Option<Self::File>;
    /// The program made the file longer and wants to use `len` bytes. If it cannot be, `memory` stays.
    fn grow(&mut self, memory: &mut Self::Memory, len: u32) -> bool;

    /// A new window, which has nothing to show yet. Answer with [`Client::configure`], now or later: the
    /// program waits for that before it draws.
    fn open(&mut self, window: Window);
    /// The window is gone. The same name can come again for another one.
    fn close(&mut self, window: Window);
    /// Not more than one message holds, but anything else: a program can put there what it wants.
    fn set_title(&mut self, window: Window, title: &str);
    /// The name of the program's `.desktop` file, for its icon.
    fn set_program(&mut self, window: Window, name: &str);
    /// The limits for the size, in the program's units. 0 for none.
    fn set_limits(&mut self, window: Window, least: (u32, u32), most: (u32, u32));
    /// The program draws the title bar with the buttons itself, or does not after all. Before the window has something
    /// to show. Without this it wants one from the host.
    fn draws_own_bar(&mut self, window: Window, own: bool);
    fn wish(&mut self, window: Window, wish: Wish);
    /// The mouse is over the window, and is to look like this until the next call for the same window.
    fn set_pointer(&mut self, window: Window, shape: PointerShape);
    /// The program put something in the clipboard, or took it away. All programs, also this one, are to hear it with
    /// [`Client::set_clipboard`], and the one that had something there before with [`Client::lose_clipboard`].
    fn copy(&mut self, types: Option<Types>);
    /// The program wants what is in the clipboard written to the file: [`Client::write_clipboard`] of the program
    /// that put it there.
    fn paste(&mut self, form: &str, file: Self::File);
    /// Copy the parts of the window that changed. After this the program may draw on its pictures again. If the size
    /// is a new one, `changed` is everything.
    fn show(&mut self, window: Window, content: &Content<'_, Self::Memory>, changed: &[Rect]);
}
