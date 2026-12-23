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
//! Written from the protocol's descriptions, `wayland.xml`, `xdg-shell.xml` and `xdg-decoration-unstable-v1.xml`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

extern crate alloc;

mod client;
pub mod keymap;
mod surface;
#[cfg(test)]
mod tests;
mod wire;

use core::ops::BitOr;

pub use client::{Button, Client, Ended, PointerEvent};

/// The name of a window, until [`Host::close`].
pub type Window = u32;

/// The keyboard layout.
pub use toren_keymap::Layout;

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
    /// How many pixels a unit of the program's sizes should have.
    pub scale: i32,
}

/// Pixels of a picture. `x` and `y` are inside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// What a window shows from now on. The pixels are 32 bits each, blue in the lowest, in the program's memory.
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
    /// Pixels for each unit of the program's sizes.
    pub scale: u32,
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
    /// A new file with this text and a zero after it, which the program can read and map, but not change for others.
    /// It gets it with [`Client::output_files`]. `None` without memory.
    fn text_file(&mut self, text: &str) -> Option<Self::File>;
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
    fn wish(&mut self, window: Window, wish: Wish);
    /// Copy the parts of the picture that changed. After this the program may draw on it again. If the size is
    /// a new one, `changed` is everything.
    fn show(&mut self, window: Window, picture: Picture<'_, Self::Memory>, changed: &[Rect]);
}
