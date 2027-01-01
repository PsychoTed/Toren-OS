// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network for programs without a heap: calls to `net-service` over a program's network capability (ADR-0053),
//! and the little of the web that needs nothing else ([`web`]). `toren-web` builds on it.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

#[path = "../../net-protocol.rs"]
#[allow(dead_code)] // Each program needs some of it.
pub mod protocol;
pub mod web;

use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{Deadline, Endpoint, Message, OwnedHandle, clock_get};
use protocol as np;

pub const SECOND: u64 = 1_000_000_000;
/// Longer than the service's own limit for a name.
const ANSWER_NS: u64 = 15 * SECOND;

/// The service cannot be reached, or answered nonsense. Never an error code of the protocol.
pub const BROKEN: u32 = u32::MAX;
/// No name server answered; the same way.
pub const NO_NAME_SERVER: u32 = BROKEN - 1;

/// Why a connection to a web server failed, besides the protocol's error codes.
pub mod why {
    /// Nobody that Toren trusts vouches for the machine.
    pub const UNTRUSTED: u32 = 200;
    pub const OTHER_NAME: u32 = 201;
    /// The certificate is not valid now, or the clock is wrong.
    pub const TIME: u32 = 202;
    pub const CERTIFICATE: u32 = 203;
    /// No TLS 1.3.
    pub const INCOMPATIBLE: u32 = 204;
    pub const BROKEN: u32 = 205;
    /// No memory or no random numbers here.
    pub const INTERNAL: u32 = 206;
    /// The connection ended before the other side said that it was done.
    pub const CUT: u32 = 207;
    /// What came is not an answer that `toren-web` understands.
    pub const ANSWER: u32 = 208;
}

/// One call of a protocol (number, version, operation) in which 0 answers a success and `u32::MAX` a failure, with
/// an error code or nothing. `buffer` has room for the request and the answer.
pub fn call(
    service: Endpoint,
    kind: (u16, u16, u32),
    payload: &[u8],
    reply: &mut [u8],
    buffer: &mut [u8],
) -> Result<usize, u32> {
    call_with(service, kind, payload, None, reply, buffer).map(|(length, _)| length)
}

/// The same with a capability along, and the one that came with the answer.
pub fn call_with(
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

/// Asks the service; the answer goes to the start of `reply`.
pub fn ask(service: Endpoint, op: u32, payload: &[u8], reply: &mut [u8]) -> Result<usize, u32> {
    let mut buffer = [0; HEADER_SIZE + np::NAME_MAX];
    let kind = (np::PROTOCOL, np::VERSION, op);
    call(service, kind, payload, reply, &mut buffer)
}

/// The address of a machine that is given by its name or its address.
pub fn address_of(service: Endpoint, target: &str) -> Result<[u8; 4], u32> {
    if let Some(address) = web::ipv4(target) {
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

/// Ask the network service for a capability with only `rights`, and its badge for [`change`].
pub fn limit(service: Endpoint, rights: u64) -> Result<(u64, OwnedHandle), u32> {
    let mut buffer = [0; HEADER_SIZE + 8];
    let request = (np::PROTOCOL, np::VERSION, np::LIMIT);
    let rights = rights.to_le_bytes();
    let mut badge = [0; 8];
    match call_with(service, request, &rights, None, &mut badge, &mut buffer)? {
        (8, Some(capability)) => Ok((u64::from_le_bytes(badge), capability)),
        _ => Err(BROKEN),
    }
}

/// From now on the program with this badge has these `rights`, also for what it has open.
pub fn change(service: Endpoint, badge: u64, rights: u64) -> Result<(), u32> {
    let mut payload = [0; 16];
    payload[..8].copy_from_slice(&badge.to_le_bytes());
    payload[8..].copy_from_slice(&rights.to_le_bytes());
    let mut buffer = [0; HEADER_SIZE + 16];
    let request = (np::PROTOCOL, np::VERSION, np::CHANGE);
    call(service, request, &payload, &mut [], &mut buffer).map(|_| ())
}

/// Whether the program with this badge has tried to reach the home network, so that the user is to be asked
/// ([`np::TRIED`]).
pub fn has_tried_home(service: Endpoint, badge: u64) -> Result<bool, u32> {
    let mut answer = [0; 4];
    ask(service, np::TRIED, &badge.to_le_bytes(), &mut answer)?;
    Ok(answer != [0; 4])
}

/// Bytes in one call for programs with a small stack.
pub const PIECE: usize = 1024;

/// A socket of `net-service`. It ends with the value.
pub struct Socket(OwnedHandle);

impl Socket {
    /// `kind`: `np::TCP` or `np::UDP`.
    pub fn open(service: Endpoint, kind: u32) -> Result<Self, u32> {
        let kind = kind.to_le_bytes();
        let mut buffer = [0; HEADER_SIZE + 8];
        let request = (np::PROTOCOL, np::VERSION, np::OPEN);
        let (_, socket) = call_with(service, request, &kind, None, &mut [], &mut buffer)?;
        socket.map(Self).ok_or(BROKEN)
    }

    pub fn ask(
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

    /// The next bytes that came, to the start of `bytes`, and how many. `buffer` has room for the answer: for programs with a
    /// heap, as it takes fewer calls than [`Socket::ask`].
    pub fn receive(&self, bytes: &mut [u8], buffer: &mut [u8]) -> Result<usize, u32> {
        let most = bytes.len().min(buffer.len().saturating_sub(HEADER_SIZE)) as u32;
        let request = (np::PROTOCOL, np::VERSION, np::RECEIVE);
        let service = Endpoint(self.0.handle());
        call(service, request, &most.to_le_bytes(), bytes, buffer)
    }

    /// All of `data` that there is room for, with how much that was.
    pub fn send(&self, data: &[u8]) -> Result<usize, u32> {
        let mut taken = [0; 4];
        let data = &data[..data.len().min(PIECE)];
        self.ask(np::SEND, data, None, &mut taken)?;
        Ok(u32::from_le_bytes(taken) as usize)
    }
}
