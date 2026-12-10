// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod headless;
mod ui;

pub use ui::{Action, Demo, Key, Locale, Message, SemanticNode, SemanticWindow, Theme};

/// Opaque, surface-local identifier for one buffer submission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameId(u64);

impl FrameId {
    /// Backends must allocate a fresh identifier for each submission.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidSize,
    InvalidFrame,
    OutOfMemory,
    /// Wait for a release notification before asking for another buffer.
    WouldBlockOnRelease,
    PeerDead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Size {
    pub width: usize,
    pub height: usize,
}

impl Size {
    fn pixel_count(self) -> Result<usize, Error> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::InvalidSize);
        }
        self.width
            .checked_mul(self.height)
            .ok_or(Error::InvalidSize)
    }
}

/// Non-empty rectangular damage in buffer coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Damage {
    pub x: usize,
    pub y: usize,
    pub size: Size,
}

impl Damage {
    fn fits(self, bounds: Size) -> bool {
        self.size.pixel_count().is_ok()
            && self
                .x
                .checked_add(self.size.width)
                .is_some_and(|x| x <= bounds.width)
            && self
                .y
                .checked_add(self.size.height)
                .is_some_and(|y| y <= bounds.height)
    }
}

/// A writable buffer in the client phase. Pixels are premultiplied RGBA in sRGB.
pub struct Frame<'a> {
    pub id: FrameId,
    pub size: Size,
    pub pixels: &'a mut [[u8; 4]],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// A replacement surface is ready after peer loss.
    Connected,
    DrawNext,
    Hidden,
    Presented {
        id: FrameId,
        monotonic_ns: u64,
    },
    Discarded(FrameId),
    Released(FrameId),
    PeerDead,
}

/// Conceptual client interface. Backends own buffer allocation and event delivery.
pub trait Surface {
    fn acquire(&mut self) -> Result<Frame<'_>, Error>;
    fn commit(&mut self, id: FrameId, damage: Damage) -> Result<(), Error>;
    /// Return a client buffer without submitting it.
    fn cancel(&mut self, id: FrameId) -> Result<(), Error>;
}
