// SPDX-License-Identifier: MIT OR Apache-2.0
//! The programs that draw (`../../graphics-protocol.rs`): their calls, their memory in the guest, and the page where each reads how far
//! its drawing has come. `graphics.rs` keeps the books.

use crate::graphics::{CONNECTIONS, News, Tables};
use crate::graphics_protocol::{self as gp, Area, State};
use crate::growth::Need;
use crate::host::{MAP_WRITE, say};
use crate::memory::Memory;
use crate::port::Port;
use core::sync::atomic::{AtomicU64, Ordering};
use libtoren::vm::Vm;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header, u32_at};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, ReplyToken, flags,
    mem_create, mem_map, mem_map_object, mem_unmap, rights,
};

const PAGE: u64 = 4096;
/// How often to look for programs that have ended.
const LOOK_NS: u64 = 1_000_000_000;
/// The guest has started by then, or programs are told that there is none.
const START_NS: u64 = 60_000_000_000;
/// Calls that are answered before the guest runs again.
const CALL_BURST: usize = 64;
/// A program that opens the card may pass the connection on, as Linux programs do with an open file.
const GIVEN: u32 = rights::SEND | rights::GRANT;

/// A connection that a program still has.
struct Client {
    /// The program waits on it.
    wake: OwnedHandle,
    /// The program has the same page, read-only.
    page: &'static [AtomicU64; (PAGE / 8) as usize],
    _object: OwnedHandle,
    /// The page says something new.
    news: bool,
}

impl Client {
    fn tell(&mut self, word: usize, value: u64) {
        self.page[word].store(value, Ordering::Release);
        self.news = true;
    }
}

pub struct Painter {
    /// Whoever may draw.
    programs: Endpoint,
    /// Where the connections lead that were given out. The badge is a connection's number.
    connections: OwnedHandle,
    wake: Notification,
    tables: &'static mut Tables,
    /// By their places in the tables.
    clients: [Option<Client>; CONNECTIONS],
    /// Where the pages of the clients are.
    pages: u64,
    look: u64,
    begun: Option<u64>,
    /// Given a capability of their own, ever.
    count: u64,
    /// What the guest last said of its own memory: all, and available.
    memory: Option<(u64, u64)>,
    need: Need,
}

struct Answer {
    bytes: [u8; gp::CAPSET_MAX],
    length: usize,
    caps: [Option<OwnedHandle>; 2],
}

impl Answer {
    fn of(bytes: &[u8]) -> Self {
        let mut answer = Self {
            bytes: [0; gp::CAPSET_MAX],
            length: bytes.len(),
            caps: [None, None],
        };
        answer.bytes[..bytes.len()].copy_from_slice(bytes);
        answer
    }
}

/// Takes a piece from the guest. The program may have revoked its memory, and then the kernel has done it already.
fn hide(vm: &Vm, start: u64) -> Result<(), Error> {
    match vm.unmap(start) {
        Err(Error::InvalidArgument) => Ok(()),
        result => result,
    }
}

impl Painter {
    /// `tables` and `pages` are free addresses, the second for a page for each connection. `most`: bytes that the guest may have of its own.
    pub fn new(
        programs: Handle,
        wake: Notification,
        tables: u64,
        pages: u64,
        most: u64,
    ) -> Result<Self, Error> {
        let programs = Endpoint(programs);
        let connections = Endpoint::create()?;
        for endpoint in [programs, Endpoint(connections.handle())] {
            endpoint.bind(Some((wake, 1)))?;
        }
        let size = size_of::<Tables>().next_multiple_of(PAGE as usize) as u64;
        // SAFETY: the caller's addresses are free. New memory is zeroed, which is what empty tables are, and nobody else has it.
        let tables = unsafe {
            mem_map(tables, size, MAP_WRITE)?;
            &mut *(tables as *mut Tables)
        };
        Ok(Self {
            programs,
            connections,
            wake,
            tables,
            clients: [const { None }; CONNECTIONS],
            pages,
            look: 0,
            begun: None,
            count: 0,
            memory: None,
            need: Need::new(most),
        })
    }

    /// Answers the programs and moves what waits. An error means that the guest is of no use any more.
    pub fn exchange(
        &mut self,
        vm: &Vm,
        port: &mut Port,
        ram: &mut impl Memory,
        now: u64,
    ) -> Result<(), Error> {
        let begun = *self.begun.get_or_insert(now);
        port.connect(true);
        port.control(ram);
        self.hear(vm, port, ram)?;
        if self.tables.is_ready() || now.saturating_sub(begun) > START_NS {
            let own = Endpoint(self.connections.handle());
            let more = self.answer(vm, self.programs, now)? | self.answer(vm, own, now)?;
            if more {
                // The guest runs in between.
                self.wake.signal(1)?;
            }
        }
        if now >= self.look {
            self.look = now.saturating_add(LOOK_NS);
            for place in 0..CONNECTIONS {
                let gone = |c: &Client| !Notification(c.wake.handle()).is_heard();
                if self.clients[place].as_ref().is_some_and(gone) {
                    self.close(vm, place, now)?;
                }
            }
            if self.tables.hangs(now) {
                say(format_args!(
                    "vm-host: the graphics guest does not let go of a program's memory\n"
                ));
                return Err(Error::TimedOut);
            }
        }
        self.tables.flush(port, ram);
        while let Some(place) = self.tables.take_held_up() {
            if let Some(client) = &mut self.clients[place] {
                client.news = true;
            }
        }
        for client in self.clients.iter_mut().flatten() {
            if core::mem::take(&mut client.news) {
                // If it is gone, the next look finds that out.
                let _ = Notification(client.wake.handle()).signal(gp::SIGNAL);
            }
        }
        Ok(())
    }

    /// Has any program a connection?
    pub fn in_use(&self) -> bool {
        self.tables.in_use()
    }

    /// How many blocks of its own the guest should have, once it has said what it uses.
    pub fn blocks(&mut self, now: u64) -> Option<usize> {
        let (total, available) = self.memory?;
        let busy = self.tables.in_use();
        Some(self.need.blocks(total, available, busy, now))
    }

    fn hear(&mut self, vm: &Vm, port: &mut Port, ram: &mut impl Memory) -> Result<(), Error> {
        let mut hidden = Ok(());
        loop {
            let news = self
                .tables
                .hear(port, ram, |start| hidden = hidden.and(hide(vm, start)));
            hidden?;
            let Ok(news) = news else {
                say(format_args!(
                    "vm-host: the graphics guest broke the protocol\n"
                ));
                return Err(Error::InvalidArgument);
            };
            let (place, word, value) = match news {
                None => return Ok(()),
                Some(News::Passed(place, line, fence)) => (place, State::done(line), fence),
                Some(News::Lost(place)) => (place, State::LOST, 1),
                Some(News::Ended(_)) => continue,
                Some(News::Memory(total, available)) => {
                    self.memory = Some((total, available));
                    continue;
                }
            };
            if let Some(client) = &mut self.clients[place] {
                client.tell(word, value);
            }
        }
    }

    /// `true`: more calls may wait.
    fn answer(&mut self, vm: &Vm, endpoint: Endpoint, now: u64) -> Result<bool, Error> {
        for _ in 0..CALL_BURST {
            let mut buffer = [0; MAX_MESSAGE];
            let mut message = Message::new(&mut buffer)?;
            let token = match endpoint.recv(&mut message, Deadline::Now) {
                Ok(token) => token,
                Err(Error::TimedOut | Error::WouldBlock | Error::PeerDead) => return Ok(false),
                Err(error) => return Err(error),
            };
            let from = token.badge()?;
            let mut caps = [const { None }; gp::PIECES];
            let sent = message.caps().map(OwnedHandle::from_received);
            caps.iter_mut()
                .zip(sent)
                .for_each(|(at, cap)| *at = Some(cap));
            let packet = Packet::decode(message.bytes())
                .ok()
                .filter(|p| (p.protocol, p.version, p.flags) == (gp::PROTOCOL, gp::VERSION, 0));
            let result = match packet {
                None => Err(gp::ERR_MALFORMED),
                Some(p) if endpoint.0 == self.programs.0 => match (p.op, p.payload, caps) {
                    (gp::OPEN, [], [Some(wake), None, None, None]) => {
                        self.open(vm, from, wake, now)?
                    }
                    (gp::PROGRAM, [], [None, None, None, None]) if from == 0 => self.program(),
                    _ => Err(gp::ERR_MALFORMED),
                },
                Some(p) => self.serve(vm, from as u32, p.op, p.payload, &caps, now)?,
            };
            reply(token, &result);
        }
        Ok(true)
    }

    fn open(
        &mut self,
        vm: &Vm,
        program: u64,
        wake: OwnedHandle,
        now: u64,
    ) -> Result<Result<Answer, u32>, Error> {
        if !self.tables.is_ready() {
            return Ok(Err(gp::ERR_LOST));
        }
        if Notification(wake.handle()).signal(0).is_err() {
            return Ok(Err(gp::ERR_MALFORMED));
        }
        let (place, number) = match self.tables.open(program) {
            Ok(new) => new,
            Err(code) => return Ok(Err(code)),
        };
        let mut given = || {
            let object = mem_create(1)?;
            let theirs = object
                .handle()
                .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)?;
            let connection = Endpoint(self.connections.handle()).mint(
                GIVEN,
                flags::TRANSFERABLE,
                number.into(),
            )?;
            let at = self.page(place);
            // SAFETY: the page is this place's, and the client before it is gone. It stays until this one is.
            let page = unsafe {
                mem_map_object(object.handle(), at, true)?;
                &*(at as *const [AtomicU64; (PAGE / 8) as usize])
            };
            self.clients[place] = Some(Client {
                wake: wake.handle().derive(rights::SEND, 0)?,
                page,
                _object: object,
                news: false,
            });
            Ok([Some(connection), Some(theirs)])
        };
        let caps: Result<_, Error> = given();
        let Ok(caps) = caps else {
            self.close(vm, place, now)?;
            return Ok(Err(gp::ERR_NO_MEMORY));
        };
        Ok(Ok(Answer {
            caps,
            ..Answer::of(self.tables.capset())
        }))
    }

    fn program(&mut self) -> Result<Answer, u32> {
        self.count += 1;
        let program = self
            .programs
            .mint(GIVEN, flags::TRANSFERABLE, self.count)
            .map_err(|_| gp::ERR_NO_MEMORY)?;
        Ok(Answer {
            caps: [Some(program), None],
            ..Answer::of(&[])
        })
    }

    fn page(&self, place: usize) -> u64 {
        self.pages + place as u64 * PAGE
    }

    /// Of no effect if it is closed already.
    fn close(&mut self, vm: &Vm, place: usize, now: u64) -> Result<(), Error> {
        self.clients[place] = None;
        // SAFETY: only the client used it. A page that is not mapped is skipped.
        let _ = unsafe { mem_unmap(self.page(place), PAGE) };
        let mut hidden = Ok(());
        self.tables
            .close(place, now, |start| hidden = hidden.and(hide(vm, start)));
        hidden
    }

    /// A call through a connection. The outer error is for all, the inner one for the caller.
    fn serve(
        &mut self,
        vm: &Vm,
        connection: u32,
        op: u32,
        payload: &[u8],
        caps: &[Option<OwnedHandle>; gp::PIECES],
        now: u64,
    ) -> Result<Result<Answer, u32>, Error> {
        let count = caps.iter().flatten().count();
        let mut hidden = Ok(());
        let away = |start| hidden = hidden.and(hide(vm, start));
        let result = match (op, count) {
            (gp::AREA, 1..) => match payload.split_first_chunk() {
                Some((head, sizes)) if sizes.len() == count * 4 => match Area::decode(head) {
                    Some(area) => {
                        let mut bytes = [0; gp::PIECES];
                        for (at, size) in bytes.iter_mut().zip(sizes.as_chunks::<4>().0) {
                            *at = u32::from_le_bytes(*size);
                        }
                        let show = |index: usize, start, size: u64| match &caps[index] {
                            Some(memory) => vm
                                .map(memory.handle(), start, size / PAGE, false)
                                .map_err(|error| match error {
                                    Error::NoMemory => gp::ERR_NO_MEMORY,
                                    _ => gp::ERR_MALFORMED,
                                }),
                            None => Err(gp::ERR_MALFORMED),
                        };
                        self.tables
                            .add(connection, area, &bytes[..count], show, away)
                            .map(|there| Answer::of(&u32::from(there).to_le_bytes()))
                    }
                    None => Err(gp::ERR_MALFORMED),
                },
                _ => Err(gp::ERR_MALFORMED),
            },
            (gp::DROP, 0) if payload.len() == 4 => {
                let number = u32_at(payload, 0).unwrap_or(0);
                self.tables
                    .drop_area(connection, number, away)
                    .map(|()| Answer::of(&[]))
            }
            (gp::SUBMIT, 0) if payload.len() >= 4 => {
                let timeline = u32_at(payload, 0).unwrap_or(u32::MAX);
                self.tables
                    .submit(connection, timeline, &payload[4..])
                    .map(|fence| Answer::of(&fence.to_le_bytes()))
            }
            (gp::CLOSE, 0) if payload.is_empty() => {
                if let Some(place) = self.tables.place(connection) {
                    self.close(vm, place, now)?;
                }
                Ok(Answer::of(&[]))
            }
            _ => Err(gp::ERR_MALFORMED),
        };
        hidden?;
        Ok(result)
    }
}

/// The guest has ended, and with it all that the programs had there.
impl Drop for Painter {
    fn drop(&mut self) {
        for client in self.clients.iter_mut().flatten() {
            client.tell(State::LOST, 1);
            let _ = Notification(client.wake.handle()).signal(gp::SIGNAL);
        }
    }
}

/// The capabilities move to the caller. One that is gone, or that left no room for the answer, gets none.
fn reply(mut token: ReplyToken, result: &Result<Answer, u32>) {
    let code;
    let (op, payload, caps) = match result {
        Ok(answer) => (gp::OK, &answer.bytes[..answer.length], &answer.caps[..]),
        Err(number) => {
            code = number.to_le_bytes();
            (gp::FAILURE, &code[..], &[][..])
        }
    };
    let mut buffer = [0; HEADER_SIZE + gp::CAPSET_MAX];
    let Ok(length) = header(&mut buffer, gp::PROTOCOL, gp::VERSION, op, 0, payload.len()) else {
        return;
    };
    buffer[HEADER_SIZE..length].copy_from_slice(payload);
    let Ok(mut message) = Message::new(&mut buffer) else {
        return;
    };
    let mut caps = caps.iter().flatten();
    if message.set_len(length).is_ok() && caps.all(|cap| message.push_cap(cap.handle()).is_ok()) {
        let _ = token.reply(message);
    }
}
