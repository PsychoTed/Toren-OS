// SPDX-License-Identifier: MIT OR Apache-2.0
//! `wifi`: names the network that Linux in the driver VM logs in to (docs/DRIVER_VM.md, "Wi-Fi"). The password is
//! typed on its own, never shown, and wiped as soon as it is sent; the history never has it. `vm-host` keeps those that
//! the user wants remembered (ADR-0048), and tells nobody more than their names.

use super::{BRIGHT, DIM, NORMAL, RED, Shell};
use crate::line::{Line, Typing, type_secret};
use crate::text::Msg;
use crate::wifi_protocol as wp;
use core::fmt::Write;
use libtoren::{Deadline, Endpoint, clock_get};
use toren_net::{BROKEN, SECOND, call};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// Finding the network and logging in, with a card that is still starting.
const JOIN_NS: u64 = 45 * SECOND;
/// For a card that is still starting: Linux has it only once its firmware runs.
const CARD_NS: u64 = 15 * SECOND;
const LOOK_NS: u64 = SECOND / 4;
const LEAVE: &str = "--leave";
const HIDDEN: &str = "--hidden";
const SCAN: &str = "--scan";
/// All channels take a card some seconds.
const SCAN_NS: u64 = 15 * SECOND;
const LIST: &str = "--list";
const FORGET: &str = "--forget";

fn ask(service: Endpoint, op: u32, payload: &[u8], reply: &mut [u8]) -> Result<usize, u32> {
    let mut buffer = [0; libtoren::wire::HEADER_SIZE + wp::NEARBY_MAX];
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

/// For what is answered with one byte.
fn answer(service: Endpoint, op: u32, payload: &[u8]) -> Result<u8, u32> {
    let mut reply = [0];
    match ask(service, op, payload, &mut reply)? {
        1 => Ok(reply[0]),
        _ => Err(BROKEN),
    }
}

fn status(service: Endpoint) -> Result<u8, u32> {
    answer(service, wp::STATUS, &[])
}

/// What follows `option` in `args`.
fn after<'a>(args: &'a str, option: &str) -> Option<&'a str> {
    let rest = args.strip_prefix(option)?;
    (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim_start())
}

impl Shell {
    /// `wifi`: what became of the network; `wifi <name>` and `wifi --hidden <name>`: join it; `wifi --leave`;
    /// `wifi --scan`: the networks in reach; `wifi --list` and `wifi --forget <name>`: the remembered ones.
    pub(super) fn wifi(&mut self, args: &str) {
        let Some(service) = self.wifi.map(Endpoint) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoWifi));
            return;
        };
        let mut name = args.trim();
        if name.is_empty() {
            match status(service) {
                Ok(status) => {
                    self.wifi_status(status);
                    let mut state = [0; 1 + wp::NAME_MAX];
                    let known = ask(service, wp::STATE, &[], &mut state).is_ok();
                    if known && state[0] & wp::CABLE != 0 {
                        out!(self, "{}\n", self.t(Msg::WifiCable));
                    }
                }
                Err(_) => out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken)),
            }
            return;
        }
        if name == LIST {
            return self.wifi_list(service);
        }
        if name == SCAN {
            return self.wifi_scan(service);
        }
        if let Some(name) = after(name, FORGET) {
            return self.wifi_forget(service, name);
        }
        let hidden = after(name, HIDDEN);
        name = hidden.unwrap_or(name);
        if name.is_empty() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBadRequest));
            return;
        }
        if name != LEAVE
            && hidden.is_none()
            && answer(service, wp::JOIN_KNOWN, name.as_bytes()) == Ok(wp::KEPT)
        {
            // With another password than the remembered one it goes on below.
            if self.wait_for_wifi(service) != Some(wp::WRONG_PASSWORD) {
                return;
            }
        }
        let mut request = [0; wp::JOIN_MAX];
        let length = if name == LEAVE {
            wp::encode(b"", false, b"", &mut request)
        } else {
            let Some(mut password) = self.read_password() else {
                return;
            };
            let secret = password.as_str().as_bytes();
            let length = wp::encode(name.as_bytes(), hidden.is_some(), secret, &mut request);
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
            match self.wait_for_wifi(service) {
                Some(wp::JOINED) => self.offer_to_remember(service),
                Some(wp::NOT_FOUND) if hidden.is_none() => {
                    out!(self, "{DIM}{}{NORMAL}\n", self.t(Msg::WifiMayHide));
                }
                _ => {}
            }
        }
    }

    fn wifi_scan(&mut self, service: Endpoint) {
        if ask(service, wp::LOOK, &[], &mut []).is_err() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken));
            return;
        }
        out!(self, "{}\n", self.t(Msg::WifiScanning));
        self.out.flush();
        let mut list = [0; wp::NEARBY_MAX];
        let start = clock_get().unwrap_or(u64::MAX);
        // The time to look starts when there is a card.
        let mut end = start.saturating_add(CARD_NS);
        let mut card = false;
        let length = loop {
            let answers = (status(service), ask(service, wp::NEARBY, &[], &mut list));
            let (Ok(status), Ok(length)) = answers else {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken));
                return;
            };
            if length != 0 {
                break length;
            }
            let now = clock_get().unwrap_or(u64::MAX);
            if !card && !matches!(status, wp::WAITING | wp::NO_CARD) {
                card = true;
                end = now.saturating_add(SCAN_NS);
            }
            if now >= end {
                let text = if card {
                    Msg::WifiBroken
                } else {
                    Msg::WifiNoCard
                };
                out!(self, "{RED}{}{NORMAL}\n", self.t(text));
                return;
            }
            if !self.pause(now.saturating_add(LOOK_NS)) {
                return;
            }
        };
        let mut none = true;
        for (name, login, strength) in wp::networks(&list[..length]) {
            none = false;
            out!(self, "{:>4} %  ", strength.min(100));
            self.wifi_name(name);
            match login {
                wp::PASSWORD_LOGIN => {}
                wp::NO_LOGIN => out!(self, "  {DIM}{}{NORMAL}", self.t(Msg::WifiNoPassword)),
                _ => out!(self, "  {DIM}{}{NORMAL}", self.t(Msg::WifiOtherLogin)),
            }
            out!(self, "\n");
        }
        if none {
            out!(self, "{}\n", self.t(Msg::WifiNothing));
        }
    }

    /// Whoever has the access point chose the name.
    fn wifi_name(&mut self, name: &[u8]) {
        for part in name.utf8_chunks() {
            for c in part.valid().chars() {
                out!(self, "{}", if c.is_control() { '?' } else { c });
            }
            if !part.invalid().is_empty() {
                out!(self, "?");
            }
        }
    }

    /// `false` after Ctrl+C.
    fn pause(&mut self, until: u64) -> bool {
        while clock_get().unwrap_or(u64::MAX) < until {
            if self.read_keys_with(true).1 {
                out!(self, "{DIM}^C{NORMAL}\n");
                return false;
            }
            let _ = self.wake.wait(Deadline::At(until));
        }
        true
    }

    fn offer_to_remember(&mut self, service: Endpoint) {
        match answer(service, wp::REMEMBER, &[0]) {
            Ok(wp::POSSIBLE) => {}
            Ok(wp::POSSIBLE_PLAIN) => out!(self, "{DIM}{}{NORMAL}\n", self.t(Msg::WifiReadable)),
            Ok(wp::KEPT) => return,
            Ok(why) => return self.wifi_kept(why),
            Err(_) => return,
        }
        out!(self, "{}", self.t(Msg::WifiRemember));
        self.out.flush();
        let key = self.next_key();
        let key = char::from_u32(key).unwrap_or('n');
        let yes = matches!(key, 'y' | 'Y' | 'j' | 'J');
        out!(self, "{}\n", if yes { key } else { 'n' });
        if yes {
            self.wifi_kept(answer(service, wp::REMEMBER, &[1]).unwrap_or(wp::NOT_SAVED));
        }
    }

    fn wifi_kept(&mut self, result: u8) {
        let (colour, text) = match result {
            wp::KEPT => (NORMAL, Msg::WifiRemembered),
            wp::NO_DISK => (DIM, Msg::WifiNoDisk),
            wp::OPEN => (DIM, Msg::WifiOpen),
            wp::FULL => (RED, Msg::WifiFull),
            wp::UNKNOWN => (RED, Msg::WifiUnknown),
            _ => (RED, Msg::WifiNotSaved),
        };
        out!(self, "{colour}{}{NORMAL}\n", self.t(text));
    }

    fn wifi_list(&mut self, service: Endpoint) {
        let mut names = [0; wp::LIST_MAX];
        let Ok(length) = ask(service, wp::LIST, &[], &mut names) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiNotSaved));
            return;
        };
        let mut rest = &names[..length];
        if rest.is_empty() {
            out!(self, "{}\n", self.t(Msg::WifiNone));
        }
        while let Some((&length, more)) = rest.split_first() {
            let Some((name, more)) = more.split_at_checked(length.into()) else {
                return;
            };
            self.wifi_name(name);
            out!(self, "\n");
            rest = more;
        }
    }

    fn wifi_forget(&mut self, service: Endpoint, name: &str) {
        match answer(service, wp::FORGET, name.as_bytes()) {
            Ok(wp::KEPT) => out!(self, "{}\n", self.t(Msg::WifiForgotten)),
            result => self.wifi_kept(result.unwrap_or(wp::NOT_SAVED)),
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

    /// Until the login succeeds or fails, and says so. Ctrl+C ends only the wait (`None`).
    fn wait_for_wifi(&mut self, service: Endpoint) -> Option<u8> {
        out!(self, "{}\n", self.t(Msg::WifiJoining));
        self.out.flush();
        let now = || clock_get().unwrap_or(u64::MAX);
        let (card_end, end) = (now().saturating_add(CARD_NS), now().saturating_add(JOIN_NS));
        loop {
            let status = match status(service) {
                Ok(status) => status,
                Err(_) => {
                    out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::WifiBroken));
                    return None;
                }
            };
            let end = if status == wp::NO_CARD { card_end } else { end };
            if !matches!(status, wp::WAITING | wp::JOINING | wp::NO_CARD) || now() >= end {
                self.wifi_status(status);
                return Some(status);
            }
            if !self.pause(now().saturating_add(LOOK_NS)) {
                return None;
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
            wp::LOST => (RED, Msg::WifiLost),
            _ => (NORMAL, Msg::WifiIdle),
        };
        out!(self, "{colour}{}{NORMAL}\n", self.t(text));
    }
}
