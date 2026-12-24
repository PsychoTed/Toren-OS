// SPDX-License-Identifier: MIT OR Apache-2.0
//! `udp`: sends one datagram, and shows what comes back (ADR-0053).

use super::{DIM, NET, NORMAL, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{Deadline, Endpoint, clock_get, flags, rights};
use toren_net::protocol as np;
use toren_net::web::{Datagram, Text, datagram};
use toren_net::{BROKEN, PIECE, SECOND, Socket, address_of};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// How long to wait for answers.
const LISTEN_NS: u64 = 3 * SECOND;

enum Stop {
    CtrlC,
    Error(u32),
}

impl From<u32> for Stop {
    fn from(code: u32) -> Self {
        Self::Error(code)
    }
}

impl Shell {
    /// `udp <address or name>:<port> <text>`. Ctrl+C ends it.
    pub(super) fn udp(&mut self, args: &str) {
        let Some(datagram) = datagram(args) else {
            let usage = self.t(Msg::Usage);
            out!(self, "{usage} udp {}\n", self.t(Msg::ArgUdp));
            return;
        };
        // What comes back is a stranger's: this command gets no more than it needs.
        let Some(net) = self.limited_net(np::rights::CONNECT | np::rights::LOCAL) else {
            return;
        };
        let service = Endpoint(net.handle());
        self.out.flush();
        let result = address_of(service, datagram.host).and_then(|address| {
            let socket = Socket::open(service, np::UDP)?;
            Ok((address, socket))
        });
        let result = match result {
            Ok((address, socket)) => self.exchange(&socket, address, &datagram),
            Err(code) => Err(Stop::Error(code)),
        };
        match result {
            Ok(()) => {}
            Err(Stop::CtrlC) => out!(self, "{DIM}^C{NORMAL}\n"),
            Err(Stop::Error(code)) => self.net_failed(datagram.host, code),
        }
    }

    fn exchange(
        &mut self,
        socket: &Socket,
        address: [u8; 4],
        datagram: &Datagram<'_>,
    ) -> Result<(), Stop> {
        self.watch(socket)?;
        let mut piece = [0; PIECE];
        let text = datagram.text.as_bytes();
        let whole = np::REMOTE_BYTES + text.len();
        let to = piece.get_mut(..whole).ok_or(np::ERR_TOO_LONG)?;
        to[..np::REMOTE_BYTES].copy_from_slice(&np::encode_remote(address, datagram.port));
        to[np::REMOTE_BYTES..].copy_from_slice(text);
        let end = clock_get().map_err(|_| BROKEN)?.saturating_add(LISTEN_NS);
        self.wait_for_net(end, || socket.send(&piece[..whole]))?;

        let most = (PIECE as u32).to_le_bytes();
        let mut answers = 0;
        loop {
            let next = self.wait_for_net(end, || socket.ask(np::RECEIVE, &most, None, &mut piece));
            let count = match next {
                Err(Stop::Error(np::ERR_TIMEOUT)) if answers > 0 => return Ok(()),
                next => next?,
            };
            answers += 1;
            let data = piece.get(np::REMOTE_BYTES..count).ok_or(BROKEN)?;
            let mut shown = Text::default();
            for &byte in data {
                shown.take(byte, &mut |c| out!(self, "{c}"));
            }
            out!(self, "\n");
            self.out.flush();
        }
    }

    /// Asks to be woken when `socket` has something new.
    fn watch(&self, socket: &Socket) -> Result<(), u32> {
        let share = self.wake.0.derive(rights::SEND, flags::TRANSFERABLE);
        let bell = share.map_err(|_| BROKEN)?;
        let watched = socket.ask(np::WATCH, &NET.to_le_bytes(), Some(bell), &mut []);
        watched.map(|_| ())
    }

    /// Tries again every time that the socket has something new, until it is not `ERR_WAIT`, or
    /// `ERR_TIMEOUT` at the time `end`.
    fn wait_for_net(
        &mut self,
        end: u64,
        mut attempt: impl FnMut() -> Result<usize, u32>,
    ) -> Result<usize, Stop> {
        loop {
            if self.read_keys_with(true).1 {
                return Err(Stop::CtrlC);
            }
            match attempt() {
                Err(np::ERR_WAIT) => {}
                result => return Ok(result?),
            }
            if clock_get().map_err(|_| BROKEN)? >= end {
                return Err(Stop::Error(np::ERR_TIMEOUT));
            }
            let _ = self.wake.wait(Deadline::At(end));
        }
    }
}
