// SPDX-License-Identifier: MIT OR Apache-2.0
//! The guest's USB device (`../../usb-link.rs`): the USB driver offers one, and its bytes go through the guest's
//! port `usb` (tools/driver-vm/init). This program looks at none of them; the USB driver checks what the guest
//! asks for.

use super::memory::Memory;
use super::port::Port;
use super::usb_link as ul;
use libtoren::wire::{HEADER_SIZE, Packet, header, u32_at};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, ReplyToken, flags,
    mem_create, mem_map, mem_map_object, mem_map_object_part, mem_unmap, rights, window,
};

const PAGE: u64 = 4096;
/// Our object of the link and the driver's, which can be 48 MiB.
const LINK_VA: [u64; 2] = [0x2e00_0000, 0x3000_0000];
const BYTES_VA: u64 = 0x2d80_0000;
const CHUNK: usize = PAGE as usize;

struct Link {
    /// Which driver it is: the badge of its capability. A driver that was started again has the same.
    driver: u64,
    stream: ul::Stream,
    bell: OwnedHandle,
    /// What the guest hears first: the device's speed and number, big-endian.
    head: [u8; ul::ATTACH_BYTES],
    told: usize,
    _objects: [OwnedHandle; 2],
}

pub struct Usb {
    drivers: Endpoint,
    /// What the driver signals.
    wake: Notification,
    link: Option<Link>,
    /// The guest has not closed the port yet after its last device went.
    closing: bool,
    /// Not on the stack, which is small.
    bytes: &'static mut [u8; CHUNK],
}

impl Usb {
    pub fn new(drivers: Handle, wake: Notification) -> Result<Self, Error> {
        let drivers = Endpoint(drivers);
        drivers.bind(Some((wake, 1)))?;
        let at = window(BYTES_VA);
        // SAFETY: nothing else in this program uses this address, and there is one `Usb`. New memory is zeroed.
        let bytes = unsafe {
            mem_map(at, PAGE, crate::host::MAP_WRITE)?;
            &mut *(at as *mut [u8; CHUNK])
        };
        Ok(Self {
            drivers,
            wake,
            link: None,
            closing: false,
            bytes,
        })
    }

    /// Answers the driver before the guest runs. `true`: it has a device.
    pub fn offered(&mut self, port: &mut Port) -> Result<bool, Error> {
        while self.answer(port)? {}
        Ok(self.link.is_some())
    }

    /// Answers the driver, and moves the bytes that wait on either side.
    pub fn exchange(&mut self, port: &mut Port, ram: &mut impl Memory) -> Result<(), Error> {
        while self.answer(port)? {}
        port.control(ram);
        self.closing &= port.opened();
        if self.closing {
            // Its last words, to a device that is gone.
            while port.receive(ram, self.bytes) > 0 {}
            return Ok(());
        }
        if self.link.is_none() {
            return Ok(());
        }
        port.connect(true);
        port.control(ram);
        if self.carry(port, ram).is_err() {
            crate::host::say(format_args!("vm-host: the USB driver broke the protocol\n"));
            self.disconnect(port);
        }
        Ok(())
    }

    fn carry(&mut self, port: &mut Port, ram: &mut impl Memory) -> Result<(), ul::Broken> {
        let Some(link) = &mut self.link else {
            return Ok(());
        };
        while link.told < link.head.len() {
            match port.send(ram, &link.head[link.told..]) {
                0 => return Ok(()),
                sent => link.told += sent,
            }
        }
        let stream = &mut link.stream;
        loop {
            let waiting = stream.peek(self.bytes)?;
            match port.send(ram, &self.bytes[..waiting]) {
                0 => break,
                sent => stream.take(sent),
            }
        }
        loop {
            let room = stream.room(CHUNK)?.min(CHUNK);
            match port.receive(ram, &mut self.bytes[..room]) {
                0 => break,
                length => stream.write(&self.bytes[..length])?,
            };
        }
        if stream.take_signal() {
            Notification(link.bell.handle())
                .signal(ul::SIGNAL)
                .map_err(|_| ul::Broken)?;
        }
        Ok(())
    }

    fn disconnect(&mut self, port: &mut Port) {
        if self.link.take().is_some() {
            unmap();
            port.connect(false);
            self.closing = port.opened();
        }
    }

    /// The driver's next call. `false`: none waits.
    fn answer(&mut self, port: &mut Port) -> Result<bool, Error> {
        let mut buffer = [0; HEADER_SIZE + ul::ATTACH_BYTES];
        let mut message = Message::new(&mut buffer)?;
        let token = match self.drivers.recv(&mut message, Deadline::Now) {
            Ok(token) => token,
            // Without memory it is taken later (DOS-343).
            Err(Error::TimedOut | Error::WouldBlock | Error::PeerDead | Error::NoMemory) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        let driver = token.badge()?;
        let mut caps = message.caps().map(OwnedHandle::from_received);
        let (memory, bell) = (caps.next(), caps.next());
        let rest = caps.count();
        let packet = Packet::decode(message.bytes())
            .ok()
            .filter(|p| (p.protocol, p.version, p.flags) == (ul::PROTOCOL, ul::VERSION, 0));
        match (packet, memory, bell, rest) {
            (Some(p), Some(memory), Some(bell), 0) if p.op == ul::ATTACH => {
                if self.link.as_ref().is_some_and(|link| link.driver != driver) {
                    fail(token, ul::ERR_BUSY);
                    return Ok(true);
                }
                // The driver was started again and knows nothing of the old link. For the guest its device is
                // unplugged, and the new one comes after it has closed the port.
                self.disconnect(port);
                match self.attach(p.payload, memory, bell, driver) {
                    Ok(caps) => reply(token, ul::OK, &[], &caps),
                    Err(code) => {
                        self.link = None;
                        unmap();
                        fail(token, code);
                    }
                }
            }
            (Some(p), None, None, 0) if p.op == ul::DETACH && p.payload.is_empty() => {
                if self.link.as_ref().is_some_and(|link| link.driver == driver) {
                    self.disconnect(port);
                }
                reply(token, ul::OK, &[], &[]);
            }
            _ => fail(token, ul::ERR_MALFORMED),
        }
        Ok(true)
    }

    /// Maps both objects. Returns what the driver gets: our object, read-only, and what wakes us.
    fn attach(
        &mut self,
        payload: &[u8],
        theirs: OwnedHandle,
        bell: OwnedHandle,
        driver: u64,
    ) -> Result<[OwnedHandle; 2], u32> {
        let (Some(speed), Some(device)) = (u32_at(payload, 0), u32_at(payload, 4)) else {
            return Err(ul::ERR_MALFORMED);
        };
        if payload.len() != ul::ATTACH_BYTES || !matches!(speed, 1..=3 | 5) || device == 0 {
            return Err(ul::ERR_MALFORMED);
        }
        let no_memory = |_| ul::ERR_NO_MEMORY;
        let [mine_at, theirs_at] = LINK_VA.map(window);
        let mine = mem_create(ul::PAGES).map_err(no_memory)?;
        // SAFETY: both ranges are reserved for the link and free: there is none now. No more than its room is
        // mapped, however large the driver's object is.
        unsafe {
            mem_map_object(mine.handle(), mine_at, true).map_err(no_memory)?;
            mem_map_object_part(theirs.handle(), theirs_at, false, 0, ul::PAGES as u32)
                .map_err(|_| ul::ERR_MALFORMED)?;
        }
        let share = |handle: Handle, rights| handle.derive(rights, flags::TRANSFERABLE);
        let caps = [
            share(mine.handle(), rights::READ | rights::MAP).map_err(no_memory)?,
            share(self.wake.0, rights::SEND).map_err(no_memory)?,
        ];
        let mut head = [0; ul::ATTACH_BYTES];
        head[..4].copy_from_slice(&speed.to_be_bytes());
        head[4..].copy_from_slice(&device.to_be_bytes());
        self.link = Some(Link {
            driver,
            // SAFETY: both objects are mapped, `BYTES` long, and unmapped only after the stream is gone.
            stream: unsafe { ul::Stream::new(mine_at as *mut u8, theirs_at as *const u8) },
            bell,
            head,
            told: 0,
            _objects: [mine, theirs],
        });
        Ok(caps)
    }
}

/// Only without a link.
fn unmap() {
    for at in LINK_VA {
        // SAFETY: only the stream used these ranges, and it is gone or never existed. Pages that are not mapped are
        // skipped.
        let _ = unsafe { mem_unmap(window(at), ul::BYTES as u64) };
    }
}

fn fail(token: ReplyToken, code: u32) {
    reply(token, ul::FAILURE, &code.to_le_bytes(), &[]);
}

/// The capabilities move to the caller. One that is gone gets no answer.
fn reply(mut token: ReplyToken, op: u32, payload: &[u8], caps: &[OwnedHandle]) {
    let mut buffer = [0; HEADER_SIZE + 4];
    let Ok(length) = header(&mut buffer, ul::PROTOCOL, ul::VERSION, op, 0, payload.len()) else {
        return;
    };
    buffer[HEADER_SIZE..length].copy_from_slice(payload);
    let Ok(mut message) = Message::new(&mut buffer) else {
        return;
    };
    let filled = message.set_len(length).is_ok()
        && caps
            .iter()
            .all(|cap| message.push_cap(cap.handle()).is_ok());
    if filled {
        let _ = token.reply(message);
    }
}
