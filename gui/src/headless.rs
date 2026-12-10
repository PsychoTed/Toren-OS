// SPDX-License-Identifier: MIT OR Apache-2.0
//! In-memory surface. The test driver explicitly controls presentation and release.

use alloc::vec::Vec;

use crate::{Damage, Error, Event, Frame, FrameId, Size, Surface};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Free,
    Drawing,
    Pending { ready: bool },
    Presented,
    Discarded,
}

struct Buffer {
    id: FrameId,
    state: State,
    pixels: Vec<[u8; 4]>,
}

impl Buffer {
    fn new(count: usize) -> Result<Self, Error> {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count)
            .map_err(|_| Error::OutOfMemory)?;
        pixels.resize(count, [0; 4]);
        Ok(Self {
            id: FrameId(0),
            state: State::Free,
            pixels,
        })
    }
}

/// Two buffers shared by the client and the simulated presentation path.
pub struct Headless {
    size: Size,
    buffers: [Buffer; 2],
    next_id: u64,
    connected: bool,
    visible: bool,
}

impl Headless {
    pub fn new(size: Size) -> Result<Self, Error> {
        let count = size.pixel_count()?;
        Ok(Self {
            size,
            buffers: [Buffer::new(count)?, Buffer::new(count)?],
            next_id: 0,
            connected: true,
            visible: true,
        })
    }

    fn check_connection(&self) -> Result<(), Error> {
        if self.connected {
            Ok(())
        } else {
            Err(Error::PeerDead)
        }
    }

    fn buffer(&mut self, id: FrameId) -> Result<&mut Buffer, Error> {
        self.check_connection()?;
        self.buffers
            .iter_mut()
            .find(|buffer| buffer.id == id && buffer.state != State::Free)
            .ok_or(Error::InvalidFrame)
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn draw_next(&self) -> Option<Event> {
        (self.connected && self.visible).then_some(Event::DrawNext)
    }

    /// The test compositor controls when the acquire point is signalled.
    pub fn signal_acquire(&mut self, id: FrameId) -> Result<(), Error> {
        let buffer = self.buffer(id)?;
        if !matches!(buffer.state, State::Pending { .. }) {
            return Err(Error::InvalidFrame);
        }
        buffer.state = State::Pending { ready: true };
        Ok(())
    }

    /// An unsignalled buffer cannot be read or presented.
    pub fn present(&mut self, id: FrameId, monotonic_ns: u64) -> Result<Option<Event>, Error> {
        let visible = self.visible;
        let buffer = self.buffer(id)?;
        match buffer.state {
            State::Pending { ready: true } if visible => {
                buffer.state = State::Presented;
                Ok(Some(Event::Presented { id, monotonic_ns }))
            }
            State::Pending { .. } => Ok(None),
            _ => Err(Error::InvalidFrame),
        }
    }

    pub fn discard(&mut self, id: FrameId) -> Result<Event, Error> {
        let buffer = self.buffer(id)?;
        if !matches!(buffer.state, State::Pending { .. }) {
            return Err(Error::InvalidFrame);
        }
        buffer.state = State::Discarded;
        Ok(Event::Discarded(id))
    }

    pub fn release(&mut self, id: FrameId) -> Result<Event, Error> {
        let buffer = self.buffer(id)?;
        if !matches!(buffer.state, State::Presented | State::Discarded) {
            return Err(Error::InvalidFrame);
        }
        buffer.state = State::Free;
        Ok(Event::Released(id))
    }

    /// Inspect pixels that the simulated compositor may read.
    pub fn pixels(&mut self, id: FrameId) -> Result<&[[u8; 4]], Error> {
        let buffer = self.buffer(id)?;
        if !matches!(
            buffer.state,
            State::Pending { ready: true } | State::Presented
        ) {
            return Err(Error::InvalidFrame);
        }
        Ok(&buffer.pixels)
    }

    pub fn disconnect(&mut self) -> Result<Event, Error> {
        self.check_connection()?;
        self.connected = false;
        for buffer in &mut self.buffers {
            buffer.state = State::Free;
        }
        Ok(Event::PeerDead)
    }

    pub fn reconnect(&mut self) -> Result<Event, Error> {
        if self.connected {
            return Err(Error::InvalidFrame);
        }
        self.connected = true;
        self.visible = true;
        Ok(Event::Connected)
    }
}

impl Surface for Headless {
    fn acquire(&mut self) -> Result<Frame<'_>, Error> {
        self.check_connection()?;
        let buffer = self
            .buffers
            .iter_mut()
            .find(|buffer| buffer.state == State::Free)
            .ok_or(Error::WouldBlockOnRelease)?;
        let next = self.next_id.checked_add(1).ok_or(Error::InvalidFrame)?;
        self.next_id = next;
        let id = FrameId(next);
        buffer.id = id;
        buffer.state = State::Drawing;
        Ok(Frame {
            id,
            size: self.size,
            pixels: &mut buffer.pixels,
        })
    }

    fn commit(&mut self, id: FrameId, damage: Damage) -> Result<(), Error> {
        let size = self.size;
        let buffer = self.buffer(id)?;
        if buffer.state != State::Drawing {
            return Err(Error::InvalidFrame);
        }
        if !damage.fits(size) {
            return Err(Error::InvalidSize);
        }
        buffer.state = State::Pending { ready: false };
        Ok(())
    }

    fn cancel(&mut self, id: FrameId) -> Result<(), Error> {
        let buffer = self.buffer(id)?;
        if buffer.state != State::Drawing {
            return Err(Error::InvalidFrame);
        }
        buffer.state = State::Free;
        Ok(())
    }
}
