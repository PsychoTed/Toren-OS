// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the programs that draw have in the graphics guest (docs/DRIVER_VM.md, "How a program's drawing reaches the guest"): their
//! connections, where their memory is among the guest's addresses, and what is on its way to the guest. `painter.rs` has the calls and
//! the real memory.
//!
//! Programs and the guest are both untrusted, and neither can speak for another connection: a program's number comes from the badge of
//! its capability, and nothing that the guest says gives anybody memory.

use crate::graphics_link::{FromGuest, Head, MORE_MAX, ToGuest};
use crate::graphics_protocol::{self as gp, Area, Reader, TIMELINES};
use crate::memory::Memory;
use crate::port::Port;

const PAGE: u64 = 4096;
const LARGE: u64 = 2 << 20;
/// Where the programs' memory is.
const FIRST: u64 = 1 << 32;
const END: u64 = crate::growth::START;
/// What the kernel's `vm_map` has room for, but for the guest's own.
const PIECES: usize = 16384 - crate::growth::BLOCKS;
/// Of all programs.
pub const CONNECTIONS: usize = 128;
/// Submissions of one connection that have not been carried out.
const WAITING_MAX: u32 = 4096;
/// How much may wait for the guest before programs have to.
const COMMANDS: usize = 256 * 1024;
/// So much that everything else always has room: each piece can come and go once, and each connection.
const QUEUE: usize = COMMANDS + 2 * Head::SIZE * (PIECES + CONNECTIONS);
/// How long the guest may take to end a render process. A card that hangs does not let go of it.
const END_NS: u64 = 20_000_000_000;

/// One memory object, or a part of an area that nobody has filled yet.
#[derive(Clone, Copy)]
#[repr(C)]
struct Piece {
    start: u64,
    end: u64,
    /// The end of the whole area.
    area_end: u64,
    /// The connection's number, not its place.
    connection: u32,
    number: u32,
    /// The guest knows of it.
    told: bool,
    /// The guest has been asked to let go.
    leaving: bool,
}

/// From the first call until the guest has nothing left of it.
#[repr(C)]
struct Connection {
    /// 0: this place is free.
    number: u32,
    /// Not carried out yet, in all timelines.
    waiting: u32,
    program: u64,
    sent: [u64; TIMELINES],
    done: [u64; TIMELINES],
    /// When it was closed, or 0.
    closed: u64,
    lost: bool,
    /// It was told to wait because the queue was full.
    held_up: bool,
}

/// Zeros are an empty one: `painter.rs` maps it, because it is larger than a stack.
#[repr(C)]
pub struct Tables {
    /// The first `count`, by address.
    pieces: [Piece; PIECES],
    count: usize,
    connections: [Connection; CONNECTIONS],
    /// The last number given out.
    last: u32,
    queue: [u8; QUEUE],
    /// Where the queue begins, and its bytes.
    first: usize,
    length: usize,
    /// The part of a message from the guest that has come.
    message: [u8; Head::SIZE + MORE_MAX],
    filled: usize,
    capset: [u8; gp::CAPSET_MAX],
    capset_length: usize,
}

/// What the guest's words mean for a program. The number is the connection's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// A timeline has passed this fence.
    Passed(usize, usize, u64),
    Lost(usize),
    /// There is nothing left of it.
    Ended(usize),
    /// All of the guest's own memory, and how much of it is available.
    Memory(u64, u64),
}

/// The guest broke the protocol, or hangs.
#[derive(Debug, PartialEq, Eq)]
pub struct Useless;

impl Tables {
    /// Has the guest said that it is there?
    pub fn is_ready(&self) -> bool {
        self.capset_length != 0
    }

    pub fn capset(&self) -> &[u8] {
        &self.capset[..self.capset_length]
    }

    fn send(&mut self, bytes: &[u8]) {
        debug_assert!(self.length + bytes.len() <= QUEUE);
        for &byte in bytes {
            self.queue[(self.first + self.length) % QUEUE] = byte;
            self.length += 1;
        }
    }

    /// Has any program a connection?
    pub fn in_use(&self) -> bool {
        self.connections.iter().any(|c| c.number != 0)
    }

    /// The connection's place, if the program can still use it.
    fn running(&mut self, number: u32) -> Result<usize, u32> {
        let place = self.place(number).ok_or(gp::ERR_LOST)?;
        let connection = &self.connections[place];
        if connection.lost || connection.closed != 0 {
            return Err(gp::ERR_LOST);
        }
        Ok(place)
    }

    pub fn place(&self, number: u32) -> Option<usize> {
        let same = |connection: &Connection| number != 0 && connection.number == number;
        self.connections.iter().position(same)
    }

    /// Starts a connection. Answers its place and its number.
    pub fn open(&mut self, program: u64) -> Result<(usize, u32), u32> {
        let taken = |connection: &&Connection| connection.number != 0;
        let used = self.connections.iter().filter(taken);
        if used.filter(|c| c.program == program).count() >= gp::CONNECTIONS {
            return Err(gp::ERR_NO_MEMORY);
        }
        let free = self.connections.iter().position(|c| c.number == 0);
        let place = free.ok_or(gp::ERR_NO_MEMORY)?;
        // The guest never sees a number twice. After four billion it has to start again.
        self.last = self.last.checked_add(1).ok_or(gp::ERR_LOST)?;
        self.connections[place] = Connection {
            number: self.last,
            waiting: 0,
            program,
            sent: [0; TIMELINES],
            done: [0; TIMELINES],
            closed: 0,
            lost: false,
            held_up: false,
        };
        let connection = self.last;
        self.send(&ToGuest::Begin { connection }.encode());
        Ok((place, self.last))
    }

    /// The pieces of an area: they lie one after another.
    fn area(&self, connection: u32, number: u32) -> core::ops::Range<usize> {
        let pieces = &self.pieces[..self.count];
        let same = |piece: &Piece| (piece.connection, piece.number) == (connection, number);
        let first = pieces.iter().position(same).unwrap_or(0);
        let length = pieces[first..]
            .iter()
            .take_while(|piece| same(piece))
            .count();
        first..first + length
    }

    /// Takes the pieces of an area out of the list and tells where each began.
    fn forget(&mut self, connection: u32, number: u32, mut gone: impl FnMut(u64)) -> usize {
        let area = self.area(connection, number);
        self.pieces[area.clone()].iter().for_each(|p| gone(p.start));
        self.pieces.copy_within(area.end..self.count, area.start);
        self.count -= area.len();
        area.len()
    }

    /// The first room for an area, and its place in the list. Large ones can then have large pages.
    fn room(&self, size: u64) -> Option<(usize, u64)> {
        let align = if size >= LARGE { LARGE } else { PAGE };
        let mut from = FIRST;
        for (at, piece) in self.pieces[..self.count].iter().enumerate() {
            let start = from.next_multiple_of(align);
            if piece
                .start
                .checked_sub(start)
                .is_some_and(|room| room >= size)
            {
                return Some((at, start));
            }
            // An area that is not filled yet keeps its room.
            from = piece.area_end;
        }
        let start = from.next_multiple_of(align);
        (END.checked_sub(start)? >= size).then_some((self.count, start))
    }

    /// Adds memory to an area, and answers whether it is complete. `show` lets the guest reach the piece with this place in `sizes`, at an
    /// address, and `hide` takes back what lies there. After an error nothing is left of the area, except with `ERR_NUMBER`.
    pub fn add(
        &mut self,
        connection: u32,
        area: Area,
        sizes: &[u32],
        mut show: impl FnMut(usize, u64, u64) -> Result<(), u32>,
        mut hide: impl FnMut(u64),
    ) -> Result<bool, u32> {
        self.running(connection)?;
        let Area {
            number,
            size,
            reader,
        } = area;
        let old = self.area(connection, number);
        if self.pieces[old.clone()].iter().any(|p| p.told) {
            return Err(gp::ERR_NUMBER);
        }
        let mut result = self.fits(connection, old.clone(), size, sizes);
        if let Ok((mut at, mut start)) = result {
            let area_end = match self.pieces[old].first() {
                Some(piece) => piece.area_end,
                None => start + size,
            };
            for (index, &bytes) in sizes.iter().enumerate() {
                if let Err(code) = show(index, start, bytes.into()) {
                    result = Err(code);
                    break;
                }
                self.pieces.copy_within(at..self.count, at + 1);
                self.count += 1;
                let end = start + u64::from(bytes);
                self.pieces[at] = Piece {
                    start,
                    end,
                    area_end,
                    connection,
                    number,
                    told: false,
                    leaving: false,
                };
                (at, start) = (at + 1, end);
            }
        }
        if let Err(code) = result {
            self.forget(connection, number, &mut hide);
            return Err(code);
        }
        let pieces = self.area(connection, number);
        let (start, end) = (
            self.pieces[pieces.start].start,
            self.pieces[pieces.end - 1].end,
        );
        if end != self.pieces[pieces.start].area_end {
            return Ok(false);
        }
        self.pieces[pieces].iter_mut().for_each(|p| p.told = true);
        let message = ToGuest::Area {
            connection,
            number,
            card: reader == Reader::Card,
            start,
            size,
        };
        self.send(&message.encode());
        Ok(true)
    }

    /// Where new pieces go in the list and among the addresses. `old` are those that the area has.
    fn fits(
        &self,
        connection: u32,
        old: core::ops::Range<usize>,
        size: u64,
        sizes: &[u32],
    ) -> Result<(usize, u64), u32> {
        let whole = |&bytes: &u32| bytes != 0 && u64::from(bytes).is_multiple_of(PAGE);
        if sizes.is_empty() || sizes.len() > gp::PIECES || !sizes.iter().all(whole) {
            return Err(gp::ERR_MALFORMED);
        }
        let new: u64 = sizes.iter().copied().map(u64::from).sum();
        let program = |number| {
            let of = self.connections.iter().find(|c| c.number == number);
            of.map(|connection| connection.program)
        };
        let mine = program(connection);
        let (mut objects, mut areas) = (0, 0);
        for (at, piece) in self.pieces[..self.count].iter().enumerate() {
            // The list has all pieces of an area side by side.
            let same = |other: &Piece| {
                (other.connection, other.number) == (piece.connection, piece.number)
            };
            let begins = at == 0 || !same(&self.pieces[at - 1]);
            areas += usize::from(begins && piece.connection == connection);
            objects +=
                usize::from(piece.connection == connection || program(piece.connection) == mine);
        }
        if objects + sizes.len() > gp::OBJECTS || self.count + sizes.len() > PIECES {
            return Err(gp::ERR_NO_MEMORY);
        }
        if let (Some(first), Some(last)) = (
            self.pieces[old.clone()].first(),
            self.pieces[old.clone()].last(),
        ) {
            let fits = first.area_end - first.start == size && new <= last.area_end - last.end;
            return if fits {
                Ok((old.end, last.end))
            } else {
                Err(gp::ERR_MALFORMED)
            };
        }
        if new > size {
            return Err(gp::ERR_MALFORMED);
        }
        if areas >= gp::AREAS {
            return Err(gp::ERR_NO_MEMORY);
        }
        self.room(size).ok_or(gp::ERR_NO_MEMORY)
    }

    /// The program needs an area no more.
    pub fn drop_area(
        &mut self,
        connection: u32,
        number: u32,
        hide: impl FnMut(u64),
    ) -> Result<(), u32> {
        self.running(connection)?;
        let area = self.area(connection, number);
        match self.pieces[area.clone()].first() {
            None | Some(Piece { leaving: true, .. }) => return Err(gp::ERR_NUMBER),
            Some(Piece { told: false, .. }) => {
                self.forget(connection, number, hide);
            }
            Some(_) => {
                self.pieces[area].iter_mut().for_each(|p| p.leaving = true);
                self.send(&ToGuest::Drop { connection, number }.encode());
            }
        }
        Ok(())
    }

    /// Sends commands to the render process, and answers their fence.
    pub fn submit(&mut self, number: u32, timeline: u32, commands: &[u8]) -> Result<u64, u32> {
        let place = self.running(number)?;
        let line = timeline as usize;
        if line >= TIMELINES
            || commands.len() > gp::COMMANDS_MAX
            || !commands.len().is_multiple_of(4)
        {
            return Err(gp::ERR_MALFORMED);
        }
        let full = self.length + Head::SIZE + commands.len() > COMMANDS;
        let connection = &mut self.connections[place];
        if full || connection.waiting >= WAITING_MAX {
            // The other reason ends with a fence, which wakes the program anyway.
            connection.held_up |= full;
            return Err(gp::ERR_BUSY);
        }
        connection.waiting += 1;
        connection.sent[line] += 1;
        let fence = connection.sent[line];
        let head = ToGuest::Submit {
            connection: number,
            timeline,
            length: commands.len() as u32,
            fence,
        };
        self.send(&head.encode());
        self.send(commands);
        Ok(fence)
    }

    /// The program has closed the connection or is gone. Its memory stays with the guest until that has let go.
    pub fn close(&mut self, place: usize, now: u64, mut hide: impl FnMut(u64)) {
        let connection = self.connections[place].number;
        if connection == 0 || self.connections[place].closed != 0 {
            return;
        }
        self.connections[place].closed = now.max(1);
        // The guest does not know of these.
        let untold = |p: &&Piece| p.connection == connection && !p.told;
        while let Some(piece) = self.pieces[..self.count].iter().find(untold) {
            self.forget(connection, piece.number, &mut hide);
        }
        self.send(&ToGuest::End { connection }.encode());
    }

    /// Does a render process not end?
    pub fn hangs(&self, now: u64) -> bool {
        let late = |c: &Connection| {
            c.number != 0 && c.closed != 0 && now.saturating_sub(c.closed) > END_NS
        };
        self.connections.iter().any(late)
    }

    /// Those that a full queue held up, once there is room again.
    pub fn take_held_up(&mut self) -> Option<usize> {
        if self.length > COMMANDS / 2 {
            return None;
        }
        let place = self.connections.iter().position(|c| c.held_up)?;
        self.connections[place].held_up = false;
        Some(place)
    }

    /// Gives the guest what waits, as far as it has buffers.
    pub fn flush(&mut self, port: &mut Port, ram: &mut impl Memory) {
        while self.length > 0 {
            let end = (self.first + self.length).min(QUEUE);
            let sent = port.send(ram, &self.queue[self.first..end]);
            if sent == 0 {
                break;
            }
            self.first = (self.first + sent) % QUEUE;
            self.length -= sent;
        }
    }

    /// What the guest has said, one message at a time. `hide` takes back memory that it has let go of.
    pub fn hear(
        &mut self,
        port: &mut Port,
        ram: &mut impl Memory,
        mut hide: impl FnMut(u64),
    ) -> Result<Option<News>, Useless> {
        loop {
            let mut need = Head::SIZE;
            let mut message = None;
            if let Some(head) = self.message[..self.filled].first_chunk() {
                let head = FromGuest::decode(head).ok_or(Useless)?;
                need += head.more();
                message = Some(head);
            }
            if self.filled < need {
                let read = port.receive(ram, &mut self.message[self.filled..need]);
                if read == 0 {
                    return Ok(None);
                }
                self.filled += read;
                continue;
            }
            self.filled = 0;
            let message = message.ok_or(Useless)?;
            if let Some(news) = self.obey(message, need, &mut hide)? {
                return Ok(Some(news));
            }
        }
    }

    fn obey(
        &mut self,
        message: FromGuest,
        length: usize,
        hide: impl FnMut(u64),
    ) -> Result<Option<News>, Useless> {
        if self.is_ready() == matches!(message, FromGuest::Ready { .. }) {
            return Err(Useless);
        }
        Ok(match message {
            FromGuest::Ready { .. } => {
                let capset = &self.message[Head::SIZE..length];
                let room = self.capset.get_mut(..capset.len()).ok_or(Useless)?;
                room.copy_from_slice(capset);
                self.capset_length = capset.len();
                if capset.is_empty() {
                    return Err(Useless);
                }
                None
            }
            // Also without having been asked: the render process has died, and the rest of the news comes.
            FromGuest::Dropped { connection, number } => {
                let area = self.area(connection, number);
                if self.pieces[area].iter().any(|p| !p.told) {
                    return Err(Useless);
                }
                self.forget(connection, number, hide);
                None
            }
            FromGuest::Done {
                connection,
                timeline,
                fence,
            } => {
                let line = timeline as usize;
                let place = self.place(connection).ok_or(Useless)?;
                let connection = &mut self.connections[place];
                let passed = connection.done.get(line).copied().ok_or(Useless)?;
                if fence <= passed || fence > connection.sent[line] {
                    return Err(Useless);
                }
                connection.done[line] = fence;
                connection.waiting = connection.waiting.saturating_sub((fence - passed) as u32);
                Some(News::Passed(place, line, fence))
            }
            FromGuest::Lost { connection } => {
                let place = self.place(connection).ok_or(Useless)?;
                self.connections[place].lost = true;
                Some(News::Lost(place))
            }
            FromGuest::Ended { connection } => {
                let place = self.place(connection).ok_or(Useless)?;
                let left = |piece: &Piece| piece.connection == connection;
                if self.connections[place].closed == 0 || self.pieces[..self.count].iter().any(left)
                {
                    return Err(Useless);
                }
                self.connections[place].number = 0;
                Some(News::Ended(place))
            }
            FromGuest::Memory { total, available } => Some(News::Memory(total, available)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::tests::Guest;

    fn tables() -> Box<Tables> {
        // SAFETY: zeros are an empty one, as `painter.rs` says too.
        let mut tables: Box<Tables> = unsafe { Box::new_zeroed().assume_init() };
        tables.capset_length = 4;
        tables
    }

    fn card(number: u32, size: u64) -> Area {
        Area {
            number,
            size,
            reader: Reader::Card,
        }
    }

    /// Adds pieces and notes where they came.
    fn add(
        t: &mut Tables,
        c: u32,
        area: Area,
        sizes: &[u32],
        at: &mut Vec<u64>,
    ) -> Result<bool, u32> {
        let at = core::cell::RefCell::new(at);
        t.add(
            c,
            area,
            sizes,
            |_, start, _| {
                at.borrow_mut().push(start);
                Ok(())
            },
            |start| at.borrow_mut().retain(|other| *other != start),
        )
    }

    /// The messages that wait for the guest.
    fn said(t: &mut Tables) -> Vec<ToGuest> {
        let bytes: Vec<u8> = (0..t.length)
            .map(|i| t.queue[(t.first + i) % QUEUE])
            .collect();
        t.length = 0;
        let mut rest = &bytes[..];
        let mut all = Vec::new();
        while let Some((head, more)) = rest.split_first_chunk() {
            let message = ToGuest::decode(head).unwrap();
            rest = &more[message.more()..];
            all.push(message);
        }
        all
    }

    const M: u64 = 1 << 20;

    #[test]
    fn an_area_of_several_pieces_is_one_range() {
        let (mut t, mut at) = (tables(), Vec::new());
        let (_, c) = t.open(1).unwrap();
        assert_eq!(add(&mut t, c, card(1, 4096), &[4096], &mut at), Ok(true));
        // More than two calls, with another area in between that must not take its room.
        let big = card(2, 40 * M);
        assert_eq!(add(&mut t, c, big, &[8 << 20; 2], &mut at), Ok(false));
        assert_eq!(
            add(&mut t, c, card(3, 4 * M), &[4 << 20], &mut at),
            Ok(true)
        );
        assert_eq!(add(&mut t, c, big, &[8 << 20; 2], &mut at), Ok(false));
        said(&mut t);
        assert_eq!(add(&mut t, c, big, &[8 << 20], &mut at), Ok(true));
        let start = FIRST + 2 * M;
        let whole = ToGuest::Area {
            connection: c,
            number: 2,
            card: true,
            start,
            size: 40 * M,
        };
        assert_eq!(said(&mut t), [whole]);
        assert_eq!(at[1..3], [start, start + 8 * M]);
        assert_eq!(at[3], start + 40 * M);
        assert_eq!(add(&mut t, c, big, &[4096], &mut at), Err(gp::ERR_NUMBER));
        assert_eq!(at.len(), 7);
        // The hole before it is used for what fits there.
        assert_eq!(
            add(&mut t, c, card(4, 8192), &[4096, 4096], &mut at),
            Ok(true)
        );
        assert_eq!(at[7..], [FIRST + 4096, FIRST + 8192]);
    }

    #[test]
    fn nothing_is_left_of_an_area_that_failed() {
        let (mut t, mut at) = (tables(), Vec::new());
        let (_, c) = t.open(1).unwrap();
        for (first, second) in [
            (&[4096, 4096][..], &[4096, 8192][..]),
            (&[4096], &[0]),
            (&[4096], &[100]),
            (&[4096], &[]),
        ] {
            let area = card(1, 16384);
            assert_eq!(add(&mut t, c, area, first, &mut at), Ok(false));
            assert_eq!(
                add(&mut t, c, area, second, &mut at),
                Err(gp::ERR_MALFORMED)
            );
            assert_eq!((t.count, at.len()), (0, 0));
        }
        // Another size than the first call said.
        assert_eq!(add(&mut t, c, card(1, 16384), &[4096], &mut at), Ok(false));
        let other = add(&mut t, c, card(1, 32768), &[4096], &mut at);
        assert_eq!((other, t.count), (Err(gp::ERR_MALFORMED), 0));
        // The kernel refuses the second.
        let mut hidden = Vec::new();
        let result = t.add(
            c,
            card(1, 8192),
            &[4096, 4096],
            |index, _, _| {
                if index == 1 {
                    Err(gp::ERR_NO_MEMORY)
                } else {
                    Ok(())
                }
            },
            |start| hidden.push(start),
        );
        assert_eq!((result, hidden), (Err(gp::ERR_NO_MEMORY), vec![FIRST]));
        assert_eq!(
            add(&mut t, c, card(1, END), &[4096], &mut at),
            Err(gp::ERR_NO_MEMORY)
        );
        assert_eq!(said(&mut t), [ToGuest::Begin { connection: c }]);
    }

    #[test]
    fn one_program_does_not_take_everything() {
        let (mut t, mut at) = (tables(), Vec::new());
        let mut numbers = Vec::new();
        for _ in 0..gp::CONNECTIONS {
            numbers.push(t.open(7).unwrap().1);
        }
        assert_eq!(t.open(7), Err(gp::ERR_NO_MEMORY));
        let (_, other) = t.open(8).unwrap();
        for number in 0..gp::OBJECTS as u32 {
            let c = numbers[number as usize % numbers.len()];
            assert_eq!(
                add(&mut t, c, card(number + 1, 4096), &[4096], &mut at),
                Ok(true)
            );
        }
        let more = add(&mut t, numbers[0], card(9999, 4096), &[4096], &mut at);
        assert_eq!(more, Err(gp::ERR_NO_MEMORY));
        assert_eq!(
            add(&mut t, other, card(1, 4096), &[4096], &mut at),
            Ok(true)
        );
        assert!(t.length <= QUEUE);
    }

    #[test]
    fn numbers_belong_to_their_connection() {
        let (mut t, mut at) = (tables(), Vec::new());
        let ((place, one), (_, two)) = (t.open(1).unwrap(), t.open(2).unwrap());
        assert_eq!(add(&mut t, one, card(5, 4096), &[4096], &mut at), Ok(true));
        assert_eq!(t.drop_area(two, 5, |_| panic!()), Err(gp::ERR_NUMBER));
        assert_eq!(add(&mut t, two, card(5, 4096), &[4096], &mut at), Ok(true));
        assert_eq!(t.drop_area(one, 5, |_| panic!()), Ok(()));
        // The memory is still the guest's, and so is the number.
        assert_eq!(t.drop_area(one, 5, |_| panic!()), Err(gp::ERR_NUMBER));
        assert_eq!(
            add(&mut t, one, card(5, 4096), &[4096], &mut at),
            Err(gp::ERR_NUMBER)
        );
        let mut hidden = Vec::new();
        let dropped = FromGuest::Dropped {
            connection: one,
            number: 5,
        };
        assert_eq!(t.obey(dropped, 32, |start| hidden.push(start)), Ok(None));
        assert_eq!(hidden, [FIRST]);
        assert_eq!(add(&mut t, one, card(5, 4096), &[4096], &mut at), Ok(true));
        assert_eq!(at.last(), Some(&FIRST));

        // Closed with an area that the guest knows and one that it does not.
        assert_eq!(add(&mut t, one, card(6, 8192), &[4096], &mut at), Ok(false));
        hidden.clear();
        t.close(place, 5, |start| hidden.push(start));
        assert_eq!(hidden, [FIRST + 8192]);
        assert_eq!(t.submit(one, 0, &[]), Err(gp::ERR_LOST));
        assert_eq!(
            add(&mut t, one, card(7, 4096), &[4096], &mut at),
            Err(gp::ERR_LOST)
        );
        let ended = FromGuest::Ended { connection: one };
        assert_eq!(t.obey(ended, 32, |_| panic!()), Err(Useless));
        assert_eq!(t.obey(dropped, 32, |start| hidden.push(start)), Ok(None));
        assert!(!t.hangs(END_NS) && t.hangs(6 + END_NS));
        assert_eq!(
            t.obey(ended, 32, |_| panic!()),
            Ok(Some(News::Ended(place)))
        );
        assert!(!t.hangs(u64::MAX));
        assert_eq!(t.open(1).unwrap(), (place, two + 1));
    }

    #[test]
    fn fences_rise_and_a_full_queue_holds_programs_up() {
        let mut t = tables();
        let ((place, c), (_, other)) = (t.open(1).unwrap(), t.open(2).unwrap());
        assert_eq!(t.submit(c, 3, &[0; 8]), Ok(1));
        assert_eq!(t.submit(c, 3, &[]), Ok(2));
        assert_eq!(t.submit(c, 4, &[]), Ok(1));
        assert_eq!(t.submit(c, 64, &[]), Err(gp::ERR_MALFORMED));
        assert_eq!(t.submit(c, 0, &[0; 6]), Err(gp::ERR_MALFORMED));
        let done = |timeline, fence| FromGuest::Done {
            connection: c,
            timeline,
            fence,
        };
        assert_eq!(
            t.obey(done(3, 2), 32, |_| ()),
            Ok(Some(News::Passed(place, 3, 2)))
        );
        assert_eq!(t.connections[place].waiting, 1);
        // Twice, never sent, and in a timeline that is not there.
        for bad in [done(3, 2), done(4, 2), done(64, 1)] {
            assert_eq!(t.obey(bad, 32, |_| ()), Err(Useless));
        }
        while t.submit(c, 0, &[1; gp::COMMANDS_MAX]).is_ok() {}
        assert_eq!(t.submit(c, 0, &[1; gp::COMMANDS_MAX]), Err(gp::ERR_BUSY));
        assert_eq!(t.take_held_up(), None);
        assert!(t.open(3).is_ok());
        said(&mut t);
        assert_eq!((t.take_held_up(), t.take_held_up()), (Some(place), None));
        for _ in 0..WAITING_MAX {
            assert!(t.submit(other, 0, &[]).is_ok());
            t.length = 0;
        }
        assert_eq!(t.submit(other, 0, &[]), Err(gp::ERR_BUSY));
    }

    #[test]
    fn the_guest_speaks_through_the_pipe() {
        let mut guest = Guest::new("graphics");
        guest.open();
        let mut t = tables();
        t.capset_length = 0;
        guest.write(&FromGuest::Ready { length: 3 }.encode());
        assert_eq!(t.hear(&mut guest.port, &mut guest.ram, |_| ()), Ok(None));
        assert!(!t.is_ready());
        guest.write(b"cap");
        assert_eq!(t.hear(&mut guest.port, &mut guest.ram, |_| ()), Ok(None));
        assert_eq!(t.capset(), b"cap");
        let (place, connection) = t.open(1).unwrap();
        let at = guest.room();
        t.flush(&mut guest.port, &mut guest.ram);
        assert_eq!(guest.heard(at, 32), ToGuest::Begin { connection }.encode());
        assert_eq!(t.length, 0);
        guest.write(&FromGuest::Lost { connection }.encode());
        let news = t.hear(&mut guest.port, &mut guest.ram, |_| ());
        assert_eq!(news, Ok(Some(News::Lost(place))));
        assert_eq!(t.submit(connection, 0, &[]), Err(gp::ERR_LOST));
        assert!(t.in_use());
        let (total, available) = (9, 4);
        guest.write(&FromGuest::Memory { total, available }.encode());
        let news = t.hear(&mut guest.port, &mut guest.ram, |_| ());
        assert_eq!(news, Ok(Some(News::Memory(9, 4))));
        // It says twice that it is there.
        guest.write(&FromGuest::Ready { length: 0 }.encode());
        assert_eq!(
            t.hear(&mut guest.port, &mut guest.ram, |_| ()),
            Err(Useless)
        );
    }
}
