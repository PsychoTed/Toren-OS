// SPDX-License-Identifier: MIT OR Apache-2.0
//! `fetch`: a page over HTTP, shown as it is sent. The first program with a TCP connection
//! (ADR-0053).

use super::net::{BROKEN, SECOND, address_of, call_with};
use super::{DIM, NET, NORMAL, RED, Shell};
use crate::http::{Answer, Bad, Page, page};
use crate::net_protocol as np;
use crate::text::Msg;
use core::fmt::Write;
use libtoren::wire::HEADER_SIZE;
use libtoren::{Deadline, Endpoint, OwnedHandle, clock_get, flags, rights};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// Bytes received in one call: the shell's stack is small.
pub(super) const PIECE: usize = 1024;
/// A longer page is cut here: nobody reads more on a console.
const PAGE_MAX: usize = 256 * 1024;
/// How long a server may say nothing.
const SILENCE_NS: u64 = 30 * SECOND;

/// A socket of `net-service`. It ends with the value.
pub(super) struct Socket(OwnedHandle);

impl Socket {
    /// `kind`: `np::TCP` or `np::UDP`.
    pub(super) fn open(service: Endpoint, kind: u32) -> Result<Self, u32> {
        let kind = kind.to_le_bytes();
        let mut buffer = [0; HEADER_SIZE + 8];
        let request = (np::PROTOCOL, np::VERSION, np::OPEN);
        let (_, socket) = call_with(service, request, &kind, None, &mut [], &mut buffer)?;
        socket.map(Self).ok_or(BROKEN)
    }

    pub(super) fn ask(
        &self,
        op: u32,
        payload: &[u8],
        cap: Option<OwnedHandle>,
        reply: &mut [u8],
    ) -> Result<usize, u32> {
        let mut buffer = [0; HEADER_SIZE + PIECE];
        let request = (np::PROTOCOL, np::VERSION, op);
        let service = Endpoint(self.0.handle());
        let answer = call_with(service, request, payload, cap, reply, &mut buffer);
        answer.map(|(length, _)| length)
    }

    /// All of `data` that there is room for, with how much that was.
    pub(super) fn send(&self, data: &[u8]) -> Result<usize, u32> {
        let mut taken = [0; 4];
        let data = &data[..data.len().min(PIECE)];
        self.ask(np::SEND, data, None, &mut taken)?;
        Ok(u32::from_le_bytes(taken) as usize)
    }
}

pub(super) enum Stop {
    CtrlC,
    Error(u32),
}

impl From<u32> for Stop {
    fn from(code: u32) -> Self {
        Self::Error(code)
    }
}

/// When a server that says nothing from now on has been silent for too long.
fn silence() -> Result<u64, u32> {
    let now = clock_get().map_err(|_| BROKEN)?;
    Ok(now.saturating_add(SILENCE_NS))
}

impl Shell {
    /// `fetch <address of a page>`. Ctrl+C ends it.
    pub(super) fn fetch(&mut self, args: &str) {
        let page = match page(args.trim()) {
            Ok(page) => page,
            Err(Bad::Address) => {
                let usage = self.t(Msg::Usage);
                out!(self, "{usage} fetch {}\n", self.t(Msg::ArgPage));
                return;
            }
            Err(Bad::Secure) => {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::FetchSecure));
                return;
            }
        };
        // What comes back is a stranger's: this command gets no more than it needs.
        let Some(net) = self.limited_net(np::rights::CONNECT | np::rights::LOCAL) else {
            return;
        };
        let service = Endpoint(net.handle());
        self.out.flush();
        match self.show_page(service, page) {
            Ok(()) => {}
            Err(Stop::CtrlC) => out!(self, "{DIM}^C{NORMAL}\n"),
            Err(Stop::Error(code)) => self.net_failed(page.host, code),
        }
    }

    fn show_page(&mut self, service: Endpoint, page: Page<'_>) -> Result<(), Stop> {
        let address = address_of(service, page.host)?;
        let socket = Socket::open(service, np::TCP)?;
        self.watch(&socket)?;
        let remote = np::encode_remote(address, page.port);
        socket.ask(np::CONNECT, &remote, None, &mut [])?;

        let path = if page.path.is_empty() { "/" } else { page.path };
        // Version 1.0: the server sends the page in one piece and hangs up.
        for part in ["GET ", path, " HTTP/1.0\r\nHost: ", page.place, "\r\n\r\n"] {
            let mut part = part.as_bytes();
            while !part.is_empty() {
                let sent = self.wait_for_net(silence()?, || socket.send(part))?;
                part = part.get(sent..).ok_or(BROKEN)?;
            }
        }

        let mut answer = Answer::new();
        let (mut total, mut last) = (0, '\n');
        let mut piece = [0; PIECE];
        let most = (PIECE as u32).to_le_bytes();
        while total < PAGE_MAX {
            let count = self.wait_for_net(silence()?, || {
                socket.ask(np::RECEIVE, &most, None, &mut piece)
            })?;
            if count == 0 {
                break;
            }
            total += count;
            answer.take(&piece[..count], &mut |c| {
                last = c;
                out!(self, "{c}");
            });
            self.out.flush();
        }
        if last != '\n' {
            out!(self, "\n");
        }
        Ok(())
    }

    /// Asks to be woken when `socket` has something new.
    pub(super) fn watch(&self, socket: &Socket) -> Result<(), u32> {
        let share = self.wake.0.derive(rights::SEND, flags::TRANSFERABLE);
        let bell = share.map_err(|_| BROKEN)?;
        let watched = socket.ask(np::WATCH, &NET.to_le_bytes(), Some(bell), &mut []);
        watched.map(|_| ())
    }

    /// Tries again every time that the socket has something new, until it is not `ERR_WAIT`, or
    /// `ERR_TIMEOUT` at the time `end`.
    pub(super) fn wait_for_net(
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
