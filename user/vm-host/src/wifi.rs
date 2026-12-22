// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whoever may name a Wi-Fi network (`../../wifi-protocol.rs`), and the guest's port `wifi`.

use super::login::{Login, wipe};
use super::memory::Memory;
use super::port::Port;
use super::wifi_protocol as wp;
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle};

pub struct Wifi {
    clients: Endpoint,
    login: Login,
}

impl Wifi {
    pub fn new(clients: Handle, wake: Notification) -> Result<Self, Error> {
        let clients = Endpoint(clients);
        clients.bind(Some((wake, 1)))?;
        Ok(Self {
            clients,
            login: Login::new(),
        })
    }

    /// Answers the shell before the guest runs. `true`: it has named a network.
    pub fn wanted(&mut self) -> Result<bool, Error> {
        while self.answer()? {}
        Ok(self.login.waits())
    }

    /// See [`Login::guest_starts`].
    pub fn guest_starts(&mut self) {
        self.login.guest_starts();
    }

    pub fn exchange(&mut self, port: &mut Port, ram: &mut impl Memory) -> Result<(), Error> {
        while self.answer()? {}
        self.login.exchange(port, ram);
        Ok(())
    }

    /// The next call. `false`: none waits.
    fn answer(&mut self) -> Result<bool, Error> {
        let mut buffer = [0; HEADER_SIZE + wp::JOIN_MAX];
        let mut message = Message::new(&mut buffer)?;
        let mut token = match self.clients.recv(&mut message, Deadline::Now) {
            Ok(token) => token,
            Err(Error::TimedOut | Error::WouldBlock | Error::PeerDead) => return Ok(false),
            Err(error) => return Err(error),
        };
        // Nobody has to send a capability along: those are closed.
        let caps = message.caps().map(OwnedHandle::from_received).count();
        let packet = Packet::decode(message.bytes()).ok().filter(|p| {
            (p.protocol, p.version, p.flags, caps) == (wp::PROTOCOL, wp::VERSION, 0, 0)
        });
        let status;
        let (op, payload): (u32, &[u8]) = match packet {
            Some(p) if p.op == wp::JOIN && self.login.ask(p.payload) => (wp::OK, &[]),
            Some(p) if p.op == wp::STATUS && p.payload.is_empty() => {
                status = [self.login.status()];
                (wp::OK, &status)
            }
            _ => (wp::FAILURE, &[]),
        };
        // It may have held the password.
        wipe(&mut buffer);
        let length = header(&mut buffer, wp::PROTOCOL, wp::VERSION, op, 0, payload.len())
            .map_err(|_| Error::InvalidArgument)?;
        buffer[HEADER_SIZE..length].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer)?;
        message.set_len(length)?;
        // A caller that is gone gets no answer.
        let _ = token.reply(message);
        Ok(true)
    }
}
