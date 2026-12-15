// SPDX-License-Identifier: MIT OR Apache-2.0

use super::buffers::Buffers;
use libtoren::Error;
use toren_gui_proto::{
    ClientMessage, CompositorEvent, CompositorMessage, Damage, Output, Rejection,
    control::{Request, Session},
};

pub struct Client {
    id: u64,
    session: Session,
    follow_up: FollowUp,
}

impl Client {
    pub fn new(id: u64, generation: u64, width: u32, height: u32) -> Option<Self> {
        Some(Self {
            id,
            session: Session::new(generation, width, height)?,
            follow_up: FollowUp::Idle,
        })
    }
}

/// A reply and its state changes. Dropping an undelivered reply drops its
/// donated capability and leaves the previous registration in place.
pub struct Reply<T> {
    pub message: CompositorMessage,
    client_id: u64,
    registration: Option<(u64, T)>,
    used: Option<u64>,
    presented: Option<u64>,
    now: u64,
}

pub trait PixelTransport<T> {
    fn output(&self, index: usize) -> Option<Output>;
    fn validate(&self, memory: &T) -> Result<bool, Error>;
    fn copy_and_check(&mut self, client: u64, memory: &T, frame: u64) -> Result<CopyResult, Error>;
}

#[cfg_attr(test, allow(dead_code))]
pub enum CopyResult {
    Copied,
    Presented(u64),
    Revoked,
    InvalidPixels,
    Unavailable,
}

pub struct Compositor<T> {
    buffers: Buffers<T>,
    damage: Damage,
}

impl<T> Compositor<T> {
    pub fn new(damage: Damage) -> Self {
        Self {
            buffers: Buffers::new(),
            damage,
        }
    }

    pub fn prepare(
        &mut self,
        client: &Client,
        request: Option<ClientMessage>,
        donated: Option<T>,
        now: u64,
        transport: &mut impl PixelTransport<T>,
    ) -> Result<Reply<T>, Error> {
        let mut reply = Reply {
            client_id: client.id,
            message: client
                .session
                .response(CompositorEvent::Rejected(Rejection::Malformed)),
            registration: None,
            used: None,
            presented: None,
            now,
        };
        reply.message = match client.session.route(request) {
            Request::Reply(message) => message,
            Request::Poll => client.session.response(client.follow_up.event()),
            Request::GetOutput { index } => client.session.response(CompositorEvent::Output {
                index,
                output: transport.output(index as usize),
            }),
            Request::RegisterBuffer { buffer } => {
                if let Some(memory) = donated {
                    let event = match self.buffers.check_capacity(client.id, buffer, now) {
                        Err(reason) => CompositorEvent::Rejected(reason),
                        Ok(()) if transport.validate(&memory)? => {
                            reply.registration = Some((buffer, memory));
                            CompositorEvent::BufferRegistered { buffer }
                        }
                        Ok(()) => CompositorEvent::Rejected(Rejection::Malformed),
                    };
                    client.session.response(event)
                } else {
                    reply.message
                }
            }
            Request::Submit {
                frame,
                buffer,
                configure_serial,
                damage,
            } => {
                let event = if client.follow_up != FollowUp::Idle {
                    CompositorEvent::Rejected(Rejection::Session)
                } else if configure_serial != 0 || damage != self.damage {
                    CompositorEvent::Rejected(Rejection::Malformed)
                } else if let Some(memory) = self.buffers.get(client.id, buffer) {
                    match transport.copy_and_check(client.id, memory, frame)? {
                        result @ (CopyResult::Copied | CopyResult::Presented(_)) => {
                            if let CopyResult::Presented(time) = result {
                                reply.presented = Some(time);
                            }
                            reply.used = Some(buffer);
                            CompositorEvent::Released { frame }
                        }
                        CopyResult::Revoked => {
                            self.buffers.remove(client.id, buffer);
                            CompositorEvent::Rejected(Rejection::UnknownBuffer)
                        }
                        CopyResult::InvalidPixels => {
                            CompositorEvent::Rejected(Rejection::Malformed)
                        }
                        CopyResult::Unavailable => {
                            CompositorEvent::Rejected(Rejection::PixelTransportUnavailable)
                        }
                    }
                } else {
                    CompositorEvent::Rejected(Rejection::UnknownBuffer)
                };
                client.session.response(event)
            }
        };
        Ok(reply)
    }

    pub fn delivered(&mut self, client: &mut Client, reply: Reply<T>) -> Result<(), Error> {
        if client.id != reply.client_id {
            return Err(Error::InvalidArgument);
        }
        if let Some((id, memory)) = reply.registration {
            self.buffers
                .insert(client.id, id, reply.now, memory)
                .map_err(|_| Error::InvalidArgument)?;
        }
        if let Some(id) = reply.used {
            self.buffers.refresh(client.id, id, reply.now);
        }
        client.session.delivered(reply.message);
        client
            .follow_up
            .delivered(reply.message.event, reply.presented);
        Ok(())
    }

    pub fn disconnect(&mut self, client: Client) {
        self.buffers.disconnect(client.id);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FollowUp {
    Idle,
    Outcome { frame: u64, presented: Option<u64> },
    Draw,
}

impl FollowUp {
    fn event(self) -> CompositorEvent {
        match self {
            Self::Idle => CompositorEvent::Rejected(Rejection::NoEvent),
            Self::Outcome {
                frame,
                presented: Some(monotonic_ns),
            } => CompositorEvent::Presented {
                frame,
                monotonic_ns,
            },
            Self::Outcome {
                frame,
                presented: None,
            } => CompositorEvent::Discarded { frame },
            Self::Draw => CompositorEvent::DrawNext,
        }
    }

    fn delivered(&mut self, event: CompositorEvent, presented: Option<u64>) {
        *self = match (*self, event) {
            (Self::Idle, CompositorEvent::Released { frame }) => Self::Outcome { frame, presented },
            (
                Self::Outcome { .. },
                CompositorEvent::Discarded { .. } | CompositorEvent::Presented { .. },
            ) => Self::Draw,
            (Self::Draw, CompositorEvent::DrawNext) => Self::Idle,
            (state, _) => state,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use toren_gui_proto::ClientEvent;

    const DAMAGE: Damage = Damage {
        x: 0,
        y: 0,
        width: 192,
        height: 80,
    };

    #[derive(Clone, Copy)]
    enum Buffer {
        Valid(u8),
        Revoked,
        Invalid,
        Unavailable,
    }

    struct HostPixels(Cell<Option<u8>>, [Output; 2]);

    impl PixelTransport<Buffer> for HostPixels {
        fn output(&self, index: usize) -> Option<Output> {
            self.1.get(index).copied()
        }

        fn validate(&self, memory: &Buffer) -> Result<bool, Error> {
            Ok(!matches!(memory, Buffer::Invalid))
        }

        fn copy_and_check(&mut self, _: u64, memory: &Buffer, _: u64) -> Result<CopyResult, Error> {
            Ok(match memory {
                Buffer::Valid(pixel) => {
                    self.0.set(Some(*pixel));
                    CopyResult::Copied
                }
                Buffer::Revoked => CopyResult::Revoked,
                Buffer::Invalid => CopyResult::InvalidPixels,
                Buffer::Unavailable => CopyResult::Unavailable,
            })
        }
    }

    struct Harness {
        compositor: Compositor<Buffer>,
        transport: HostPixels,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                compositor: Compositor::new(DAMAGE),
                transport: HostPixels(
                    Cell::new(None),
                    [
                        Output {
                            id: 1,
                            x: 0,
                            y: 0,
                            width: 1920,
                            height: 1080,
                        },
                        Output {
                            id: 2,
                            x: -1280,
                            y: 0,
                            width: 1280,
                            height: 720,
                        },
                    ],
                ),
            }
        }

        fn call(
            &mut self,
            client: &mut Client,
            event: ClientEvent,
            cap: Option<Buffer>,
        ) -> CompositorEvent {
            let reply = self.prepare(client, event, cap);
            let event = reply.message.event;
            self.compositor.delivered(client, reply).unwrap();
            event
        }

        fn prepare(
            &mut self,
            client: &Client,
            event: ClientEvent,
            cap: Option<Buffer>,
        ) -> Reply<Buffer> {
            self.compositor
                .prepare(
                    client,
                    Some(ClientMessage {
                        generation: 0,
                        event,
                    }),
                    cap,
                    0,
                    &mut self.transport,
                )
                .unwrap()
        }
    }

    const REGISTER: ClientEvent = ClientEvent::RegisterBuffer { buffer: 1 };
    const SUBMIT: ClientEvent = ClientEvent::Submit {
        buffer: 1,
        frame: 1,
        configure_serial: 0,
        damage: DAMAGE,
    };

    #[test]
    fn output_enumeration_checks_session_and_preserves_startup() {
        let mut host = Harness::new();
        let mut client = Client::new(0, 0, 192, 80).unwrap();
        assert_eq!(
            host.call(&mut client, ClientEvent::GetOutput { index: 0 }, None),
            CompositorEvent::Rejected(Rejection::Session),
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::Connect, None),
            CompositorEvent::Connected
        );
        assert!(matches!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Configure { .. },
        ));
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::DrawNext
        );
        for index in 0..=2 {
            let expected = host.transport.1.get(index as usize).copied();
            assert_eq!(
                host.call(&mut client, ClientEvent::GetOutput { index }, None),
                CompositorEvent::Output {
                    index,
                    output: expected
                },
            );
        }
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent),
        );
    }

    #[test]
    fn interleaved_clients_keep_buffers_lifecycle_and_disconnect_independent() {
        let mut host = Harness::new();
        let mut first = Client::new(0, 0, 192, 80).unwrap();
        let mut second = Client::new(1, 0, 192, 80).unwrap();
        for client in [&mut first, &mut second] {
            assert_eq!(
                host.call(client, ClientEvent::Connect, None),
                CompositorEvent::Connected
            );
        }
        for client in [&mut second, &mut first] {
            assert_eq!(
                host.call(client, ClientEvent::NextEvent, None),
                CompositorEvent::Configure {
                    width: 192,
                    height: 80,
                    serial: 0,
                    state: toren_gui_proto::WindowState::Normal,
                }
            );
            assert_eq!(
                host.call(client, ClientEvent::NextEvent, None),
                CompositorEvent::DrawNext
            );
        }

        {
            let lost_reply = host.prepare(&first, REGISTER, Some(Buffer::Valid(10)));
            assert_eq!(
                lost_reply.message.event,
                CompositorEvent::BufferRegistered { buffer: 1 }
            );
        }
        let wrong_endpoint = host.prepare(&first, REGISTER, Some(Buffer::Valid(10)));
        assert_eq!(
            host.compositor.delivered(&mut second, wrong_endpoint),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            host.call(&mut first, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut first, REGISTER, Some(Buffer::Valid(11))),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
        assert_eq!(
            host.call(&mut second, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut second, REGISTER, Some(Buffer::Valid(22))),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );

        assert_eq!(
            host.call(&mut first, SUBMIT, None),
            CompositorEvent::Released { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(11));
        assert_eq!(
            host.call(&mut second, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
        assert_eq!(
            host.call(&mut second, SUBMIT, None),
            CompositorEvent::Released { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(22));

        host.compositor.disconnect(first);
        assert!(host.compositor.buffers.get(0, 1).is_none());
        assert_eq!(
            host.call(&mut second, ClientEvent::NextEvent, None),
            CompositorEvent::Discarded { frame: 1 }
        );
        assert_eq!(
            host.call(&mut second, ClientEvent::NextEvent, None),
            CompositorEvent::DrawNext
        );
        assert_eq!(
            host.call(&mut second, SUBMIT, None),
            CompositorEvent::Released { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(22));
    }

    #[test]
    fn failed_copies_do_not_consume_a_draw_or_release_a_frame() {
        let mut host = Harness::new();
        let mut client = Client::new(0, 0, 192, 80).unwrap();
        host.call(&mut client, ClientEvent::Connect, None);
        host.call(&mut client, ClientEvent::NextEvent, None);
        host.call(&mut client, ClientEvent::NextEvent, None);

        assert_eq!(
            host.call(&mut client, REGISTER, Some(Buffer::Invalid)),
            CompositorEvent::Rejected(Rejection::Malformed)
        );
        assert_eq!(
            host.call(&mut client, REGISTER, Some(Buffer::Revoked)),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
        assert_eq!(
            host.call(&mut client, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut client, REGISTER, Some(Buffer::Unavailable)),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
        assert_eq!(
            host.call(&mut client, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::PixelTransportUnavailable)
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
    }
}
