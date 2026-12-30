// SPDX-License-Identifier: MIT OR Apache-2.0
//! The graphics card of the programs, in the service that they share: its calls to `vm-host`, which has the graphics
//! guest (docs/DRIVER_VM.md, "How a program's drawing reaches the guest"). What programs see of it is in the library.

use super::lock::new_notification;
use super::memory::Object;
use super::service::{SERVICE, start_thread};
use super::{CARDS, PAGE};
use crate::graphics_protocol::{
    AREA, Area, CAPSET_MAX, CLOSE, COMMANDS_MAX, CONNECTIONS, DROP, ERR_BUSY, ERR_NO_MEMORY,
    FAILURE, OK, OPEN, PROTOCOL, Reader, SIGNAL, SUBMIT, State, VERSION,
};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, flags,
    rights, window,
};
use toren_linux::HostError;
use toren_linux::shared::{CardConnection, Graphics, ShownArea};

/// How long `vm-host` may take to answer, in nanoseconds. It answers at once, and all programs of the service wait meanwhile.
const LIMIT: u64 = 5_000_000_000;
/// How long it may take before the first program starts. Calls wait for a guest that has not started yet, for a minute at most.
const FIRST: u64 = 65_000_000_000;
/// The longest message: a head, a timeline and commands.
const LONGEST: usize = HEADER_SIZE + 4 + COMMANDS_MAX;
const _: () = assert!(CAPSET_MAX <= COMMANDS_MAX);

libtoren::thread_entry!("linux_cards_entry", watch);

unsafe extern "C" {
    /// [`watch`], from a new thread.
    fn linux_cards_entry();
}

/// The way to the card, if there is one now.
pub struct Card {
    service: Endpoint,
    /// What `vm-host` raises for all connections.
    events: Notification,
    /// Which parts of the window have a connection's page.
    pages: Arc<Pages>,
}

impl Card {
    /// `None` if nobody draws.
    pub fn new(service: Endpoint) -> Option<Card> {
        let card = Card {
            service,
            events: new_notification().ok()?,
            pages: Arc::new(Pages(AtomicU64::new(0))),
        };
        // It is only looked at. Dropping it ends it.
        card.connect(FIRST).ok()?;
        Some(card)
    }

    /// Start the thread that hears of commands that have been carried out.
    pub fn watch(&self) -> Result<(), Error> {
        let arg = self.events.0.raw().into();
        // SAFETY: the service has no other thread in this place, and this one never ends.
        unsafe { start_thread(4, linux_cards_entry as *const () as u64, arg) }
    }

    fn connect(&self, limit: u64) -> Result<Connection, HostError> {
        let page = self.pages.take().ok_or(HostError::NoMemory)?;
        let hear = self.events.0.derive(rights::SEND, flags::TRANSFERABLE);
        let hear = hear.map_err(|_| HostError::NoMemory)?;
        let mut answer = call(self.service, OPEN, &[], &[hear.handle()], limit)?;
        let mut caps = answer.caps.drain(..);
        let (Some(way), Some(state), None) = (caps.next(), caps.next(), caps.next()) else {
            return Err(HostError::Io);
        };
        drop(caps);
        // SAFETY: nobody else has this part of the window as long as `page` is there, and `Page` unmaps it.
        unsafe { libtoren::mem_map_object_part(state.handle(), page.address(), false, 0, 1) }
            .map_err(|_| HostError::NoMemory)?;
        Ok(Connection {
            way,
            state: page.mapped(),
            capset: answer.data,
        })
    }
}

impl Graphics<Object> for Card {
    fn open(&mut self) -> Result<Box<dyn CardConnection<Object>>, HostError> {
        Ok(Box::new(self.connect(LIMIT)?))
    }
}

/// A bit for each page in the window.
struct Pages(AtomicU64);
const _: () = assert!(CONNECTIONS <= u64::BITS as usize);

/// One of them.
struct Page {
    pages: Arc<Pages>,
    place: u32,
    is_mapped: bool,
}

impl Pages {
    fn take(self: &Arc<Pages>) -> Option<Page> {
        // All this is done with the service's lock.
        let place = self.0.load(Ordering::Relaxed).trailing_ones();
        if place >= CONNECTIONS as u32 {
            return None;
        }
        self.0.fetch_or(1 << place, Ordering::Relaxed);
        Some(Page {
            pages: self.clone(),
            place,
            is_mapped: false,
        })
    }
}

impl Page {
    fn address(&self) -> u64 {
        window(CARDS) + u64::from(self.place) * PAGE
    }

    fn mapped(mut self) -> Page {
        self.is_mapped = true;
        self
    }

    fn read(&self, place: usize) -> u64 {
        assert!(self.is_mapped && place < PAGE as usize / 8);
        let at = (self.address() as *const AtomicU64).wrapping_add(place);
        // SAFETY: the page is mapped as long as `self` is there, and `place` is inside. `vm-host` writes there meanwhile, also with
        // atomic operations.
        unsafe { &*at }.load(Ordering::Acquire)
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        if self.is_mapped {
            // SAFETY: mapped by `Card::connect`, and `read` gives out no references.
            let unmapped = unsafe { libtoren::mem_unmap(self.address(), PAGE) };
            if unmapped.is_err() {
                // Then nothing can be mapped there again.
                return;
            }
        }
        self.pages
            .0
            .fetch_and(!(1 << self.place), Ordering::Relaxed);
    }
}

struct Connection {
    way: OwnedHandle,
    state: Page,
    capset: Vec<u8>,
}

impl Connection {
    fn call(&self, op: u32, parts: &[&[u8]], caps: &[Handle]) -> Result<Vec<u8>, HostError> {
        call(Endpoint(self.way.handle()), op, parts, caps, LIMIT).map(|answer| answer.data)
    }
}

impl CardConnection<Object> for Connection {
    fn capset(&self) -> &[u8] {
        &self.capset
    }

    fn show(&mut self, area: ShownArea, memory: &mut Object, len: u64) -> Result<(), HostError> {
        let shared = memory.share_with_card().map_err(|_| HostError::NoMemory);
        let shown = shared.and_then(|shared| {
            let head = Area {
                number: area.number,
                size: area.size,
                reader: match area.reader {
                    toren_linux::Reader::Renderer => Reader::Renderer,
                    toren_linux::Reader::Vulkan => Reader::Card,
                },
            };
            let len = u32::try_from(len).map_err(|_| HostError::NotSupported)?;
            let parts: [&[u8]; 2] = [&head.encode(), &len.to_le_bytes()];
            self.call(AREA, &parts, &[shared.handle()]).map(drop)
        });
        if shown.is_err() {
            // `vm-host` does this itself when it refuses, but not when it never heard of this piece.
            self.drop_area(area.number);
        }
        shown
    }

    fn drop_area(&mut self, number: u32) {
        // If it is not there, or the card is gone, there is nothing to give back.
        let _ = self.call(DROP, &[&number.to_le_bytes()], &[]);
    }

    fn submit(&mut self, timeline: u32, commands: &[u8]) -> Result<u64, HostError> {
        let answer = self.call(SUBMIT, &[&timeline.to_le_bytes(), commands], &[])?;
        let fence = answer.try_into().map_err(|_| HostError::Io)?;
        Ok(u64::from_le_bytes(fence))
    }

    fn done(&self, timeline: u32) -> u64 {
        self.state.read(State::done(timeline as usize))
    }

    fn is_lost(&self) -> bool {
        self.state.read(State::LOST) != 0
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.call(CLOSE, &[], &[]);
    }
}

struct Answer {
    data: Vec<u8>,
    caps: Vec<OwnedHandle>,
}

/// Every failure but a full queue and a limit is a card that is gone.
fn call(
    to: Endpoint,
    op: u32,
    parts: &[&[u8]],
    caps: &[Handle],
    limit: u64,
) -> Result<Answer, HostError> {
    let mut buf = [0; LONGEST];
    let mut end = HEADER_SIZE;
    for part in parts {
        let start = end;
        end += part.len();
        let room = buf.get_mut(start..end).ok_or(HostError::TooLarge)?;
        room.copy_from_slice(part);
    }
    header(&mut buf, PROTOCOL, VERSION, op, 0, end - HEADER_SIZE).map_err(|_| HostError::Io)?;
    let mut message = Message::new(&mut buf).map_err(|_| HostError::Io)?;
    message.set_len(end).map_err(|_| HostError::Io)?;
    for cap in caps {
        message.push_cap(*cap).map_err(|_| HostError::Io)?;
    }
    let until = clock_get().unwrap_or(0).saturating_add(limit);
    to.call(&mut message, Deadline::At(until))
        .map_err(|_| HostError::Io)?;
    let caps = message.caps().map(OwnedHandle::from_received).collect();
    let answer = Packet::decode(message.bytes()).map_err(|_| HostError::Io)?;
    if (answer.protocol, answer.version) != (PROTOCOL, VERSION) {
        return Err(HostError::Io);
    }
    match answer.op {
        OK => Ok(Answer {
            data: answer.payload.into(),
            caps,
        }),
        FAILURE => Err(match answer.payload.try_into().map(u32::from_le_bytes) {
            Ok(ERR_BUSY) => HostError::Busy,
            Ok(ERR_NO_MEMORY) => HostError::NoMemory,
            _ => HostError::Io,
        }),
        _ => Err(HostError::Io),
    }
}

/// Tell the programs what has been carried out.
extern "C" fn watch(events: u64) -> ! {
    let Ok(events) = Handle::from_raw(events as u32) else {
        super::fail("the graphics card has no notification");
    };
    loop {
        match Notification(events).wait(Deadline::Never) {
            Ok(bits) if bits & SIGNAL != 0 => {
                let mut service = SERVICE.take();
                service.group.look_at_cards();
                service.wake_others();
            }
            Ok(_) => {}
            Err(_) => super::fail("the service cannot wait"),
        }
    }
}
