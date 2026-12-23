// SPDX-License-Identifier: MIT OR Apache-2.0
//! `net` and `ping` over the network capability (docs/NETWORK.md). `net-service` does the work;
//! the shell only asks and prints.

use super::{BRIGHT, DIM, NORMAL, RED, Shell};
use crate::net_protocol as np;
use crate::text::Msg;
use core::fmt::Write;
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{Deadline, Endpoint, Message, OwnedHandle, clock_get};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

pub(super) const SECOND: u64 = 1_000_000_000;
/// Longer than the service's own limit for a name.
const ANSWER_NS: u64 = 15 * SECOND;
const PINGS: u32 = 4;
const PING_MS: u32 = 2_000;

/// The service cannot be reached, or answered nonsense. Never an error code of the protocol.
pub(super) const BROKEN: u32 = u32::MAX;
/// No name server answered; the same way.
const NO_NAME_SERVER: u32 = BROKEN - 1;

struct Ip([u8; 4]);

impl core::fmt::Display for Ip {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

/// Asks the service; the answer goes to the start of `reply`.
pub(super) fn ask(
    service: Endpoint,
    op: u32,
    payload: &[u8],
    reply: &mut [u8],
) -> Result<usize, u32> {
    let mut buffer = [0; HEADER_SIZE + np::NAME_MAX];
    let kind = (np::PROTOCOL, np::VERSION, op);
    call(service, kind, payload, reply, &mut buffer)
}

/// The address of a machine that is given by its name or its address.
pub(super) fn address_of(service: Endpoint, target: &str) -> Result<[u8; 4], u32> {
    if let Some(address) = crate::line::ipv4(target) {
        return Ok(address);
    }
    // One to four addresses; the first will do.
    let mut reply = [0; 16];
    match ask(service, np::RESOLVE, target.as_bytes(), &mut reply) {
        Ok(4..) => Ok([reply[0], reply[1], reply[2], reply[3]]),
        Ok(_) => Err(BROKEN),
        Err(np::ERR_TIMEOUT) => Err(NO_NAME_SERVER),
        Err(code) => Err(code),
    }
}

/// One call of a protocol (number, version, operation) in which 0 answers a success and `u32::MAX` a failure, with
/// an error code or nothing. `buffer` has room for the request and the answer.
pub(super) fn call(
    service: Endpoint,
    kind: (u16, u16, u32),
    payload: &[u8],
    reply: &mut [u8],
    buffer: &mut [u8],
) -> Result<usize, u32> {
    call_with(service, kind, payload, None, reply, buffer).map(|(length, _)| length)
}

/// The same with a capability along, and the one that came with the answer.
pub(super) fn call_with(
    service: Endpoint,
    (protocol, version, op): (u16, u16, u32),
    payload: &[u8],
    send: Option<OwnedHandle>,
    reply: &mut [u8],
    buffer: &mut [u8],
) -> Result<(usize, Option<OwnedHandle>), u32> {
    let broken = |_| BROKEN;
    let length = header(buffer, protocol, version, op, 0, payload.len()).map_err(|_| BROKEN)?;
    buffer
        .get_mut(HEADER_SIZE..length)
        .ok_or(BROKEN)?
        .copy_from_slice(payload);
    let mut message = Message::new(buffer).map_err(broken)?;
    message.set_len(length).map_err(broken)?;
    // Kept until after the call, which takes it.
    if let Some(cap) = &send {
        message.push_cap(cap.handle()).map_err(broken)?;
    }
    let deadline = Deadline::At(clock_get().map_err(broken)?.saturating_add(ANSWER_NS));
    service.call(&mut message, deadline).map_err(broken)?;
    let mut caps = message.caps().map(OwnedHandle::from_received);
    let cap = caps.next();
    caps.for_each(drop);
    let packet = Packet::decode(message.bytes()).map_err(|_| BROKEN)?;
    if (packet.protocol, packet.version) != (protocol, version) {
        return Err(BROKEN);
    }
    match packet.op {
        np::OK => {
            let to = reply.get_mut(..packet.payload.len()).ok_or(BROKEN)?;
            to.copy_from_slice(packet.payload);
            Ok((packet.payload.len(), cap))
        }
        np::FAILURE => Err(packet.payload.try_into().map_or(BROKEN, u32::from_le_bytes)),
        _ => Err(BROKEN),
    }
}

/// Ask the network service for a capability with only `rights`.
pub(super) fn limit(service: Endpoint, rights: u64) -> Result<OwnedHandle, u32> {
    let mut buffer = [0; HEADER_SIZE + 8];
    let request = (np::PROTOCOL, np::VERSION, np::LIMIT);
    let rights = rights.to_le_bytes();
    let (_, capability) = call_with(service, request, &rights, None, &mut [], &mut buffer)?;
    capability.ok_or(BROKEN)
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
            Ok(capability) => Some(capability),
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
            np::ERR_NOT_FOUND => Msg::NetNotFound,
            np::ERR_ADDRESS => Msg::NetAddress,
            np::ERR_RIGHT => Msg::NetRight,
            np::ERR_REFUSED => Msg::NetRefused,
            np::ERR_TOO_LONG => Msg::NetTooLong,
            np::ERR_RESET | np::ERR_NOT_CONNECTED => Msg::NetReset,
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
