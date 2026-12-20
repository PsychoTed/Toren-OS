// SPDX-License-Identifier: MIT OR Apache-2.0
//! The compositor's private link to the `powerbox` (ADR-0037 sections 1-2,
//! step 4): protocol 7. Nothing else speaks it.
//!
//! The kernel gives the compositor the receive side (`powerbox`) and the
//! powerbox the send side (`compositor`) at session start. The powerbox
//! calls, the compositor answers:
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `NEXT` | empty | `JOB` (op 10) with one capability, or `APP_GONE` (op 11); the compositor holds the call until there is one |
//! | 2 `CHOSEN` | `u64 serial`, `u64 kind` ([`ObjectKind`]), name + the chosen object's capability | `OK` (op 20) or `FAILED` (op 21, `u64` [`Failure`]) |
//! | 3 `END` | `u64 serial`, `u64 reason` ([`PickEnd`]) | `OK` or `FAILED` |
//!
//! `JOB`: `u64 serial`, `u64 app` (the launched app's instance, the `app`
//! of every `GRANT` for it), `u64 flags` (bits 0-31 the pick op 35-38, bit
//! 32 read-write, bit 33 multiple), `u64` the three text lengths (16 bits
//! each: suggested name, filter label, extension list), then the texts; its
//! capability is a fresh window endpoint (send and grant) for the dialog,
//! which the compositor shows as trusted and modal for the app's window.
//! `APP_GONE`: `u64 app`, an app that exited: the powerbox removes its
//! grants (`REVOKE_APP`).
//!
//! A pick ends with exactly one `END`. The dialog window closing without
//! one (the user closed the app, or the compositor took the dialog away)
//! means the compositor ended the pick already; a later `CHOSEN` or `END`
//! for it answers [`Failure::Unknown`].

use crate::pick::{self, ObjectKind, PickEnd, PickKind, PickRequest, PickTexts};
use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 7;
pub const VERSION: u16 = 1;

const NEXT: u32 = 1;
const CHOSEN: u32 = 2;
const END: u32 = 3;
const JOB: u32 = 10;
const APP_GONE: u32 = 11;
const OK: u32 = 20;
const FAILED: u32 = 21;

/// The largest message in either direction (a `JOB` with the longest texts).
pub const MAX_ENCODED: usize = HEADER_SIZE
    + 32
    + pick::MAX_PICK_NAME_BYTES
    + pick::MAX_FILTER_LABEL_BYTES
    + pick::MAX_FILTER_BYTES;

/// A request from the powerbox.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request<'a> {
    Next,
    Chosen {
        serial: u64,
        kind: ObjectKind,
        name: &'a str,
    },
    End {
        serial: u64,
        reason: PickEnd,
    },
}

/// One pick for the powerbox to show.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Job<'a> {
    pub serial: u64,
    pub app: u64,
    pub request: PickRequest,
    pub texts: PickTexts<'a>,
}

/// The compositor's answer to `NEXT`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event<'a> {
    /// Comes with the dialog's window endpoint.
    Job(Job<'a>),
    AppGone(u64),
}

/// Why the compositor refused a `CHOSEN` or `END`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u64)]
pub enum Failure {
    /// No such open pick: it ended (the window closed) or never existed.
    Unknown = 1,
    /// The app's event queue is full; try again after a short wait.
    Busy = 2,
    Malformed = 3,
}

/// The compositor's answer to `CHOSEN` and `END`.
pub type Answer = Result<(), Failure>;

fn words<const N: usize>(bytes: &[u8]) -> Result<[u64; N], DecodeError> {
    let (words, rest) = bytes.as_chunks::<8>();
    if words.len() < N {
        return Err(DecodeError::Length);
    }
    let _ = rest;
    Ok(core::array::from_fn(|i| u64::from_le_bytes(words[i])))
}

fn put(output: &mut [u8], at: usize, words: &[u64]) {
    for (i, word) in words.iter().enumerate() {
        output[at + 8 * i..at + 8 * i + 8].copy_from_slice(&word.to_le_bytes());
    }
}

fn packet(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL || packet.version != VERSION || packet.flags != 0 {
        return Err(DecodeError::Value);
    }
    Ok(packet)
}

fn object_kind(word: u64) -> Result<ObjectKind, DecodeError> {
    match word {
        0 => Ok(ObjectKind::File),
        1 => Ok(ObjectKind::Folder),
        _ => Err(DecodeError::Value),
    }
}

impl<'a> Request<'a> {
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, DecodeError> {
        match *self {
            Self::Next => header(output, PROTOCOL, VERSION, NEXT, 0, 0),
            Self::Chosen { serial, kind, name } => {
                if serial == 0 || !pick::valid_name(name) {
                    return Err(DecodeError::Value);
                }
                let len = header(output, PROTOCOL, VERSION, CHOSEN, 0, 16 + name.len())?;
                put(output, HEADER_SIZE, &[serial, kind as u64]);
                output[HEADER_SIZE + 16..len].copy_from_slice(name.as_bytes());
                Ok(len)
            }
            Self::End { serial, reason } => {
                if serial == 0 {
                    return Err(DecodeError::Value);
                }
                let len = header(output, PROTOCOL, VERSION, END, 0, 16)?;
                put(output, HEADER_SIZE, &[serial, reason as u64]);
                Ok(len)
            }
        }
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let packet = packet(bytes)?;
        let p = packet.payload;
        match packet.op {
            NEXT if p.is_empty() => Ok(Self::Next),
            CHOSEN => {
                let [serial, kind] = words(p)?;
                let name = core::str::from_utf8(&p[16..]).map_err(|_| DecodeError::Value)?;
                if serial == 0 || !pick::valid_name(name) {
                    return Err(DecodeError::Value);
                }
                Ok(Self::Chosen {
                    serial,
                    kind: object_kind(kind)?,
                    name,
                })
            }
            END if p.len() == 16 => {
                let [serial, reason] = words(p)?;
                if serial == 0 {
                    return Err(DecodeError::Value);
                }
                Ok(Self::End {
                    serial,
                    reason: PickEnd::from_word(reason)?,
                })
            }
            NEXT | END => Err(DecodeError::Length),
            _ => Err(DecodeError::Value),
        }
    }

    /// Whether the request carries exactly one capability.
    pub fn takes_capability(&self) -> bool {
        matches!(self, Self::Chosen { .. })
    }
}

impl<'a> Event<'a> {
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, DecodeError> {
        match *self {
            Self::Job(job) => {
                if job.serial == 0 || !job.request.valid(&job.texts) {
                    return Err(DecodeError::Value);
                }
                let parts = [job.texts.name, job.texts.label, job.texts.filter].map(str::as_bytes);
                let total: usize = parts.iter().map(|t| t.len()).sum();
                let len = header(output, PROTOCOL, VERSION, JOB, 0, 32 + total)?;
                let flags = job.request.kind as u64
                    | u64::from(job.request.write) << 32
                    | u64::from(job.request.multiple) << 33;
                let lengths = parts
                    .iter()
                    .enumerate()
                    .fold(0u64, |acc, (i, t)| acc | (t.len() as u64) << (16 * i));
                put(output, HEADER_SIZE, &[job.serial, job.app, flags, lengths]);
                let mut at = HEADER_SIZE + 32;
                for part in parts {
                    output[at..at + part.len()].copy_from_slice(part);
                    at += part.len();
                }
                Ok(len)
            }
            Self::AppGone(app) => {
                let len = header(output, PROTOCOL, VERSION, APP_GONE, 0, 8)?;
                put(output, HEADER_SIZE, &[app]);
                Ok(len)
            }
        }
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let packet = packet(bytes)?;
        let p = packet.payload;
        match packet.op {
            JOB => {
                let [serial, app, flags, lengths] = words(p)?;
                let kind = u32::try_from(flags & 0xffff_ffff)
                    .ok()
                    .and_then(PickKind::from_op)
                    .ok_or(DecodeError::Value)?;
                if flags >> 34 != 0 || lengths >> 48 != 0 || serial == 0 {
                    return Err(DecodeError::Value);
                }
                let mut text = &p[32..];
                let mut take = |index: u32| {
                    let len = (lengths >> (16 * index)) as u16 as usize;
                    let (head, rest) = text.split_at_checked(len).ok_or(DecodeError::Length)?;
                    text = rest;
                    core::str::from_utf8(head).map_err(|_| DecodeError::Value)
                };
                let texts = PickTexts {
                    name: take(0)?,
                    label: take(1)?,
                    filter: take(2)?,
                };
                if !text.is_empty() {
                    return Err(DecodeError::Length);
                }
                let request = PickRequest {
                    kind,
                    write: flags >> 32 & 1 != 0,
                    multiple: flags >> 33 & 1 != 0,
                };
                if !request.valid(&texts) {
                    return Err(DecodeError::Value);
                }
                Ok(Self::Job(Job {
                    serial,
                    app,
                    request,
                    texts,
                }))
            }
            APP_GONE if p.len() == 8 => Ok(Self::AppGone(words::<1>(p)?[0])),
            APP_GONE => Err(DecodeError::Length),
            _ => Err(DecodeError::Value),
        }
    }

    /// Whether the event carries exactly one capability.
    pub fn takes_capability(&self) -> bool {
        matches!(self, Self::Job(_))
    }
}

pub fn encode_answer(answer: Answer, output: &mut [u8]) -> Result<usize, DecodeError> {
    match answer {
        Ok(()) => header(output, PROTOCOL, VERSION, OK, 0, 0),
        Err(failure) => {
            let len = header(output, PROTOCOL, VERSION, FAILED, 0, 8)?;
            put(output, HEADER_SIZE, &[failure as u64]);
            Ok(len)
        }
    }
}

pub fn decode_answer(bytes: &[u8]) -> Result<Answer, DecodeError> {
    let packet = packet(bytes)?;
    match (packet.op, packet.payload.len()) {
        (OK, 0) => Ok(Ok(())),
        (FAILED, 8) => Ok(Err(match words::<1>(packet.payload)?[0] {
            1 => Failure::Unknown,
            2 => Failure::Busy,
            3 => Failure::Malformed,
            _ => return Err(DecodeError::Value),
        })),
        _ => Err(DecodeError::Value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip_event(event: Event<'_>) {
        let mut out = [0; MAX_ENCODED];
        let len = event.encode(&mut out).unwrap();
        assert_eq!(Event::decode(&out[..len]).unwrap(), event);
    }

    #[test]
    fn jobs_and_app_exits_round_trip() {
        round_trip_event(Event::AppGone(7));
        round_trip_event(Event::Job(Job {
            serial: 3,
            app: 9,
            request: PickRequest::open_file(false, true),
            texts: PickTexts {
                name: "",
                label: "Text files",
                filter: "txt md",
            },
        }));
        let longest = "x".repeat(pick::MAX_PICK_NAME_BYTES);
        let label = "l".repeat(pick::MAX_FILTER_LABEL_BYTES);
        let filter = ["abcdefg"; 8].join(" ");
        round_trip_event(Event::Job(Job {
            serial: u64::MAX,
            app: 1,
            request: PickRequest::save_file(),
            texts: PickTexts {
                name: &longest,
                label: &label,
                filter: &filter,
            },
        }));
    }

    #[test]
    fn requests_round_trip_and_bad_ones_are_refused() {
        let mut out = [0; MAX_ENCODED];
        for request in [
            Request::Next,
            Request::Chosen {
                serial: 1,
                kind: ObjectKind::Folder,
                name: "Documents",
            },
            Request::End {
                serial: 4,
                reason: PickEnd::Cancelled,
            },
        ] {
            let len = request.encode(&mut out).unwrap();
            assert_eq!(Request::decode(&out[..len]).unwrap(), request);
        }
        for bad in [
            Request::Chosen {
                serial: 1,
                kind: ObjectKind::File,
                name: "a/b",
            },
            Request::Chosen {
                serial: 0,
                kind: ObjectKind::File,
                name: "a",
            },
            Request::End {
                serial: 0,
                reason: PickEnd::Done,
            },
        ] {
            assert!(bad.encode(&mut out).is_err());
        }
        // A save without the write bit is no valid job.
        let job = Event::Job(Job {
            serial: 1,
            app: 1,
            request: PickRequest {
                write: false,
                ..PickRequest::save_file()
            },
            texts: PickTexts::NONE,
        });
        assert!(job.encode(&mut out).is_err());
    }

    #[test]
    fn answers_round_trip() {
        let mut out = [0; 64];
        for answer in [Ok(()), Err(Failure::Busy), Err(Failure::Unknown)] {
            let len = encode_answer(answer, &mut out).unwrap();
            assert_eq!(decode_answer(&out[..len]), Ok(answer));
        }
    }

    #[test]
    fn decoding_garbage_never_panics() {
        let mut out = [0; MAX_ENCODED];
        let len = Event::AppGone(1).encode(&mut out).unwrap();
        for cut in 0..len {
            let _ = Event::decode(&out[..cut]);
            let _ = Request::decode(&out[..cut]);
            let _ = decode_answer(&out[..cut]);
        }
        for byte in 0..=255u8 {
            let mut copy = out;
            copy[HEADER_SIZE] = byte;
            copy[8] = byte;
            let _ = Event::decode(&copy[..len]);
            let _ = Request::decode(&copy[..len]);
        }
    }
}
