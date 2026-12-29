// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages as bytes: "Marshaling" and "Message Format" in the D-Bus specification.

use alloc::string::String;
use alloc::vec::Vec;

/// The longest message. The specification allows 128 MiB, which the service that has the bus could not hold.
pub const MAX_MESSAGE: usize = 4 << 20;
/// The part of the header that is always there, with the length of the fields after it.
pub const START: usize = 16;
/// Arrays, structures and variants inside each other.
const MAX_DEPTH: u32 = 64;

pub const CALL: u8 = 1;
pub const RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

/// The sender does not wait for an answer.
pub const NO_REPLY: u8 = 1;

const PATH: u8 = 1;
const INTERFACE: u8 = 2;
const MEMBER: u8 = 3;
const ERROR_NAME: u8 = 4;
const REPLY_SERIAL: u8 = 5;
const DESTINATION: u8 = 6;
const SENDER: u8 = 7;
const SIGNATURE: u8 = 8;
const UNIX_FDS: u8 = 9;

/// Reads values one after the other. `None` for what is not written as it should be.
#[derive(Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    big: bool,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], big: bool) -> Reader<'a> {
        Reader { data, at: 0, big }
    }

    pub fn align(&mut self, to: usize) -> Option<()> {
        let next = self.at.checked_next_multiple_of(to)?;
        self.data.get(self.at..next)?;
        self.at = next;
        Some(())
    }

    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let bytes = self.data.get(self.at..end)?;
        self.at = end;
        Some(bytes)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.bytes(1)?.first().copied()
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.align(4)?;
        let bytes = *self.bytes(4)?.first_chunk()?;
        Some(match self.big {
            true => u32::from_be_bytes(bytes),
            false => u32::from_le_bytes(bytes),
        })
    }

    fn text(&mut self, len: usize) -> Option<&'a str> {
        let text = self.bytes(len)?;
        let end = self.u8()?;
        (end == 0 && !text.contains(&0)).then_some(())?;
        core::str::from_utf8(text).ok()
    }

    pub fn string(&mut self) -> Option<&'a str> {
        let len = self.u32()?;
        self.text(len as usize)
    }

    pub fn signature(&mut self) -> Option<&'a str> {
        let len = self.u8()?;
        self.text(len.into())
    }

    /// The values of an array, which are aligned to `alignment`, and nothing after them.
    pub fn array(&mut self, alignment: usize) -> Option<Reader<'a>> {
        let len = self.u32()? as usize;
        self.align(alignment)?;
        let at = self.at;
        self.bytes(len)?;
        Some(Reader {
            data: self.data.get(..self.at)?,
            at,
            big: self.big,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.at >= self.data.len()
    }

    /// Go past a value of the type that `types` begins with, and take that from `types`.
    pub fn skip(&mut self, types: &mut &[u8]) -> Option<()> {
        self.skip_in(types, 0)
    }

    fn skip_in(&mut self, types: &mut &[u8], depth: u32) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let deeper = depth.saturating_add(1);
        let (kind, rest) = types.split_first()?;
        *types = rest;
        match kind {
            b'y' => self.bytes(1).map(drop),
            b'n' | b'q' | b'b' | b'i' | b'u' | b'h' | b'x' | b't' | b'd' => {
                let size = alignment(*kind);
                self.align(size)?;
                self.bytes(size).map(drop)
            }
            b's' | b'o' => self.string().map(drop),
            b'g' => self.signature().map(drop),
            b'v' => {
                let mut inner = self.signature()?.as_bytes();
                self.skip_in(&mut inner, deeper)?;
                inner.is_empty().then_some(())
            }
            b'a' => {
                let len = self.u32()?;
                let of = *types.first()?;
                skip_type(types, deeper)?;
                self.align(alignment(of))?;
                self.bytes(len as usize).map(drop)
            }
            b'(' | b'{' => {
                self.align(8)?;
                let end = if *kind == b'(' { b')' } else { b'}' };
                while *types.first()? != end {
                    self.skip_in(types, deeper)?;
                }
                *types = types.get(1..)?;
                Some(())
            }
            _ => None,
        }
    }
}

fn alignment(kind: u8) -> usize {
    match kind {
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b'h' | b's' | b'o' | b'a' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 1,
    }
}

/// Take one type from the front.
fn skip_type(types: &mut &[u8], depth: u32) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    let deeper = depth.saturating_add(1);
    let (kind, rest) = types.split_first()?;
    *types = rest;
    let end = match kind {
        b'a' => return skip_type(types, deeper),
        b'(' => b')',
        b'{' => b'}',
        _ => return b"ybnqiuxtdhsogv".contains(kind).then_some(()),
    };
    while *types.first()? != end {
        skip_type(types, deeper)?;
    }
    *types = types.get(1..)?;
    Some(())
}

/// Writes values one after the other.
#[derive(Default)]
pub struct Writer {
    pub data: Vec<u8>,
    big: bool,
}

impl Writer {
    fn new(big: bool) -> Writer {
        Writer {
            data: Vec::new(),
            big,
        }
    }

    pub fn align(&mut self, to: usize) {
        self.data.resize(self.data.len().next_multiple_of(to), 0);
    }

    pub fn u8(&mut self, value: u8) {
        self.data.push(value);
    }

    pub fn u32(&mut self, value: u32) {
        self.align(4);
        let bytes = self.number(value);
        self.data.extend(bytes);
    }

    fn number(&self, value: u32) -> [u8; 4] {
        match self.big {
            true => value.to_be_bytes(),
            false => value.to_le_bytes(),
        }
    }

    pub fn string(&mut self, text: &str) {
        self.u32(length(text.len()));
        self.data.extend(text.as_bytes());
        self.u8(0);
    }

    /// Not longer than 255 bytes.
    pub fn signature(&mut self, text: &str) {
        self.u8(length(text.len()) as u8);
        self.data.extend(text.as_bytes());
        self.u8(0);
    }

    /// An array whose values `write` writes, each with this alignment.
    pub fn array(&mut self, alignment: usize, write: impl FnOnce(&mut Writer)) {
        self.u32(0);
        let place = self.data.len();
        self.align(alignment);
        let start = self.data.len();
        write(self);
        let len = self.number(length(self.data.len().saturating_sub(start)));
        let place = place.saturating_sub(len.len())..place;
        if let Some(room) = self.data.get_mut(place) {
            room.copy_from_slice(&len);
        }
    }
}

/// Everything here is far shorter ([`MAX_MESSAGE`]).
fn length(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

/// What a message says about itself. The body is apart, and is as it came.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Header {
    pub big: bool,
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error: Option<String>,
    pub reply_to: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
    /// How many files came with it. They are not in the message, so [`Header::write`] does not say it.
    pub files: u32,
}

/// How long the message is that starts with these bytes.
pub fn message_len(start: &[u8; START]) -> Option<usize> {
    let mut reader = Reader::new(start, is_big(start[0])?);
    reader.bytes(3)?;
    (reader.u8()? == 1).then_some(())?;
    let body = reader.u32()? as usize;
    reader.u32()?;
    let fields = reader.u32()? as usize;
    let header = START.checked_add(fields)?.checked_next_multiple_of(8)?;
    header.checked_add(body).filter(|len| *len <= MAX_MESSAGE)
}

fn is_big(order: u8) -> Option<bool> {
    match order {
        b'l' => Some(false),
        b'B' => Some(true),
        _ => None,
    }
}

/// A whole message.
pub fn read(message: &[u8]) -> Option<(Header, &[u8])> {
    let big = is_big(*message.first()?)?;
    let mut reader = Reader::new(message, big);
    reader.u8()?;
    let mut header = Header {
        big,
        kind: reader.u8()?,
        flags: reader.u8()?,
        ..Header::default()
    };
    reader.u8()?;
    let body = reader.u32()? as usize;
    header.serial = reader.u32()?;
    let fields = reader.u32()? as usize;
    let end = reader.at.checked_add(fields)?;
    while reader.at < end {
        reader.align(8)?;
        let field = reader.u8()?;
        let mut kind = reader.signature()?;
        let text = match field {
            PATH => &mut header.path,
            INTERFACE => &mut header.interface,
            MEMBER => &mut header.member,
            ERROR_NAME => &mut header.error,
            DESTINATION => &mut header.destination,
            SENDER => &mut header.sender,
            REPLY_SERIAL if kind == "u" => {
                header.reply_to = Some(reader.u32()?);
                continue;
            }
            SIGNATURE if kind == "g" => {
                header.signature = reader.signature()?.into();
                continue;
            }
            UNIX_FDS if kind == "u" => {
                header.files = reader.u32()?;
                continue;
            }
            _ => {
                let mut types = kind.as_bytes();
                reader.skip(&mut types)?;
                continue;
            }
        };
        let wanted = if field == PATH { "o" } else { "s" };
        (core::mem::take(&mut kind) == wanted).then_some(())?;
        *text = Some(reader.string()?.into());
    }
    (reader.at == end && header.serial != 0).then_some(())?;
    let has = |field: &Option<String>| field.is_some();
    let is_whole = match header.kind {
        CALL => has(&header.path) && has(&header.member),
        SIGNAL => has(&header.path) && has(&header.member) && has(&header.interface),
        RETURN => header.reply_to.is_some(),
        ERROR => header.reply_to.is_some() && has(&header.error),
        // To be ignored.
        _ => header.kind != 0,
    };
    is_whole.then_some(())?;
    reader.align(8)?;
    let body = reader.bytes(body)?;
    (reader.at == message.len()).then_some((header, body))
}

impl Header {
    pub fn write(&self, body: &[u8]) -> Vec<u8> {
        let mut out = Writer::new(self.big);
        out.u8(if self.big { b'B' } else { b'l' });
        out.u8(self.kind);
        out.u8(self.flags);
        out.u8(1);
        out.u32(length(body.len()));
        out.u32(self.serial);
        out.array(8, |out| {
            let texts = [
                (PATH, &self.path),
                (INTERFACE, &self.interface),
                (MEMBER, &self.member),
                (ERROR_NAME, &self.error),
                (DESTINATION, &self.destination),
                (SENDER, &self.sender),
            ];
            for (field, text) in texts {
                if let Some(text) = text {
                    out.align(8);
                    out.u8(field);
                    out.signature(if field == PATH { "o" } else { "s" });
                    out.string(text);
                }
            }
            if let Some(serial) = self.reply_to {
                out.align(8);
                out.u8(REPLY_SERIAL);
                out.signature("u");
                out.u32(serial);
            }
            if !self.signature.is_empty() {
                out.align(8);
                out.u8(SIGNATURE);
                out.signature("g");
                out.signature(&self.signature);
            }
        });
        out.align(8);
        out.data.extend(body);
        out.data
    }

    /// The values of the body that are text, by their number: whether each is a path.
    pub fn arguments<'a>(&'a self, body: &'a [u8]) -> impl Iterator<Item = (usize, bool, &'a str)> {
        let mut reader = Reader::new(body, self.big);
        let mut types = self.signature.as_bytes();
        let mut number = 0usize;
        core::iter::from_fn(move || {
            loop {
                let kind = *types.first()?;
                let at = number;
                number = number.saturating_add(1);
                if matches!(kind, b's' | b'o') {
                    types = types.get(1..)?;
                    return Some((at, kind == b'o', reader.string()?));
                }
                reader.skip(&mut types)?;
            }
        })
    }
}
