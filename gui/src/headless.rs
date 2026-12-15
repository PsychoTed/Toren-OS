// SPDX-License-Identifier: MIT OR Apache-2.0
//! In-memory surface. The test driver explicitly controls presentation and release.

use alloc::{string::String, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

use crate::{
    CloseDecision, Damage, Error, Event, Frame, FrameId, Size, Surface, WakeOn, WindowControl,
    WindowTitle,
};

static NEXT_FRAME: AtomicU64 = AtomicU64::new(1);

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
    copied: Vec<(FrameId, Vec<[u8; 4]>)>,
    generation: u64,
    connected: bool,
    visible: bool,
    last_close_serial: u64,
    pending_close: Option<u64>,
    title: String,
}

impl Headless {
    pub fn new(size: Size) -> Result<Self, Error> {
        let count = size.pixel_count()?;
        Ok(Self {
            size,
            buffers: [Buffer::new(count)?, Buffer::new(count)?],
            copied: Vec::new(),
            generation: 0,
            connected: true,
            visible: true,
            last_close_serial: 0,
            pending_close: None,
            title: String::new(),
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

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn copied_index(&self, id: FrameId) -> Option<usize> {
        self.copied.iter().position(|(frame, _)| *frame == id)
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
        self.check_connection()?;
        let visible = self.visible;
        if let Some(index) = self.copied_index(id) {
            if !visible {
                return Ok(None);
            }
            self.copied.swap_remove(index);
            return Ok(Some(Event::Presented { id, monotonic_ns }));
        }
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
        self.check_connection()?;
        if let Some(index) = self.copied_index(id) {
            self.copied.swap_remove(index);
            return Ok(Event::Discarded(id));
        }
        let buffer = self.buffer(id)?;
        if !matches!(buffer.state, State::Pending { .. }) {
            return Err(Error::InvalidFrame);
        }
        buffer.state = State::Discarded;
        Ok(Event::Discarded(id))
    }

    /// Reclaim a finished buffer, or copy a ready frame before reclaiming it early.
    pub fn release(&mut self, id: FrameId) -> Result<Event, Error> {
        match self.buffer(id)?.state {
            State::Pending { ready: true } => {
                self.copied.try_reserve(1).map_err(|_| Error::OutOfMemory)?;
                let pixels = &self.buffer(id)?.pixels;
                let mut copy = Vec::new();
                copy.try_reserve_exact(pixels.len())
                    .map_err(|_| Error::OutOfMemory)?;
                copy.extend_from_slice(pixels);
                self.copied.push((id, copy));
            }
            State::Presented | State::Discarded => {}
            _ => return Err(Error::InvalidFrame),
        }
        self.buffer(id)?.state = State::Free;
        Ok(Event::Released(id))
    }

    /// Inspect pixels that the simulated compositor may read.
    pub fn pixels(&mut self, id: FrameId) -> Result<&[[u8; 4]], Error> {
        self.check_connection()?;
        if let Some(index) = self.copied_index(id) {
            return Ok(&self.copied[index].1);
        }
        let buffer = self.buffer(id)?;
        if !matches!(
            buffer.state,
            State::Pending { ready: true } | State::Presented
        ) {
            return Err(Error::InvalidFrame);
        }
        Ok(&buffer.pixels)
    }

    /// Generate one close request. A repeated request keeps its serial
    /// until the app answers or the headless driver retires the surface.
    pub fn request_close(&mut self) -> Result<Event, Error> {
        self.check_connection()?;
        let serial = match self.pending_close {
            Some(serial) => serial,
            None => {
                let serial = self
                    .last_close_serial
                    .checked_add(1)
                    .ok_or(Error::InvalidFrame)?;
                self.last_close_serial = serial;
                self.pending_close = Some(serial);
                serial
            }
        };
        Ok(Event::CloseRequested { serial })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn disconnect(&mut self) -> Result<Event, Error> {
        self.check_connection()?;
        self.connected = false;
        self.pending_close = None;
        self.title.clear();
        self.copied.clear();
        for buffer in &mut self.buffers {
            buffer.state = State::Free;
        }
        Ok(Event::PeerDead)
    }

    pub fn reconnect(&mut self) -> Result<Event, Error> {
        if self.connected {
            return Err(Error::InvalidFrame);
        }
        self.generation = self.generation.checked_add(1).ok_or(Error::InvalidFrame)?;
        self.connected = true;
        self.visible = true;
        Ok(Event::Connected)
    }
}

impl WindowControl for Headless {
    type Error = Error;

    fn answer_close(
        &mut self,
        serial: u64,
        decision: CloseDecision,
    ) -> Result<Option<Event>, Error> {
        self.check_connection()?;
        if self.pending_close != Some(serial) {
            return Ok(None);
        }
        match decision {
            CloseDecision::Close => {
                self.disconnect()?;
                Ok(Some(Event::SurfaceClosed))
            }
            CloseDecision::KeepOpen => {
                self.pending_close = None;
                Ok(None)
            }
            CloseDecision::Pending => Ok(None),
        }
    }

    fn apply_title(&mut self, title: WindowTitle<'_>) -> Result<(), Error> {
        self.check_connection()?;
        let title = title.as_str();
        self.title
            .try_reserve(title.len().saturating_sub(self.title.len()))
            .map_err(|_| Error::OutOfMemory)?;
        self.title.clear();
        self.title.push_str(title);
        Ok(())
    }
}

impl Surface for Headless {
    fn acquire(&mut self) -> Result<Frame<'_>, Error> {
        self.check_connection()?;
        let buffer = self
            .buffers
            .iter_mut()
            .find(|buffer| buffer.state == State::Free)
            .ok_or(Error::WouldBlock(WakeOn::SurfaceRelease))?;
        let next = NEXT_FRAME
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| Error::InvalidFrame)?;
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
