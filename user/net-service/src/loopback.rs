// SPDX-License-Identifier: MIT OR Apache-2.0
//! Connections of a program to itself, at 127.0.0.0/8 (ADR-0053). They never see the network: what one end
//! sends is there for the other at once, also while the machine is offline. Every program, with those that it
//! started, has such addresses of its own, and cannot reach those of another one.
//!
//! Every TCP socket begins here. One that goes somewhere else moves to `crate::tcp` then.

use crate::places::free_place;
use crate::protocol::{
    BACKLOG_MAX, CAN_READ, CAN_WRITE, CONNECTED, ENDED, ERR_ADDRESS, ERR_BUSY, ERR_IN_USE,
    ERR_MALFORMED, ERR_NOT_CONNECTED, ERR_REFUSED, ERR_RESET, ERR_WAIT, LISTENING, NO_DELAY,
    REMOTE_BYTES, SocketState, UNCONNECTED, encode_remote,
};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// Ends in all, two for a connection, and those of one program.
pub const ENDS: usize = 256;
const PER_OWNER: usize = 128;
/// What waits at one end at most, taken when the connection is made.
const BYTES: usize = 32 * 1024;
/// The dynamic ports, 49152 and up.
const PORTS: u16 = 0xc000;

/// An address and a port.
type Name = ([u8; 4], u16);

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Unconnected,
    Listening,
    /// To that end, `None` once nobody has it.
    Connected(Option<usize>),
    /// The other end went without reading everything.
    Broken,
}

struct End {
    owner: u64,
    phase: Phase,
    name: Option<Name>,
    peer: Option<Name>,
    options: u32,
    /// What came and is not read yet.
    came: VecDeque<u8>,
    /// Nothing more comes, and nothing more will be sent.
    done: [bool; 2],
    /// Not accepted yet at that end, which listens.
    listener: Option<usize>,
    /// The order in which connections came to be.
    number: u64,
    /// `came` and `went` of the state.
    changes: [u32; 2],
    changed: bool,
}

impl End {
    fn note(&mut self, news: [bool; 2]) {
        for (count, new) in self.changes.iter_mut().zip(news) {
            *count = count.wrapping_add(new.into());
            self.changed |= new;
        }
    }

    fn is_connected(&self) -> bool {
        matches!(self.phase, Phase::Connected(_))
    }

    fn room(&self) -> usize {
        BYTES.saturating_sub(self.came.len())
    }
}

/// On the heap, because the stack is small.
pub struct Loopback {
    ends: Vec<Option<End>>,
    made: u64,
}

pub fn is_loopback(address: [u8; 4]) -> bool {
    address[0] == 127
}

/// Room for what comes, `None` when there is no memory left.
fn buffer() -> Option<VecDeque<u8>> {
    let mut buffer = VecDeque::new();
    buffer.try_reserve_exact(BYTES).ok()?;
    Some(buffer)
}

impl Loopback {
    pub fn new() -> Self {
        Self {
            ends: Vec::with_capacity(ENDS),
            made: 0,
        }
    }

    fn get(&mut self, id: usize) -> Result<&mut End, u32> {
        let end = self.ends.get_mut(id).and_then(Option::as_mut);
        end.ok_or(ERR_NOT_CONNECTED)
    }

    /// The other end of a connection, while somebody has it.
    fn other(&mut self, id: usize) -> Option<&mut End> {
        let Phase::Connected(Some(other)) = self.get(id).ok()?.phase else {
            return None;
        };
        self.get(other).ok()
    }

    fn insert(&mut self, end: End) -> Result<usize, u32> {
        let ends = self.ends.iter().flatten();
        if ends.filter(|other| other.owner == end.owner).count() >= PER_OWNER {
            return Err(ERR_BUSY);
        }
        let id = free_place(&mut self.ends, ENDS).ok_or(ERR_BUSY)?;
        self.ends[id] = Some(end);
        Ok(id)
    }

    /// A new TCP socket of `owner`.
    pub fn open(&mut self, owner: u64) -> Result<usize, u32> {
        self.insert(End {
            owner,
            phase: Phase::Unconnected,
            name: None,
            peer: None,
            options: 0,
            came: VecDeque::new(),
            done: [false; 2],
            listener: None,
            number: 0,
            changes: [0; 2],
            changed: false,
        })
    }

    /// Its options, if it is nowhere yet and can still move to the network.
    pub fn can_leave(&mut self, id: usize) -> Option<u32> {
        let end = self.get(id).ok()?;
        (end.phase == Phase::Unconnected && end.name.is_none()).then_some(end.options)
    }

    /// Whether an end of `owner` has that name. Accepted ones have the name of the end that listens.
    fn is_used(&self, owner: u64, name: Name) -> bool {
        let mut ends = self.ends.iter().flatten();
        ends.any(|end| end.owner == owner && end.name == Some(name) && !end.is_connected())
    }

    /// A dynamic port that no end of `owner` has at `address`. There are more of them than ends.
    fn free_port(&self, owner: u64, address: [u8; 4], random: u16) -> u16 {
        let used = |port| {
            let mut ends = self.ends.iter().flatten();
            ends.any(|end| end.owner == owner && end.name == Some((address, port)))
        };
        let mut port = PORTS | random;
        while used(port) {
            port = PORTS | port.wrapping_add(1);
        }
        port
    }

    /// Gives it a name at a loopback address, with a free port if that is 0.
    pub fn bind(&mut self, id: usize, (address, port): Name, random: u16) -> Result<(), u32> {
        if !is_loopback(address) {
            return Err(ERR_ADDRESS);
        }
        let end = self.get(id)?;
        if end.phase != Phase::Unconnected || end.name.is_some() {
            return Err(ERR_MALFORMED);
        }
        let owner = end.owner;
        let port = match port {
            0 => self.free_port(owner, address, random),
            port => port,
        };
        if self.is_used(owner, (address, port)) {
            return Err(ERR_IN_USE);
        }
        self.get(id)?.name = Some((address, port));
        Ok(())
    }

    /// Others can connect to it from now on, at the name that it has.
    pub fn listen(&mut self, id: usize) -> Result<(), u32> {
        let end = self.get(id)?;
        if end.phase != Phase::Unconnected || end.name.is_none() {
            return Err(ERR_MALFORMED);
        }
        end.phase = Phase::Listening;
        end.note([true; 2]);
        Ok(())
    }

    /// The connection is there at once, or refused. As many as [`BACKLOG_MAX`] may wait to be accepted, however few the
    /// end that listens asked for: Linux would let the others wait too, but where nobody sees them.
    pub fn connect(&mut self, id: usize, to: Name, random: u16) -> Result<(), u32> {
        let end = self.get(id)?;
        if end.phase != Phase::Unconnected || to.1 == 0 {
            return Err(ERR_MALFORMED);
        }
        let (owner, own) = (end.owner, end.name);
        let listener = self.ends.iter().position(|end| {
            end.as_ref().is_some_and(|end| {
                (end.owner, end.name, end.phase) == (owner, Some(to), Phase::Listening)
            })
        });
        if !is_loopback(to.0) {
            // Its name is known only here.
            return Err(ERR_ADDRESS);
        }
        let listener = listener.ok_or(ERR_REFUSED)?;
        if self.waiting(listener).count() >= BACKLOG_MAX.into() {
            return Err(ERR_REFUSED);
        }
        let name = own.unwrap_or_else(|| {
            let address = [127, 0, 0, 1];
            (address, self.free_port(owner, address, random))
        });
        let (here, there) = buffer().zip(buffer()).ok_or(ERR_BUSY)?;
        let accepted = self.open(owner)?;
        self.made += 1;
        let number = self.made;
        let options = self.get(listener)?.options;
        let end = self.get(accepted)?;
        end.phase = Phase::Connected(Some(id));
        (end.name, end.peer) = (Some(to), Some(name));
        (end.came, end.listener, end.number) = (there, Some(listener), number);
        end.options = options;
        let end = self.get(id)?;
        end.phase = Phase::Connected(Some(accepted));
        (end.name, end.peer, end.came) = (Some(name), Some(to), here);
        end.note([true; 2]);
        self.get(listener)?.note([true, false]);
        Ok(())
    }

    /// Those that wait at `listener`.
    fn waiting(&self, listener: usize) -> impl Iterator<Item = (u64, usize)> {
        let ends = self.ends.iter().enumerate();
        ends.filter_map(move |(id, end)| {
            let end = end.as_ref()?;
            (end.listener == Some(listener)).then_some((end.number, id))
        })
    }

    /// The connection that has waited longest at an end that listens. [`Loopback::take`] accepts it.
    pub fn first_waiting(&mut self, id: usize) -> Result<usize, u32> {
        if self.get(id)?.phase != Phase::Listening {
            return Err(ERR_MALFORMED);
        }
        let first = self.waiting(id).min();
        first.map(|(_, id)| id).ok_or(ERR_WAIT)
    }

    pub fn take(&mut self, id: usize) {
        if let Ok(end) = self.get(id) {
            end.listener = None;
        }
    }

    /// How many bytes were taken, at least one.
    pub fn send(&mut self, id: usize, data: &[u8]) -> Result<usize, u32> {
        let end = self.get(id)?;
        if end.phase == Phase::Broken {
            return Err(ERR_RESET);
        }
        let [_, sent_all] = end.done;
        let other = self.other(id).filter(|_| !sent_all);
        let other = other.ok_or(ERR_NOT_CONNECTED)?;
        let part = data.get(..other.room()).unwrap_or(data);
        if part.is_empty() {
            return Err(ERR_WAIT);
        }
        other.came.extend(part);
        other.note([true, false]);
        Ok(part.len())
    }

    /// How many bytes there are in `out` now, 0 when the other end has said that it is done. With `peek` they
    /// also stay here.
    pub fn receive(&mut self, id: usize, out: &mut [u8], peek: bool) -> Result<usize, u32> {
        let end = self.get(id)?;
        if end.came.is_empty() {
            return match end.phase {
                Phase::Connected(_) if end.done[0] => Ok(0),
                Phase::Connected(_) => Err(ERR_WAIT),
                Phase::Broken => Err(ERR_RESET),
                Phase::Unconnected | Phase::Listening => Err(ERR_NOT_CONNECTED),
            };
        }
        let length = end.came.len().min(out.len());
        for (to, from) in out.iter_mut().zip(&end.came) {
            *to = *from;
        }
        if !peek {
            let was_full = end.room() == 0;
            end.came.drain(..length);
            if was_full && let Some(other) = self.other(id) {
                other.note([false, true]);
            }
        }
        Ok(length)
    }

    /// Nothing more will be sent.
    pub fn finish(&mut self, id: usize) -> Result<(), u32> {
        let end = self.get(id)?;
        if !end.is_connected() {
            return Err(ERR_NOT_CONNECTED);
        }
        end.done[1] = true;
        if let Some(other) = self.other(id) {
            other.done[0] = true;
            other.note([true, false]);
        }
        Ok(())
    }

    pub fn set_options(&mut self, id: usize, options: u32) -> Result<(), u32> {
        if options & !NO_DELAY != 0 {
            return Err(ERR_MALFORMED);
        }
        // Nothing is kept back here anyway. It matters if the socket moves to the network.
        self.get(id)?.options = options;
        Ok(())
    }

    /// The own address and port, and the other end's, for `ADDRESS`.
    pub fn addresses(&mut self, id: usize) -> [[u8; REMOTE_BYTES]; 2] {
        let names = self.get(id).map_or([None; 2], |end| [end.name, end.peer]);
        names.map(|name| {
            let (address, port) = name.unwrap_or_default();
            encode_remote(address, port)
        })
    }

    pub fn state(&mut self, id: usize) -> Result<SocketState, u32> {
        // Only then it is worth to look at all of them.
        let waiting = match self.get(id)?.phase {
            Phase::Listening => self.waiting(id).count(),
            _ => 0,
        };
        let room = self.other(id).map(|other| other.room());
        let end = self.get(id)?;
        let [came, went] = end.changes;
        let [got_all, sent_all] = end.done;
        let (state, reason) = match end.phase {
            Phase::Unconnected => (UNCONNECTED, 0),
            Phase::Listening => (LISTENING, 0),
            Phase::Connected(_) if got_all && sent_all => (ENDED, 0),
            Phase::Connected(_) => (CONNECTED, 0),
            Phase::Broken => (ENDED, ERR_RESET),
        };
        // An answer that is not `ERR_WAIT` counts, also when it is the end.
        let (read, write) = match state {
            LISTENING => (waiting > 0, false),
            CONNECTED => (!end.came.is_empty() || got_all, room != Some(0) || sent_all),
            state => (state == ENDED, state == ENDED),
        };
        Ok(SocketState {
            state,
            reason,
            can: if read { CAN_READ } else { 0 } | if write { CAN_WRITE } else { 0 },
            waiting: match state {
                LISTENING => waiting,
                _ => end.came.len(),
            } as u32,
            room: room.filter(|_| !sent_all).unwrap_or(0) as u32,
            came,
            went,
        })
    }

    /// Nobody has it any more. The other end can read what was sent. If something was not read here, it is told so.
    pub fn release(&mut self, id: usize) {
        let waiting: Vec<_> = self.waiting(id).map(|(_, id)| id).collect();
        for connection in waiting {
            // Nobody will accept it.
            if let Some(other) = self.other(connection) {
                other.phase = Phase::Broken;
                other.note([true; 2]);
            }
            self.ends[connection] = None;
        }
        let Some(end) = self.ends.get_mut(id).and_then(Option::take) else {
            return;
        };
        if let Phase::Connected(Some(other)) = end.phase
            && let Ok(other) = self.get(other)
        {
            other.phase = match end.came.is_empty() {
                true => Phase::Connected(None),
                false => Phase::Broken,
            };
            other.done[0] = true;
            other.note([true; 2]);
        }
    }

    /// The next end with something new for its owner. Call it after everything that can change one, until `None`.
    pub fn changed(&mut self) -> Option<usize> {
        let changed = |end: &Option<End>| end.as_ref().is_some_and(|end| end.changed);
        let id = self.ends.iter().position(changed)?;
        self.get(id).ok()?.changed = false;
        Some(id)
    }
}
