// SPDX-License-Identifier: MIT OR Apache-2.0
//! Initial GUI session for a dedicated client endpoint.

use crate::{ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Rejection};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Startup {
    WaitingForConnect,
    Configure,
    DrawNext,
    Ready,
}

/// One session on a dedicated endpoint. The generation is assigned by the
/// owner of the endpoint, then checked against every request.
pub struct Session {
    generation: u64,
    width: u32,
    height: u32,
    startup: Startup,
}

impl Session {
    pub fn new(generation: u64, width: u32, height: u32) -> Option<Self> {
        (width != 0 && height != 0).then_some(Self {
            generation,
            width,
            height,
            startup: Startup::WaitingForConnect,
        })
    }

    /// Check the application request without advancing session state. The
    /// caller commits the reply only after successfully delivering it.
    pub fn reply(&self, request: Option<ClientMessage>) -> CompositorMessage {
        let event = match request {
            None => CompositorEvent::Rejected(Rejection::Malformed),
            Some(request) if request.generation != self.generation => {
                CompositorEvent::Rejected(Rejection::Session)
            }
            Some(request) => match (self.startup, request.event) {
                (Startup::WaitingForConnect, ClientEvent::Connect) => CompositorEvent::Connected,
                (Startup::Configure, ClientEvent::NextEvent) => CompositorEvent::Configure {
                    width: self.width,
                    height: self.height,
                },
                (Startup::DrawNext, ClientEvent::NextEvent) => CompositorEvent::DrawNext,
                (Startup::Ready, ClientEvent::NextEvent) => {
                    CompositorEvent::Rejected(Rejection::NoEvent)
                }
                (Startup::Ready, ClientEvent::Submit { .. }) => {
                    CompositorEvent::Rejected(Rejection::PixelTransportUnavailable)
                }
                _ => CompositorEvent::Rejected(Rejection::Session),
            },
        };
        CompositorMessage {
            generation: self.generation,
            event,
        }
    }

    pub fn delivered(&mut self, reply: CompositorMessage) {
        self.startup = match (self.startup, reply.event) {
            (Startup::WaitingForConnect, CompositorEvent::Connected) => Startup::Configure,
            (Startup::Configure, CompositorEvent::Configure { .. }) => Startup::DrawNext,
            (Startup::DrawNext, CompositorEvent::DrawNext) => Startup::Ready,
            (Startup::Ready, CompositorEvent::Released { .. }) => Startup::DrawNext,
            (state, _) => state,
        };
    }
}
