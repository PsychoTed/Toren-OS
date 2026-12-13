// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;

#[cfg(target_os = "none")]
mod display;

#[cfg(any(target_os = "none", test))]
mod buffers;

#[cfg(any(target_os = "none", test))]
mod compositor;

#[cfg(any(target_os = "none", test))]
mod connections;

#[cfg(any(target_os = "none", test))]
mod input;

#[cfg(any(target_os = "none", test))]
mod sak;

#[cfg(target_os = "none")]
mod target {
    use super::compositor::{Client, Compositor, CopyResult, PixelTransport};
    use super::connections::{
        ConnectionStatus, INPUT_READY, SessionError, endpoint_bit, finish_reply, receive_error,
        serve_connections,
    };
    use super::display::Display;
    use super::input::{Keyboard, Update, drain_batch};
    use super::pixels::{BYTES, DAMAGE, Pixels};
    use core::cell::Cell;
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get,
        debug_write, input_bind, input_read, rights, startup::Startup,
    };
    use toren_gui_proto::{ClientMessage, MAX_ENCODED, Output};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        match run_session(start) {
            Ok(()) => 0,
            Err(error) => {
                let message = match error {
                    SessionError::Runtime => "gui-control-server: FAIL\n",
                    SessionError::Input => "gui-control-server: input failure (exit 2)\n",
                };
                let _ = debug_write(message);
                error.exit_code()
            }
        }
    }

    fn run_session(start: Startup<'_>) -> Result<(), SessionError> {
        #[cfg(feature = "test-budget")]
        let _ = debug_write("gui-control-server: test buffer budget=3\n");
        let mut connections = [const { None }; 8];
        let input = if let Some(handle) = start.capability("gui-control") {
            connections[0] = Some(Connection::new(handle, 0)?);
            None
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
            Some(start.capability("input").ok_or(SessionError::Input)?)
        };
        if connections.iter().all(Option::is_none) {
            return Err(Error::InvalidArgument.into());
        }
        let display = if input.is_some() {
            let handle = start.capability("display").ok_or(Error::InvalidArgument)?;
            let slots = connections.iter().rposition(Option::is_some).unwrap_or(0) + 1;
            Some(Display::map(handle, slots)?)
        } else {
            None
        };
        // SAFETY: There is one entry invocation and no other thread or
        // access to the private staging buffer.
        let snapshot = &raw mut SNAPSHOT;
        let snapshot = unsafe { &mut *snapshot };
        #[cfg(feature = "test-budget")]
        if let Some(display) = &display {
            if display.present(usize::MAX, snapshot) != Err(Error::InvalidArgument) {
                return Err(Error::InvalidArgument.into());
            }
            let _ = debug_write("gui-control-server: out-of-range window rejected\n");
        }
        let mut pixels = NativePixels {
            displays: display.as_slice(),
            snapshot,
        };
        serve(&mut connections, input, &mut pixels)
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
        input: Option<Handle>,
        pixels: &mut NativePixels<'_>,
    ) -> Result<(), SessionError> {
        let owned_notification = Notification::create()?;
        let notification = Notification(owned_notification.handle());
        let mut compositor = Compositor::new(DAMAGE);
        let mut storage = [0; MAX_ENCODED];
        let mut keyboard = Keyboard::default();
        let trusted = Cell::new(false);
        let displays = pixels.displays;
        for (index, connection) in connections.iter().enumerate() {
            if let Some(connection) = connection {
                connection
                    .endpoint
                    .bind(Some((notification, endpoint_bit(index)?)))?;
            }
        }
        if let Some(handle) = input {
            require_input(
                handle,
                input_bind(handle, Some((notification, INPUT_READY))),
            )?;
        }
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
                if bits & INPUT_READY != 0
                    && let Some(handle) = input
                {
                    // The shared wait services input before dispatching client
                    // requests, including frame submissions, in this pass.
                    let more = drain_input(handle, &mut keyboard, displays, &trusted)
                        .map_err(|_| input_failure(handle))?;
                    // Carry work into the next pass even with no new kernel events.
                    if more {
                        notification.signal(INPUT_READY)?;
                    }
                }
                Ok(if trusted.get() {
                    0
                } else {
                    bits & !INPUT_READY
                })
            },
            |connection, compositor| {
                if trusted.get() {
                    return Ok(ConnectionStatus::Idle);
                }
                receive(connection, compositor, &mut storage, pixels).map_err(SessionError::from)
            },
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
        pixels: &mut NativePixels<'_>,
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
            pixels,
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

    fn require_input(handle: Handle, result: Result<(), Error>) -> Result<(), SessionError> {
        result.map_err(|_| input_failure(handle))
    }

    fn input_failure(handle: Handle) -> SessionError {
        if input_bind(handle, None).is_err() {
            let _ = debug_write("gui-control-server: input unbind failed\n");
        }
        // Process exit revokes display and input capabilities and resets
        // the queue even when the explicit unbind cannot succeed.
        SessionError::Input
    }

    fn drain_input(
        input: Handle,
        keyboard: &mut Keyboard,
        displays: &[Display],
        trusted: &Cell<bool>,
    ) -> Result<bool, Error> {
        drain_batch(
            keyboard,
            |events| input_read(input, events),
            |update| {
                match update {
                    Update::Overflow => {
                        let _ = debug_write("gui-control-server: input overflow; keys released\n");
                        return Err(Error::InvalidArgument);
                    }
                    Update::SecureAttention(..) => {
                        if !trusted.replace(true) {
                            for display in displays {
                                display.present_secure_attention();
                            }
                            #[cfg(feature = "test-trace")]
                            let _ = debug_write("gui-control-server: secure attention shown\n");
                        }
                    }
                    Update::Resynchronized => {
                        #[cfg(feature = "test-trace")]
                        let _ = debug_write("gui-control-server: input resynchronized\n");
                    }
                    #[cfg(feature = "test-trace")]
                    Update::InjectFailure => return Err(Error::CapDenied),
                    Update::KeyChanged(_) if !trusted.get() => {
                        #[cfg(feature = "test-trace")]
                        let _ = debug_write("gui-control-server: input key\n");
                    }
                    Update::Ignored | Update::KeyChanged(_) => {}
                }
                Ok(())
            },
        )
    }

    static mut SNAPSHOT: [u8; BYTES] = [0; BYTES];

    struct NativePixels<'a> {
        displays: &'a [Display],
        snapshot: &'static mut [u8; BYTES],
    }

    impl PixelTransport<OwnedHandle> for NativePixels<'_> {
        fn output(&self, index: usize) -> Option<Output> {
            self.displays.get(index).map(Display::output)
        }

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

        fn copy_and_check(
            &mut self,
            client: u64,
            memory: &OwnedHandle,
            frame: u64,
        ) -> Result<CopyResult, Error> {
            let pixels = match map_read_only(memory.handle()) {
                Ok(pixels) => pixels,
                Err(Error::CapRevoked | Error::InvalidHandle) => return Ok(CopyResult::Revoked),
                Err(_) => return Ok(CopyResult::Unavailable),
            };
            let valid = pixels.copy_and_check(frame, self.snapshot);
            pixels.close()?;
            if !valid {
                return Ok(CopyResult::InvalidPixels);
            }
            if let Some(display) = self.displays.first() {
                display.present(client as usize, self.snapshot)?;
                Ok(CopyResult::Presented(clock_get()?))
            } else {
                Ok(CopyResult::Copied)
            }
        }
    }

    fn map_read_only(handle: Handle) -> Result<Pixels, Error> {
        // SAFETY: The static single-threaded server uses the fixed arena for
        // one mapping at a time and closes it before accepting another.
        unsafe { Pixels::map(handle, false) }
    }
}
