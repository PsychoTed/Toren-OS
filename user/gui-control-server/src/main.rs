// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;

#[cfg(any(target_os = "none", test))]
mod buffers;

#[cfg(target_os = "none")]
mod target {
    use super::buffers::Buffers;
    use super::pixels::{DAMAGE, Pixels};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, OwnedHandle, clock_get, debug_write, rights,
        startup::Startup,
    };
    use toren_gui_proto::{
        ClientMessage, CompositorEvent, MAX_ENCODED, Rejection,
        control::{Request, Session},
    };

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        if let Some(handle) = start.capability("gui-control")
            && serve(Endpoint(handle)).is_ok()
        {
            return 0;
        }
        let _ = debug_write("gui-control-server: FAIL\n");
        1
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum FollowUp {
        Idle,
        Discard(u64),
        Draw,
    }

    impl FollowUp {
        fn event(self) -> CompositorEvent {
            match self {
                Self::Idle => CompositorEvent::Rejected(Rejection::NoEvent),
                Self::Discard(frame) => CompositorEvent::Discarded { frame },
                Self::Draw => CompositorEvent::DrawNext,
            }
        }

        fn delivered(&mut self, event: CompositorEvent) {
            *self = match (*self, event) {
                (Self::Idle, CompositorEvent::Released { frame }) => Self::Discard(frame),
                (Self::Discard(_), CompositorEvent::Discarded { .. }) => Self::Draw,
                (Self::Draw, CompositorEvent::DrawNext) => Self::Idle,
                (state, _) => state,
            };
        }
    }

    fn serve(endpoint: Endpoint) -> Result<(), Error> {
        // This demo is launched with a dedicated endpoint and a single generation.
        let mut session = Session::new(0, 192, 80).ok_or(Error::InvalidArgument)?;
        const CLIENT: u64 = 0;
        let mut buffers = Buffers::new();
        let mut follow_up = FollowUp::Idle;
        let mut storage = [0; MAX_ENCODED];
        loop {
            buffers.expire(clock_get()?);
            let mut request = Message::new(&mut storage)?;
            let mut token = match endpoint.recv(
                &mut request,
                buffers.deadline().map_or(Deadline::Never, Deadline::At),
            ) {
                Ok(token) => token,
                Err(Error::TimedOut) => continue,
                Err(Error::PeerDead) => {
                    buffers.disconnect(CLIENT);
                    let _ = debug_write("gui-control-server: peer closed\n");
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let decoded = ClientMessage::read_with_attachment(&request).ok();
            let mut received = [const { None }; 4];
            for (slot, handle) in received.iter_mut().zip(request.caps()) {
                *slot = Some(OwnedHandle::from_received(handle));
            }
            let now = clock_get()?;
            buffers.expire(now);
            let response = match session.route(decoded.map(|(message, _)| message)) {
                Request::Reply(reply) => reply,
                Request::Poll => session.response(follow_up.event()),
                Request::RegisterBuffer { buffer } => {
                    let memory = received[0].take().ok_or(Error::InvalidArgument)?;
                    session.response(register(&mut buffers, CLIENT, buffer, now, memory)?)
                }
                Request::Submit {
                    frame,
                    buffer,
                    damage,
                } => {
                    let event = if follow_up != FollowUp::Idle {
                        CompositorEvent::Rejected(Rejection::Session)
                    } else if damage != DAMAGE {
                        CompositorEvent::Rejected(Rejection::Malformed)
                    } else {
                        submit(&mut buffers, CLIENT, buffer, frame, now)?
                    };
                    session.response(event)
                }
            };
            drop(received);
            let mut reply = Message::new(&mut storage)?;
            response
                .write_ipc(&mut reply)
                .map_err(|_| Error::InvalidArgument)?;
            let registered = match response.event {
                CompositorEvent::BufferRegistered { buffer } => Some(buffer),
                _ => None,
            };
            if reply.bytes().len() > token.capacity() {
                if let Some(buffer) = registered {
                    buffers.remove(CLIENT, buffer);
                }
                // A short reply buffer must not leave the caller waiting.
                reply.set_len(0)?;
                match token.reply(reply) {
                    Ok(()) | Err(Error::PeerDead) => continue,
                    Err(error) => return Err(error),
                }
            }
            match token.reply(reply) {
                Ok(()) => {
                    session.delivered(response);
                    follow_up.delivered(response.event);
                }
                Err(Error::PeerDead) => {
                    // A timed-out call may also return PeerDead. Discard any
                    // registration whose acknowledgement did not arrive.
                    if let Some(buffer) = registered {
                        buffers.remove(CLIENT, buffer);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn register(
        buffers: &mut Buffers<OwnedHandle>,
        client: u64,
        buffer: u64,
        now: u64,
        memory: OwnedHandle,
    ) -> Result<CompositorEvent, Error> {
        let handle = memory.handle();
        let Ok(info) = handle.info() else {
            return Ok(CompositorEvent::Rejected(Rejection::Malformed));
        };
        if info.kind != 3 || info.rights != rights::READ | rights::MAP {
            return Ok(CompositorEvent::Rejected(Rejection::Malformed));
        }
        if let Err(reason) = buffers.check_capacity(client, buffer) {
            return Ok(CompositorEvent::Rejected(reason));
        }
        // Verify the exact fixed object size before assigning a budget slot.
        let Ok(pixels) = map_read_only(handle) else {
            return Ok(CompositorEvent::Rejected(Rejection::Malformed));
        };
        pixels.close()?;
        Ok(match buffers.insert(client, buffer, now, memory) {
            Ok(()) => CompositorEvent::BufferRegistered { buffer },
            Err(reason) => CompositorEvent::Rejected(reason),
        })
    }

    fn submit(
        buffers: &mut Buffers<OwnedHandle>,
        client: u64,
        buffer: u64,
        frame: u64,
        now: u64,
    ) -> Result<CompositorEvent, Error> {
        let Some(memory) = buffers.get(client, buffer) else {
            return Ok(CompositorEvent::Rejected(Rejection::UnknownBuffer));
        };
        let pixels = match map_read_only(memory.handle()) {
            Ok(pixels) => pixels,
            Err(Error::CapRevoked | Error::InvalidHandle) => {
                buffers.remove(client, buffer);
                return Ok(CompositorEvent::Rejected(Rejection::UnknownBuffer));
            }
            Err(_) => {
                return Ok(CompositorEvent::Rejected(
                    Rejection::PixelTransportUnavailable,
                ));
            }
        };
        let valid = pixels.check(frame);
        pixels.close()?;
        if !valid {
            return Ok(CompositorEvent::Rejected(Rejection::Malformed));
        }
        buffers.refresh(client, buffer, now);
        Ok(CompositorEvent::Released { frame })
    }

    fn map_read_only(handle: Handle) -> Result<Pixels, Error> {
        // SAFETY: The static single-threaded server uses the fixed arena for
        // one mapping at a time and closes it before accepting another.
        unsafe { Pixels::map(handle, false) }
    }
}
