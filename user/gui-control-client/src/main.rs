// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use libtoren::{Deadline, Endpoint, Message, clock_get, debug_write, startup::Startup};
    use toren_gui_proto::{
        ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Damage, MAX_ENCODED,
        Rejection,
    };

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let result = start
            .capability("gui-control")
            .ok_or("missing endpoint")
            .and_then(|handle| check(Endpoint(handle)));
        match result {
            Ok(()) => {
                let _ = debug_write("gui-control: OK\n");
                0
            }
            Err(check) => {
                let _ = debug_write("gui-control: FAIL ");
                let _ = debug_write(check);
                let _ = debug_write("\n");
                1
            }
        }
    }

    fn exchange(
        endpoint: Endpoint,
        encode: impl FnOnce(&mut Message<'_>) -> Result<(), libtoren::wire::DecodeError>,
        check: &'static str,
    ) -> Result<CompositorEvent, &'static str> {
        let mut storage = [0; MAX_ENCODED];
        let mut message = Message::new(&mut storage).map_err(|_| check)?;
        encode(&mut message).map_err(|_| check)?;
        let now = clock_get().map_err(|_| check)?;
        let deadline = Deadline::At(now.saturating_add(5_000_000_000).min(u64::MAX - 1));
        endpoint.call(&mut message, deadline).map_err(|_| check)?;
        let response = CompositorMessage::read_ipc(&message).map_err(|_| check)?;
        if response.generation != 0 {
            return Err(check);
        }
        Ok(response.event)
    }

    fn check(endpoint: Endpoint) -> Result<(), &'static str> {
        let expect = |generation, request, want, check| {
            let message = ClientMessage {
                generation,
                event: request,
            };
            let reply = exchange(endpoint, |out| message.write_ipc(out), check)?;
            (reply == want).then_some(()).ok_or(check)
        };
        // A compositor-only packet must never be accepted as a client request.
        let wrong_direction = CompositorMessage {
            generation: 0,
            event: CompositorEvent::Released { frame: 1 },
        };
        if exchange(
            endpoint,
            |out| wrong_direction.write_ipc(out),
            "wrong direction",
        )? != CompositorEvent::Rejected(Rejection::Malformed)
        {
            return Err("wrong direction");
        }
        expect(
            0,
            ClientEvent::Connect,
            CompositorEvent::Connected,
            "connect",
        )?;
        expect(
            1,
            ClientEvent::NextEvent,
            CompositorEvent::Rejected(Rejection::Session),
            "stale generation",
        )?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::Configure {
                width: 192,
                height: 80,
            },
            "configure",
        )?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::DrawNext,
            "draw request",
        )?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::Rejected(Rejection::NoEvent),
            "duplicate draw request",
        )?;
        expect(
            0,
            ClientEvent::Submit {
                frame: 1,
                buffer: 1,
                damage: Damage {
                    x: 0,
                    y: 0,
                    width: 192,
                    height: 80,
                },
            },
            CompositorEvent::Rejected(Rejection::PixelTransportUnavailable),
            "pixel transport",
        )
    }
}
