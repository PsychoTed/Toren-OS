// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{buffers::Buffers, close::Close};
use libtoren::Error;
use toren_gui_proto::{
    ClientMessage, CloseDecision, CompositorEvent, CompositorMessage, Damage, Output, Rejection,
    control::{Request, Session},
};

pub struct Client {
    id: u64,
    session: Session,
    follow_up: FollowUp,
    close: Close,
}

impl Client {
    pub fn new(id: u64, generation: u64, width: u32, height: u32) -> Option<Self> {
        Some(Self {
            id,
            session: Session::new(generation, width, height)?,
            follow_up: FollowUp::Idle,
            close: Close::default(),
        })
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn request_close(&mut self, serial: u64, now: u64) {
        if self.session.ready() {
            self.close.request(serial, now);
        }
    }
    pub fn deadline(&self) -> Option<u64> {
        self.close.deadline()
    }
    pub fn expire(&mut self, now: u64) {
        self.close.expire(now);
    }
    pub fn prompt(&self) -> bool {
        self.close.prompt()
    }
    pub fn closed(&self) -> bool {
        self.close.closed()
    }
    pub fn wait_close(&mut self) {
        self.close.wait();
    }
}

/// A reply and its state changes. Dropping an undelivered reply drops its
/// donated capability and leaves the previous registration in place.
pub struct Reply<T> {
    pub message: CompositorMessage,
    pub empty: bool,
    close_answer: Option<CloseDecision>,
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
    pub const fn new(damage: Damage) -> Self {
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
            empty: false,
            close_answer: None,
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
            Request::Poll => client.session.response(
                client
                    .close
                    .event()
                    .unwrap_or_else(|| client.follow_up.event()),
            ),
            Request::CloseAnswer { serial, decision } => {
                if client.close.accepts(serial) {
                    reply.close_answer = Some(decision);
                    if decision == CloseDecision::Close {
                        client.session.response(CompositorEvent::SurfaceClosed)
                    } else {
                        reply.empty = true;
                        reply.message
                    }
                } else {
                    reply.empty = true;
                    reply.message
                }
            }
            Request::Submit {
                configure_serial, ..
            } if configure_serial != 0 => {
                reply.empty = true;
                reply.message
            }
            _ if client.closed() => client
                .session
                .response(CompositorEvent::Rejected(Rejection::Session)),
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
                damage,
                ..
            } => {
                let event = if damage.width == 0 || damage.height == 0 {
                    CompositorEvent::Rejected(Rejection::Malformed)
                } else if client.follow_up != FollowUp::Idle {
                    CompositorEvent::Rejected(Rejection::Session)
                } else if damage != self.damage {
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
        if let Some(decision) = reply.close_answer {
            client.close.answer(decision);
            if client.closed() {
                self.remove_surface(client);
            }
        }
        if reply.empty {
            return Ok(());
        }
        client.close.delivered(reply.message.event);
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

    pub fn confirm_close(&mut self, client: &mut Client) {
        if client.close.confirm() {
            self.remove_surface(client);
        }
    }

    fn remove_surface(&mut self, client: &mut Client) {
        self.buffers.disconnect(client.id);
        client.follow_up = FollowUp::Idle;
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

    fn ready(host: &mut Harness, id: u64) -> Client {
        let mut client = Client::new(id, 0, 192, 80).unwrap();
        host.call(&mut client, ClientEvent::Connect, None);
        for _ in 0..2 {
            host.call(&mut client, ClientEvent::NextEvent, None);
        }
        client
    }

    #[test]
    fn stale_configure_is_silent_even_with_an_outstanding_frame() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        assert_eq!(
            host.call(&mut client, SUBMIT, None),
            CompositorEvent::Released { frame: 1 },
        );
        let empty = Damage {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        for damage in [DAMAGE, empty] {
            let reply = host.prepare(
                &client,
                ClientEvent::Submit {
                    frame: 2,
                    buffer: u64::MAX,
                    configure_serial: 99,
                    damage,
                },
                None,
            );
            assert!(reply.empty);
            host.compositor.delivered(&mut client, reply).unwrap();
        }
        let zero_serial = ClientEvent::Submit {
            frame: 2,
            buffer: 1,
            configure_serial: 0,
            damage: empty,
        };
        assert_eq!(
            host.call(&mut client, zero_serial, None),
            CompositorEvent::Rejected(Rejection::Malformed)
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Discarded { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(11));
    }

    #[test]
    fn wait_keeps_the_same_serial_and_late_keep_open_cancels_it() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        client.request_close(1, 20);
        assert_eq!(client.id(), 0);
        assert!(client.deadline().is_some());
        let poll = ClientEvent::NextEvent;
        assert_eq!(
            host.call(&mut client, poll, None),
            CompositorEvent::CloseRequested { serial: 1 }
        );
        client.request_close(2, 21);
        assert!(client.prompt() && !client.closed());
        client.wait_close();
        assert!(!client.prompt());
        client.expire(u64::MAX);
        assert!(!client.prompt());
        for serial in [2, 1] {
            let reply = host.prepare(
                &client,
                ClientEvent::CloseAnswer {
                    serial,
                    decision: CloseDecision::KeepOpen,
                },
                None,
            );
            assert!(reply.empty);
            host.compositor.delivered(&mut client, reply).unwrap();
            assert_eq!(client.close.accepts(1), serial != 1);
        }
        client.request_close(3, 22);
        assert_eq!(
            host.call(&mut client, poll, None),
            CompositorEvent::CloseRequested { serial: 3 }
        );
    }

    #[test]
    fn pending_stops_timer_second_close_prompts_and_only_confirmation_forces_teardown() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let mut other = ready(&mut host, 1);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        host.call(&mut other, REGISTER, Some(Buffer::Valid(12)));
        host.compositor.confirm_close(&mut client);
        assert!(!client.closed());
        client.request_close(1, 1);
        host.call(&mut client, ClientEvent::NextEvent, None);
        let pending = ClientEvent::CloseAnswer {
            serial: 1,
            decision: CloseDecision::Pending,
        };
        host.call(&mut client, pending, None);
        assert_eq!(client.deadline(), None);
        client.expire(u64::MAX);
        assert!(!client.prompt());
        client.request_close(2, 2);
        assert!(client.prompt() && !client.closed());
        host.call(&mut client, pending, None);
        assert!(!client.prompt() && !client.closed());
        client.request_close(3, 3);
        host.compositor.confirm_close(&mut client);
        assert!(client.closed());
        assert!(host.compositor.buffers.get(0, 1).is_none());
        assert!(host.compositor.buffers.get(1, 1).is_some());
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::SurfaceClosed
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
    }

    #[test]
    fn timed_out_prompt_waits_for_user_or_a_delivered_app_close() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        client.request_close(1, 1);
        let poll = ClientEvent::NextEvent;
        let _undelivered = host.prepare(&client, poll, None);
        assert_eq!(
            host.call(&mut client, poll, None),
            CompositorEvent::CloseRequested { serial: 1 }
        );
        let deadline = client.deadline().unwrap();
        client.expire(deadline - 1);
        assert!(!client.prompt());
        client.expire(deadline);
        assert!(client.prompt() && !client.closed());
        client.wait_close();
        let close = ClientEvent::CloseAnswer {
            serial: 1,
            decision: CloseDecision::Close,
        };
        let lost = host.prepare(&client, close, None);
        assert_eq!(lost.message.event, CompositorEvent::SurfaceClosed);
        assert!(!client.closed());
        assert_eq!(
            host.call(&mut client, close, None),
            CompositorEvent::SurfaceClosed
        );
        assert!(client.closed());
    }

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
