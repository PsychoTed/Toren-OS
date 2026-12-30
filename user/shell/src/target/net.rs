// SPDX-License-Identifier: MIT OR Apache-2.0
//! `net` and `ping` over the network capability (docs/NETWORK.md). `net-service` does the work;
//! the shell only asks and prints.

use super::{BRIGHT, DIM, NORMAL, RED, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{Deadline, Endpoint, OwnedHandle, clock_get};
use toren_net::protocol as np;
use toren_net::{BROKEN, NO_NAME_SERVER, SECOND, address_of, ask, limit, why};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const PINGS: u32 = 4;
const PING_MS: u32 = 2_000;

struct Ip([u8; 4]);

impl core::fmt::Display for Ip {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

impl Shell {
    pub(super) fn net_service(&mut self) -> Option<Endpoint> {
        if self.net.is_none() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoNet));
        }
        self.net.map(Endpoint)
    }

    /// A network capability with only `rights`, for one command.
    pub(super) fn limited_net(&mut self, rights: u64) -> Option<OwnedHandle> {
        match limit(self.net_service()?, rights) {
            Ok((_, capability)) => Some(capability),
            Err(code) => {
                out!(self, "{RED}{}{NORMAL}\n", self.net_error(code));
                None
            }
        }
    }

    fn net_error(&self, code: u32) -> &'static str {
        self.t(match code {
            np::ERR_OFFLINE => Msg::NetOffline,
            np::ERR_BUSY => Msg::NetBusy,
            np::ERR_TIMEOUT => Msg::NetTimeout,
            NO_NAME_SERVER => Msg::NetNoNameServer,
            np::ERR_MALFORMED => Msg::NetBadName,
            np::ERR_NOT_FOUND => Msg::NetNotFound,
            np::ERR_ADDRESS => Msg::NetAddress,
            np::ERR_RIGHT => Msg::NetRight,
            np::ERR_REFUSED => Msg::NetRefused,
            np::ERR_TOO_LONG => Msg::NetTooLong,
            np::ERR_RESET | np::ERR_NOT_CONNECTED => Msg::NetReset,
            why::UNTRUSTED => Msg::TlsUntrusted,
            why::OTHER_NAME => Msg::TlsOtherName,
            why::TIME => Msg::TlsTime,
            why::CERTIFICATE => Msg::TlsCertificate,
            why::INCOMPATIBLE => Msg::TlsIncompatible,
            why::BROKEN | why::INTERNAL => Msg::TlsBroken,
            why::CUT => Msg::TlsCut,
            _ => Msg::NoNet,
        })
    }

    /// `net`: whether the machine is online, and as what.
    pub(super) fn net(&mut self, _: &str) {
        let Some(service) = self.net_service() else {
            return;
        };
        let mut reply = [0; np::STATUS_BYTES];
        let status = ask(service, np::STATUS, &[], &mut reply)
            .and_then(|length| np::Status::decode(&reply[..length]).ok_or(BROKEN));
        let status = match status {
            Ok(status) => status,
            Err(code) => {
                out!(self, "{RED}{}{NORMAL}\n", self.net_error(code));
                return;
            }
        };
        let state = match status.state {
            np::NO_DEVICE => Msg::NetNoDevice,
            np::NO_CARRIER => Msg::NetNoCarrier,
            np::CONFIGURING => Msg::NetConfiguring,
            _ => Msg::NetOnline,
        };
        out!(self, "{BRIGHT}{}{NORMAL}\n", self.t(state));
        if status.state == np::NO_DEVICE {
            return;
        }
        let [a, b, c, d, e, f] = status.mac;
        out!(
            self,
            "  {}  {a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}\n",
            self.t(Msg::NetCard)
        );
        if status.state != np::ONLINE {
            return;
        }
        out!(
            self,
            "  {}  {}/{}\n",
            self.t(Msg::NetIp),
            Ip(status.address),
            status.prefix
        );
        if status.router != [0; 4] {
            out!(
                self,
                "  {}  {}\n",
                self.t(Msg::NetRouter),
                Ip(status.router)
            );
        }
        for server in status.dns.into_iter().filter(|server| *server != [0; 4]) {
            out!(self, "  {}  {}\n", self.t(Msg::NetDns), Ip(server));
        }
    }

    /// `ping <address or name>`: four times, a second apart. Ctrl+C ends it between two.
    pub(super) fn ping(&mut self, args: &str) {
        let target = args.trim();
        if target.is_empty() || target.contains(char::is_whitespace) || target.len() > np::NAME_MAX
        {
            let usage = self.t(Msg::Usage);
            out!(self, "{usage} ping {}\n", self.t(Msg::ArgHost));
            return;
        }
        let Some(service) = self.net_service() else {
            return;
        };
        self.out.flush();
        let address = match address_of(service, target) {
            Ok(address) => address,
            Err(code) => return self.net_failed(target, code),
        };
        let [l0, l1, l2, l3] = PING_MS.to_le_bytes();
        let [a, b, c, d] = address;
        let request = [a, b, c, d, l0, l1, l2, l3];
        for number in 1..=PINGS {
            let started = clock_get().unwrap_or(0);
            let mut reply = [0; 8];
            match ask(service, np::PING, &request, &mut reply) {
                Ok(8) => {
                    let micros = u64::from_le_bytes(reply) / 1_000;
                    let (whole, part) = (micros / 1_000, micros % 1_000);
                    out!(self, "{}  {number}  {whole}.{part:03} ms\n", Ip(address));
                }
                Ok(_) => return self.net_failed(target, BROKEN),
                Err(np::ERR_TIMEOUT) => out!(
                    self,
                    "{}  {number}  {}\n",
                    Ip(address),
                    self.t(Msg::NetTimeout)
                ),
                Err(code) => return self.net_failed(target, code),
            }
            self.out.flush();
            let next = started.saturating_add(SECOND);
            while number < PINGS && clock_get().is_ok_and(|now| now < next) {
                if self.read_keys_with(true).1 {
                    out!(self, "{DIM}^C{NORMAL}\n");
                    return;
                }
                let _ = self.wake.wait(Deadline::At(next));
            }
        }
    }

    /// Prints why `target` cannot be reached.
    pub(super) fn net_failed(&mut self, target: &str, code: u32) {
        out!(self, "{RED}{target}: {}{NORMAL}\n", self.net_error(code));
    }
}
