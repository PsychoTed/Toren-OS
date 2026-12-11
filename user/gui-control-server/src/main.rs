// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use libtoren::{Deadline, Endpoint, Error, Message, debug_write, startup::Startup};
    use toren_gui_proto::{ClientMessage, MAX_ENCODED, control::Session};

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
            let response = session.reply(ClientMessage::read_ipc(&request).ok());
            for handle in request.caps() {
                let _ = handle.close();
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
}
