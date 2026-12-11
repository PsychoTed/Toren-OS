// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;

#[cfg(target_os = "none")]
mod target {
    use super::pixels::{DAMAGE, Pixels};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, debug_write, rights, startup::Startup,
    };
    use toren_gui_proto::{
        ClientEvent, ClientMessage, CompositorEvent, MAX_ENCODED, Rejection, control::Session,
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

    fn serve(endpoint: Endpoint) -> Result<(), Error> {
        // This demo is launched with a dedicated endpoint and a single generation.
        let mut session = Session::new(0, 192, 80).ok_or(Error::InvalidArgument)?;
        let mut storage = [0; MAX_ENCODED];
        loop {
            let mut request = Message::new(&mut storage)?;
            let mut token = match endpoint.recv(&mut request, Deadline::Never) {
                Ok(token) => token,
                Err(Error::PeerDead) => {
                    let _ = debug_write("gui-control-server: peer closed\n");
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let decoded = ClientMessage::read_with_attachment(&request).ok();
            let mut response = session.reply(decoded.map(|(message, _)| message));
            let copied = match decoded {
                Some((
                    ClientMessage {
                        event: ClientEvent::Submit { frame, damage, .. },
                        ..
                    },
                    Some(handle),
                )) if response.event
                    == CompositorEvent::Rejected(Rejection::PixelTransportUnavailable) =>
                {
                    if damage == DAMAGE {
                        copy_and_check(handle, frame)
                    } else {
                        Ok(false)
                    }
                    .map(|valid| Some((frame, valid)))
                }
                _ => Ok(None),
            };
            for handle in request.caps() {
                let _ = handle.close();
            }
            if let Some((frame, valid)) = copied? {
                response.event = if valid {
                    CompositorEvent::Released { frame }
                } else {
                    CompositorEvent::Rejected(Rejection::Malformed)
                };
            }
            let mut reply = Message::new(&mut storage)?;
            response
                .write_ipc(&mut reply)
                .map_err(|_| Error::InvalidArgument)?;
            if reply.bytes().len() > token.capacity() {
                // A short reply buffer must not leave the caller waiting.
                reply.set_len(0)?;
                match token.reply(reply) {
                    Ok(()) | Err(Error::PeerDead) => continue,
                    Err(error) => return Err(error),
                }
            }
            match token.reply(reply) {
                Ok(()) => session.delivered(response),
                Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn copy_and_check(handle: Handle, frame: u64) -> Result<bool, Error> {
        let Ok(info) = handle.info() else {
            return Ok(false);
        };
        if info.kind != 3 || info.rights != rights::READ | rights::MAP {
            return Ok(false);
        }
        // SAFETY: The static single-threaded server reserves this address
        // range for one mapping, and closes it before accepting another.
        let Ok(pixels) = (unsafe { Pixels::map(handle, false) }) else {
            return Ok(false);
        };
        let valid = pixels.check(frame);
        pixels.close()?;
        Ok(valid)
    }
}
