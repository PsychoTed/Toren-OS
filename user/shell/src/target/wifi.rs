// SPDX-License-Identifier: MIT OR Apache-2.0
//! `wifi`: names the network that Linux in the driver VM logs in to (docs/DRIVER_VM.md, "Wi-Fi"). The password is
//! typed on its own, never shown, and wiped as soon as it is sent; the history never has it.

use super::net::{BROKEN, SECOND, call};
use super::{BRIGHT, DIM, NORMAL, RED, Shell};
use crate::line::{Line, Typing, type_secret};
use crate::text::Msg;
use crate::wifi_protocol as wp;
use core::fmt::Write;
use libtoren::{Deadline, Endpoint, clock_get};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// Finding the network and logging in, with a card that is still starting.
const JOIN_NS: u64 = 45 * SECOND;
/// For a card that is still starting: Linux has it only once its firmware runs.
const CARD_NS: u64 = 15 * SECOND;
const LOOK_NS: u64 = SECOND / 4;
const LEAVE: &str = "--leave";

fn ask(service: Endpoint, op: u32, payload: &[u8], reply: &mut [u8]) -> Result<usize, u32> {
    let mut buffer = [0; libtoren::wire::HEADER_SIZE + wp::JOIN_MAX];
    let result = call(
        service,
        (wp::PROTOCOL, wp::VERSION, op),
        payload,
        reply,
        &mut buffer,
    );
    wipe(&mut buffer);
    result
}

/// Writes zeros that the compiler may not leave out.
fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    core::hint::black_box(bytes);
}

fn status(service: Endpoint) -> Result<u8, u32> {
    let mut reply = [0];
    match ask(service, wp::STATUS, &[], &mut reply)? {
        1 => Ok(reply[0]),
        _ => Err(BROKEN),
    }
}

impl Shell {
    /// `wifi`: what became of the network; `wifi <name>`: join it; `wifi --leave`.
    pub(super) fn wifi(&mut self, args: &str) {
        let Some(service) = self.wifi.map(Endpoint) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoWifi));
            return;
        };
        let name = args.trim();
        if name.is_empty() {
            match status(service) {
                Ok(status) => self.wifi_status(status),
                Err(_) => out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken)),
            }
            return;
        }
        let mut request = [0; wp::JOIN_MAX];
        let length = if name == LEAVE {
            wp::encode(b"", b"", &mut request)
        } else {
            let Some(mut password) = self.read_password() else {
                return;
            };
            let length = wp::encode(name.as_bytes(), password.as_str().as_bytes(), &mut request);
            password.wipe();
            length
        };
        let Some(length) = length else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBadRequest));
            return;
        };
        let asked = ask(service, wp::JOIN, &request[..length], &mut []);
        wipe(&mut request);
        if asked.is_err() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken));
        } else if name != LEAVE {
            self.wait_for_wifi(service);
        }
    }

    /// `None` after Ctrl+C.
    fn read_password(&mut self) -> Option<Line> {
        out!(self, "{}", self.t(Msg::WifiPassword));
        let mut line = Line::EMPTY;
        loop {
            let key = self.next_key();
            if key == crate::line::keys::CTRL_C {
                line.wipe();
                out!(self, "{DIM}^C{NORMAL}\n");
                return None;
            }
            match type_secret(&mut line, key) {
                Typing::Echo(c) => out!(self, "{c}"),
                Typing::Erase => out!(self, "\x08"),
                Typing::Line => {
                    out!(self, "\n");
                    return Some(line);
                }
                Typing::None | Typing::Send => {}
            }
        }
    }

    /// Until the login succeeds or fails. Ctrl+C ends only the wait.
    fn wait_for_wifi(&mut self, service: Endpoint) {
        out!(self, "{}\n", self.t(Msg::WifiJoining));
        self.out.flush();
        let now = || clock_get().unwrap_or(u64::MAX);
        let (card_end, end) = (now().saturating_add(CARD_NS), now().saturating_add(JOIN_NS));
        loop {
            let status = match status(service) {
                Ok(status) => status,
                Err(_) => {
                    out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken));
                    return;
                }
            };
            let end = if status == wp::NO_CARD { card_end } else { end };
            if !matches!(status, wp::WAITING | wp::JOINING | wp::NO_CARD) || now() >= end {
                return self.wifi_status(status);
            }
            let next = now().saturating_add(LOOK_NS);
            while now() < next {
                if self.read_keys_with(true).1 {
                    out!(self, "{DIM}^C{NORMAL}\n");
                    return;
                }
                let _ = self.wake.wait(Deadline::At(next));
            }
        }
    }

    fn wifi_status(&mut self, status: u8) {
        let (colour, text) = match status {
            wp::JOINED => (BRIGHT, Msg::WifiJoined),
            wp::JOINING => (NORMAL, Msg::WifiStillJoining),
            wp::WAITING => (NORMAL, Msg::WifiStarting),
            wp::WRONG_PASSWORD => (RED, Msg::WifiWrongPassword),
            wp::NOT_FOUND => (RED, Msg::WifiNotFound),
            wp::BAD_REQUEST => (RED, Msg::WifiBadRequest),
            wp::NO_CARD => (RED, Msg::WifiNoCard),
            _ => (NORMAL, Msg::WifiIdle),
        };
        out!(self, "{colour}{}{NORMAL}\n", self.t(text));
    }
}
