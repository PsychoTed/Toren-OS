// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hands one USB device to the Linux guest (docs/DRIVER_VM.md, step 6). Linux speaks USB/IP, a public protocol
//! (<https://docs.kernel.org/usb/usbip_protocol.html>): a 48-byte message for each transfer, with its data, and one back
//! when it ends. This module reads the messages, keeps the transfers that wait and writes the answers. The
//! controller is behind [`Hardware`].
//!
//! The guest is hostile. It names an endpoint and a length, never an address, and what is not an endpoint of
//! this device is answered with an error. A message that makes no sense ends the connection.

use crate::descriptor::{CONFIG_HEADER_SIZE, configuration_length, interrupt_parameters};

/// The devices the guest gets even if Toren could use them itself, by vendor and product. The others are in
/// `crate::adapters`.
pub fn wanted(vendor: u16, product: u16) -> bool {
    matches!(
        (vendor, product),
        // Marvell AVASTAR 88W8797, the Wi-Fi of Microsoft's Surface Pro 1 and 2: before and after it has its
        // firmware.
        (0x1286, 0x2043 | 0x2044)
        // QEMU's `usb-net`, for the tests. Toren has a driver for it, which the other boots use.
        | (0x0525, 0xa4a2)
    )
}

/// A message's fixed part.
const HEAD: usize = 48;
const SUBMIT: u32 = 1;
const UNLINK: u32 = 2;
const ANSWER: u32 = 3;
const UNLINKED: u32 = 4;
/// Of `transfer_flags`: end a transfer of full packets with an empty one.
const ZERO_PACKET: u32 = 0x40;

/// Linux's error numbers.
const STALLED: i32 = -32;
const PROTOCOL_ERROR: i32 = -71;
const OVERFLOW: i32 = -75;
const UNLINKED_IN_TIME: i32 = -104;

/// Endpoints besides endpoint 0. A Wi-Fi card with Bluetooth beside it has at least 7.
pub const MAX_PIPES: usize = 15;
/// The buffer of each pipe, and the longest transfer to the device: a multiple of every packet size.
pub const BUFFER: usize = 4096;
/// The buffer of the first bulk pipes to the host. Fast adapters send many frames in one transfer, up to 48 KiB.
/// No more than one TRB can take.
pub const LARGE_BUFFER: usize = 64 * 1024;
pub const LARGE_BUFFERS: usize = 3;
/// Data of a control request to the device.
const CONTROL: usize = 1024;
/// What the guest may ask for in one go.
const TRANSFER_MAX: usize = 1 << 20;
/// Transfers to the host that wait. Linux's network drivers keep up to 60.
const WAITING: usize = 80;

/// The guest broke the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The device refused. The endpoint works again when the guest has cleared the halt.
    Stall,
    Other,
}

/// Where data lies: a pipe's buffer, or the one of endpoint 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffer {
    Control,
    Pipe(usize),
}

pub trait Hardware {
    /// Starts a transfer of `length` bytes, at most the pipe's [`Place::size`], on an idle pipe.
    fn start(&mut self, pipe: usize, length: usize);
    /// A whole control request, with `data` to the device. Answers the bytes received.
    fn control(&mut self, setup: [u8; 8], data: &mut [u8]) -> Result<usize, Fault>;
    /// SET_CONFIGURATION: ends all transfers and makes this configuration's pipes ready.
    fn configure(&mut self, value: u8) -> Result<Pipes, Fault>;
    /// Ends the pipe's transfer, and starts over as the device does: the next packet is an even one.
    fn restart(&mut self, pipe: usize);
    fn write(&mut self, pipe: usize, offset: usize, data: &[u8]);
    fn read(&mut self, buffer: Buffer, offset: usize, data: &mut [u8]);
}

/// An endpoint of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pipe {
    /// As in its descriptor: bit 7 set is to the host.
    pub address: u8,
    pub packet: u16,
    pub interface: u8,
    /// An interrupt endpoint's, as the controller wants it. `None`: bulk.
    pub interval: Option<u8>,
    /// USB 3: packets after the first that a bulk endpoint takes in one go.
    pub burst: u8,
}

pub type Pipes = [Option<Pipe>; MAX_PIPES];

/// A pipe's buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The pipe's own.
    Small,
    /// One of the [`LARGE_BUFFERS`].
    Large(usize),
}

impl Place {
    pub const fn size(self) -> usize {
        match self {
            Self::Small => BUFFER,
            Self::Large(_) => LARGE_BUFFER,
        }
    }
}

pub fn place(pipes: &Pipes, pipe: usize) -> Place {
    let large = |pipe: &Option<Pipe>| {
        pipe.is_some_and(|info| info.interval.is_none() && info.address & 0x80 != 0)
    };
    let before = pipes[..pipe].iter().filter(|pipe| large(pipe)).count();
    if large(&pipes[pipe]) && before < LARGE_BUFFERS {
        Place::Large(before)
    } else {
        Place::Small
    }
}

/// The bulk and interrupt endpoints of a configuration, whichever setting of an interface has them. Others, and
/// interrupt endpoints to the device, are left out: the guest finds that they do not answer.
pub fn pipes(bytes: &[u8], major: u8, speed: u32) -> Option<Pipes> {
    if configuration_length(bytes)? != bytes.len() {
        return None;
    }
    let mut pipes: Pipes = [None; MAX_PIPES];
    let mut interface = 0;
    // The endpoint that was just read, for what USB 3 says about it next.
    let mut last = None;
    let mut rest = &bytes[CONFIG_HEADER_SIZE..];
    while let [length, kind, ..] = *rest {
        let (d, next) = rest.split_at_checked(length.into())?;
        rest = next;
        let described = last.take();
        match (kind, d) {
            (48, [_, _, burst, ..]) => {
                if let Some(Some(pipe)) = described.map(|at: usize| &mut pipes[at])
                    && pipe.interval.is_none()
                {
                    pipe.burst = (*burst).min(15);
                }
            }
            (4, [_, _, number, ..]) => interface = *number,
            (5, &[_, _, address, attributes, p0, p1, interval, ..]) if address & 15 != 0 => {
                let raw = u16::from_le_bytes([p0, p1]);
                let (packet, interval) = match attributes & 3 {
                    2 => (raw & 0x7ff, None),
                    3 if address & 0x80 != 0 => {
                        let Some((interval, packet)) =
                            interrupt_parameters(major, speed, interval, raw)
                        else {
                            continue;
                        };
                        (packet, Some(interval))
                    }
                    _ => continue,
                };
                let known = pipes.iter().flatten().any(|pipe| pipe.address == address);
                if !known
                    && (1..=1024).contains(&packet)
                    && let Some(free) = pipes.iter().position(|pipe| pipe.is_none())
                {
                    last = Some(free);
                    pipes[free] = Some(Pipe {
                        address,
                        packet,
                        interface,
                        interval,
                        burst: 0,
                    });
                }
            }
            (_, []) => return None,
            _ => {}
        }
    }
    rest.is_empty().then_some(pipes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Idle,
    Running,
    /// Ended, and the guest has not been told. To the host: the bytes in the buffer.
    Ended(Result<usize, Fault>),
}

/// A transfer to the host that waits for data.
#[derive(Clone, Copy)]
struct Waiting {
    sequence: u32,
    length: u32,
    pipe: u8,
}

/// The transfer to the device whose data is arriving or on its way. One for each pipe.
#[derive(Clone, Copy)]
struct Outgoing {
    sequence: u32,
    length: usize,
    /// Bytes of it taken from the guest, and those of them in the buffer.
    taken: usize,
    buffered: usize,
    zero_packet: bool,
    /// Linux has given it up: nobody waits for the answer.
    unlinked: bool,
}

/// An answer on its way to the guest.
struct Answer {
    head: [u8; HEAD],
    data: Option<(Buffer, usize)>,
    sent: usize,
}

pub struct Forward {
    pipes: Pipes,
    states: [State; MAX_PIPES],
    outgoing: [Option<Outgoing>; MAX_PIPES],
    waiting: [Waiting; WAITING],
    waiting_count: usize,
    head: [u8; HEAD],
    head_length: usize,
    /// The pipe whose data comes next in the stream.
    filling: Option<usize>,
    /// Data for a refused transfer that still comes.
    skip: usize,
    /// A control request whose data is arriving: its sequence number and setup packet, and how much there is and
    /// will be.
    sending: Option<(u32, [u8; 8], usize, usize)>,
    control: [u8; CONTROL],
    answer: Option<Answer>,
}

fn word(bytes: &[u8; HEAD], at: usize) -> u32 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_be_bytes(word)
}

fn head(words: &[(usize, u32)]) -> [u8; HEAD] {
    let mut head = [0; HEAD];
    for (at, word) in words {
        head[*at..at + 4].copy_from_slice(&word.to_be_bytes());
    }
    head
}

impl Forward {
    /// Without pipes until the guest chooses a configuration.
    pub const fn new() -> Self {
        Self {
            pipes: [None; MAX_PIPES],
            states: [State::Idle; MAX_PIPES],
            outgoing: [None; MAX_PIPES],
            waiting: [Waiting {
                sequence: 0,
                length: 0,
                pipe: 0,
            }; WAITING],
            waiting_count: 0,
            head: [0; HEAD],
            head_length: 0,
            filling: None,
            skip: 0,
            sending: None,
            control: [0; CONTROL],
            answer: None,
        }
    }

    fn pipe(&self, address: u8) -> Option<usize> {
        self.pipes
            .iter()
            .position(|pipe| pipe.is_some_and(|pipe| pipe.address == address))
    }

    /// Takes bytes from the guest, and answers how many. Fewer than there are: come back after a transfer has
    /// ended or an answer has gone out.
    pub fn feed(&mut self, data: &[u8], hardware: &mut impl Hardware) -> Result<usize, Broken> {
        let mut taken = 0;
        loop {
            let rest = &data[taken..];
            if self.skip > 0 {
                let part = self.skip.min(rest.len());
                self.skip -= part;
                taken += part;
                if self.skip > 0 {
                    return Ok(taken);
                }
            } else if let Some((sequence, setup, have, length)) = self.sending {
                let part = (length - have).min(rest.len());
                self.control[have..have + part].copy_from_slice(&rest[..part]);
                taken += part;
                if have + part < length {
                    self.sending = Some((sequence, setup, have + part, length));
                    return Ok(taken);
                }
                self.sending = None;
                let result = hardware.control(setup, &mut self.control[..length]);
                let (status, actual) = match result {
                    Ok(_) => (0, length),
                    Err(fault) => (status(fault), 0),
                };
                self.reply(sequence, status, actual, None);
            } else if let Some(pipe) = self.filling {
                let part = self.fill(pipe, rest, hardware);
                taken += part;
                if self.filling.is_some() && (part == 0 || taken == data.len()) {
                    return Ok(taken);
                }
            } else {
                if self.head_length < HEAD {
                    let part = (HEAD - self.head_length).min(rest.len());
                    self.head[self.head_length..self.head_length + part]
                        .copy_from_slice(&rest[..part]);
                    self.head_length += part;
                    taken += part;
                    if self.head_length < HEAD {
                        return Ok(taken);
                    }
                }
                // It stays until there is room for what it leads to.
                if !self.message(hardware)? {
                    return Ok(taken);
                }
                self.head_length = 0;
            }
        }
    }

    /// Acts on a complete head. `false`: not possible yet.
    fn message(&mut self, hardware: &mut impl Hardware) -> Result<bool, Broken> {
        let head = self.head;
        let sequence = word(&head, 4);
        match word(&head, 0) {
            SUBMIT => {}
            UNLINK => {
                if self.answer.is_some() {
                    return Ok(false);
                }
                let status = self.unlink(word(&head, 20));
                self.answer = Some(Answer {
                    head: self::head(&[(0, UNLINKED), (4, sequence), (20, status as u32)]),
                    data: None,
                    sent: 0,
                });
                return Ok(true);
            }
            _ => return Err(Broken),
        }
        let to_host = word(&head, 12) != 0;
        let endpoint = word(&head, 16);
        let length = word(&head, 24) as usize;
        if length > TRANSFER_MAX || endpoint > 15 {
            return Err(Broken);
        }
        if endpoint == 0 {
            if self.answer.is_some() {
                return Ok(false);
            }
            let setup = [
                head[40], head[41], head[42], head[43], head[44], head[45], head[46], head[47],
            ];
            let asked = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
            let result = if (setup[0] & 0x80 != 0) != to_host && asked != 0 {
                self.skip = if to_host { 0 } else { length };
                Err(Fault::Other)
            } else if !to_host && length > 0 {
                // `answer` is empty, and stays so until the data is here.
                if length == asked && length <= CONTROL {
                    self.sending = Some((sequence, setup, 0, length));
                    return Ok(true);
                }
                self.skip = length;
                Err(Fault::Stall)
            } else {
                self.request(setup, hardware)
            };
            let (status, actual) = match result {
                Ok(actual) => (0, if to_host { actual.min(length) } else { 0 }),
                Err(fault) => (status(fault), 0),
            };
            self.reply(sequence, status, actual, to_host.then_some(Buffer::Control));
            return Ok(true);
        }
        let address = endpoint as u8 | u8::from(to_host) << 7;
        let Some(pipe) = self.pipe(address) else {
            if self.answer.is_some() {
                return Ok(false);
            }
            self.skip = if to_host { 0 } else { length };
            self.reply(sequence, STALLED, 0, None);
            return Ok(true);
        };
        if to_host {
            if self.waiting_count == WAITING {
                return Ok(false);
            }
            self.waiting[self.waiting_count] = Waiting {
                sequence,
                length: length as u32,
                pipe: pipe as u8,
            };
            self.waiting_count += 1;
            self.start_waiting(pipe, hardware);
            return Ok(true);
        }
        if self.outgoing[pipe].is_some() || self.states[pipe] != State::Idle {
            return Ok(false);
        }
        self.outgoing[pipe] = Some(Outgoing {
            sequence,
            length,
            taken: 0,
            buffered: 0,
            zero_packet: word(&head, 20) & ZERO_PACKET != 0,
            unlinked: false,
        });
        if length == 0 {
            self.states[pipe] = State::Running;
            hardware.start(pipe, 0);
        } else {
            self.filling = Some(pipe);
        }
        Ok(true)
    }

    /// A control request. Some also change what the controller knows.
    fn request(&mut self, setup: [u8; 8], hardware: &mut impl Hardware) -> Result<usize, Fault> {
        let [kind, request, value, _, index, ..] = setup;
        match (kind, request) {
            // SET_ADDRESS. Linux's virtual controller keeps it to itself; the address is Toren's.
            (0, 5) => Err(Fault::Stall),
            // SET_CONFIGURATION.
            (0, 9) => {
                let pipes = hardware.configure(value)?;
                for pipe in 0..MAX_PIPES {
                    self.stopped(pipe);
                }
                self.pipes = pipes;
                Ok(0)
            }
            // SET_INTERFACE, and CLEAR_FEATURE for a halted endpoint.
            (1, 11) | (2, 1) => {
                hardware.control(setup, &mut [])?;
                for pipe in 0..MAX_PIPES {
                    if self.pipes[pipe].is_some_and(|info| {
                        index
                            == if kind == 1 {
                                info.interface
                            } else {
                                info.address
                            }
                    }) {
                        hardware.restart(pipe);
                        self.stopped(pipe);
                    }
                }
                Ok(0)
            }
            _ => hardware.control(setup, &mut []),
        }
    }

    /// The controller has nothing more on this pipe. What was to come from it is lost.
    fn stopped(&mut self, pipe: usize) {
        self.states[pipe] = if self.outgoing[pipe].is_some() {
            State::Ended(Err(Fault::Other))
        } else {
            State::Idle
        };
    }

    /// Data for the transfer on `pipe`. Answers how much was taken.
    fn fill(&mut self, pipe: usize, data: &[u8], hardware: &mut impl Hardware) -> usize {
        let Some(transfer) = &mut self.outgoing[pipe] else {
            self.filling = None;
            return 0;
        };
        if self.states[pipe] != State::Idle {
            return 0;
        }
        let part = data
            .len()
            .min(transfer.length - transfer.taken)
            .min(BUFFER - transfer.buffered);
        hardware.write(pipe, transfer.buffered, &data[..part]);
        transfer.taken += part;
        transfer.buffered += part;
        let whole = transfer.taken == transfer.length;
        if whole || transfer.buffered == BUFFER {
            self.states[pipe] = State::Running;
            hardware.start(pipe, transfer.buffered);
        }
        if whole {
            self.filling = None;
        }
        part
    }

    /// Lets an idle pipe fetch data if somebody waits for it. It is not tied to that transfer: if Linux gives
    /// the transfer up, the data goes to the next one.
    fn start_waiting(&mut self, pipe: usize, hardware: &mut impl Hardware) {
        if self.states[pipe] != State::Idle {
            return;
        }
        let (Some(waiting), Some(info)) = (self.first_waiting(pipe), self.pipes[pipe]) else {
            return;
        };
        // Whole packets, or a full one would not fit.
        let length = (self.waiting[waiting].length as usize)
            .next_multiple_of(usize::from(info.packet).max(1))
            .min(place(&self.pipes, pipe).size());
        self.states[pipe] = State::Running;
        hardware.start(pipe, length);
    }

    fn first_waiting(&self, pipe: usize) -> Option<usize> {
        self.waiting[..self.waiting_count]
            .iter()
            .position(|waiting| usize::from(waiting.pipe) == pipe)
    }

    fn remove_waiting(&mut self, at: usize) -> Waiting {
        let waiting = self.waiting[at];
        self.waiting.copy_within(at + 1..self.waiting_count, at);
        self.waiting_count -= 1;
        waiting
    }

    fn unlink(&mut self, sequence: u32) -> i32 {
        if let Some(at) = self.waiting[..self.waiting_count]
            .iter()
            .position(|waiting| waiting.sequence == sequence)
        {
            self.remove_waiting(at);
            return UNLINKED_IN_TIME;
        }
        for transfer in self.outgoing.iter_mut().flatten() {
            if transfer.sequence == sequence && !transfer.unlinked {
                transfer.unlinked = true;
                return UNLINKED_IN_TIME;
            }
        }
        // It has ended, and its answer is ahead of this one.
        0
    }

    /// The transfer on `pipe` has ended: with this many bytes, or a fault. `false`: none was running.
    pub fn ended(
        &mut self,
        pipe: usize,
        result: Result<usize, Fault>,
        hardware: &mut impl Hardware,
    ) -> bool {
        if self.states.get(pipe) != Some(&State::Running) {
            return false;
        }
        self.states[pipe] = State::Ended(result);
        let Some(transfer) = &mut self.outgoing[pipe] else {
            return true;
        };
        if result.is_err() {
            // The rest of its data is not wanted.
            if self.filling == Some(pipe) {
                self.filling = None;
                self.skip = transfer.length - transfer.taken;
            }
        } else if transfer.taken < transfer.length {
            transfer.buffered = 0;
            self.states[pipe] = State::Idle;
            return true;
        } else if transfer.zero_packet
            && transfer.length > 0
            && let Some(info) = self.pipes[pipe]
            && transfer
                .length
                .is_multiple_of(usize::from(info.packet).max(1))
        {
            transfer.zero_packet = false;
            self.states[pipe] = State::Running;
            hardware.start(pipe, 0);
            return true;
        }
        if transfer.unlinked {
            self.outgoing[pipe] = None;
            self.states[pipe] = State::Idle;
        }
        true
    }

    fn reply(&mut self, sequence: u32, status: i32, length: usize, data: Option<Buffer>) {
        self.answer = Some(Answer {
            head: head(&[
                (0, ANSWER),
                (4, sequence),
                (20, status as u32),
                (24, length as u32),
            ]),
            data: data.filter(|_| length > 0).map(|buffer| (buffer, length)),
            sent: 0,
        });
    }

    /// Turns an ended transfer into an answer.
    fn next_answer(&mut self) {
        for pipe in 0..MAX_PIPES {
            let State::Ended(result) = self.states[pipe] else {
                continue;
            };
            if let Some(transfer) = self.outgoing[pipe].take() {
                self.states[pipe] = State::Idle;
                let (status, length) = match result {
                    Ok(_) => (0, transfer.length),
                    Err(fault) => (status(fault), 0),
                };
                return self.reply(transfer.sequence, status, length, None);
            }
            // Without anybody who waits, the data stays for the next one.
            let Some(at) = self.first_waiting(pipe) else {
                continue;
            };
            let waiting = self.remove_waiting(at);
            let buffer = place(&self.pipes, pipe).size();
            let (status, length) = match result {
                // Longer than the buffer, or than what the guest has room for.
                Ok(length)
                    if length > waiting.length as usize
                        || (length == buffer && waiting.length as usize > buffer) =>
                {
                    (OVERFLOW, 0)
                }
                Ok(length) => (0, length),
                Err(fault) => (status(fault), 0),
            };
            if length == 0 {
                self.states[pipe] = State::Idle;
            }
            return self.reply(waiting.sequence, status, length, Some(Buffer::Pipe(pipe)));
        }
    }

    /// The next bytes for the guest. Answers how many, 0 when there is nothing to say.
    pub fn emit(&mut self, out: &mut [u8], hardware: &mut impl Hardware) -> usize {
        let mut written = 0;
        while written < out.len() {
            if self.answer.is_none() {
                self.next_answer();
            }
            let Some(answer) = &mut self.answer else {
                break;
            };
            let room = &mut out[written..];
            if answer.sent < HEAD {
                let part = room.len().min(HEAD - answer.sent);
                room[..part].copy_from_slice(&answer.head[answer.sent..answer.sent + part]);
                answer.sent += part;
                written += part;
            } else if let Some((buffer, length)) = answer.data {
                let offset = answer.sent - HEAD;
                let part = room.len().min(length - offset);
                hardware.read(buffer, offset, &mut room[..part]);
                answer.sent += part;
                written += part;
            }
            let length = answer.data.map_or(0, |(_, length)| length);
            if answer.sent == HEAD + length {
                if let Some((Buffer::Pipe(pipe), _)) = answer.data {
                    self.states[pipe] = State::Idle;
                }
                self.answer = None;
            }
        }
        for pipe in 0..MAX_PIPES {
            self.start_waiting(pipe, hardware);
        }
        written
    }
}

fn status(fault: Fault) -> i32 {
    match fault {
        Fault::Stall => STALLED,
        Fault::Other => PROTOCOL_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const OUT: usize = 0;
    const IN: usize = 1;

    const PIPES: Pipes = {
        let mut pipes = [None; MAX_PIPES];
        pipes[0] = Some(Pipe {
            address: 2,
            packet: 512,
            interface: 1,
            interval: None,
            burst: 0,
        });
        pipes[1] = Some(Pipe {
            address: 0x81,
            packet: 512,
            interface: 1,
            interval: None,
            burst: 0,
        });
        pipes
    };

    struct Fake {
        buffers: [Vec<u8>; MAX_PIPES],
        control: Vec<u8>,
        sent: Vec<([u8; 8], Vec<u8>)>,
        started: Vec<(usize, usize)>,
        restarted: Vec<usize>,
    }

    impl Hardware for Fake {
        fn start(&mut self, pipe: usize, length: usize) {
            assert!(length <= place(&PIPES, pipe).size());
            self.started.push((pipe, length));
        }
        fn control(&mut self, setup: [u8; 8], data: &mut [u8]) -> Result<usize, Fault> {
            if setup[1] == 0xff {
                return Err(Fault::Stall);
            }
            if !data.is_empty() {
                self.sent.push((setup, data.to_vec()));
                return Ok(data.len());
            }
            Ok(self.control.len())
        }
        fn configure(&mut self, value: u8) -> Result<Pipes, Fault> {
            if value == 1 {
                Ok(PIPES)
            } else {
                Err(Fault::Stall)
            }
        }
        fn restart(&mut self, pipe: usize) {
            self.restarted.push(pipe);
        }
        fn write(&mut self, pipe: usize, offset: usize, data: &[u8]) {
            self.buffers[pipe][offset..offset + data.len()].copy_from_slice(data);
        }
        fn read(&mut self, buffer: Buffer, offset: usize, data: &mut [u8]) {
            let from = match buffer {
                Buffer::Control => &self.control,
                Buffer::Pipe(pipe) => &self.buffers[pipe],
            };
            data.copy_from_slice(&from[offset..offset + data.len()]);
        }
    }

    fn device() -> (Forward, Fake) {
        let mut fake = Fake {
            buffers: core::array::from_fn(|pipe| vec![0; place(&PIPES, pipe).size()]),
            control: b"descriptor".to_vec(),
            sent: Vec::new(),
            started: Vec::new(),
            restarted: Vec::new(),
        };
        let mut forward = Forward::new();
        assert_eq!(
            forward.feed(&request(1, [0, 9, 1, 0, 0, 0, 0, 0]), &mut fake),
            Ok(HEAD)
        );
        assert_eq!(answers(&mut forward, &mut fake), [(ANSWER, 1, 0, vec![])]);
        (forward, fake)
    }

    fn submit(sequence: u32, to_host: bool, endpoint: u32, flags: u32, length: usize) -> Vec<u8> {
        head(&[
            (0, SUBMIT),
            (4, sequence),
            (8, 1),
            (12, to_host.into()),
            (16, endpoint),
            (20, flags),
            (24, length as u32),
        ])
        .to_vec()
    }

    fn request(sequence: u32, setup: [u8; 8]) -> Vec<u8> {
        let mut message = submit(sequence, setup[0] & 0x80 != 0, 0, 0, setup[6].into());
        message[40..].copy_from_slice(&setup);
        message
    }

    fn unlink(sequence: u32, wanted: u32) -> Vec<u8> {
        head(&[(0, UNLINK), (4, sequence), (20, wanted)]).to_vec()
    }

    /// Everything to say, as (command, sequence, status, data).
    fn answers(forward: &mut Forward, fake: &mut Fake) -> Vec<(u32, u32, i32, Vec<u8>)> {
        let mut bytes = Vec::new();
        let mut piece = [0; 37];
        loop {
            let length = forward.emit(&mut piece, fake);
            if length == 0 {
                break;
            }
            bytes.extend_from_slice(&piece[..length]);
        }
        let mut all = Vec::new();
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let head: [u8; HEAD] = rest[..HEAD].try_into().unwrap();
            let length = word(&head, 24) as usize;
            let has_data = rest.len() >= HEAD + length && !matches!(word(&head, 4), 100..200);
            let end = HEAD + if has_data { length } else { 0 };
            all.push((
                word(&head, 0),
                word(&head, 4),
                word(&head, 20) as i32,
                rest[HEAD..end].to_vec(),
            ));
            rest = &rest[end..];
        }
        all
    }

    #[test]
    fn control_requests_are_answered() {
        let (mut forward, mut fake) = device();
        let mut message = submit(1, true, 0, 0, 64);
        message[40..].copy_from_slice(&[0x80, 6, 0, 1, 0, 0, 64, 0]);
        assert_eq!(forward.feed(&message, &mut fake), Ok(HEAD));
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 1, 0, b"descriptor".to_vec())]
        );
        message[41] = 0xff;
        // The second waits until the first is answered.
        let two = [&message[..], &message].concat();
        assert_eq!(forward.feed(&two, &mut fake), Ok(2 * HEAD));
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 1, STALLED, vec![])]
        );
        assert_eq!(forward.feed(&[], &mut fake), Ok(0));
        assert_eq!(answers(&mut forward, &mut fake).len(), 1);
    }

    #[test]
    fn a_control_request_can_carry_data() {
        let (mut forward, mut fake) = device();
        let write = |sequence, request, data: &[u8]| {
            let mut message = submit(sequence, false, 0, 0, data.len());
            let [low, high] = (data.len() as u16).to_le_bytes();
            message[40..].copy_from_slice(&[0x40, request, 0, 0x55, 0, 0, low, high]);
            [message, data.to_vec()].concat()
        };
        // In two pieces, and with another message after it, which waits for the answer.
        let message = [write(101, 5, b"value"), write(102, 0xff, b"no")].concat();
        assert_eq!(forward.feed(&message[..HEAD + 2], &mut fake), Ok(HEAD + 2));
        assert!(answers(&mut forward, &mut fake).is_empty());
        let fed = HEAD + 2 + forward.feed(&message[HEAD + 2..], &mut fake).unwrap();
        assert_eq!(
            fake.sent,
            [([0x40, 5, 0, 0x55, 0, 0, 5, 0], b"value".to_vec())]
        );
        assert_eq!(answers(&mut forward, &mut fake), [(ANSWER, 101, 0, vec![])]);
        forward.feed(&message[fed..], &mut fake).unwrap();
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 102, STALLED, vec![])]
        );
        // More than the buffer holds: refused, and the stream goes on after it.
        let message = [write(103, 5, &[1; CONTROL + 1]), write(104, 5, b"x")].concat();
        let fed = forward.feed(&message, &mut fake).unwrap();
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 103, STALLED, vec![])]
        );
        forward.feed(&message[fed..], &mut fake).unwrap();
        assert_eq!(answers(&mut forward, &mut fake), [(ANSWER, 104, 0, vec![])]);
    }

    #[test]
    fn a_long_transfer_to_the_host_comes_in_one() {
        let (mut forward, mut fake) = device();
        assert_eq!(
            forward.feed(&submit(1, true, 1, 0, 48 * 1024), &mut fake),
            Ok(HEAD)
        );
        assert_eq!(fake.started, [(IN, 48 * 1024)]);
        let frames: Vec<u8> = (0..20_000).map(|i| (i % 249) as u8).collect();
        fake.buffers[IN][..frames.len()].copy_from_slice(&frames);
        assert!(forward.ended(IN, Ok(frames.len()), &mut fake));
        assert_eq!(answers(&mut forward, &mut fake), [(ANSWER, 1, 0, frames)]);
    }

    #[test]
    fn the_first_bulk_pipes_to_the_host_have_large_buffers() {
        let pipe = |address, interval| {
            Some(Pipe {
                address,
                packet: 512,
                interface: 0,
                interval,
                burst: 0,
            })
        };
        let mut pipes: Pipes = [None; MAX_PIPES];
        pipes[..6].copy_from_slice(&[
            pipe(0x81, Some(4)),
            pipe(0x82, None),
            pipe(3, None),
            pipe(0x84, None),
            pipe(0x85, None),
            pipe(0x86, None),
        ]);
        let places: Vec<_> = (0..7).map(|at| place(&pipes, at)).collect();
        use Place::{Large, Small};
        assert_eq!(
            places,
            [Small, Large(0), Small, Large(1), Large(2), Small, Small]
        );
    }

    #[test]
    fn long_data_to_the_device_goes_in_pieces() {
        let (mut forward, mut fake) = device();
        let data: Vec<u8> = (0..BUFFER + 512).map(|i| (i % 251) as u8).collect();
        // 100 and up: the test does not expect data in the answer.
        let message = [submit(100, false, 2, ZERO_PACKET, data.len()), data.clone()].concat();
        let mut fed = forward.feed(&message, &mut fake).unwrap();
        assert_eq!(fed, HEAD + BUFFER);
        assert_eq!(fake.started, [(OUT, BUFFER)]);
        assert_eq!(fake.buffers[OUT], data[..BUFFER]);
        assert!(forward.ended(OUT, Ok(BUFFER), &mut fake));
        fed += forward.feed(&message[fed..], &mut fake).unwrap();
        assert_eq!(fed, message.len());
        assert_eq!(fake.buffers[OUT][..512], data[BUFFER..]);
        assert!(forward.ended(OUT, Ok(512), &mut fake));
        // Full packets only: the guest asked for an empty one after them.
        assert_eq!(fake.started, [(OUT, BUFFER), (OUT, 512), (OUT, 0)]);
        assert!(answers(&mut forward, &mut fake).is_empty());
        assert!(forward.ended(OUT, Ok(0), &mut fake));
        assert_eq!(answers(&mut forward, &mut fake), [(ANSWER, 100, 0, vec![])]);
        assert!(!forward.ended(OUT, Ok(0), &mut fake));
    }

    #[test]
    fn a_given_up_transfer_loses_no_data() {
        let (mut forward, mut fake) = device();
        let two = [submit(1, true, 1, 0, 600), submit(2, true, 1, 0, 600)].concat();
        assert_eq!(forward.feed(&two, &mut fake), Ok(two.len()));
        assert_eq!(fake.started, [(IN, 1024)]);
        assert_eq!(forward.feed(&unlink(3, 1), &mut fake), Ok(HEAD));
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(UNLINKED, 3, UNLINKED_IN_TIME, vec![])]
        );
        fake.buffers[IN][..5].copy_from_slice(b"frame");
        assert!(forward.ended(IN, Ok(5), &mut fake));
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 2, 0, b"frame".to_vec())]
        );
        // Too late: it has been answered.
        assert_eq!(forward.feed(&unlink(4, 2), &mut fake), Ok(HEAD));
        assert_eq!(answers(&mut forward, &mut fake), [(UNLINKED, 4, 0, vec![])]);
        // Nobody waits, so nothing was started.
        assert_eq!(fake.started.len(), 1);
    }

    #[test]
    fn faults_and_wrong_endpoints() {
        let (mut forward, mut fake) = device();
        let message = [
            submit(1, true, 5, 0, 9),
            submit(2, false, 7, 0, 3),
            b"abc".to_vec(),
        ]
        .concat();
        let fed = forward.feed(&message, &mut fake).unwrap();
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 1, STALLED, vec![])]
        );
        assert_eq!(
            forward.feed(&message[fed..], &mut fake),
            Ok(message.len() - fed)
        );
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 2, STALLED, vec![])]
        );

        let two = [submit(3, true, 1, 0, 100), submit(4, true, 1, 0, 100)].concat();
        assert_eq!(forward.feed(&two, &mut fake), Ok(two.len()));
        assert!(forward.ended(IN, Err(Fault::Stall), &mut fake));
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 3, STALLED, vec![])]
        );
        assert!(forward.ended(IN, Ok(200), &mut fake));
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 4, OVERFLOW, vec![])]
        );

        assert_eq!(forward.feed(&[0xff; HEAD], &mut fake), Err(Broken));
    }

    #[test]
    fn requests_that_change_the_pipes() {
        let (mut forward, mut fake) = device();
        let two = [
            submit(2, true, 1, 0, 100),
            submit(3, false, 2, 0, 4),
            vec![7; 4],
        ]
        .concat();
        assert_eq!(forward.feed(&two, &mut fake), Ok(two.len()));
        assert_eq!(fake.started.len(), 2);
        // Another interface, then this one: the write ends, the read starts again.
        let other = request(4, [1, 11, 0, 0, 0, 0, 0, 0]);
        assert_eq!(forward.feed(&other, &mut fake), Ok(HEAD));
        assert!(fake.restarted.is_empty());
        assert_eq!(answers(&mut forward, &mut fake).len(), 1);
        let this = request(5, [1, 11, 1, 0, 1, 0, 0, 0]);
        assert_eq!(forward.feed(&this, &mut fake), Ok(HEAD));
        assert_eq!(fake.restarted, [OUT, IN]);
        assert_eq!(
            answers(&mut forward, &mut fake),
            [(ANSWER, 5, 0, vec![]), (ANSWER, 3, PROTOCOL_ERROR, vec![])]
        );
        assert_eq!(fake.started[2..], [(IN, 512)]);
        // A halted endpoint, named by its address.
        let halt = request(6, [2, 1, 0, 0, 0x81, 0, 0, 0]);
        assert_eq!(forward.feed(&halt, &mut fake), Ok(HEAD));
        assert_eq!(fake.restarted, [OUT, IN, IN]);
        // The address is not the guest's, and a configuration must exist.
        for setup in [[0, 5, 9, 0, 0, 0, 0, 0], [0, 9, 7, 0, 0, 0, 0, 0]] {
            answers(&mut forward, &mut fake);
            assert_eq!(forward.feed(&request(7, setup), &mut fake), Ok(HEAD));
            assert_eq!(
                answers(&mut forward, &mut fake),
                [(ANSWER, 7, STALLED, vec![])]
            );
        }
    }

    #[test]
    fn endpoints_of_every_setting_are_found() {
        const ADAPTER: &[u8] = &[
            9, 2, 62, 0, 2, 1, 0, 0x80, 50, //
            9, 4, 0, 0, 1, 2, 6, 0, 0, //
            7, 5, 0x81, 3, 16, 0, 9, //
            9, 4, 1, 0, 0, 10, 0, 0, 0, //
            9, 4, 1, 1, 2, 10, 0, 0, 0, //
            7, 5, 0x82, 2, 0, 2, 0, //
            7, 5, 2, 2, 0, 2, 0,
        ];
        let mut bytes = ADAPTER.to_vec();
        bytes[2] = bytes.len() as u8;
        let found = pipes(&bytes, 2, 3).unwrap();
        let addresses: Vec<_> = found
            .iter()
            .flatten()
            .map(|pipe| (pipe.address, pipe.packet, pipe.interface, pipe.interval))
            .collect();
        assert_eq!(
            addresses,
            [
                (0x81, 16, 0, Some(8)),
                (0x82, 512, 1, None),
                (2, 512, 1, None)
            ]
        );
        for offset in 0..bytes.len() {
            for value in 0..=255 {
                let mut bytes = bytes.clone();
                bytes[offset] = value;
                for pipe in pipes(&bytes, 2, 3).iter().flatten().flatten() {
                    assert!(pipe.address & 15 != 0 && (1..=1024).contains(&pipe.packet));
                }
            }
        }
    }

    #[test]
    fn usb_3_says_how_much_a_bulk_endpoint_takes() {
        const ADAPTER: &[u8] = &[
            9, 2, 57, 0, 1, 1, 0, 0x80, 50, //
            9, 4, 0, 0, 3, 255, 255, 0, 0, //
            7, 5, 0x81, 2, 0, 4, 0, //
            6, 48, 3, 0, 0, 0, //
            7, 5, 2, 2, 0, 4, 0, //
            6, 48, 200, 0, 0, 0, //
            7, 5, 0x83, 3, 2, 0, 8, //
            6, 48, 1, 0, 2, 0,
        ];
        let found = pipes(ADAPTER, 3, 4).unwrap();
        let bursts: Vec<_> = found
            .iter()
            .flatten()
            .map(|pipe| (pipe.address, pipe.packet, pipe.burst))
            .collect();
        assert_eq!(bursts, [(0x81, 1024, 3), (2, 1024, 15), (0x83, 2, 0)]);
    }

    #[test]
    fn wifi_behind_bluetooth_keeps_its_endpoints() {
        // As a card that is both can look: Bluetooth with its sound settings first, then Wi-Fi.
        let mut bytes = vec![9, 2, 0, 0, 3, 1, 0, 0xc0, 50];
        bytes.extend([9, 4, 0, 0, 3, 0xe0, 1, 1, 0]);
        bytes.extend([
            7, 5, 0x81, 3, 16, 0, 1, 7, 5, 0x82, 2, 0, 2, 0, 7, 5, 2, 2, 0, 2, 0,
        ]);
        for setting in 0..6 {
            bytes.extend([9, 4, 1, setting, 2, 0xe0, 1, 1, 0]);
            bytes.extend([
                7,
                5,
                0x83,
                1,
                9 * setting,
                0,
                4,
                7,
                5,
                3,
                1,
                9 * setting,
                0,
                4,
            ]);
        }
        bytes.extend([9, 4, 2, 0, 5, 255, 255, 255, 0]);
        let wifi = [0x84, 0x85, 4, 5, 6];
        for address in wifi {
            bytes.extend([7, 5, address, 2, 0, 2, 0]);
        }
        bytes[2] = bytes.len() as u8;
        let found = pipes(&bytes, 2, 3).unwrap();
        let of = |interface| {
            let pipes = found.iter().flatten();
            let its = pipes.filter(move |pipe| pipe.interface == interface);
            its.map(|pipe| pipe.address).collect::<Vec<_>>()
        };
        assert_eq!(of(0), [0x81, 0x82, 2]);
        // Sound is left out.
        assert_eq!(of(1), []);
        assert_eq!(of(2), wifi);
    }

    proptest! {
        /// Whatever comes, nothing panics, no transfer starts on a busy pipe, and the hardware never gets
        /// more than its buffer.
        #[test]
        fn any_messages(
            messages in prop::collection::vec(
                (1u32..3, 0u32..12, any::<bool>(), 0u32..4, any::<bool>(), 0usize..9000), 1..60),
            piece in 1usize..5000,
            ends in prop::collection::vec((0..2usize, 0..3u8, 0..=BUFFER), 0..200),
        ) {
            let (mut forward, mut fake) = device();
            let mut stream = Vec::new();
            for (command, sequence, to_host, endpoint, zero, length) in messages {
                if command == UNLINK {
                    stream.extend(unlink(sequence, sequence / 2));
                } else {
                    stream.extend(submit(sequence, to_host, endpoint, if zero { ZERO_PACKET } else { 0 }, length));
                    if !to_host {
                        stream.resize(stream.len() + length, 7);
                    }
                }
            }
            let (mut fed, mut seen) = (0, 0);
            let mut running = [None; 2];
            let mut out = [0; 1000];
            for (pipe, kind, length) in ends {
                let end = stream.len().min(fed + piece);
                fed += forward.feed(&stream[fed..end], &mut fake).unwrap();
                forward.emit(&mut out[..piece.min(1000)], &mut fake);
                for (pipe, length) in &fake.started[seen..] {
                    prop_assert!(running[*pipe].replace(*length).is_none());
                }
                seen = fake.started.len();
                let result = match kind {
                    0 => Err(Fault::Stall),
                    1 => Err(Fault::Other),
                    _ => Ok(length.min(running[pipe].unwrap_or(0))),
                };
                prop_assert_eq!(forward.ended(pipe, result, &mut fake), running[pipe].take().is_some());
            }
        }
    }
}
