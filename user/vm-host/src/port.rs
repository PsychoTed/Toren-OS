// SPDX-License-Identifier: MIT OR Apache-2.0
//! A named pipe between Toren and the guest: a `virtio` console (Virtual I/O Device 1.2, section 5.3) with one
//! named port. The guest finds it as `/dev/vport…`. The nameless first port that the standard asks for is never
//! announced.

use super::memory::Memory;
use super::virtio::{Chain, Transport};

/// Port 0 (to the guest, from it), control (the same), port 1 (the same).
const QUEUES: usize = 6;
const CONTROL_IN: usize = 2;
const CONTROL_OUT: usize = 3;
const TO_GUEST: usize = 4;
const FROM_GUEST: usize = 5;
const PORT: u32 = 1;

const FEATURE_MULTIPORT: u64 = 1 << 1;
/// Columns and rows (not offered), then the number of ports.
const CONFIG: [u8; 8] = [0, 0, 0, 0, 2, 0, 0, 0];

const DEVICE_READY: u16 = 0;
const DEVICE_ADD: u16 = 1;
const PORT_READY: u16 = 3;
const PORT_OPEN: u16 = 6;
const PORT_NAME: u16 = 7;

/// What the guest has not been told yet, in this order.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct News {
    add: bool,
    name: bool,
    open: bool,
}

pub struct Port {
    transport: Transport<QUEUES>,
    name: &'static [u8],
    news: News,
    /// The guest knows the port.
    ready: bool,
    /// Our end is open.
    connected: bool,
    /// A program in the guest has it open.
    opened: bool,
    /// The buffer from the guest that is being read, and how much of it has been.
    reading: Option<(Chain, usize)>,
}

impl Port {
    pub fn new(name: &'static str) -> Self {
        Self {
            transport: Transport::new(3, FEATURE_MULTIPORT),
            name: name.as_bytes(),
            news: News::default(),
            ready: false,
            connected: false,
            opened: false,
            reading: None,
        }
    }

    pub fn read(&self, offset: u64, width: usize) -> u32 {
        self.transport.read(offset, width, &CONFIG)
    }

    /// Answers `true` if the guest wants something: call [`Port::control`], then move what waits.
    pub fn write(&mut self, offset: u64, width: usize, value: u32) -> bool {
        let queue = self.transport.write(offset, width, value);
        if !self.transport.running() {
            // Reset, or not started yet. Whatever was agreed is forgotten.
            self.news = News::default();
            (self.ready, self.opened, self.reading) = (false, false, None);
        }
        queue.is_some()
    }

    /// See [`Transport::interrupt`].
    pub fn interrupt(&self) -> bool {
        self.transport.interrupt()
    }

    /// Opens or closes our end. A closed one ends the guest's reads.
    pub fn connect(&mut self, connected: bool) {
        self.news.open |= self.ready && self.connected != connected;
        self.connected = connected;
    }

    /// A program in the guest has the port open.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// Answers the guest's questions about the port.
    pub fn control(&mut self, memory: &mut impl Memory) {
        let mut message = [0; 8];
        while let Some(chain) = self.transport.take(memory, CONTROL_OUT) {
            let length = self
                .transport
                .copy_from(memory, CONTROL_OUT, &chain, &mut message);
            self.transport.give_back(memory, CONTROL_OUT, chain, 0);
            if length != Some(message.len()) {
                continue;
            }
            let [i0, i1, i2, i3, e0, e1, v0, v1] = message;
            let port = u32::from_le_bytes([i0, i1, i2, i3]);
            let value = u16::from_le_bytes([v0, v1]);
            match u16::from_le_bytes([e0, e1]) {
                DEVICE_READY => self.news.add = value == 1,
                PORT_READY if port == PORT && value == 1 => {
                    self.ready = true;
                    self.news.name = true;
                    self.news.open = self.connected;
                }
                PORT_OPEN if port == PORT => self.opened = value == 1,
                _ => {}
            }
        }
        // Without a free buffer the rest waits for the guest's next one.
        if self.news.add && self.tell(memory, DEVICE_ADD, 1, b"") {
            self.news.add = false;
        }
        if self.news.name && self.tell(memory, PORT_NAME, 1, self.name) {
            self.news.name = false;
        }
        if self.news.open && self.tell(memory, PORT_OPEN, self.connected.into(), b"") {
            self.news.open = false;
        }
    }

    fn tell(&mut self, memory: &mut impl Memory, event: u16, value: u16, text: &[u8]) -> bool {
        let Some(chain) = self.transport.take(memory, CONTROL_IN) else {
            return false;
        };
        let mut message = [0; 32];
        message[..4].copy_from_slice(&PORT.to_le_bytes());
        message[4..6].copy_from_slice(&event.to_le_bytes());
        message[6..8].copy_from_slice(&value.to_le_bytes());
        let text = &text[..text.len().min(message.len() - 8)];
        let length = 8 + text.len();
        message[8..length].copy_from_slice(text);
        let fits = self
            .transport
            .copy_to(memory, CONTROL_IN, &chain, &message[..length])
            .is_some();
        self.transport.give_back(
            memory,
            CONTROL_IN,
            chain,
            if fits { length as u32 } else { 0 },
        );
        fits
    }

    /// The next bytes from the guest, 0 without any.
    pub fn receive(&mut self, memory: &mut impl Memory, out: &mut [u8]) -> usize {
        let mut filled = 0;
        while filled < out.len() {
            let Some((chain, done)) = self.reading.take().or_else(|| {
                let chain = self.transport.take(memory, FROM_GUEST)?;
                Some((chain, 0))
            }) else {
                break;
            };
            let room = &mut out[filled..];
            let Some(length) = self
                .transport
                .copy_from_offset(memory, FROM_GUEST, &chain, done, room)
            else {
                break;
            };
            // The guest can change the length in between.
            let copied = length.saturating_sub(done).min(room.len());
            filled += copied;
            if done + copied < length {
                self.reading = Some((chain, done + copied));
            } else {
                self.transport.give_back(memory, FROM_GUEST, chain, 0);
            }
        }
        filled
    }

    /// Gives the guest as much of `data` as fits in its next buffer, at most a page. Answers how much that was:
    /// 0 if no program has the port open or no buffer is free.
    pub fn send(&mut self, memory: &mut impl Memory, data: &[u8]) -> usize {
        if !self.opened || data.is_empty() {
            return 0;
        }
        let Some(chain) = self.transport.take(memory, TO_GUEST) else {
            return 0;
        };
        // Linux's buffers are pages. A smaller one would go back empty, and the port would never move.
        let part = &data[..data.len().min(4096)];
        let sent = match self.transport.copy_to(memory, TO_GUEST, &chain, part) {
            Some(()) => part.len(),
            None => 0,
        };
        self.transport
            .give_back(memory, TO_GUEST, chain, sent as u32);
        sent
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::memory::tests::Ram;
    use crate::virtio::tests::{describe, offer, start};

    const fn base(queue: usize) -> u64 {
        queue as u64 * 0x4000
    }
    const DATA: u64 = 0x2_0000;

    /// The guest's side.
    pub struct Guest {
        pub port: Port,
        pub ram: Ram,
        given: [u16; QUEUES],
    }

    impl Guest {
        pub fn new(name: &'static str) -> Self {
            let mut port = Port::new(name);
            start::<QUEUES>(
                |offset, value| assert!(!port.write(offset, 4, value)),
                FEATURE_MULTIPORT as u32,
            );
            Self {
                port,
                ram: Ram(vec![0; 0x3_0000]),
                given: [0; QUEUES],
            }
        }

        fn give(&mut self, queue: usize, length: u32, writable: bool) -> u64 {
            let slot = u64::from(self.given[queue] % 4);
            let at = DATA + queue as u64 * 0x1000 + slot * 0x400;
            describe(
                &mut self.ram,
                base(queue),
                slot,
                at,
                length,
                if writable { 2 } else { 0 },
                0,
            );
            self.given[queue] += 1;
            offer(&mut self.ram, base(queue), self.given[queue], slot as u16);
            at
        }

        fn say(&mut self, port: u32, event: u16, value: u16) {
            let at = self.give(CONTROL_OUT, 8, false);
            let message = [
                &port.to_le_bytes()[..],
                &event.to_le_bytes(),
                &value.to_le_bytes(),
            ]
            .concat();
            assert!(self.ram.write(at, &message));
            assert!(self.port.write(0x50, 4, CONTROL_OUT as u32));
            self.port.control(&mut self.ram);
        }

        /// A program in the guest opens the port.
        pub fn open(&mut self) {
            self.say(1, PORT_READY, 1);
            self.say(1, PORT_OPEN, 1);
        }

        pub fn close(&mut self) {
            self.say(1, PORT_OPEN, 0);
        }

        /// Offers a page for what comes from Toren, and answers where it is.
        pub fn room(&mut self) -> u64 {
            self.give(TO_GUEST, 0x1000, true)
        }

        pub fn write(&mut self, data: &[u8]) {
            let at = self.give(FROM_GUEST, data.len() as u32, false);
            assert!(self.ram.write(at, data));
        }

        /// How much Toren put into the last buffer of [`Guest::room`], or 0 if it is still free.
        pub fn used(&self) -> usize {
            crate::virtio::tests::used(&self.ram, base(TO_GUEST), self.given[TO_GUEST])
        }

        pub fn heard(&self, at: u64, length: usize) -> &[u8] {
            &self.ram.0[at as usize..][..length]
        }
    }

    #[test]
    fn a_program_finds_the_port_by_name_and_talks() {
        let mut guest = Guest::new("usb");
        assert_eq!(guest.port.read(0x104, 4), 2);
        let buffers: Vec<u64> = (0..3).map(|_| guest.give(CONTROL_IN, 64, true)).collect();
        guest.port.connect(true);
        guest.say(u32::MAX, DEVICE_READY, 1);
        assert_eq!(guest.heard(buffers[0], 8), [1, 0, 0, 0, 1, 0, 1, 0]);
        guest.say(1, PORT_READY, 1);
        assert_eq!(guest.heard(buffers[1], 11), b"\x01\0\0\0\x07\0\x01\0usb");
        assert_eq!(guest.heard(buffers[2], 8), [1, 0, 0, 0, 6, 0, 1, 0]);
        assert_eq!(guest.port.send(&mut guest.ram, b"early"), 0);
        guest.say(1, PORT_OPEN, 1);
        assert!(guest.port.opened());

        assert_eq!(guest.port.send(&mut guest.ram, b"hello"), 0);
        let at = guest.give(TO_GUEST, 0x400, true);
        assert_eq!(guest.port.send(&mut guest.ram, b"hello"), 5);
        assert_eq!(guest.heard(at, 5), b"hello");

        // Two buffers, read in pieces that end elsewhere.
        for text in [b"abcdef", b"ghijkl"] {
            let at = guest.give(FROM_GUEST, 6, false);
            assert!(guest.ram.write(at, text));
        }
        let mut out = [0; 4];
        let mut all = Vec::new();
        loop {
            let length = guest.port.receive(&mut guest.ram, &mut out);
            if length == 0 {
                break;
            }
            all.extend_from_slice(&out[..length]);
        }
        assert_eq!(all, b"abcdefghijkl");

        // Closing our end is told when there is a buffer for it.
        guest.port.connect(false);
        guest.port.control(&mut guest.ram);
        let at = guest.give(CONTROL_IN, 64, true);
        guest.port.control(&mut guest.ram);
        assert_eq!(guest.heard(at, 8), [1, 0, 0, 0, 6, 0, 0, 0]);
    }

    #[test]
    fn a_reset_forgets_everything() {
        let mut guest = Guest::new("usb");
        guest.say(1, PORT_READY, 1);
        guest.say(1, PORT_OPEN, 1);
        let at = guest.give(FROM_GUEST, 6, false);
        assert!(guest.ram.write(at, b"abcdef"));
        assert_eq!(guest.port.receive(&mut guest.ram, &mut [0; 2]), 2);
        guest.port.write(0x70, 4, 0);
        assert!(!guest.port.opened());
        assert_eq!(guest.port.receive(&mut guest.ram, &mut [0; 2]), 0);
    }

    #[test]
    fn nonsense_from_the_guest_is_ignored() {
        let mut guest = Guest::new("usb");
        for (port, event, value) in [(0, PORT_OPEN, 1), (2, PORT_READY, 1), (1, 99, 7)] {
            guest.say(port, event, value);
        }
        assert!(!guest.port.opened() && !guest.port.ready);
        guest.give(CONTROL_OUT, 3, false);
        guest.port.control(&mut guest.ram);
        // A buffer too small for the message: it is told again with the next one.
        guest.give(CONTROL_IN, 4, true);
        guest.say(u32::MAX, DEVICE_READY, 1);
        let at = guest.give(CONTROL_IN, 64, true);
        guest.port.control(&mut guest.ram);
        assert_eq!(guest.heard(at, 8), [1, 0, 0, 0, 1, 0, 1, 0]);
    }
}
