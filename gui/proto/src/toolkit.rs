// SPDX-License-Identifier: MIT OR Apache-2.0
//! Adapter for the control portion of a connected Toren window.

use libtoren::{Deadline, Endpoint, Message, clock_get, wire::DecodeError};
use toren_gui::{CloseDecision, Event, Size, WindowControl, WindowState, WindowTitle};

use crate::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, MAX_ENCODED, Rejection, Title,
};

const _: () = assert!(crate::MAX_TITLE_BYTES == toren_gui::MAX_TITLE_BYTES);

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Ipc(libtoren::Error),
    Wire(DecodeError),
    Rejected(Rejection),
    UnexpectedReply,
}

/// The caller owns endpoint lifetime, startup and buffer scheduling.
pub struct WindowEndpoint {
    endpoint: Endpoint,
    generation: u64,
}

impl WindowEndpoint {
    pub fn new(endpoint: Endpoint, generation: u64) -> Self {
        Self {
            endpoint,
            generation,
        }
    }

    fn call(&mut self, event: ClientEvent) -> Result<Option<CompositorEvent>, Error> {
        let mut storage = [0; MAX_ENCODED];
        let mut message = Message::new(&mut storage).map_err(Error::Ipc)?;
        ClientMessage {
            generation: self.generation,
            event,
        }
        .write_ipc(&mut message)
        .map_err(Error::Wire)?;
        let now = clock_get().map_err(Error::Ipc)?;
        let deadline = Deadline::At(now.saturating_add(5_000_000_000).min(u64::MAX - 1));
        self.endpoint
            .call(&mut message, deadline)
            .map_err(Error::Ipc)?;
        if message.bytes().is_empty() && message.caps().next().is_none() {
            return Ok(None);
        }
        let reply = CompositorMessage::read_ipc(&message).map_err(Error::Wire)?;
        if reply.generation != self.generation {
            return Err(Error::UnexpectedReply);
        }
        if let CompositorEvent::Rejected(reason) = reply.event {
            return Err(Error::Rejected(reason));
        }
        Ok(Some(reply.event))
    }
}

impl WindowControl for WindowEndpoint {
    type Error = Error;

    fn answer_close(
        &mut self,
        serial: u64,
        decision: CloseDecision,
    ) -> Result<Option<Event>, Error> {
        match self.call(close_answer(serial, decision))? {
            None => Ok(None),
            Some(CompositorEvent::SurfaceClosed) if decision == CloseDecision::Close => {
                Ok(Some(Event::SurfaceClosed))
            }
            _ => Err(Error::UnexpectedReply),
        }
    }

    fn apply_title(&mut self, title: WindowTitle<'_>) -> Result<(), Error> {
        let title = Title::new(title.as_str()).map_err(Error::Wire)?;
        match self.call(ClientEvent::SetTitle(title))? {
            Some(CompositorEvent::TitleSet) => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }
}

/// Translate window control messages after filtering by connection generation.
pub fn event(generation: u64, message: CompositorMessage) -> Option<Event> {
    if message.generation != generation {
        return None;
    }
    match message.event {
        CompositorEvent::CloseRequested { serial } => Some(Event::CloseRequested { serial }),
        CompositorEvent::Configure {
            width,
            height,
            serial,
            state,
            ..
        } => Some(Event::Configure {
            size: Size {
                width: usize::try_from(width).ok()?,
                height: usize::try_from(height).ok()?,
            },
            serial,
            state: match state {
                crate::WindowState::Normal => WindowState::Normal,
                crate::WindowState::Maximized => WindowState::Maximized,
                crate::WindowState::Fullscreen => WindowState::Fullscreen,
                crate::WindowState::Tiled => WindowState::Tiled,
                crate::WindowState::Desktop => WindowState::Desktop,
            },
        }),
        CompositorEvent::SurfaceClosed => Some(Event::SurfaceClosed),
        _ => None,
    }
}

fn close_answer(serial: u64, decision: CloseDecision) -> ClientEvent {
    ClientEvent::CloseAnswer {
        serial,
        decision: match decision {
            CloseDecision::Close => crate::CloseDecision::Close,
            CloseDecision::KeepOpen => crate::CloseDecision::KeepOpen,
            CloseDecision::Pending => crate::CloseDecision::Pending,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_event_conversion_preserves_serial_and_checks_generation() {
        let mut message = CompositorMessage {
            generation: 9,
            event: CompositorEvent::Configure {
                width: 160,
                height: 64,
                serial: 7,
                state: crate::WindowState::Maximized,
                scale: 100,
            },
        };
        assert_eq!(event(8, message), None);
        assert_eq!(
            event(9, message),
            Some(Event::Configure {
                size: Size {
                    width: 160,
                    height: 64
                },
                serial: 7,
                state: WindowState::Maximized,
            })
        );
        message.event = CompositorEvent::CloseRequested { serial: 23 };
        assert_eq!(
            event(9, message),
            Some(Event::CloseRequested { serial: 23 })
        );
        message.event = CompositorEvent::SurfaceClosed;
        assert_eq!(event(9, message), Some(Event::SurfaceClosed));
    }

    #[test]
    fn toolkit_close_decisions_preserve_wire_semantics() {
        for (decision, expected) in [
            (CloseDecision::Close, crate::CloseDecision::Close),
            (CloseDecision::KeepOpen, crate::CloseDecision::KeepOpen),
            (CloseDecision::Pending, crate::CloseDecision::Pending),
        ] {
            assert_eq!(
                close_answer(9, decision),
                ClientEvent::CloseAnswer {
                    serial: 9,
                    decision: expected
                }
            );
        }
    }
}
