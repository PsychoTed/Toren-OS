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

#[cfg(target_os = "none")]
mod target {
    use super::compositor::{Client, Compositor, CopyResult, PixelTransport};
    use super::pixels::{DAMAGE, Pixels};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, OwnedHandle, clock_get, debug_write, rights,
        startup::Startup,
    };
    use toren_gui_proto::{ClientMessage, MAX_ENCODED};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        if let Some(handle) = start.capability("gui-control")
            && let Some(client) = Client::new(0, 0, DAMAGE.width, DAMAGE.height)
            && serve(&mut [Some(Connection {
                endpoint: Endpoint(handle),
                client,
            })])
            .is_ok()
        {
            return 0;
        }
        let _ = debug_write("gui-control-server: FAIL\n");
        1
    }

    struct Connection {
        endpoint: Endpoint,
        client: Client,
    }

    fn serve(connections: &mut [Option<Connection>]) -> Result<(), Error> {
        let mut compositor = Compositor::new(DAMAGE);
        let mut active = connections.iter().flatten().count();
        let mut storage = [0; MAX_ENCODED];
        while active != 0 {
            for slot in connections.iter_mut() {
                let Some(connection) = slot else { continue };
                // Receive at most one call per endpoint per pass. A quiet
                // client can only block other connections for this short wait.
                let deadline = if active == 1 {
                    Deadline::Never
                } else {
                    Deadline::At(clock_get()?.saturating_add(1_000_000).min(u64::MAX - 1))
                };
                if !receive(connection, &mut compositor, &mut storage, deadline)? {
                    let connection = slot.take().ok_or(Error::InvalidArgument)?;
                    compositor.disconnect(connection.client);
                    active -= 1;
                }
            }
        }
        let _ = debug_write("gui-control-server: peer closed\n");
        Ok(())
    }

    fn receive(
        connection: &mut Connection,
        compositor: &mut Compositor<OwnedHandle>,
        storage: &mut [u8],
        deadline: Deadline,
    ) -> Result<bool, Error> {
        let mut request = Message::new(storage)?;
        let mut token = match connection.endpoint.recv(&mut request, deadline) {
            Ok(token) => token,
            Err(Error::PeerDead) => return Ok(false),
            Err(Error::TimedOut) => return Ok(true),
            Err(error) => return Err(error),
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
        if message.bytes().len() > token.capacity() {
            message.set_len(0)?;
            match token.reply(message) {
                Ok(()) | Err(Error::PeerDead) => return Ok(true),
                Err(error) => return Err(error),
            }
        }
        match token.reply(message) {
            Ok(()) => compositor.delivered(&mut connection.client, reply)?,
            // A caller timeout does not imply the endpoint has disconnected.
            Err(Error::PeerDead) => {}
            Err(error) => return Err(error),
        }
        Ok(true)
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
