// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../ipc-demo-protocol.rs"]
mod protocol;

#[cfg(target_os = "none")]
mod target {
    use crate::protocol::{self, ECHO, FAILURE, NOTIFY, PING};
    use libtoren::{
        Deadline, Endpoint, Error, Message, Notification, debug_write,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE, u32_at},
    };

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        match start
            .capability("ipc-demo")
            .ok_or(Error::InvalidHandle)
            .and_then(|handle| serve(Endpoint(handle)))
        {
            Ok(()) => 0,
            Err(_) => {
                let _ = debug_write("ipc-demo-server: FAIL\n");
                1
            }
        }
    }

    fn serve(endpoint: Endpoint) -> Result<(), Error> {
        let mut buffer = [0; MAX_MESSAGE];
        loop {
            let mut request = Message::new(&mut buffer)?;
            let mut token = match endpoint.recv(&mut request, Deadline::Never) {
                Ok(token) => token,
                Err(Error::PeerDead) => return Ok(()),
                Err(error) => return Err(error),
            };
            let (first_cap, one_cap) = {
                let mut caps = request.caps();
                let first = caps.next();
                (first, first.is_some() && caps.next().is_none())
            };
            let mut word = None;
            let (mut op, mut len) = match protocol::decode(request.bytes()) {
                Ok(p) if p.op == PING && p.payload.len() == 4 && first_cap.is_none() => {
                    word = u32_at(p.payload, 0).and_then(|n| n.checked_add(1));
                    if word.is_some() {
                        (PING, 4)
                    } else {
                        (FAILURE, 4)
                    }
                }
                Ok(p) if p.op == ECHO && first_cap.is_none() => (ECHO, p.payload.len()),
                Ok(p) if p.op == NOTIFY && p.payload.is_empty() && one_cap => {
                    if first_cap.is_some_and(|handle| Notification(handle).signal(1).is_ok()) {
                        (NOTIFY, 0)
                    } else {
                        (FAILURE, 4)
                    }
                }
                _ => (FAILURE, 4),
            };
            for handle in request.caps() {
                let _ = handle.close();
            }
            if HEADER_SIZE + len > token.capacity() {
                op = FAILURE;
                len = 4;
            }

            // Reuse the receive buffer. Echo leaves its payload in place.
            let mut reply = Message::new(&mut buffer)?;
            if HEADER_SIZE + len <= token.capacity() {
                let size = protocol::encode(reply.buffer_mut(), op, len)
                    .map_err(|_| Error::InvalidArgument)?;
                if op == FAILURE || op == PING {
                    let value = if op == FAILURE {
                        1
                    } else {
                        word.ok_or(Error::InvalidArgument)?
                    };
                    reply.buffer_mut()[HEADER_SIZE..size].copy_from_slice(&value.to_le_bytes());
                }
                reply.set_len(size)?;
            }
            match token.reply(reply) {
                Ok(()) | Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
    }
}
