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
        Deadline, Endpoint, Handle, Message, Notification, clock_get, debug_write, flags, rights,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE},
    };

    libtoren::entry!(run);

    const PING_OK: &str = "ipc-demo: ping OK\n";
    const ECHO_OK: &str = "ipc-demo: echo OK\n";
    const NOTIFY_OK: &str = "ipc-demo: notification OK\n";
    const ERRORS_OK: &str = "ipc-demo: malformed requests OK\n";

    fn run(start: Startup<'_>) -> u32 {
        let result = start
            .capability("ipc-demo")
            .ok_or("ipc-demo: FAIL missing endpoint\n")
            .and_then(|endpoint| check(Endpoint(endpoint)));
        match result {
            Ok(()) => {
                let _ = debug_write("ipc-demo: OK\n");
                0
            }
            Err(reason) => {
                let _ = debug_write(reason);
                1
            }
        }
    }

    fn deadline() -> Result<Deadline, ()> {
        let now = clock_get().map_err(|_| ())?;
        Ok(Deadline::At(
            now.saturating_add(5_000_000_000).min(u64::MAX - 1),
        ))
    }

    fn request<'a>(
        endpoint: Endpoint,
        buffer: &'a mut [u8],
        op: u32,
        payload: usize,
        cap: Option<Handle>,
    ) -> Result<Message<'a>, ()> {
        let length = protocol::encode(buffer, op, payload).map_err(|_| ())?;
        let mut message = Message::new(buffer).map_err(|_| ())?;
        if let Some(cap) = cap {
            message.push_cap(cap).map_err(|_| ())?;
        }
        message.set_len(length).map_err(|_| ())?;
        endpoint.call(&mut message, deadline()?).map_err(|_| ())?;
        Ok(message)
    }

    fn response(message: &Message<'_>, op: u32) -> Result<(), ()> {
        if message.caps().next().is_some()
            || protocol::decode(message.bytes()).map_err(|_| ())?.op != op
        {
            return Err(());
        }
        Ok(())
    }

    fn check(endpoint: Endpoint) -> Result<(), &'static str> {
        let mut buffer = [0; MAX_MESSAGE];
        let ping_error = "ipc-demo: FAIL ping\n";
        buffer[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&41u32.to_le_bytes());
        let reply = request(endpoint, &mut buffer, PING, 4, None).map_err(|_| ping_error)?;
        response(&reply, PING).map_err(|_| ping_error)?;
        if reply.bytes().get(HEADER_SIZE..) != Some(&42u32.to_le_bytes()) {
            return Err(ping_error);
        }
        let _ = debug_write(PING_OK);

        let echo_error = "ipc-demo: FAIL echo\n";
        for len in [0, 1, 4095 - HEADER_SIZE, 4096 - HEADER_SIZE] {
            for (i, byte) in buffer[HEADER_SIZE..HEADER_SIZE + len]
                .iter_mut()
                .enumerate()
            {
                *byte = i as u8;
            }
            let reply = request(endpoint, &mut buffer, ECHO, len, None).map_err(|_| echo_error)?;
            response(&reply, ECHO).map_err(|_| echo_error)?;
            let data = &reply.bytes()[HEADER_SIZE..];
            if data.len() != len || data.iter().enumerate().any(|(i, &byte)| byte != i as u8) {
                return Err(echo_error);
            }
        }
        let _ = debug_write(ECHO_OK);

        let notify_error = "ipc-demo: FAIL notification\n";
        let notification = Notification::create().map_err(|_| notify_error)?;
        let sender = notification
            .handle()
            .derive(rights::SEND, flags::TRANSFERABLE)
            .map_err(|_| notify_error)?;
        let reply = request(endpoint, &mut buffer, NOTIFY, 0, Some(sender.handle()))
            .map_err(|_| notify_error)?;
        response(&reply, NOTIFY).map_err(|_| notify_error)?;
        if !reply.bytes()[HEADER_SIZE..].is_empty()
            || Notification(notification.handle()).wait(deadline().map_err(|_| notify_error)?)
                != Ok(1)
        {
            return Err(notify_error);
        }
        let _ = debug_write(NOTIFY_OK);

        let malformed = "ipc-demo: FAIL malformed requests\n";
        for (op, version, len) in [
            (0, 1, HEADER_SIZE),
            (PING, 2, HEADER_SIZE),
            (PING, 1, HEADER_SIZE - 1),
        ] {
            protocol::encode(&mut buffer, op, 0).map_err(|_| malformed)?;
            buffer[6..8].copy_from_slice(&(version as u16).to_le_bytes());
            let mut message = Message::new(&mut buffer).map_err(|_| malformed)?;
            message.set_len(len).map_err(|_| malformed)?;
            endpoint
                .call(&mut message, deadline().map_err(|_| malformed)?)
                .map_err(|_| malformed)?;
            response(&message, FAILURE).map_err(|_| malformed)?;
            if message.bytes().get(HEADER_SIZE..) != Some(&1u32.to_le_bytes()) {
                return Err(malformed);
            }
        }
        let _ = debug_write(ERRORS_OK);
        Ok(())
    }
}
