// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sockets as capabilities (ADR-0053). Every socket has an endpoint of its own, a door: the
//! kernel tells when the last holder of its capability is gone, and the socket ends with it.

use crate::protocol as np;
use crate::server::{CLIENT, answer, fail, random};
use crate::stack::{Socket, Stack};
use crate::tcp::SOCKETS;
use alloc::{boxed::Box, vec::Vec};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header, u32_at, u64_at};
use libtoren::{Endpoint, Error, Message, Notification, OwnedHandle, ReplyToken, flags, rights};

/// The lowest bit that a door raises on the service's notification. The bits below are the
/// server's; the doors share the others.
const FIRST_BIT: u32 = 3;
/// Calls through one door before the next one gets its turn.
const TURN: usize = 16;
/// Notifications of all sockets together. A program's table has 255 entries, and the sockets and
/// the link need some too.
const WATCHERS: usize = 96;

struct Door {
    endpoint: OwnedHandle,
    /// `None` when the link that it was on is gone.
    socket: Option<Socket>,
    watchers: Vec<(OwnedHandle, u64)>,
}

pub struct Doors {
    doors: Vec<Option<Door>>,
    input: Box<[u8; MAX_MESSAGE]>,
    output: Box<[u8; MAX_MESSAGE]>,
}

fn bit(id: usize) -> u64 {
    1 << (FIRST_BIT as usize + id % (u64::BITS - FIRST_BIT) as usize)
}

impl Doors {
    pub fn new() -> Self {
        Self {
            doors: (0..SOCKETS).map(|_| None).collect(),
            input: Box::new([0; MAX_MESSAGE]),
            output: Box::new([0; MAX_MESSAGE]),
        }
    }

    /// Answers `OPEN` for a socket of that kind from the program with the badge `owner`.
    pub fn open(
        &mut self,
        stack: Option<&mut Stack>,
        wake: Notification,
        token: ReplyToken,
        (kind, owner): (u32, u64),
        now: u64,
    ) {
        let opened = stack.ok_or(np::ERR_OFFLINE).and_then(|stack| {
            let free = self.doors.iter().position(Option::is_none);
            let id = free.ok_or(np::ERR_BUSY)?;
            let mut port = [0; 2];
            if !random(&mut port) {
                return Err(np::ERR_BUSY);
            }
            let socket = stack.open(kind, owner, port)?;
            door(id, socket, wake)
                .map_err(|_| {
                    stack.release(socket, now);
                    np::ERR_BUSY
                })
                .map(|(door, sender)| {
                    self.doors[id] = Some(door);
                    sender
                })
        });
        match opened {
            // If the caller is gone, so is the only holder, and the door tells that.
            Ok(sender) => answer(CLIENT, token, &[], &[sender]),
            Err(code) => fail(CLIENT, token, code),
        }
    }

    /// The link is gone, and the sockets with it. Their holders are told when they ask.
    pub fn offline(&mut self) {
        for door in self.doors.iter_mut().flatten() {
            door.socket = None;
            door.ring();
        }
    }

    /// Tells the holders of `socket` that there is something new.
    pub fn ring(&mut self, socket: Socket) {
        let mut doors = self.doors.iter_mut().flatten();
        if let Some(door) = doors.find(|door| door.socket == Some(socket)) {
            door.ring();
        }
    }

    /// Answers the calls through the doors in `ready`, bits of the service's notification.
    /// Returns those with more calls.
    pub fn serve(
        &mut self,
        ready: u64,
        mut stack: Option<&mut Stack>,
        now: u64,
    ) -> Result<u64, Error> {
        let mut more = 0;
        for id in (0..SOCKETS).filter(|id| ready & bit(*id) != 0) {
            for turn in 0..=TURN {
                let watchers = self.doors.iter().flatten();
                let watchers = watchers.map(|door| door.watchers.len()).sum::<usize>();
                let Some(door) = &mut self.doors[id] else {
                    break;
                };
                if turn == TURN {
                    more |= bit(id);
                    break;
                }
                let mut message = Message::new(&mut self.input[..])?;
                let endpoint = Endpoint(door.endpoint.handle());
                let token = match endpoint.recv(&mut message, libtoren::Deadline::Now) {
                    Ok(token) => token,
                    Err(Error::PeerDead) => {
                        if let (Some(stack), Some(socket)) = (&mut stack, door.socket) {
                            stack.release(socket, now);
                        }
                        self.doors[id] = None;
                        break;
                    }
                    Err(Error::TimedOut | Error::WouldBlock) => break,
                    Err(error) => return Err(error),
                };
                let stack = stack.as_deref_mut().zip(door.socket);
                let output = &mut self.output[HEADER_SIZE..];
                let result = call(door, watchers, stack, &message, &token, output, now);
                reply(&mut self.output, token, result);
            }
        }
        Ok(more)
    }
}

/// A new door and the capability to it.
fn door(id: usize, socket: Socket, wake: Notification) -> Result<(Door, OwnedHandle), Error> {
    let root = Endpoint::create()?;
    let endpoint = root.handle().derive(rights::RECEIVE, 0)?;
    // `GRANT`: `WATCH` carries a notification.
    let sender = root
        .handle()
        .derive(rights::SEND | rights::GRANT, flags::TRANSFERABLE)?;
    // Only the holder can send once `root` is gone, so the kernel tells when it is.
    drop(root);
    Endpoint(endpoint.handle()).bind(Some((wake, bit(id))))?;
    let door = Door {
        endpoint,
        socket: Some(socket),
        watchers: Vec::new(),
    };
    Ok((door, sender))
}

impl Door {
    fn ring(&mut self) {
        // A notification that cannot be raised is no use to anybody.
        self.watchers
            .retain(|(watcher, bits)| Notification(watcher.handle()).signal(*bits).is_ok());
    }
}

/// One call through `door`. `watchers`: those of all doors. Returns the length of the answer in
/// `out`.
fn call(
    door: &mut Door,
    watchers: usize,
    stack: Option<(&mut Stack, Socket)>,
    message: &Message<'_>,
    token: &ReplyToken,
    out: &mut [u8],
    now: u64,
) -> Result<usize, u32> {
    let mut caps = message.caps().map(OwnedHandle::from_received);
    let cap = caps.next();
    let extra = caps.count();
    let packet = Packet::decode(message.bytes())
        .ok()
        .filter(|p| (p.protocol, p.version, p.flags) == (np::PROTOCOL, np::VERSION, 0))
        .ok_or(np::ERR_MALFORMED)?;
    let payload = packet.payload;
    let mut put = |bytes: &[u8]| {
        out[..bytes.len()].copy_from_slice(bytes);
        Ok(bytes.len())
    };
    if packet.op == np::WATCH {
        let bits = u64_at(payload, 0).filter(|&bits| bits != 0 && payload.len() == 8);
        let (Some(bits), Some(watcher), 0) = (bits, cap, extra) else {
            return Err(np::ERR_MALFORMED);
        };
        if door.watchers.len() >= np::WATCHERS || watchers >= WATCHERS {
            return Err(np::ERR_BUSY);
        }
        door.watchers.push((watcher, bits));
        return Ok(0);
    }
    if cap.is_some() {
        return Err(np::ERR_MALFORMED);
    }
    let Some((stack, socket)) = stack else {
        let ended = np::SocketState {
            state: np::ENDED,
            reason: np::ERR_OFFLINE,
            can: np::CAN_READ | np::CAN_WRITE,
            // Nobody counts that far.
            came: u32::MAX,
            went: u32::MAX,
            ..Default::default()
        };
        return match (packet.op, payload) {
            (np::STATE, []) => put(&ended.encode()),
            _ => Err(np::ERR_OFFLINE),
        };
    };
    match (packet.op, payload) {
        (np::CONNECT, remote) => {
            let (address, port) = np::decode_remote(remote).ok_or(np::ERR_MALFORMED)?;
            let mut chance = [0; 10];
            if !random(&mut chance) {
                return Err(np::ERR_BUSY);
            }
            stack.connect(socket, address, port, chance, now)?;
            Ok(0)
        }
        (np::SEND, data @ [_, ..]) => {
            let mut chance = [0; 4];
            if !random(&mut chance) {
                return Err(np::ERR_BUSY);
            }
            let taken = stack.send(socket, data, chance, now)?;
            put(&(taken as u32).to_le_bytes())
        }
        (np::RECEIVE | np::PEEK, &[_, _, _, _]) => {
            let most = u32_at(payload, 0).unwrap_or(0) as usize;
            // What the caller has no room for would be lost.
            let room = token.capacity().saturating_sub(HEADER_SIZE).min(out.len());
            if most == 0 || room == 0 {
                return Err(np::ERR_MALFORMED);
            }
            stack.receive(socket, &mut out[..most.min(room)], packet.op == np::PEEK)
        }
        (np::STATE, []) => put(&stack.state(socket)?.encode()),
        (np::ADDRESS, []) => put(stack.addresses(socket).as_flattened()),
        (np::FINISH, []) => stack.finish(socket).map(|()| 0),
        _ => Err(np::ERR_MALFORMED),
    }
}

/// Answers with the first bytes behind the header in `buffer`, or with an error code.
fn reply(buffer: &mut [u8; MAX_MESSAGE], mut token: ReplyToken, result: Result<usize, u32>) {
    let length = match result {
        Ok(length) => length,
        Err(code) => return fail(CLIENT, token, code),
    };
    let Ok(length) = header(&mut buffer[..], CLIENT.0, CLIENT.1, np::OK, 0, length) else {
        return;
    };
    if let Ok(mut message) = Message::new(&mut buffer[..])
        && message.set_len(length).is_ok()
    {
        // A caller that is gone gets no answer.
        let _ = token.reply(message);
    }
}
