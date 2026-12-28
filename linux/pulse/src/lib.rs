// SPDX-License-Identifier: MIT OR Apache-2.0

//! The sound server that Linux programs know (docs/SOUND.md): the server's side of PulseAudio's native protocol. Most programs
//! for Linux play through it, and Wine does for Windows programs.
//!
//! It takes and gives bytes, and adds up what the programs play into one sound for whoever has the loudspeakers. Where the
//! connections come from is up to the caller, so the same code runs on Toren and, for the tests, with real programs on an
//! ordinary Linux machine.
//!
//! Programs see one place to play to, and none to record from. They set the volume of what they play themselves, and never that of
//! the computer. They hear about each other only within one [`Sound`], and every app has its own.
//!
//! What a program sends is untrusted. One that breaks the protocol loses its connection.
//!
//! Written from PulseAudio's `PROTOCOL`, the MIT-licensed crate `pulseaudio`, whose code is not used, and from the answers of the
//! real server, which the tests compare with ours. None of PulseAudio's code (LGPL) was read.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

extern crate alloc;

mod format;
mod resample;
mod stream;
#[cfg(test)]
mod tests;
mod wire;

use alloc::vec;
use alloc::vec::Vec;
use format::{MAX_RATE, Map, NORMAL, OURS, choose, describe, narrow};
use stream::{Buffering, Stream};
use wire::{Properties, Reader, Writer};

/// Frames a second that [`Sound::mix`] gives.
pub const RATE: u32 = 48_000;
/// The left side and the right.
pub type Frame = [i16; 2];

/// What we say that we are. Nothing after it concerns us: it is about cards, ports and shared memory.
const VERSION: u32 = 32;
/// PulseAudio 1.0, from 2011.
const OLDEST: u32 = 23;
/// The rest of the number says what kinds of shared memory a program knows.
const VERSION_BITS: u32 = 0xffff;

/// Before each message: how long it is, the stream that it is for, where in it, and how that is meant.
const HEADER: usize = 20;
/// Instead of a stream.
const COMMAND: u32 = u32::MAX;
const NOTHING: u32 = u32::MAX;
/// Programs send at most 64 KiB at once.
const MAX_MESSAGE: usize = 1 << 20;
/// What waits for a program that does not read. Then it loses its connection.
const MAX_WAITING: usize = 1 << 20;
const MAX_STREAMS: usize = 32;
/// Bytes that are read at a time.
const FRAMES_TOGETHER: usize = 4096;

/// The one place to play to.
const SINK: u32 = 0;
const SINK_NAME: &[u8] = b"toren";
const SINK_TEXT: &[u8] = b"Toren";
const DEFAULT_SINK: &[u8] = b"@DEFAULT_SINK@";
/// It knows its delay, and volumes can be told in decibels.
const SINK_FLAGS: u32 = 0x22;

const ERROR: u32 = 0;
const REPLY: u32 = 2;

/// Why something was refused, as the protocol numbers it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Refusal {
    Denied = 1,
    Command = 2,
    Invalid = 3,
    NotThere = 5,
    Broken = 7,
    Version = 17,
    TooMany = 18,
    NotSupported = 19,
    NoExtension = 21,
}

/// What changed, for programs that asked to hear of it.
#[derive(Clone, Copy)]
enum Kind {
    Stream = 2,
    Client = 5,
}

#[derive(Clone, Copy)]
enum Change {
    New = 0,
    Other = 0x10,
    Gone = 0x20,
}

/// A connection, until [`Sound::disconnect`]. No later one gets the same number.
pub type Program = u32;

struct Client {
    program: Program,
    process: u32,
    is_known: bool,
    has_ended: bool,
    input: Vec<u8>,
    output: Vec<u8>,
    properties: Properties,
    /// What it wants to hear of: a bit for each [`Kind`].
    watches: u32,
    /// Not told yet: programs hear of what they did after the answer.
    changes: Vec<(u32, u32)>,
    streams: Vec<Stream>,
    /// The next stream's number.
    channel: u32,
}

#[derive(Default)]
pub struct Sound {
    clients: Vec<Client>,
    /// How many programs and streams there have been.
    programs: u32,
    streams: u32,
    /// Frames from [`Sound::mix`] to the loudspeakers.
    delay: usize,
    sums: Vec<[i64; 2]>,
}

/// What a command answers. `Later`: the answer comes when it is done.
enum Answer {
    Now(Writer),
    Later,
}

type Result<T> = core::result::Result<T, Refusal>;

/// A request that cannot be read breaks the protocol.
fn read<T>(value: Option<T>) -> Result<T> {
    value.ok_or(Refusal::Broken)
}

impl Client {
    fn send(&mut self, channel: u32, content: &[u8]) {
        if self.output.len().saturating_add(content.len()) > MAX_WAITING {
            self.has_ended = true;
            self.output.clear();
            return;
        }
        let len = u32::try_from(content.len()).unwrap_or(u32::MAX);
        for number in [len, channel, 0, 0, 0] {
            self.output.extend_from_slice(&number.to_be_bytes());
        }
        self.output.extend_from_slice(content);
    }

    /// `request`: the number of what is answered, or [`NOTHING`].
    fn tell(&mut self, command: u32, request: u32, write: impl FnOnce(&mut Writer)) {
        let mut writer = Writer::default();
        writer.u32(command);
        writer.u32(request);
        write(&mut writer);
        self.send(COMMAND, &writer.0);
    }

    fn stream(&mut self, channel: u32) -> Result<&mut Stream> {
        let found = self.streams.iter_mut().find(|s| s.channel == channel);
        found.ok_or(Refusal::NotThere)
    }

    /// Ask for more, if one of its streams needs it.
    fn ask(&mut self) {
        let mut wanted = Vec::new();
        for stream in &mut self.streams {
            if let Some(len) = stream.ask() {
                wanted.push((stream.channel, len));
            }
        }
        for (channel, len) in wanted {
            self.tell(REQUEST, NOTHING, |to| {
                to.u32(channel);
                to.u32(len);
            });
        }
    }

    /// Sound for a stream.
    fn write(&mut self, channel: u32, offset: i64, seek: u32, data: &[u8]) {
        // It can have been deleted already.
        let Ok(stream) = self.stream(channel) else {
            return;
        };
        match stream.write(offset, seek, data) {
            Some(true) => {}
            Some(false) => self.tell(OVERFLOW, NOTHING, |to| to.u32(channel)),
            None => self.has_ended = true,
        }
        self.ask();
    }
}

const CREATE_STREAM: u32 = 3;
const DELETE_STREAM: u32 = 4;
const CREATE_RECORDING: u32 = 5;
const AUTH: u32 = 8;
const SET_NAME: u32 = 9;
const LOOK_UP_SINK: u32 = 10;
const LOOK_UP_SOURCE: u32 = 11;
const DRAIN: u32 = 12;
const STATISTICS: u32 = 13;
const LATENCY: u32 = 14;
const SERVER: u32 = 20;
const SINK_INFO: u32 = 21;
const SINKS: u32 = 22;
const SOURCE_INFO: u32 = 23;
const SOURCES: u32 = 24;
const MODULES: u32 = 26;
const CLIENT: u32 = 27;
const CLIENTS: u32 = 28;
const STREAM_INFO: u32 = 29;
const STREAMS: u32 = 30;
const RECORDINGS: u32 = 32;
const SAMPLES: u32 = 34;
const SUBSCRIBE: u32 = 35;
const SET_SINK_VOLUME: u32 = 36;
const SET_STREAM_VOLUME: u32 = 37;
const SET_SINK_MUTED: u32 = 39;
const CORK: u32 = 41;
const FLUSH: u32 = 42;
const TRIGGER: u32 = 43;
const SET_STREAM_NAME: u32 = 46;
const FILL: u32 = 60;
const REQUEST: u32 = 61;
const OVERFLOW: u32 = 62;
const UNDERFLOW: u32 = 63;
const CHANGED: u32 = 66;
const SET_STREAM_MUTED: u32 = 69;
const SET_BUFFERING: u32 = 72;
const SET_RATE: u32 = 74;
const UPDATE_STREAM: u32 = 81;
const UPDATE_CLIENT: u32 = 82;
const REMOVE_FROM_STREAM: u32 = 84;
const REMOVE_FROM_CLIENT: u32 = 85;
const STARTED: u32 = 86;
const EXTENSION: u32 = 87;
const CARDS: u32 = 89;
const LAST_COMMAND: u32 = 104;

const MEDIA_NAME: &[u8] = b"media.name";
const PROGRAM_NAME: &[u8] = b"application.name";

fn property<'a>(properties: &'a Properties, name: &[u8]) -> &'a [u8] {
    let found = properties.iter().find(|(known, _)| known == name);
    let value = found.map(|(_, value)| value.as_slice());
    let value = value.unwrap_or_default();
    value.split(|byte| *byte == 0).next().unwrap_or_default()
}

fn set_property(properties: &mut Properties, name: &[u8], value: &[u8]) {
    properties.retain(|(known, _)| known != name);
    properties.push((name.to_vec(), value.to_vec()));
}

/// `mode` 0: only the new ones. 1: those that are not there yet. 2: all of them.
fn update(properties: &mut Properties, mode: u32, new: Properties) -> Result<()> {
    if mode == 0 {
        properties.clear();
    }
    for (name, value) in new {
        match mode {
            1 if properties.iter().any(|(known, _)| *known == name) => {}
            0..=2 => set_property(properties, &name, &value),
            _ => return Err(Refusal::Invalid),
        }
    }
    // Many updates of a program do not add up.
    properties.truncate(256);
    Ok(())
}

fn remove(properties: &mut Properties, request: &mut Reader) -> Result<()> {
    while let Some(name) = read(request.text())? {
        properties.retain(|(known, _)| known != name);
    }
    Ok(())
}

fn buffering(request: &mut Reader) -> Option<Buffering> {
    Some(Buffering {
        most: request.u32()?,
        target: request.u32()?,
        start: request.u32()?,
        least: request.u32()?,
    })
}

fn put_buffering(to: &mut Writer, buffering: &Buffering) {
    to.u32(buffering.most);
    to.u32(buffering.target);
    to.u32(buffering.start);
    to.u32(buffering.least);
}

/// A sink by number or name: ours, or none.
fn check_sink(request: &mut Reader) -> Result<()> {
    let (number, name) = (read(request.u32())?, read(request.text())?);
    let is_ours = match (number, name) {
        (NOTHING, name) => name.is_none_or(|name| name == SINK_NAME || name == DEFAULT_SINK),
        (number, _) => number == SINK,
    };
    is_ours.then_some(()).ok_or(Refusal::NotThere)
}

impl Sound {
    pub fn new() -> Sound {
        Sound::default()
    }

    /// `process`: the number of its process.
    pub fn connect(&mut self, process: u32) -> Program {
        self.programs = self.programs.saturating_add(1);
        self.clients.push(Client {
            program: self.programs,
            process,
            is_known: false,
            has_ended: false,
            input: Vec::new(),
            output: Vec::new(),
            properties: Properties::new(),
            watches: 0,
            changes: Vec::new(),
            streams: Vec::new(),
            channel: 0,
        });
        self.programs
    }

    fn client(&mut self, program: Program) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.program == program)
    }

    /// What `program` sent. There can be output for every program after it.
    pub fn receive(&mut self, program: Program, data: &[u8]) {
        let Some(client) = self.client(program) else {
            return;
        };
        client.input.extend_from_slice(data);
        let mut input = core::mem::take(&mut client.input);
        let mut used = 0usize;
        while !self.has_ended(program) {
            let rest = input.get(used..).unwrap_or_default();
            let Some(header) = rest.first_chunk::<HEADER>() else {
                break;
            };
            let (words, _) = header.as_chunks();
            let mut words = words.iter().copied().map(u32::from_be_bytes);
            let mut word = || words.next().unwrap_or(0);
            let (len, channel, high, low, flags) = (word(), word(), word(), word(), word());
            let len = usize::try_from(len).unwrap_or(usize::MAX);
            if len > MAX_MESSAGE {
                self.end(program);
                break;
            }
            let end = HEADER.saturating_add(len);
            let Some(content) = rest.get(HEADER..end) else {
                break;
            };
            used = used.saturating_add(end);
            if channel == COMMAND {
                self.command(program, content);
            } else if let Some(client) = self.client(program) {
                let offset = (u64::from(high) << 32 | u64::from(low)) as i64;
                // The rest of the flags is about shared memory, which nobody was offered.
                client.write(channel, offset, flags & 0xff, content);
            }
        }
        input.drain(..used);
        if let Some(client) = self.client(program) {
            client.input = input;
        }
    }

    /// What `program` has to get. [`Sound::sent`] says how much of it went.
    pub fn output(&self, program: Program) -> &[u8] {
        let client = self.clients.iter().find(|c| c.program == program);
        client.map_or(&[], |client| &client.output)
    }

    pub fn sent(&mut self, program: Program, len: usize) {
        if let Some(client) = self.client(program) {
            client.output.drain(..len.min(client.output.len()));
        }
    }

    /// The connection has to end. What is left of the output still goes, if the program reads it.
    pub fn has_ended(&self, program: Program) -> bool {
        let client = self.clients.iter().find(|c| c.program == program);
        client.is_none_or(|client| client.has_ended)
    }

    /// Its connection is broken. [`Sound::disconnect`] has to follow.
    pub fn end(&mut self, program: Program) {
        if let Some(client) = self.client(program) {
            client.has_ended = true;
        }
    }

    pub fn disconnect(&mut self, program: Program) {
        let is_it = |client: &mut Client| client.program == program;
        let gone: Vec<Client> = self.clients.extract_if(.., is_it).collect();
        for client in gone {
            for stream in client.streams {
                self.changed(Kind::Stream, Change::Gone, stream.index);
            }
            self.changed(Kind::Client, Change::Gone, program);
        }
        self.tell_changes();
    }

    /// Whether [`Sound::mix`] has something to do. It can change with everything that a program sends.
    pub fn is_active(&self) -> bool {
        let mut streams = self.clients.iter().flat_map(|client| &client.streams);
        streams.any(Stream::is_active)
    }

    /// How long it takes until what [`Sound::mix`] gives next is heard, in frames. Programs that show a video ask for it all the
    /// time, so set it before each [`Sound::receive`].
    pub fn set_delay(&mut self, frames: usize) {
        self.delay = frames;
    }

    /// The next frames of everything that plays. There can be output for every program after it.
    pub fn mix(&mut self, sound: &mut [Frame]) {
        self.sums.clear();
        self.sums.resize(sound.len(), [0; 2]);
        for client in &mut self.clients {
            let mut all = Vec::new();
            for stream in &mut client.streams {
                let news = stream.mix(&mut self.sums, self.delay);
                all.push((stream.channel, news));
            }
            for (channel, news) in all {
                if news.has_started {
                    client.tell(STARTED, NOTHING, |to| to.u32(channel));
                }
                if let Some(at) = news.is_dry {
                    client.tell(UNDERFLOW, NOTHING, |to| {
                        to.u32(channel);
                        to.i64(at);
                    });
                }
                if let Some(request) = news.is_drained {
                    client.tell(REPLY, request, |_| {});
                }
            }
            client.ask();
        }
        for (frame, sum) in sound.iter_mut().zip(&self.sums) {
            *frame = sum.map(narrow);
        }
        self.delay = self.delay.saturating_add(sound.len());
    }

    fn changed(&mut self, kind: Kind, change: Change, index: u32) {
        let bit = 1u32.checked_shl(kind as u32).unwrap_or(0);
        for client in &mut self.clients {
            if client.watches & bit != 0 {
                client.changes.push((kind as u32 | change as u32, index));
            }
        }
    }

    fn tell_changes(&mut self) {
        for client in &mut self.clients {
            for (what, index) in core::mem::take(&mut client.changes) {
                client.tell(CHANGED, NOTHING, |to| {
                    to.u32(what);
                    to.u32(index);
                });
            }
        }
    }

    fn command(&mut self, program: Program, content: &[u8]) {
        let mut request = Reader(content);
        let (Some(command), Some(number)) = (request.u32(), request.u32()) else {
            return self.end(program);
        };
        let answer = self.answer(program, command, number, &mut request);
        let Some(client) = self.client(program) else {
            return;
        };
        match answer {
            Ok(Answer::Now(values)) => client.tell(REPLY, number, |to| to.0.extend(values.0)),
            Ok(Answer::Later) => {}
            Err(why) => {
                client.tell(ERROR, number, |to| to.u32(why as u32));
                client.has_ended |= matches!(why, Refusal::Broken | Refusal::Version);
            }
        }
        // After the answer that a new stream is there.
        client.ask();
        self.tell_changes();
    }

    fn answer(
        &mut self,
        program: Program,
        command: u32,
        number: u32,
        request: &mut Reader,
    ) -> Result<Answer> {
        let delay = self.delay;
        let client = self.client(program).ok_or(Refusal::Broken)?;
        if !client.is_known {
            if command != AUTH {
                return Err(Refusal::Broken);
            }
            let version = read(request.u32())? & VERSION_BITS;
            // Something that only the user's programs know. Only the app's are here.
            read(request.blob())?;
            if version < OLDEST {
                return Err(Refusal::Version);
            }
            client.is_known = true;
            let mut to = Writer::default();
            to.u32(VERSION);
            return Ok(Answer::Now(to));
        }
        let mut to = Writer::default();
        match command {
            SET_NAME => {
                client.properties = read(request.properties())?;
                to.u32(program);
                self.changed(Kind::Client, Change::New, program);
            }
            UPDATE_CLIENT => {
                let mode = read(request.u32())?;
                update(&mut client.properties, mode, read(request.properties())?)?;
                self.changed(Kind::Client, Change::Other, program);
            }
            REMOVE_FROM_CLIENT => {
                remove(&mut client.properties, request)?;
                self.changed(Kind::Client, Change::Other, program);
            }
            SUBSCRIBE => client.watches = read(request.u32())?,
            CREATE_STREAM => return self.create(program, request),
            DELETE_STREAM => {
                let channel = read(request.u32())?;
                let index = client.stream(channel)?.index;
                client.streams.retain(|stream| stream.channel != channel);
                self.changed(Kind::Stream, Change::Gone, index);
            }
            DRAIN => {
                let stream = client.stream(read(request.u32())?)?;
                if stream.drain(number) {
                    return Ok(Answer::Later);
                }
            }
            LATENCY => {
                let stream = client.stream(read(request.u32())?)?;
                let time = read(request.time())?;
                to.microseconds(microseconds(delay));
                to.microseconds(0);
                to.bool(stream.is_playing());
                // The same clock: the program takes the time that the answer needed for half of it on each way.
                to.time(time);
                to.time(time);
                to.i64(stream.write);
                to.i64(stream.read);
                to.u64(stream.missed);
                to.u64(stream.played);
            }
            CORK => {
                let stream = client.stream(read(request.u32())?)?;
                stream.cork(read(request.bool())?);
                let index = stream.index;
                self.changed(Kind::Stream, Change::Other, index);
            }
            FLUSH => client.stream(read(request.u32())?)?.flush(),
            TRIGGER => client.stream(read(request.u32())?)?.trigger(),
            FILL => client.stream(read(request.u32())?)?.fill(),
            SET_STREAM_NAME => {
                let stream = client.stream(read(request.u32())?)?;
                let name = [read(request.text())?.ok_or(Refusal::Invalid)?, b"\0"].concat();
                set_property(&mut stream.properties, MEDIA_NAME, &name);
                let index = stream.index;
                self.changed(Kind::Stream, Change::Other, index);
            }
            UPDATE_STREAM => {
                let stream = client.stream(read(request.u32())?)?;
                let mode = read(request.u32())?;
                update(&mut stream.properties, mode, read(request.properties())?)?;
                let index = stream.index;
                self.changed(Kind::Stream, Change::Other, index);
            }
            REMOVE_FROM_STREAM => {
                let stream = client.stream(read(request.u32())?)?;
                remove(&mut stream.properties, request)?;
                let index = stream.index;
                self.changed(Kind::Stream, Change::Other, index);
            }
            SET_BUFFERING => {
                let stream = client.stream(read(request.u32())?)?;
                let buffering = read(buffering(request))?.fit(&stream.spec);
                stream.set_buffering(buffering);
                put_buffering(&mut to, &buffering);
                to.microseconds(0);
            }
            SET_RATE => {
                let stream = client.stream(read(request.u32())?)?;
                let rate = read(request.u32())?;
                if !(1..=MAX_RATE).contains(&rate) {
                    return Err(Refusal::Invalid);
                }
                stream.set_rate(rate);
            }
            SET_STREAM_VOLUME | SET_STREAM_MUTED => {
                let index = read(request.u32())?;
                let stream = self.stream(index).ok_or(Refusal::NotThere)?;
                if command == SET_STREAM_MUTED {
                    stream.set_muted(read(request.bool())?);
                } else if !stream.set_volume(&read(request.volume())?) {
                    return Err(Refusal::Invalid);
                }
                self.changed(Kind::Stream, Change::Other, index);
            }
            // The user sets it, on the desktop.
            SET_SINK_VOLUME | SET_SINK_MUTED => return Err(Refusal::Denied),
            LOOK_UP_SINK => {
                let name = read(request.text())?;
                if name.is_some_and(|name| name != SINK_NAME && name != DEFAULT_SINK) {
                    return Err(Refusal::NotThere);
                }
                to.u32(SINK);
            }
            LOOK_UP_SOURCE | SOURCE_INFO | CREATE_RECORDING => return Err(Refusal::NotThere),
            STATISTICS => (0..5).for_each(|_| to.u32(0)),
            SERVER => {
                to.text(b"pulseaudio");
                to.text(b"10.0.0");
                to.text(b"user");
                to.text(b"toren");
                to.spec(&OURS);
                to.text(SINK_NAME);
                to.no_text();
                to.u32(0);
                to.map(&Map::usual(OURS.channels));
            }
            SINK_INFO => {
                check_sink(request)?;
                self.put_sink(&mut to);
            }
            SINKS => self.put_sink(&mut to),
            // There is nothing to record from, and nothing to change about the server.
            SOURCES | MODULES | RECORDINGS | SAMPLES | CARDS => {}
            CLIENT => {
                let index = read(request.u32())?;
                let client = self.client(index).ok_or(Refusal::NotThere)?;
                put_client(&mut to, client);
            }
            CLIENTS => self.clients.iter().for_each(|c| put_client(&mut to, c)),
            STREAM_INFO | STREAMS => {
                let one = match command {
                    STREAMS => None,
                    _ => Some(read(request.u32())?),
                };
                for client in &self.clients {
                    for stream in &client.streams {
                        if one.is_none_or(|one| one == stream.index) {
                            put_stream(&mut to, client.program, stream, delay);
                        }
                    }
                }
                if one.is_some() && to.0.is_empty() {
                    return Err(Refusal::NotThere);
                }
            }
            EXTENSION => return Err(Refusal::NoExtension),
            0..=LAST_COMMAND => return Err(Refusal::NotSupported),
            _ => return Err(Refusal::Command),
        }
        Ok(Answer::Now(to))
    }

    fn stream(&mut self, index: u32) -> Option<&mut Stream> {
        let mut streams = self.clients.iter_mut().flat_map(|c| &mut c.streams);
        streams.find(|stream| stream.index == index)
    }

    fn create(&mut self, program: Program, request: &mut Reader) -> Result<Answer> {
        let mut spec = read(request.spec())?;
        let mut map = read(request.map())?;
        let sink = check_sink(request);
        let most = read(request.u32())?;
        let is_corked = read(request.bool())?;
        let wanted = Buffering {
            most,
            target: read(request.u32())?,
            start: read(request.u32())?,
            least: read(request.u32())?,
        };
        // Streams that begin together. They do not.
        read(request.u32())?;
        let volume = read(request.volume())?;
        let mut flags = || read(request.bool());
        let _ = (flags()?, flags()?);
        let [ours_format, ours_rate, ours_channels] = [flags()?, flags()?, flags()?];
        let _ = (flags()?, flags()?);
        let is_muted = flags()?;
        flags()?;
        let properties = read(request.properties())?;
        let mut flags = || read(request.bool());
        let has_volume = flags()?;
        flags()?;
        let has_muted = flags()?;
        let _ = (flags()?, flags()?, flags()?);
        // Sound that is packed already, for a receiver on a cable.
        let is_packed = flags()?;
        let count = read(request.u8())?;
        let mut formats = Vec::new();
        for _ in 0..count {
            formats.push(read(request.format())?);
        }
        sink?;
        if is_packed {
            return Err(Refusal::NotSupported);
        }
        if count > 0 {
            let plain = formats.iter().filter(|(encoding, _)| *encoding == 1);
            let mut chosen = plain.filter_map(|(_, about)| choose(about));
            (spec, map) = chosen.next().ok_or(Refusal::NotSupported)?;
        }
        if ours_format {
            spec.format = OURS.format;
        }
        if ours_rate {
            spec.rate = OURS.rate;
        }
        if ours_channels {
            spec.channels = OURS.channels;
            map = Map::usual(spec.channels);
        }
        if spec.frame().is_none() || !map.is_for(spec.channels) {
            return Err(Refusal::Invalid);
        }
        let all: usize = self.clients.iter().map(|c| c.streams.len()).sum();
        if all >= MAX_STREAMS {
            return Err(Refusal::TooMany);
        }
        self.streams = self.streams.saturating_add(1);
        let index = self.streams;
        let client = self.client(program).ok_or(Refusal::Broken)?;
        let channel = client.channel;
        client.channel = channel.wrapping_add(1);
        let mut stream = Stream::new(index, channel, (spec, map), wanted.fit(&spec));
        stream.properties = client.properties.clone();
        update(&mut stream.properties, 2, properties)?;
        if has_volume && !stream.set_volume(&volume) {
            return Err(Refusal::Invalid);
        }
        stream.set_muted(has_muted && is_muted);
        stream.cork(is_corked);
        let mut to = Writer::default();
        to.u32(channel);
        to.u32(index);
        to.u32(stream.buffering.target);
        put_buffering(&mut to, &stream.buffering);
        to.spec(&stream.spec);
        to.map(&stream.map);
        to.u32(SINK);
        to.text(SINK_NAME);
        to.bool(false);
        to.microseconds(0);
        to.format(&describe(&stream.spec, &stream.map));
        client.streams.push(stream);
        self.changed(Kind::Stream, Change::New, index);
        Ok(Answer::Now(to))
    }

    fn put_sink(&self, to: &mut Writer) {
        let map = Map::usual(OURS.channels);
        to.u32(SINK);
        to.text(SINK_NAME);
        to.text(SINK_TEXT);
        to.spec(&OURS);
        to.map(&map);
        to.u32(NOTHING);
        to.volume(&[NORMAL; OURS.channels as usize]);
        to.bool(false);
        // Nobody can listen to what it plays.
        to.u32(NOTHING);
        to.no_text();
        to.microseconds(0);
        to.text(b"toren");
        to.u32(SINK_FLAGS);
        to.properties(&vec![(
            b"device.description".to_vec(),
            [SINK_TEXT, b"\0"].concat(),
        )]);
        to.microseconds(0);
        to.one_volume(NORMAL);
        // Running or idle.
        to.u32(if self.is_active() { 0 } else { 1 });
        to.u32(NORMAL.saturating_add(1));
        to.u32(NOTHING);
        // Plugs, and which one is used.
        to.u32(0);
        to.no_text();
        to.u8(1);
        to.format(&Properties::new());
    }
}

fn microseconds(frames: usize) -> u64 {
    OURS.microseconds((frames as u64).saturating_mul(4))
}

fn put_client(to: &mut Writer, client: &Client) {
    to.u32(client.program);
    to.text(property(&client.properties, PROGRAM_NAME));
    to.u32(NOTHING);
    to.text(b"toren");
    let mut properties = client.properties.clone();
    let process = alloc::format!("{}\0", client.process);
    set_property(
        &mut properties,
        b"application.process.id",
        process.as_bytes(),
    );
    to.properties(&properties);
}

fn put_stream(to: &mut Writer, program: Program, stream: &Stream, delay: usize) {
    to.u32(stream.index);
    to.text(property(&stream.properties, MEDIA_NAME));
    to.u32(NOTHING);
    to.u32(program);
    to.u32(SINK);
    to.spec(&stream.spec);
    to.map(&stream.map);
    to.volume(stream.volume());
    let waiting = u64::try_from(stream.write.saturating_sub(stream.read)).unwrap_or(0);
    to.microseconds(stream.spec.microseconds(waiting));
    to.microseconds(microseconds(delay));
    to.text(b"toren");
    to.text(b"toren");
    to.bool(stream.is_muted());
    to.properties(&stream.properties);
    to.bool(stream.is_corked());
    to.bool(true);
    to.bool(true);
    to.format(&describe(&stream.spec, &stream.map));
}
