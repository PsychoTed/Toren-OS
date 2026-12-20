// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(feature = "headless", feature = "app"))]
extern crate alloc;

#[cfg(feature = "app")]
pub mod app;
pub mod compositor;
#[cfg(feature = "headless")]
pub mod headless;
// Share the compiled default without linking the settings IPC client.
#[path = "../../user/toren-settings/src/night.rs"]
mod night;
mod ui;
mod window;

pub use ui::{Action, Demo, Key, Locale, Message, SemanticNode, SemanticWindow, Theme};
pub use window::{CloseDecision, MAX_TITLE_BYTES, WindowControl, WindowState, WindowTitle};

/// Opaque, process-unique identifier for one buffer submission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameId(u64);

impl FrameId {
    /// Client backends must allocate a fresh ID that survives surface replacement.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidSize,
    InvalidFrame,
    OutOfMemory,
    WouldBlock(WakeOn),
    PeerDead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeOn {
    SurfaceRelease,
    /// A client-budget notification, potentially caused by another surface.
    ClientBudget,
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

#[cfg(feature = "headless")]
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
    CloseRequested {
        serial: u64,
    },
    Configure {
        size: Size,
        serial: u64,
        state: WindowState,
    },
    SurfaceClosed,
    /// The backend emits an initial request when a connection is established
    /// and another when a hidden surface becomes visible, without a prior commit.
    DrawNext,
    Hidden,
    Presented {
        id: FrameId,
        monotonic_ns: u64,
    },
    Discarded(FrameId),
    Released(FrameId),
    ClientBudgetAvailable,
    PeerDead,
}

/// Conceptual client interface. Backends own buffer allocation and event delivery.
pub trait Surface {
    fn acquire(&mut self) -> Result<Frame<'_>, Error>;
    fn commit(&mut self, id: FrameId, damage: Damage) -> Result<(), Error>;
    /// Return a client buffer without submitting it.
    fn cancel(&mut self, id: FrameId) -> Result<(), Error>;
}
