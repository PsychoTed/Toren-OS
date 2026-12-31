// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network protocol (protocol 8, version 1) between programs with the `net` capability and
//! `net-service`. See docs/NETWORK.md.
//!
//! A request that has to wait for the network (`RESOLVE`, `PING`) is answered when the result is
//! there, at the latest after its own time limit, and other requests are served meanwhile.
//! IPv4 addresses are four bytes in network order. Everything else is little-endian.

use core::sync::atomic::{AtomicU64, Ordering, fence};

pub const PROTOCOL: u16 = 8;
pub const VERSION: u16 = 1;

/// Empty. Reply: `STATUS_BYTES` bytes, see [`Status`]. A capability from `LIMIT` gets no hardware
/// address.
pub const STATUS: u32 = 1;
/// A host name, `1..=NAME_MAX` ASCII bytes. Reply: one to four IPv4 addresses.
pub const RESOLVE: u32 = 2;
/// An IPv4 address, `u32` time limit in milliseconds (`1..=PING_MAX_MS`). Sends one ICMP echo
/// request. Reply: `u64` nanoseconds until the answer came.
pub const PING: u32 = 3;
/// `u32` kind, [`TCP`] or [`UDP`]. Reply: a capability, the socket. Only it takes the operations below, and
/// the socket ends when the last holder of the capability is gone.
pub const OPEN: u32 = 4;
/// `u64` bits and a notification: raises the bits when there is something new for the owner that
/// the answer to the last `STATE`, `SEND` or `RECEIVE` did not say. At most [`WATCHERS`] for one
/// capability. Reply: empty.
pub const WATCH: u32 = 5;
/// An address (16 bytes, IPv4 as `::ffff:a.b.c.d`) and a `u16` port. Reply: empty, at once.
/// `STATE` tells how it goes. For UDP it changes nothing but the answer to `ADDRESS`, for all who share the socket. With TCP to
/// 127.0.0.0/8 the program reaches only itself and those that it started ([`BIND`]),
/// and needs no right.
pub const CONNECT: u32 = 6;
/// `1..=DATA_MAX` bytes. Reply: `u32`, how many of them were taken. UDP: one datagram, an address
/// and a port as in `CONNECT` and then at least one byte; it is taken whole. One to [`NAME_PORT`] of
/// this machine (127.0.0.0/8) goes to the network's name servers, if it is a plain DNS question of
/// at most [`QUESTION_MAX`] bytes.
pub const SEND: u32 = 7;
/// `u32`, how many bytes at most (`1..=DATA_MAX`). Reply: the bytes, none when the other side has
/// said that nothing more comes. UDP: one datagram from a machine and port that this socket has
/// sent to, behind their address and port. What there is no room for is lost.
pub const RECEIVE: u32 = 8;
/// Empty. Reply: `SOCKET_STATE_BYTES` bytes, see [`SocketState`].
pub const STATE: u32 = 9;
/// Empty: nothing more will be sent. Reply: empty. Only TCP.
pub const FINISH: u32 = 10;
/// `u64` rights ([`rights`]), or 0 for a program that may get some later. Reply: the `u64` badge that
/// [`CHANGE`] knows the program by, and a network capability with just those rights, to pass on
/// to one program and those that it starts, which count as one for the limits. Only for the holder
/// of a capability without a badge: others would get around the limits.
pub const LIMIT: u32 = 11;
/// Empty. Reply: the socket's own address and port and then the other side's, each as in
/// `CONNECT`. 0.0.0.0 and 0 for what there is not (yet), and for the other side of UDP what the last `CONNECT` said.
pub const ADDRESS: u32 = 12;
/// As `RECEIVE`, but what it answers with stays there for the next one.
pub const PEEK: u32 = 13;
/// Empty. Reply: another capability for the same socket, for a process that shares it. The socket ends
/// when both are gone, and each has its own [`WATCHERS`], which go with it.
pub const SHARE: u32 = 14;
/// `u32`, all that shall be on of [`NO_DELAY`]. Reply: empty. At any time, only TCP.
pub const OPTIONS: u32 = 15;

/// `u16` port, 0 for any free one of the dynamic ports, and `u16` how many connections may wait for `ACCEPT`,
/// at most [`BACKLOG_MAX`]. Reply: empty. From then on others can connect, whoever reaches this machine.
/// Needs [`rights::LISTEN`]. Only TCP, on a new socket.
pub const LISTEN: u32 = 16;
/// Empty, to a socket that listens. Reply: a capability, the socket of the connection that has waited
/// longest. It counts for the limits since it came in.
pub const ACCEPT: u32 = 17;
/// The `u64` badge of a program, from [`LIMIT`], and the `u64` rights that it has from now on. Connections that they do not
/// allow break off, and its sockets do not hear from there any more. Whoever changed them gives back those
/// from the start when the program has ended: there is only room for so many. Reply: empty. As `LIMIT` only for the holder of a
/// capability without a badge.
pub const CHANGE: u32 = 18;
/// The `u64` badge of a program with [`rights::ASK`]. Reply: `u32` 1 if it has tried to reach the home network, so that the
/// user is to be asked, else 0. 1 comes only once, until the program has lost that right and got it again. As `LIMIT` only
/// for the holder of a capability without a badge.
pub const TRIED: u32 = 19;

/// An address of this machine for the program alone (127.0.0.0/8) and a port, as in `CONNECT`, 0 for any free one of the dynamic
/// ports. Reply: empty. Only TCP, on a new socket. `LISTEN` lets only this program connect to it then, with those that it
/// started, takes 0 for the port, and needs no right. `CONNECT` reaches it at once.
pub const BIND: u32 = 20;

/// Empty. Reply: a page of memory to read, where the service keeps what `STATE` would say now ([`read_state`]): it is there
/// before the answer to whatever changed it, and before [`WATCH`]'s bits are raised. Ends with the capability of the socket.
/// `ERR_BUSY`: there is none for it, and `STATE` still answers.
pub const LEND_STATE: u32 = 21;

/// Send small pieces at once, instead of keeping them until the other side has everything before them.
pub const NO_DELAY: u32 = 1;

pub const TCP: u32 = 1;
pub const UDP: u32 = 2;
/// The address and the port in `CONNECT`, and before every datagram.
pub const REMOTE_BYTES: usize = 18;
/// One page less the header of a message.
pub const DATA_MAX: usize = 4096 - 16;
pub const WATCHERS: usize = 4;
pub const BACKLOG_MAX: u16 = 16;

pub const NAME_MAX: usize = 253;
pub const NAME_PORT: u16 = 53;
pub const QUESTION_MAX: usize = 512;
pub const PING_MAX_MS: u32 = 10_000;

/// Reply to a successful request.
pub const OK: u32 = 0;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
/// No network device, no cable, or no address yet ([`Status::state`] says which).
pub const ERR_OFFLINE: u32 = 2;
/// Too many requests are waiting already.
pub const ERR_BUSY: u32 = 3;
pub const ERR_TIMEOUT: u32 = 4;
/// The name does not exist, has no IPv4 address, or no name server answered.
pub const ERR_NOT_FOUND: u32 = 5;
/// Not an address that one machine can have (broadcast, multicast, 0.0.0.0).
pub const ERR_ADDRESS: u32 = 6;
/// The program does not have the right that this needs ([`rights`]).
pub const ERR_RIGHT: u32 = 7;
/// Nothing to receive yet, no room to send yet, or not connected yet.
pub const ERR_WAIT: u32 = 8;
/// Not connected, or nothing more may be sent.
pub const ERR_NOT_CONNECTED: u32 = 9;
/// Nobody listens on that port.
pub const ERR_REFUSED: u32 = 10;
/// The other side broke the connection off.
pub const ERR_RESET: u32 = 11;
/// The datagram does not fit in one packet; `room` in the state says how long it may be.
pub const ERR_TOO_LONG: u32 = 12;
/// Another socket listens on that port.
pub const ERR_IN_USE: u32 = 13;

/// What the owner of the network capability may do (ADR-0053), until a [`CHANGE`]: the low bits of its badge. The rest
/// of the badge tells programs apart. A capability without a badge, which only the system has, may
/// do everything.
pub mod rights {
    /// Connections and datagrams to the internet, and looking up names.
    pub const CONNECT: u64 = 1;
    /// The same to the home network and to this machine.
    pub const LOCAL: u64 = 2;
    /// Waiting for others to connect.
    pub const LISTEN: u64 = 4;
    pub const PING: u64 = 8;
    /// Without `LOCAL`: the user has not said yet whether the program may have it. For [`HELD_NS`] after its first try, a
    /// connection to there waits for the answer, which is a [`CHANGE`](super::CHANGE), and is `CONNECTING` meanwhile. Only
    /// from a `CHANGE`.
    pub const ASK: u64 = 16;
    pub const ALL: u64 = CONNECT | LOCAL | LISTEN | PING | ASK;
    /// In the badge of an app that the kernel started, over its number. The service's own numbers never reach it.
    pub const APP: u64 = 1 << 63;
    /// The rest of the badge begins here.
    pub const BITS: u32 = 8;

    pub const fn allows(badge: u64, right: u64) -> bool {
        badge == 0 || badge & right == right
    }
}

/// How long the user has to answer ([`rights::ASK`]) before what waits for it ends with [`ERR_RIGHT`].
pub const HELD_NS: u64 = 60_000_000_000;

/// [`SocketState::state`]
pub const UNCONNECTED: u32 = 0;
pub const CONNECTING: u32 = 1;
pub const CONNECTED: u32 = 2;
pub const ENDED: u32 = 3;
pub const LISTENING: u32 = 4;
/// [`SocketState::can`]: `RECEIVE` (or `ACCEPT`) or `SEND` would not answer `ERR_WAIT`.
pub const CAN_READ: u32 = 1;
pub const CAN_WRITE: u32 = 2;

pub const SOCKET_STATE_BYTES: usize = 28;

/// The words at the start of the page from [`LEND_STATE`]. The first is odd while the others change, and 0 before there is
/// anything and when the service is gone. The last has a bit that says whether the state is known.
pub const STATE_WORDS: usize = 5;
const KNOWN: u64 = 1 << 32;

/// For the one who writes there. Without a state the reader has to ask.
pub fn write_state(page: &[AtomicU64; STATE_WORDS], state: Option<&SocketState>) {
    let [turn, words @ ..] = page;
    let pair = |low: u32, high: u32| u64::from(low) | u64::from(high) << 32;
    let new = state.map_or([0; STATE_WORDS - 1], |state| {
        [
            pair(state.state, state.reason),
            pair(state.can, state.waiting),
            pair(state.room, state.came),
            u64::from(state.went) | KNOWN,
        ]
    });
    let now = turn.load(Ordering::Relaxed);
    turn.store(now.wrapping_add(1), Ordering::Relaxed);
    // Whoever sees one of the new words sees that the first is odd, or later.
    fence(Ordering::Release);
    for (word, new) in words.iter().zip(new) {
        word.store(new, Ordering::Relaxed);
    }
    turn.store(now.wrapping_add(2), Ordering::Release);
}

/// The state as a whole, unless the service writes it just now or does not know it: then `STATE` tells.
pub fn read_state(page: &[AtomicU64; STATE_WORDS]) -> Option<SocketState> {
    let [turn, words @ ..] = page;
    let before = turn.load(Ordering::Acquire);
    let [first, second, third, last] = words.each_ref().map(|word| word.load(Ordering::Relaxed));
    // If one of them was new, this sees that too.
    fence(Ordering::Acquire);
    let is_whole = before != 0 && before % 2 == 0 && turn.load(Ordering::Relaxed) == before;
    let split = |word: u64| (word as u32, (word >> 32) as u32);
    let ((state, reason), (can, waiting), (room, came)) =
        (split(first), split(second), split(third));
    (is_whole && last & KNOWN != 0).then_some(SocketState {
        state,
        reason,
        can,
        waiting,
        room,
        came,
        went: last as u32,
    })
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SocketState {
    pub state: u32,
    /// Why it ended (`ERR_*`), 0 when both sides were done.
    pub reason: u32,
    pub can: u32,
    /// Bytes that can be received now, or connections that wait for `ACCEPT`. UDP: in the next datagram, without its address.
    pub waiting: u32,
    /// Bytes that can be sent now. UDP: in one datagram.
    pub room: u32,
    /// Another number when something new has come, or it ended. Who remembers it does not miss
    /// what happens between a look and a sleep.
    pub came: u32,
    /// The same for room to send after there was none.
    pub went: u32,
}

impl SocketState {
    pub fn encode(&self) -> [u8; SOCKET_STATE_BYTES] {
        let mut out = [0; SOCKET_STATE_BYTES];
        let fields = [
            self.state,
            self.reason,
            self.can,
            self.waiting,
            self.room,
            self.came,
            self.went,
        ];
        for (to, from) in out.as_chunks_mut::<4>().0.iter_mut().zip(fields) {
            *to = from.to_le_bytes();
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; SOCKET_STATE_BYTES] = bytes.try_into().ok()?;
        let field = |i: usize| u32::from_le_bytes(bytes.as_chunks::<4>().0[i]);
        Some(Self {
            state: field(0),
            reason: field(1),
            can: field(2),
            waiting: field(3),
            room: field(4),
            came: field(5),
            went: field(6),
        })
    }
}

/// An address and a port as in `CONNECT`.
pub fn encode_remote(address: [u8; 4], port: u16) -> [u8; REMOTE_BYTES] {
    let [a, b, c, d] = address;
    let [low, high] = port.to_le_bytes();
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, a, b, c, d, low, high,
    ]
}

/// `None` for what is not an IPv4 address and a port.
pub fn decode_remote(bytes: &[u8]) -> Option<([u8; 4], u16)> {
    match *bytes {
        [
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0xff,
            0xff,
            a,
            b,
            c,
            d,
            low,
            high,
        ] => Some(([a, b, c, d], u16::from_le_bytes([low, high]))),
        _ => None,
    }
}

/// [`Status::state`]: no driver has offered a network link.
pub const NO_DEVICE: u32 = 0;
/// The device reports no cable or no connection.
pub const NO_CARRIER: u32 = 1;
/// Waiting for an address (DHCP).
pub const CONFIGURING: u32 = 2;
pub const ONLINE: u32 = 3;

pub const STATUS_BYTES: usize = 32;
pub const DNS_SERVERS: usize = 3;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    pub state: u32,
    pub mac: [u8; 6],
    /// The rest is zero unless `state` is [`ONLINE`]. 0.0.0.0 stands for "none".
    pub prefix: u8,
    pub address: [u8; 4],
    pub router: [u8; 4],
    pub dns: [[u8; 4]; DNS_SERVERS],
}

impl Status {
    pub fn encode(&self) -> [u8; STATUS_BYTES] {
        let mut out = [0; STATUS_BYTES];
        out[..4].copy_from_slice(&self.state.to_le_bytes());
        out[4..10].copy_from_slice(&self.mac);
        out[10] = self.prefix;
        out[12..16].copy_from_slice(&self.address);
        out[16..20].copy_from_slice(&self.router);
        for (to, from) in out[20..32].as_chunks_mut::<4>().0.iter_mut().zip(&self.dns) {
            *to = *from;
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let b: &[u8; STATUS_BYTES] = bytes.try_into().ok()?;
        let four = |at: usize| [b[at], b[at + 1], b[at + 2], b[at + 3]];
        Some(Self {
            state: u32::from_le_bytes(four(0)),
            mac: [b[4], b[5], b[6], b[7], b[8], b[9]],
            prefix: b[10],
            address: four(12),
            router: four(16),
            dns: [four(20), four(24), four(28)],
        })
    }
}
