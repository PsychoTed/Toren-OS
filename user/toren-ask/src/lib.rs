// SPDX-License-Identifier: MIT OR Apache-2.0
//! How a service asks the person something in the view behind Ctrl+Alt+Del, which no program can draw or read (ADR-0078):
//! protocol 20. The desktop has a sender on the service's endpoint. When the view opens, it asks for the [`Question`], shows it
//! with its code, and hands over what the person types. The service compares the code, and does only what the question said.
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `LOOK` | | [`Question`], or nothing: nobody asks |
//! | 2 `ALLOW` | `u32` the question's number, and what was typed | `u8` a [`Verdict`] |
//!
//! The desktop has the sentences, in its own translations. The service sends only which one, and the plain text that goes
//! into it. It may come late and go early: without it nobody asks.
#![no_std]
#![forbid(unsafe_code)]

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header, u32_at};
use libtoren::{Deadline, Endpoint, Message, OwnedHandle};

pub const PROTOCOL: u16 = 20;
pub const VERSION: u16 = 1;

const LOOK: u32 = 1;
const ALLOW: u32 = 2;

pub const CODE: usize = 4;
/// Characters of a code: no 0 or O, and no 1 or I.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// What is typed is no longer than this.
pub const TYPED_MAX: usize = 16;
/// The most lines in a question. A screen can have room for fewer.
pub const LINES_MAX: usize = 8;
/// The most bytes of text in a line.
pub const TEXT_MAX: usize = 96;
/// Room for every message.
pub const BUFFER: usize = HEADER_SIZE + 4 + 1 + CODE + 1 + LINES_MAX * (2 + TEXT_MAX);

/// What a question is about: which sentences the desktop uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Subject {
    /// Changes to a disk's partitions.
    Disk = 1,
}

/// The lines of a [`Subject::Disk`].
pub mod disk {
    /// Which disk: its model and size.
    pub const WHICH: u8 = 0;
    /// Everything on it goes. How many partitions there are.
    pub const EMPTY: u8 = 1;
    /// A partition goes, with what is in it.
    pub const DELETE: u8 = 2;
    /// What is in a partition goes, and it gets a new file system.
    pub const FORMAT: u8 = 3;
    /// A new partition in free space.
    pub const NEW: u8 = 4;
    /// The two copies of the partition table become the same again. No text.
    pub const REPAIR: u8 = 5;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Line {
    /// Which sentence, of those for the [`Subject`].
    pub what: u8,
    len: u8,
    text: [u8; TEXT_MAX],
}

impl Line {
    const NONE: Self = Self {
        what: 0,
        len: 0,
        text: [0; TEXT_MAX],
    };

    /// Text that is too long is cut. What is not a letter that shows is a question mark: the text can come from a disk.
    pub fn new(what: u8, text: &str) -> Self {
        let mut line = Self { what, ..Self::NONE };
        for letter in text.chars().map(plain) {
            let mut utf8 = [0; 4];
            let bytes = letter.encode_utf8(&mut utf8).as_bytes();
            let len = usize::from(line.len);
            let Some(room) = line.text.get_mut(len..len + bytes.len()) else {
                break;
            };
            room.copy_from_slice(bytes);
            line.len += bytes.len() as u8;
        }
        line
    }

    pub fn text(&self) -> &str {
        let text = self.text.get(..usize::from(self.len));
        text.and_then(|text| core::str::from_utf8(text).ok())
            .unwrap_or_default()
    }
}

/// Nothing that controls a screen, or changes how the text beside it reads.
fn plain(letter: char) -> char {
    let shows = letter.is_ascii_graphic() || letter == ' ' || letter.is_alphanumeric();
    if shows { letter } else { '?' }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Question {
    /// Another one for each question, so that an answer never fits the next.
    pub number: u32,
    pub subject: Subject,
    code: [u8; CODE],
    count: u8,
    lines: [Line; LINES_MAX],
}

impl Question {
    /// `random` makes the code. `None`: too many lines, and a question that leaves something out must not be asked.
    pub fn new(number: u32, subject: Subject, random: [u8; CODE], lines: &[Line]) -> Option<Self> {
        let mut all = [Line::NONE; LINES_MAX];
        all.get_mut(..lines.len())?.copy_from_slice(lines);
        Some(Self {
            number,
            subject,
            code: random.map(|byte| LETTERS[usize::from(byte) % LETTERS.len()]),
            count: lines.len() as u8,
            lines: all,
        })
    }

    pub fn code(&self) -> &str {
        core::str::from_utf8(&self.code).unwrap_or_default()
    }

    pub fn lines(&self) -> &[Line] {
        self.lines.get(..self.count.into()).unwrap_or_default()
    }

    /// Whether this is the code, in capitals or not.
    pub fn is_code(&self, typed: &[u8]) -> bool {
        typed.trim_ascii().eq_ignore_ascii_case(&self.code)
    }

    /// Into the start of `out`, as an answer.
    fn encode(&self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let mut at = HEADER_SIZE;
        let mut put = |bytes: &[u8]| -> Result<(), DecodeError> {
            let room = out.get_mut(at..at + bytes.len());
            room.ok_or(DecodeError::Length)?.copy_from_slice(bytes);
            at += bytes.len();
            Ok(())
        };
        put(&self.number.to_le_bytes())?;
        put(&[self.subject as u8])?;
        put(&self.code)?;
        put(&[self.count])?;
        for line in self.lines() {
            put(&[line.what, line.len])?;
            put(line.text().as_bytes())?;
        }
        header(out, PROTOCOL, VERSION, LOOK, 0, at - HEADER_SIZE)
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut rest = bytes;
        let mut take = |len: usize| -> Result<&[u8], DecodeError> {
            let (taken, left) = rest.split_at_checked(len).ok_or(DecodeError::Length)?;
            rest = left;
            Ok(taken)
        };
        let number = u32_at(take(4)?, 0).ok_or(DecodeError::Length)?;
        let subject = match take(1)? {
            [1] => Subject::Disk,
            _ => return Err(DecodeError::Value),
        };
        let code: [u8; CODE] = take(CODE)?.try_into().map_err(|_| DecodeError::Length)?;
        let count = take(1)?[0];
        let mut lines = [Line::NONE; LINES_MAX];
        let all = lines.get_mut(..count.into()).ok_or(DecodeError::Length)?;
        for line in all {
            let [what, len] = *take(2)? else {
                return Err(DecodeError::Length);
            };
            let text = core::str::from_utf8(take(len.into())?).map_err(|_| DecodeError::Value)?;
            *line = Line::new(what, text);
        }
        if !rest.is_empty() || !code.iter().all(|letter| LETTERS.contains(letter)) {
            return Err(DecodeError::Value);
        }
        Ok(Self {
            number,
            subject,
            code,
            count,
            lines,
        })
    }
}

/// What the service says to an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Verdict {
    /// It begins.
    Allowed = 0,
    WrongCode = 1,
    /// Nobody asks this any more.
    Gone = 2,
}

/// What the desktop sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request<'a> {
    Look,
    Allow(u32, &'a [u8]),
}

fn open(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL {
        return Err(DecodeError::Protocol);
    }
    if packet.version != VERSION || packet.flags != 0 {
        return Err(DecodeError::Version);
    }
    Ok(packet)
}

impl<'a> Request<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let packet = open(bytes)?;
        match (packet.op, packet.payload) {
            (LOOK, []) => Ok(Request::Look),
            (ALLOW, [a, b, c, d, typed @ ..]) if typed.len() <= TYPED_MAX => {
                Ok(Request::Allow(u32::from_le_bytes([*a, *b, *c, *d]), typed))
            }
            _ => Err(DecodeError::Operation),
        }
    }
}

/// The service's answer to [`Request::Look`], into the start of `out`; its length.
pub fn encode_look(question: Option<&Question>, out: &mut [u8]) -> Result<usize, DecodeError> {
    match question {
        Some(question) => question.encode(out),
        None => header(out, PROTOCOL, VERSION, LOOK, 0, 0),
    }
}

/// The service's answer to [`Request::Allow`].
pub fn encode_verdict(verdict: Verdict, out: &mut [u8]) -> Result<usize, DecodeError> {
    *out.get_mut(HEADER_SIZE).ok_or(DecodeError::Length)? = verdict as u8;
    header(out, PROTOCOL, VERSION, ALLOW, 0, 1)
}

/// `None`: nobody asks, or nobody answers.
pub fn look(service: Endpoint, deadline: Deadline) -> Option<Question> {
    let mut buffer = [0; BUFFER];
    let packet = call(service, &mut buffer, LOOK, 0, deadline)?;
    Question::decode(packet.payload).ok()
}

/// The person typed `typed` for the question with this number. `None`: nobody answers.
pub fn allow(service: Endpoint, number: u32, typed: &[u8], deadline: Deadline) -> Option<Verdict> {
    let mut buffer = [0; HEADER_SIZE + 4 + TYPED_MAX];
    let end = HEADER_SIZE + 4 + typed.len();
    buffer[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&number.to_le_bytes());
    // Longer than any code.
    let Some(room) = buffer.get_mut(HEADER_SIZE + 4..end) else {
        return Some(Verdict::WrongCode);
    };
    room.copy_from_slice(typed);
    let packet = call(service, &mut buffer, ALLOW, 4 + typed.len(), deadline)?;
    match packet.payload {
        [0] => Some(Verdict::Allowed),
        [1] => Some(Verdict::WrongCode),
        [2] => Some(Verdict::Gone),
        _ => None,
    }
}

fn call(
    service: Endpoint,
    buffer: &mut [u8],
    op: u32,
    len: usize,
    deadline: Deadline,
) -> Option<Packet<'_>> {
    let len = header(buffer, PROTOCOL, VERSION, op, 0, len).ok()?;
    let answered = {
        let mut message = Message::new(buffer).ok()?;
        message.set_len(len).ok()?;
        service.call(&mut message, deadline).ok()?;
        // Nothing is given here; what comes anyway is closed.
        for cap in message.caps() {
            drop(OwnedHandle::from_received(cap));
        }
        message.bytes().len()
    };
    let packet = open(buffer.get(..answered)?).ok()?;
    (packet.op == op).then_some(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(lines: &[Line]) -> Question {
        Question::new(7, Subject::Disk, [0, 31, 32, 255], lines).unwrap()
    }

    #[test]
    fn a_question_comes_back_as_it_was() {
        let long = "x".repeat_to::<200>();
        let lines = [
            Line::new(disk::WHICH, "Samsung SSD 980, 1000 GB"),
            Line::new(disk::DELETE, "2, 512 MB, exFAT, \"Ä\u{7}\u{202e}B\""),
            Line::new(disk::NEW, core::str::from_utf8(&long).unwrap()),
        ];
        assert_eq!(lines[1].text(), "2, 512 MB, exFAT, \"Ä??B\"");
        assert_eq!(lines[2].text().len(), TEXT_MAX);
        let question = question(&lines);
        assert_eq!(question.code(), "A9A9");
        let mut out = [0; BUFFER];
        let len = encode_look(Some(&question), &mut out).unwrap();
        let read = Question::decode(open(&out[..len]).unwrap().payload);
        assert_eq!(read, Ok(question));
        for cut in HEADER_SIZE..len {
            assert!(Question::decode(&out[HEADER_SIZE..cut]).is_err());
        }
        let len = encode_look(None, &mut out).unwrap();
        assert!(Question::decode(open(&out[..len]).unwrap().payload).is_err());
    }

    trait Repeat {
        fn repeat_to<const N: usize>(&self) -> [u8; N];
    }
    impl Repeat for str {
        fn repeat_to<const N: usize>(&self) -> [u8; N] {
            [self.as_bytes()[0]; N]
        }
    }

    #[test]
    fn the_largest_question_fits_and_a_larger_one_is_not_asked() {
        let line = Line::new(disk::DELETE, core::str::from_utf8(&[b'x'; 99]).unwrap());
        let mut out = [0; BUFFER];
        let largest = question(&[line; LINES_MAX]);
        assert_eq!(encode_look(Some(&largest), &mut out), Ok(BUFFER));
        let more = [line; LINES_MAX + 1];
        assert_eq!(Question::new(1, Subject::Disk, [0; CODE], &more), None);
    }

    #[test]
    fn only_the_code_is_the_code() {
        let question = question(&[]);
        for typed in ["A9A9", "a9a9", " a9A9 "] {
            assert!(question.is_code(typed.as_bytes()));
        }
        for typed in ["", "A9A", "A9A99", "A9 A9", "B9A9"] {
            assert!(!question.is_code(typed.as_bytes()), "{typed}");
        }
    }

    #[test]
    fn requests() {
        let mut out = [0; 64];
        out[HEADER_SIZE..HEADER_SIZE + 6].copy_from_slice(&[7, 0, 0, 0, b'A', b'B']);
        let len = header(&mut out, PROTOCOL, VERSION, ALLOW, 0, 6).unwrap();
        assert_eq!(Request::decode(&out[..len]), Ok(Request::Allow(7, b"AB")));
        let len = header(&mut out, PROTOCOL, VERSION, LOOK, 0, 0).unwrap();
        assert_eq!(Request::decode(&out[..len]), Ok(Request::Look));
        let len = header(&mut out, PROTOCOL, VERSION, ALLOW, 0, 3).unwrap();
        assert!(Request::decode(&out[..len]).is_err());
        let len = encode_verdict(Verdict::Gone, &mut out).unwrap();
        assert_eq!(open(&out[..len]).unwrap().payload, [2]);
    }
}
