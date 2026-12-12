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

#[cfg(any(target_os = "none", test))]
mod compositor;

#[cfg(any(target_os = "none", test))]
mod connections;

#[cfg(target_os = "none")]
mod target {
    use super::compositor::{Client, Compositor, CopyResult, PixelTransport};
    use super::connections::{
        ConnectionStatus, INPUT_READY, endpoint_bit, finish_reply, receive_error,
        serve_connections, service_input,
    };
    use super::pixels::{DAMAGE, Pixels};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get,
        debug_write, input_bind, input_read, rights, startup::Startup,
    };
    use toren_gui_proto::{ClientMessage, MAX_ENCODED};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        if run_session(start).is_ok() {
            return 0;
        }
        let _ = debug_write("gui-control-server: FAIL\n");
        1
    }

    fn run_session(start: Startup<'_>) -> Result<(), Error> {
        let mut connections = [const { None }; 8];
        if let Some(handle) = start.capability("gui-control") {
            connections[0] = Some(Connection::new(handle, 0)?);
        } else {
            for (index, name) in [
                "client1", "client2", "client3", "client4", "client5", "client6", "client7",
                "client8",
            ]
            .iter()
            .enumerate()
            {
                if let Some(handle) = start.capability(name) {
                    connections[index] = Some(Connection::new(handle, index as u64)?);
                }
            }
        }
        if connections.iter().all(Option::is_none) {
            return Err(Error::InvalidArgument);
        }
        serve(&mut connections, start.capability("input"))
    }

    struct Connection {
        endpoint: Endpoint,
        client: Client,
    }

    impl Connection {
        fn new(handle: Handle, id: u64) -> Result<Self, Error> {
            let client =
                Client::new(id, 0, DAMAGE.width, DAMAGE.height).ok_or(Error::InvalidArgument)?;
            Ok(Self {
                endpoint: Endpoint(handle),
                client,
            })
        }
    }

    fn serve(
        connections: &mut [Option<Connection>],
        mut input: Option<Handle>,
    ) -> Result<(), Error> {
        let owned_notification = Notification::create()?;
        let notification = Notification(owned_notification.handle());
        let mut compositor = Compositor::new(DAMAGE);
        let mut storage = [0; MAX_ENCODED];
        for (index, connection) in connections.iter().enumerate() {
            if let Some(connection) = connection {
                connection
                    .endpoint
                    .bind(Some((notification, endpoint_bit(index)?)))?;
            }
        }
        service_input(
            &mut input,
            |handle| input_bind(handle, Some((notification, INPUT_READY))),
            disable_input,
        );
        serve_connections(
            connections,
            &mut compositor,
            |blocking| {
                let deadline = if blocking {
                    Deadline::Never
                } else {
                    Deadline::Now
                };
                let result = notification.wait(deadline);
                #[cfg(feature = "test-trace")]
                if blocking {
                    // Trace every return from a blocking wait, including errors.
                    let _ = debug_write("gui-control-server: wake\n");
                }
                let bits = match result {
                    Err(Error::WouldBlock) if !blocking => 0,
                    result => result?,
                };
                if bits & INPUT_READY != 0 {
                    service_input(&mut input, drain_input, disable_input);
                }
                Ok(bits & !INPUT_READY)
            },
            |connection, compositor| receive(connection, compositor, &mut storage),
            |connection, compositor| {
                let _ = connection.endpoint.bind(None);
                compositor.disconnect(connection.client);
                let _ = connection.endpoint.0.close();
            },
        )?;
        let _ = debug_write("gui-control-server: peer closed\n");
        Ok(())
    }

    fn receive(
        connection: &mut Connection,
        compositor: &mut Compositor<OwnedHandle>,
        storage: &mut [u8],
    ) -> Result<ConnectionStatus, Error> {
        let mut request = Message::new(storage)?;
        let mut token = match connection.endpoint.recv(&mut request, Deadline::Now) {
            Ok(token) => token,
            Err(error) => return receive_error(error),
        };
        let decoded = ClientMessage::read_with_attachment(&request).ok();
        let mut received = [const { None }; 4];
        for (slot, handle) in received.iter_mut().zip(request.caps()) {
            *slot = Some(OwnedHandle::from_received(handle));
        }
        let donated = decoded
            .and_then(|(_, attachment)| attachment)
            .and_then(|_| received[0].take());
        let reply = compositor.prepare(
            &connection.client,
            decoded.map(|(message, _)| message),
            donated,
            clock_get()?,
            &NativePixels,
        )?;
        drop(received);
        let mut message = Message::new(storage)?;
        reply
            .message
            .write_ipc(&mut message)
            .map_err(|_| Error::InvalidArgument)?;
        let fits = message.bytes().len() <= token.capacity();
        if !fits {
            message.set_len(0)?;
        }
        let sent = token.reply(message);
        finish_reply(
            sent,
            || {
                // A failed send can leave the token open. Retire it with an
                // empty response before closing this connection.
                if let Ok(empty) = Message::new(storage) {
                    let _ = token.reply(empty);
                }
            },
            || {
                if fits {
                    compositor.delivered(&mut connection.client, reply)?;
                }
                Ok(())
            },
        )
    }

    fn disable_input(handle: Handle) {
        let _ = input_bind(handle, None);
        let _ = handle.close();
        let _ = debug_write("gui-control-server: input disabled\n");
    }

    fn drain_input(input: Handle) -> Result<(), Error> {
        let mut events = [[0; 16]; 32];
        loop {
            let count = input_read(input, &mut events)?;
            if count == 0 {
                return Ok(());
            }
            // The headless demo traces key records for the boot test.
            // A visible compositor will route decoded events to its focus.
            #[cfg(feature = "test-trace")]
            if events[..count].iter().any(|event| event[0] == 1) {
                let _ = debug_write("gui-control-server: input key\n");
            }
        }
    }

    struct NativePixels;

    impl PixelTransport<OwnedHandle> for NativePixels {
        fn validate(&self, memory: &OwnedHandle) -> Result<bool, Error> {
            let handle = memory.handle();
            let Ok(info) = handle.info() else {
                return Ok(false);
            };
            if info.kind != 3 || info.rights != rights::READ | rights::MAP {
                return Ok(false);
            }
            let Ok(pixels) = map_read_only(handle) else {
                return Ok(false);
            };
            pixels.close()?;
            Ok(true)
        }

        fn copy_and_check(&self, memory: &OwnedHandle, frame: u64) -> Result<CopyResult, Error> {
            let pixels = match map_read_only(memory.handle()) {
                Ok(pixels) => pixels,
                Err(Error::CapRevoked | Error::InvalidHandle) => return Ok(CopyResult::Revoked),
                Err(_) => return Ok(CopyResult::Unavailable),
            };
            let valid = pixels.check(frame);
            pixels.close()?;
            Ok(if valid {
                CopyResult::Copied
            } else {
                CopyResult::InvalidPixels
            })
        }
    }

    fn map_read_only(handle: Handle) -> Result<Pixels, Error> {
        // SAFETY: The static single-threaded server uses the fixed arena for
        // one mapping at a time and closes it before accepting another.
        unsafe { Pixels::map(handle, false) }
    }
}
