// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sockets as capabilities (ADR-0053). Every socket has an endpoint of its own, a door: the
//! kernel tells when the last holder of its capability is gone, and the socket ends with it. Processes that
//! share a socket have a door each (`SHARE`), so that what one of them leaves behind goes when it ends.

use crate::loopback::{ENDS, Loopback, is_loopback};
use crate::pages::Page;
use crate::places::free_place;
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
/// All of them: more than one for a socket that is shared.
pub const DOORS: usize = SOCKETS + ENDS + 64;
/// Those of one program, with the ones that it started.
const PROGRAM_DOORS: usize = 384;
/// Calls through one door before the next one gets its turn.
const TURN: usize = 16;
/// Notifications of all sockets together. Each is an entry in this program's table, as the sockets
/// and the link are, and that table has room for 1023.
const WATCHERS: usize = 384;
const _: () = assert!(DOORS + WATCHERS < 1000);

/// Where a socket is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Place {
    /// New, or connected to the program itself.
    Here(usize),
    Link(Socket),
}

struct Door {
    endpoint: OwnedHandle,
    /// `None` when the link that it was on is gone.
    socket: Option<Place>,
    /// The badge of the program that opened it.
    owner: u64,
    watchers: Vec<(OwnedHandle, u64)>,
    /// Where the holder reads the state (`LEND_STATE`).
    page: Option<Page>,
}

pub struct Doors {
    doors: Vec<Option<Door>>,
    here: Loopback,
    input: Box<[u8; MAX_MESSAGE]>,
    output: Box<[u8; MAX_MESSAGE]>,
}

fn bit(id: usize) -> u64 {
    1 << (FIRST_BIT as usize + id % (u64::BITS - FIRST_BIT) as usize)
}

impl Doors {
    pub fn new() -> Self {
        Self {
            doors: Vec::with_capacity(DOORS),
            here: Loopback::new(),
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
        let mut stack = stack;
        let opened = self.free(owner).and_then(|id| {
            let place = match (kind, &mut stack) {
                // Whether it goes to the network shows later.
                (np::TCP, _) => Place::Here(self.here.open(owner)?),
                (_, None) => return Err(np::ERR_OFFLINE),
                (_, Some(stack)) => Place::Link(stack.open(kind, owner, chance()?)?),
            };
            let (door, sender) = door(id, Some(place), owner, wake).map_err(|_| {
                self.here.release_place(place, stack, now);
                np::ERR_BUSY
            })?;
            self.doors[id] = Some(door);
            Ok(sender)
        });
        match opened {
            // If the caller is gone, so is the only holder, and the door tells that.
            Ok(sender) => answer(CLIENT, token, &[], &[sender]),
            Err(code) => fail(CLIENT, token, code),
        }
    }

    /// The place for a new door of the program with the badge `owner`.
    fn free(&mut self, owner: u64) -> Result<usize, u32> {
        let doors = self.doors.iter().flatten();
        let own = doors.filter(|door| door.owner == owner).count();
        if owner != 0 && own >= PROGRAM_DOORS {
            return Err(np::ERR_BUSY);
        }
        free_place(&mut self.doors, DOORS).ok_or(np::ERR_BUSY)
    }

    /// Answers `SHARE`: another door to the socket `socket` of `owner`.
    fn share(&mut self, socket: Option<Place>, owner: u64, wake: Notification, token: ReplyToken) {
        let shared = self.free(owner).and_then(|id| {
            let (door, sender) = door(id, socket, owner, wake).map_err(|_| np::ERR_BUSY)?;
            self.doors[id] = Some(door);
            Ok(sender)
        });
        match shared {
            Ok(sender) => answer(CLIENT, token, &[], &[sender]),
            Err(code) => fail(CLIENT, token, code),
        }
    }

    /// Answers `ACCEPT`: a door to the next connection that waits at `socket` of `owner`.
    fn accept(
        &mut self,
        socket: Option<Place>,
        stack: Option<&mut Stack>,
        owner: u64,
        wake: Notification,
        token: ReplyToken,
    ) {
        let mut stack = stack;
        let accepted = self.free(owner).and_then(|id| {
            let place = match (socket, &mut stack) {
                (Some(Place::Here(listener)), _) => Place::Here(self.here.first_waiting(listener)?),
                (Some(Place::Link(listener)), Some(stack)) => {
                    Place::Link(stack.first_waiting(listener)?)
                }
                _ => return Err(np::ERR_OFFLINE),
            };
            let (door, sender) = door(id, Some(place), owner, wake).map_err(|_| np::ERR_BUSY)?;
            match (place, &mut stack) {
                (Place::Here(id), _) => self.here.take(id),
                (Place::Link(socket), Some(stack)) => stack.take(socket),
                _ => {}
            }
            self.doors[id] = Some(door);
            Ok(sender)
        });
        self.say_states(stack);
        match accepted {
            Ok(sender) => answer(CLIENT, token, &[], &[sender]),
            Err(code) => fail(CLIENT, token, code),
        }
    }

    /// Write what has changed in the pages of the sockets. Before anybody can know of it in another way: before a call is
    /// answered, and before a holder is woken.
    pub fn say_states(&mut self, mut stack: Option<&mut Stack>) {
        for door in self.doors.iter_mut().flatten() {
            if let Some(page) = &mut door.page {
                let stack = stack.as_deref_mut();
                page.say(state(door.socket, &mut self.here, stack).ok());
            }
        }
    }

    /// Answers `LEND_STATE` for the door `id`.
    fn lend_state(&mut self, id: usize, stack: Option<&mut Stack>, token: ReplyToken) {
        let Some(door) = &mut self.doors[id] else {
            return;
        };
        if door.page.is_none() {
            door.page = Page::new(id).ok();
        }
        let lent = door.page.as_ref().map(Page::share);
        self.say_states(stack);
        match lent {
            Some(Ok(page)) => answer(CLIENT, token, &[], &[page]),
            _ => fail(CLIENT, token, np::ERR_BUSY),
        }
    }

    /// The link is gone, and the sockets on it. Their holders are told when they ask.
    pub fn offline(&mut self) {
        for door in self.doors.iter_mut().flatten() {
            if matches!(door.socket, Some(Place::Link(_))) {
                door.socket = None;
            }
        }
        self.say_states(None);
        let doors = self.doors.iter_mut().flatten();
        doors
            .filter(|door| door.socket.is_none())
            .for_each(Door::ring);
    }

    /// Tells the holders of `socket` that there is something new.
    pub fn ring(&mut self, socket: Socket) {
        self.ring_at(Place::Link(socket));
    }

    fn ring_at(&mut self, place: Place) {
        let doors = self.doors.iter_mut().flatten();
        doors
            .filter(|door| door.socket == Some(place))
            .for_each(Door::ring);
    }

    /// Tells the holders of the sockets of programs to themselves that there is something new.
    fn ring_here(&mut self, stack: Option<&mut Stack>) {
        let mut next = self.here.changed();
        if next.is_some() {
            self.say_states(stack);
        }
        while let Some(end) = next {
            self.ring_at(Place::Here(end));
            next = self.here.changed();
        }
    }

    /// Answers the calls through the doors in `ready`, bits of the service's notification.
    /// Returns those with more calls.
    pub fn serve(
        &mut self,
        ready: u64,
        mut stack: Option<&mut Stack>,
        wake: Notification,
        now: u64,
    ) -> Result<u64, Error> {
        let mut more = 0;
        for id in (0..self.doors.len()).filter(|id| ready & bit(*id) != 0) {
            for turn in 0..=TURN {
                self.ring_here(stack.as_deref_mut());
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
                        let socket = door.socket;
                        self.doors[id] = None;
                        let mut others = self.doors.iter().flatten();
                        if let Some(place) = socket
                            && others.all(|door| door.socket != Some(place))
                        {
                            self.here.release_place(place, stack.as_deref_mut(), now);
                        }
                        break;
                    }
                    Err(Error::TimedOut | Error::WouldBlock) => break,
                    Err(error) => return Err(error),
                };
                let (socket, owner) = (door.socket, door.owner);
                if is_plain(&message, np::SHARE) {
                    self.share(socket, owner, wake, token);
                    continue;
                }
                if is_plain(&message, np::LEND_STATE) {
                    self.lend_state(id, stack.as_deref_mut(), token);
                    continue;
                }
                if is_plain(&message, np::ACCEPT) {
                    self.accept(socket, stack.as_deref_mut(), owner, wake, token);
                    continue;
                }
                let mut place = socket;
                let mut moved = None;
                if let Some(Place::Here(end)) = place
                    && let Some(options) = self.here.can_leave(end)
                    && goes_out(&message)
                {
                    let there = stack.as_deref_mut().ok_or(np::ERR_OFFLINE);
                    let there = there.and_then(|stack| {
                        let socket = stack.open(np::TCP, owner, [0; 2])?;
                        stack.set_options(socket, options).map(|()| socket)
                    });
                    match there {
                        Ok(there) => {
                            place = Some(Place::Link(there));
                            moved = place.map(|there| (end, there));
                        }
                        Err(code) => {
                            fail(CLIENT, token, code);
                            continue;
                        }
                    }
                }
                let place = match (place, stack.as_deref_mut()) {
                    (Some(Place::Here(end)), _) => Some(At::Here(&mut self.here, end)),
                    (Some(Place::Link(socket)), Some(stack)) => Some(At::Link(stack, socket)),
                    _ => None,
                };
                let output = &mut self.output[HEADER_SIZE..];
                let result = call(door, watchers, place, &message, &token, output, now);
                if let Some((end, there)) = moved {
                    if result.is_ok() {
                        let doors = self.doors.iter_mut().flatten();
                        doors
                            .filter(|door| door.socket == socket)
                            .for_each(|door| door.socket = Some(there));
                        self.here.release(end);
                    } else {
                        // It can still go somewhere else.
                        self.here.release_place(there, stack.as_deref_mut(), now);
                    }
                }
                self.say_states(stack.as_deref_mut());
                reply(&mut self.output, token, result);
            }
        }
        self.ring_here(stack);
        Ok(more)
    }
}

impl Loopback {
    /// Nobody has the socket at `place` any more.
    fn release_place(&mut self, place: Place, stack: Option<&mut Stack>, now: u64) {
        match (place, stack) {
            (Place::Here(end), _) => self.release(end),
            (Place::Link(socket), Some(stack)) => stack.release(socket, now),
            // It went with the link.
            (Place::Link(_), None) => {}
        }
    }
}

/// Random bytes, for a port or a first number that nobody can guess.
fn chance<const N: usize>() -> Result<[u8; N], u32> {
    let mut bytes = [0; N];
    match random(&mut bytes) {
        true => Ok(bytes),
        false => Err(np::ERR_BUSY),
    }
}

/// A new door and the capability to it.
fn door(
    id: usize,
    socket: Option<Place>,
    owner: u64,
    wake: Notification,
) -> Result<(Door, OwnedHandle), Error> {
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
        socket,
        owner,
        watchers: Vec::new(),
        page: None,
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

/// Whether it asks for `op`, with nothing else in it. [`call`] refuses the others.
fn is_plain(message: &Message<'_>, op: u32) -> bool {
    let plain = (np::PROTOCOL, np::VERSION, 0, op);
    let packet = Packet::decode(message.bytes());
    packet.is_ok_and(|p| (p.protocol, p.version, p.flags, p.op) == plain && p.payload.is_empty())
        && message.caps().next().is_none()
}

/// Whether a new TCP socket needs the network for this: to connect to another machine, or to let others connect.
fn goes_out(message: &Message<'_>) -> bool {
    let packet = Packet::decode(message.bytes()).ok();
    message.caps().next().is_none()
        && packet.is_some_and(|packet| match packet.op {
            np::CONNECT => {
                np::decode_remote(packet.payload).is_some_and(|(address, _)| !is_loopback(address))
            }
            np::LISTEN => true,
            _ => false,
        })
}

/// What the holders of a socket are told of it.
fn state(
    socket: Option<Place>,
    here: &mut Loopback,
    stack: Option<&mut Stack>,
) -> Result<np::SocketState, u32> {
    match (socket, stack) {
        (Some(Place::Here(end)), _) => here.state(end),
        (Some(Place::Link(socket)), Some(stack)) => stack.state(socket),
        (Some(Place::Link(_)), None) | (None, _) => Ok(GONE),
    }
}

/// The state of a socket whose link is gone.
const GONE: np::SocketState = np::SocketState {
    state: np::ENDED,
    reason: np::ERR_OFFLINE,
    can: np::CAN_READ | np::CAN_WRITE,
    waiting: 0,
    room: 0,
    // Nobody counts that far.
    came: u32::MAX,
    went: u32::MAX,
};

/// What a call is for.
enum At<'a> {
    Here(&'a mut Loopback, usize),
    Link(&'a mut Stack, Socket),
}

/// One call through `door`. `watchers`: those of all doors. Returns the length of the answer in
/// `out`.
fn call(
    door: &mut Door,
    watchers: usize,
    place: Option<At<'_>>,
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
    let Some(place) = place else {
        return match (packet.op, payload) {
            (np::STATE, []) => put(&GONE.encode()),
            _ => Err(np::ERR_OFFLINE),
        };
    };
    // What the caller has no room for would be lost.
    let room = token.capacity().saturating_sub(HEADER_SIZE);
    let most = u32_at(payload, 0).unwrap_or(0) as usize;
    let (stack, socket) = match place {
        At::Link(stack, socket) => (stack, socket),
        At::Here(here, end) => {
            return match (packet.op, payload) {
                (np::BIND, name) => {
                    let name = np::decode_remote(name).ok_or(np::ERR_MALFORMED)?;
                    let port = u16::from_le_bytes(chance()?);
                    here.bind(end, name, port).map(|()| 0)
                }
                (np::CONNECT, to) => {
                    let to = np::decode_remote(to).ok_or(np::ERR_MALFORMED)?;
                    let port = u16::from_le_bytes(chance()?);
                    here.connect(end, to, port).map(|()| 0)
                }
                (np::LISTEN, &[0, 0, _, _]) => here.listen(end).map(|()| 0),
                (np::SEND, data @ [_, ..]) => {
                    let taken = here.send(end, data)?;
                    put(&(taken as u32).to_le_bytes())
                }
                (np::RECEIVE | np::PEEK, &[_, _, _, _]) if most.min(room) > 0 => {
                    let most = most.min(room).min(out.len());
                    here.receive(end, &mut out[..most], packet.op == np::PEEK)
                }
                (np::STATE, []) => put(&here.state(end)?.encode()),
                (np::ADDRESS, []) => put(here.addresses(end).as_flattened()),
                (np::OPTIONS, &[_, _, _, _]) => here.set_options(end, most as u32).map(|()| 0),
                (np::FINISH, []) => here.finish(end).map(|()| 0),
                _ => Err(np::ERR_MALFORMED),
            };
        }
    };
    match (packet.op, payload) {
        (np::CONNECT, remote) => {
            let (address, port) = np::decode_remote(remote).ok_or(np::ERR_MALFORMED)?;
            stack.connect(socket, address, port, chance()?, now)?;
            Ok(0)
        }
        (np::LISTEN, &[a, b, c, d]) => {
            let (port, backlog) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
            stack.listen(socket, port, backlog, chance()?).map(|()| 0)
        }
        (np::SEND, data @ [_, ..]) => {
            let taken = stack.send(socket, data, chance()?, now)?;
            put(&(taken as u32).to_le_bytes())
        }
        (np::RECEIVE | np::PEEK, &[_, _, _, _]) => {
            let room = room.min(out.len());
            if most == 0 || room == 0 {
                return Err(np::ERR_MALFORMED);
            }
            stack.receive(socket, &mut out[..most.min(room)], packet.op == np::PEEK)
        }
        (np::STATE, []) => put(&stack.state(socket)?.encode()),
        (np::ADDRESS, []) => put(stack.addresses(socket).as_flattened()),
        (np::OPTIONS, &[_, _, _, _]) => stack.set_options(socket, most as u32).map(|()| 0),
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
