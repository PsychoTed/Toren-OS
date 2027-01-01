// SPDX-License-Identifier: MIT OR Apache-2.0
//! Initial GUI session for a dedicated client endpoint.

use crate::{
    ClientEvent, ClientMessage, CloseDecision, CompositorEvent, CompositorMessage, Damage,
    PickRequest, PointerShape, Rejection, SizeSpec, Title, WindowAction, WindowState,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Startup {
    WaitingForConnect,
    Configure,
    DrawNext,
    Ready,
}

/// A validated request. The caller owns pixel transport and event scheduling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Reply(CompositorMessage),
    Poll,
    ReadKey,
    WaitEvent,
    SelectPointer,
    /// The caller replies with the window's current `Activity` and from
    /// then on queues each change.
    SelectActivity,
    /// The caller replies with the `Page` the user opened the app for.
    AskPage,
    /// The caller replies with the `Screen`'s own size in pixels.
    AskScreen,
    /// The caller checks the attached notification, then replies
    /// `WakeSelected` and raises `bits` in it when an event waits.
    SelectWake {
        bits: u64,
    },
    SetTitle(Title),
    /// Record the app's size wish. Allowed before the first `Configure`, so
    /// the caller can set the initial size with [`Session::set_size`], and
    /// later. The caller replies `SizeRequested`.
    RequestSize(SizeSpec),
    /// The caller decides, then replies `StateRequested` or
    /// `Rejected(NotAllowed)`.
    RequestState(WindowState),
    /// As `RequestState`, with the same replies.
    RequestAction(WindowAction),
    /// The caller draws this over the window's content from then on, and
    /// replies `StateRequested`.
    SetPointer(PointerShape),
    /// A file pick (ADR-0037). The caller checks the app's grants and the
    /// user-action rule, then replies `PickStarted` or a rejection.
    Pick(PickRequest),
    CloseAnswer {
        serial: u64,
        decision: CloseDecision,
    },
    GetOutput {
        index: u32,
    },
    RegisterBuffer {
        buffer: u64,
    },
    Submit {
        frame: u64,
        buffer: u64,
        configure_serial: u64,
        damage: Damage,
    },
}

/// One session on a dedicated endpoint. The generation is assigned by the
/// owner of the endpoint, then checked against every request.
pub struct Session {
    generation: u64,
    width: u32,
    height: u32,
    scale: u16,
    state: WindowState,
    startup: Startup,
}

impl Session {
    pub fn new(generation: u64, width: u32, height: u32) -> Option<Self> {
        (width != 0 && height != 0).then_some(Self {
            generation,
            width,
            height,
            scale: 100,
            state: WindowState::Normal,
            startup: Startup::WaitingForConnect,
        })
    }

    /// Check the application request without advancing session state. The
    /// caller commits the reply only after successfully delivering it.
    pub fn route(&self, request: Option<ClientMessage>) -> Request {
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
                    serial: 0,
                    state: self.state,
                    scale: self.scale,
                },
                (Startup::DrawNext, ClientEvent::NextEvent) => CompositorEvent::DrawNext,
                (Startup::Configure | Startup::Ready, ClientEvent::RequestSize(spec)) => {
                    return Request::RequestSize(spec);
                }
                (Startup::Ready, ClientEvent::RequestState(state)) => {
                    return Request::RequestState(state);
                }
                (Startup::Ready, ClientEvent::RequestAction(action)) => {
                    return Request::RequestAction(action);
                }
                (Startup::Ready, ClientEvent::SetPointer(shape)) => {
                    return Request::SetPointer(shape);
                }
                (Startup::Ready, ClientEvent::Pick(request)) => {
                    return Request::Pick(request);
                }
                (Startup::Ready, ClientEvent::SetTitle(title)) => {
                    return Request::SetTitle(title);
                }
                (Startup::Ready, ClientEvent::GetOutput { index }) => {
                    return Request::GetOutput { index };
                }
                (Startup::Ready, ClientEvent::RegisterBuffer { buffer }) => {
                    return Request::RegisterBuffer { buffer };
                }
                (Startup::Ready, ClientEvent::CloseAnswer { serial, decision }) => {
                    return Request::CloseAnswer { serial, decision };
                }
                (Startup::Ready, ClientEvent::WaitEvent) => return Request::WaitEvent,
                (Startup::Ready, ClientEvent::ReadKey) => return Request::ReadKey,
                (Startup::Ready, ClientEvent::SelectPointer) => return Request::SelectPointer,
                (Startup::Ready, ClientEvent::SelectActivity) => {
                    return Request::SelectActivity;
                }
                (Startup::Ready, ClientEvent::AskPage) => return Request::AskPage,
                (Startup::Ready, ClientEvent::AskScreen) => return Request::AskScreen,
                (Startup::Ready, ClientEvent::SelectWake { bits }) => {
                    return Request::SelectWake { bits };
                }
                (Startup::Ready, ClientEvent::NextEvent) => {
                    return Request::Poll;
                }
                (
                    Startup::Ready,
                    ClientEvent::Submit {
                        frame,
                        buffer,
                        configure_serial,
                        damage,
                    },
                ) => {
                    return Request::Submit {
                        frame,
                        buffer,
                        configure_serial,
                        damage,
                    };
                }
                _ => CompositorEvent::Rejected(Rejection::Session),
            },
        };
        Request::Reply(self.response(event))
    }

    /// Change the size of the first `Configure`, in physical pixels. Has no
    /// effect once that `Configure` was delivered. Zero sides are ignored.
    pub fn set_size(&mut self, width: u32, height: u32) {
        if width != 0
            && height != 0
            && matches!(
                self.startup,
                Startup::WaitingForConnect | Startup::Configure
            )
        {
            self.width = width;
            self.height = height;
        }
    }

    /// The state that the first `Configure` carries: `Normal` unless this is called.
    pub fn set_state(&mut self, state: WindowState) {
        self.state = state;
    }

    /// The output scale the first `Configure` carries (percent). Invalid
    /// scales are ignored.
    pub fn set_scale(&mut self, scale: u16) {
        if crate::valid_scale(scale) {
            self.scale = scale;
        }
    }

    /// The first `Configure` is not delivered yet, so [`Session::set_size`]
    /// still changes it.
    pub fn initial_size_open(&self) -> bool {
        matches!(
            self.startup,
            Startup::WaitingForConnect | Startup::Configure
        )
    }

    pub fn ready(&self) -> bool {
        self.startup == Startup::Ready
    }

    pub fn response(&self, event: CompositorEvent) -> CompositorMessage {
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
            (state, _) => state,
        };
    }
}
