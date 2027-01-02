// SPDX-License-Identifier: MIT OR Apache-2.0
//! `graphics`: goes the whole way that a program's drawing goes, and tells how long it takes (docs/DRIVER_VM.md, "How a program's
//! drawing reaches the guest"). Nothing is drawn.

use super::{NORMAL, RED, Shell};
use crate::graphics_protocol::{self as gp, Area, Reader, State};
use crate::text::Msg;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, Ordering};
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, flags,
    mem_create, mem_map_object, mem_unmap, rights,
};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const STATE_VA: u64 = 0x18_2000_0000;
const PAGE: u64 = 4096;
/// A guest that has just started takes some seconds.
const PATIENCE_NS: u64 = 90_000_000_000;
const TURNS: u64 = 100;

struct Card {
    connection: Endpoint,
    wake: Notification,
    state: &'static [AtomicU64; (PAGE / 8) as usize],
}

/// What was measured, in nanoseconds.
struct Times {
    open: u64,
    turn: u64,
    worst: u64,
    memory: u64,
}

impl Shell {
    pub(super) fn graphics(&mut self, _: &str) {
        let Some(service) = self.graphics.map(Endpoint) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoGraphics));
            return;
        };
        match try_card(service) {
            Ok(times) => out!(
                self,
                "{}\n  {}: {} ms\n  {}: {} us ({} us)\n  {}: {} us\n",
                self.t(Msg::GraphicsAnswers),
                self.t(Msg::GraphicsOpen),
                times.open / 1_000_000,
                self.t(Msg::GraphicsTurn),
                times.turn / 1000,
                times.worst / 1000,
                self.t(Msg::GraphicsMemory),
                times.memory / 1000,
            ),
            Err(NOT_THERE) => out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::GraphicsOff)),
            Err(code) => {
                out!(
                    self,
                    "{RED}{} ({code}){NORMAL}\n",
                    self.t(Msg::GraphicsBroken)
                );
            }
        }
        // SAFETY: only `try_card` uses the page. If it is not mapped nothing happens.
        let _ = unsafe { mem_unmap(libtoren::window(STATE_VA), PAGE) };
    }
}

/// A way of its own to the card, for a program. `None`: there is no card.
pub(super) fn for_program(service: Handle) -> Option<OwnedHandle> {
    let (_, [way, _]) = call(Endpoint(service), gp::PROGRAM, &[], &[], &mut []).ok()?;
    way
}

/// The first call reached nobody: the guest comes with a driver package, or has failed.
const NOT_THERE: u32 = 14_000 + gp::ERR_LOST;

/// The step that failed, over the protocol's code or 255.
fn try_card(service: Endpoint) -> Result<Times, u32> {
    let step = |step: u32| move |code: u32| step * 1000 + code.min(255);
    let begun = now();
    let bell = Notification::create().map_err(|_| 1u32)?;
    let wake = Notification(bell.handle());
    let theirs = give(bell.handle(), rights::SEND).map_err(step(1))?;
    // As for a program that the shell starts.
    let (_, [program, _]) = call(service, gp::PROGRAM, &[], &[], &mut []).map_err(step(14))?;
    let program = program.ok_or(14u32)?;
    let service = Endpoint(program.handle());
    if call(service, gp::PROGRAM, &[], &[], &mut []).err() != Some(gp::ERR_MALFORMED) {
        return Err(15);
    }
    let mut capset = [0; gp::CAPSET_MAX];
    let (length, [connection, page]) =
        call(service, gp::OPEN, &[], &[theirs], &mut capset).map_err(step(1))?;
    let (Some(connection), Some(page), 1..) = (connection, page, length) else {
        return Err(1);
    };
    let at = libtoren::window(STATE_VA);
    // SAFETY: nothing else in the shell uses the address, and the page stays until `Shell::graphics` is done with it.
    let state = unsafe {
        mem_map_object(page.handle(), at, false).map_err(|_| 2u32)?;
        &*(at as *const [AtomicU64; (PAGE / 8) as usize])
    };
    let card = Card {
        connection: Endpoint(connection.handle()),
        wake,
        state,
    };
    // The process in the guest has started when it has carried out this.
    card.turn(0).map_err(step(3))?;
    let open = now() - begun;

    let (mut sum, mut worst) = (0, 0);
    for _ in 0..TURNS {
        let begun = now();
        card.turn(0).map_err(step(4))?;
        let time = now() - begun;
        (sum, worst) = (sum + time, worst.max(time));
    }

    // Two pieces in two calls, and the other kind of area. After its drop a number is free when the guest has let go.
    let area = |number, reader| Area {
        number,
        size: 1024 * PAGE,
        reader,
    };
    let (renderer, picture) = (area(1, Reader::Renderer), area(2, Reader::Card));
    let first = mem_create(512).map_err(|_| 5u32)?;
    if card.give(renderer, &first, 512).map_err(step(5))?
        || !card.area(renderer, 512).map_err(step(5))?
    {
        return Err(5);
    }
    if !card.area(picture, 1024).map_err(step(6))? {
        return Err(6);
    }
    // A program may take its memory back too early. That is its own loss, and nobody else's.
    first.handle().revoke().map_err(|_| 16u32)?;
    if card.area(picture, 1024) != Err(gp::ERR_NUMBER) {
        return Err(7);
    }
    card.turn(0).map_err(step(8))?;
    let begun = now();
    for number in [1u32, 2] {
        call(
            card.connection,
            gp::DROP,
            &number.to_le_bytes(),
            &[],
            &mut [],
        )
        .map_err(step(9))?;
    }
    loop {
        match card.area(picture, 1024) {
            Ok(true) => break,
            Err(gp::ERR_NUMBER) if now() - begun < PATIENCE_NS => {
                let _ = card.wake.wait(Deadline::At(now() + 100_000));
            }
            result => return Err(result.map_or_else(step(10), |_| 10)),
        }
    }
    let memory = now() - begun;
    card.turn(0).map_err(step(11))?;
    call(card.connection, gp::CLOSE, &[], &[], &mut []).map_err(step(12))?;
    if call(card.connection, gp::SUBMIT, &[0; 4], &[], &mut [0; 8]).err() != Some(gp::ERR_LOST) {
        return Err(13);
    }
    Ok(Times {
        open,
        turn: sum / TURNS,
        worst,
        memory,
    })
}

impl Card {
    /// Sends no commands, and waits until they have been carried out.
    fn turn(&self, timeline: u32) -> Result<(), u32> {
        let mut fence = [0; 8];
        call(
            self.connection,
            gp::SUBMIT,
            &timeline.to_le_bytes(),
            &[],
            &mut fence,
        )?;
        let fence = u64::from_le_bytes(fence);
        let end = now() + PATIENCE_NS;
        let done = &self.state[State::done(timeline as usize)];
        while done.load(Ordering::Acquire) < fence {
            if self.state[State::LOST].load(Ordering::Acquire) != 0 {
                return Err(gp::ERR_LOST);
            }
            self.wake.wait(Deadline::At(end)).map_err(|_| 254u32)?;
        }
        Ok(())
    }

    /// Adds a piece of new memory. `true`: the area is complete.
    fn area(&self, area: Area, pages: u32) -> Result<bool, u32> {
        let memory = mem_create(pages.into()).map_err(|_| gp::ERR_NO_MEMORY)?;
        self.give(area, &memory, pages)
    }

    fn give(&self, area: Area, memory: &OwnedHandle, pages: u32) -> Result<bool, u32> {
        let mut payload = [0; Area::SIZE + 4];
        payload[..Area::SIZE].copy_from_slice(&area.encode());
        payload[Area::SIZE..].copy_from_slice(&(pages * PAGE as u32).to_le_bytes());
        let mut there = [0; 4];
        let theirs = memory.handle();
        let theirs = give(theirs, rights::READ | rights::WRITE | rights::MAP)?;
        call(self.connection, gp::AREA, &payload, &[theirs], &mut there)?;
        Ok(there[0] == 1)
    }
}

fn now() -> u64 {
    clock_get().unwrap_or(0)
}

fn give(handle: Handle, rights: u32) -> Result<OwnedHandle, u32> {
    handle.derive(rights, flags::TRANSFERABLE).map_err(|_| 255)
}

/// Answers how long the reply was, and what came with it. An error is one of the protocol's codes, or 255.
fn call(
    to: Endpoint,
    op: u32,
    payload: &[u8],
    give: &[OwnedHandle],
    reply: &mut [u8],
) -> Result<(usize, [Option<OwnedHandle>; 2]), u32> {
    let mut exchange = || -> Result<_, Error> {
        let mut buffer = [0; HEADER_SIZE + gp::CAPSET_MAX];
        let length = header(&mut buffer, gp::PROTOCOL, gp::VERSION, op, 0, payload.len())
            .map_err(|_| Error::InvalidArgument)?;
        buffer[HEADER_SIZE..length].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer)?;
        message.set_len(length)?;
        for cap in give {
            message.push_cap(cap.handle())?;
        }
        to.call(&mut message, Deadline::At(clock_get()? + PATIENCE_NS))?;
        let mut caps = message.caps().map(OwnedHandle::from_received);
        let caps = [caps.next(), caps.next()];
        let packet = Packet::decode(message.bytes()).map_err(|_| Error::InvalidArgument)?;
        if packet.op != gp::OK {
            let code = packet.payload.try_into().map_or(255, u32::from_le_bytes);
            return Ok(Err(code));
        }
        let to = reply.get_mut(..packet.payload.len());
        to.ok_or(Error::InvalidArgument)?
            .copy_from_slice(packet.payload);
        Ok(Ok((packet.payload.len(), caps)))
    };
    exchange().unwrap_or_else(|error| {
        // No guest runs: it was not started, or it has just ended.
        Err(if error == Error::PeerDead {
            gp::ERR_LOST
        } else {
            255
        })
    })
}
