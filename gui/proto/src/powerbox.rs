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
//! | 1 `NEXT` | empty | `JOB` (op 10), `PAGE` (op 12), `ASK_HOME` (op 13) or `LIST` (op 14); the compositor holds the call until there is one |
//! | 2 `CHOSEN` | `u64 serial`, `u64 kind` ([`ObjectKind`]), name + the chosen object's capability | `OK` (op 20) or `FAILED` (op 21, `u64` [`Failure`]) |
//! | 3 `END` | `u64 serial`, `u64 reason` ([`PickEnd`]) | `OK` or `FAILED` |
//! | 5 `RIGHTS` | the id of an installed app whose page is open | `RIGHTS` (op 22), or `FAILED`: nobody knows |
//! | 6 `SET_RIGHTS` | `u64` what the user lets it do, and its id | `OK`, or `FAILED`. A choice that cannot be kept is told on the desktop, and `RIGHTS` says how it is |
//! | 7 `APP` | `u64` which one, from 0 | `APP` (op 23): an app of the list, or `FAILED`: there are no more |
//! | 4 `WAIT_GONE` | empty | `APP_GONE` (op 11); held until an app exits |
//!
//! The powerbox keeps one `NEXT` and one `WAIT_GONE` open at a time, from
//! two threads, so an exited app's grants go at once even while a dialog
//! or a Permissions page is open (version 2; version 1 answered `NEXT`
//! with `APP_GONE` too, which waited behind an open dialog).
//!
//! `JOB`: `u64 serial`, `u64 app` (the launched app's instance, the `app`
//! of every `GRANT` for it), `u64 flags` (bits 0-31 the pick op 35-38, bit
//! 32 read-write, bit 33 multiple), `u64` the text lengths (16 bits each:
//! suggested name, filter label, extension list; then 8 bits each: app ID,
//! app label), `u64` the app's manifest grant bits, then the texts. The
//! app ID (`app.conf`, ADR-0036) names the app across sessions, for the
//! grants the user kept; the label is its menu name in the user's
//! language. A pick that shows a dialog comes with one capability, a fresh
//! window endpoint (send and grant) for it, which the compositor shows as
//! trusted and modal for the app's window; `RecentFiles` shows nothing and
//! comes without one.
//! `PAGE`: `u64` the app's manifest grant bits, `u64` the two text lengths
//! (8 bits each: app ID, app label), the texts, and a window endpoint for
//! the app's Permissions page (ADR-0037 section 5), opened from its title
//! bar or from the Settings menu.
//! `ASK_HOME`: as `PAGE`, for the question whether an installed app may reach the home network (version 4). The answer comes
//! as `SET_RIGHTS`, or not at all if the user closes the window.
//! `LIST`: a window endpoint for the list of all apps and what each may do (version 5).
//! `APP`: `u64` what the app asks for and `u64` what it has of that, as `RIGHTS`, or 0 for one of Toren's own, and
//! then as `PAGE`.
//! `RIGHTS`: `u64` what the app asks for and `u64` what it has of that, with
//! [`SAID_HOME`](crate::installed::rights::SAID_HOME) ([`crate::installed::rights`]; version 3).
//! The worker for installed apps has the choice, and the compositor asks it before it opens the page.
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
pub const VERSION: u16 = 5;

const NEXT: u32 = 1;
const CHOSEN: u32 = 2;
const END: u32 = 3;
const WAIT_GONE: u32 = 4;
const GET_RIGHTS: u32 = 5;
const SET_RIGHTS: u32 = 6;
const GET_APP: u32 = 7;
const JOB: u32 = 10;
const APP_GONE: u32 = 11;
const PAGE: u32 = 12;
const ASK_HOME: u32 = 13;
const LIST: u32 = 14;

/// The longest app ID. Toren's own apps have 1-24 of `a-z`, `0-9`, `-`
/// (`app.conf`, ADR-0036), installed Linux apps (ADR-0065) a longer one, with
/// at least one dot in it and also `A-Z` and `_`.
pub const MAX_APP_ID_BYTES: usize = crate::installed::ID;
const MAX_OWN_ID_BYTES: usize = 24;
/// The longest app label the compositor sends (cut on a character boundary).
pub const MAX_APP_LABEL_BYTES: usize = 64;
const OK: u32 = 20;
const FAILED: u32 = 21;
const RIGHTS: u32 = 22;
const APP: u32 = 23;

/// The largest message in either direction (a `JOB` with the longest texts).
pub const MAX_ENCODED: usize = HEADER_SIZE
    + 40
    + pick::MAX_PICK_NAME_BYTES
    + pick::MAX_FILTER_LABEL_BYTES
    + pick::MAX_FILTER_BYTES
    + MAX_APP_ID_BYTES
    + MAX_APP_LABEL_BYTES;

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
    WaitGone,
    /// What an installed app may do.
    Rights {
        id: &'a str,
    },
    /// The user decides that.
    SetRights {
        id: &'a str,
        has: u8,
    },
    /// An app of the list.
    App {
        index: u64,
    },
}

/// Which app a job or page is about: its manifest ID, its label in the
/// user's language and the grants its manifest declares.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppInfo<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub grants: u32,
}

impl AppInfo<'_> {
    /// An installed Linux app, and not one of Toren's own.
    pub fn is_installed(&self) -> bool {
        self.id.contains('.')
    }

    fn valid_id(&self) -> bool {
        let mut id = self.id.bytes();
        if self.is_installed() {
            let fits = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
            return self.id.len() <= MAX_APP_ID_BYTES && id.all(fits);
        }
        (1..=MAX_OWN_ID_BYTES).contains(&self.id.len())
            && id.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }

    pub fn valid(&self) -> bool {
        self.valid_id()
            && (1..=MAX_APP_LABEL_BYTES).contains(&self.label.len())
            && !self.label.chars().any(char::is_control)
    }
}

/// `label` cut to [`MAX_APP_LABEL_BYTES`] on a character boundary.
pub fn app_label(label: &str) -> &str {
    let mut end = label.len().min(MAX_APP_LABEL_BYTES);
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    &label[..end]
}

/// One pick for the powerbox to show (or, for `RecentFiles`, to answer).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Job<'a> {
    pub serial: u64,
    pub app: u64,
    pub request: PickRequest,
    pub texts: PickTexts<'a>,
    pub info: AppInfo<'a>,
}

/// The compositor's answers to `NEXT` and `WAIT_GONE`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event<'a> {
    /// Comes with the dialog's window endpoint if the pick shows one.
    Job(Job<'a>),
    /// An app's Permissions page; comes with its window endpoint.
    Page(AppInfo<'a>),
    /// The question whether an installed app may reach the home network; comes
    /// with its window endpoint.
    AskHome(AppInfo<'a>),
    /// The list of all apps; comes with its window endpoint.
    List,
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

/// The id of an installed app.
fn installed_id(bytes: &[u8]) -> Result<&str, DecodeError> {
    let id = core::str::from_utf8(bytes).map_err(|_| DecodeError::Value)?;
    let info = AppInfo {
        id,
        label: "",
        grants: 0,
    };
    if !info.is_installed() || !info.valid_id() {
        return Err(DecodeError::Value);
    }
    Ok(id)
}

fn known_rights(word: u64) -> Result<u8, DecodeError> {
    let rights = u8::try_from(word).map_err(|_| DecodeError::Value)?;
    if rights & !(crate::installed::rights::ALL | crate::installed::rights::SAID_HOME) != 0 {
        return Err(DecodeError::Value);
    }
    Ok(rights)
}

/// `first`, and then the app.
fn encode_info(
    op: u32,
    first: &[u64],
    info: &AppInfo<'_>,
    output: &mut [u8],
) -> Result<usize, DecodeError> {
    let (id, label) = (info.id.as_bytes(), info.label.as_bytes());
    let before = 8 * first.len() + 16;
    let long = before + id.len() + label.len();
    let len = header(output, PROTOCOL, VERSION, op, 0, long)?;
    put(output, HEADER_SIZE, first);
    let lengths = id.len() as u64 | (label.len() as u64) << 8;
    let at = HEADER_SIZE + before;
    put(output, at - 16, &[u64::from(info.grants), lengths]);
    output[at..at + id.len()].copy_from_slice(id);
    output[at + id.len()..len].copy_from_slice(label);
    Ok(len)
}

fn decode_info(p: &[u8]) -> Result<AppInfo<'_>, DecodeError> {
    let [grants, lengths] = words(p)?;
    let grants = u32::try_from(grants).map_err(|_| DecodeError::Value)?;
    if lengths >> 16 != 0 {
        return Err(DecodeError::Value);
    }
    let (id_len, label_len) = (lengths as u8 as usize, (lengths >> 8) as u8 as usize);
    if p.len() != 16 + id_len + label_len {
        return Err(DecodeError::Length);
    }
    let text = |range: core::ops::Range<usize>| {
        core::str::from_utf8(&p[range]).map_err(|_| DecodeError::Value)
    };
    let info = AppInfo {
        id: text(16..16 + id_len)?,
        label: text(16 + id_len..p.len())?,
        grants,
    };
    if !info.valid() {
        return Err(DecodeError::Value);
    }
    Ok(info)
}

impl<'a> Request<'a> {
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, DecodeError> {
        match *self {
            Self::Next => header(output, PROTOCOL, VERSION, NEXT, 0, 0),
            Self::WaitGone => header(output, PROTOCOL, VERSION, WAIT_GONE, 0, 0),
            Self::Rights { id } => {
                let len = header(output, PROTOCOL, VERSION, GET_RIGHTS, 0, id.len())?;
                output[HEADER_SIZE..len].copy_from_slice(id.as_bytes());
                Ok(len)
            }
            Self::App { index } => {
                let len = header(output, PROTOCOL, VERSION, GET_APP, 0, 8)?;
                put(output, HEADER_SIZE, &[index]);
                Ok(len)
            }
            Self::SetRights { id, has } => {
                let len = header(output, PROTOCOL, VERSION, SET_RIGHTS, 0, 8 + id.len())?;
                put(output, HEADER_SIZE, &[has.into()]);
                output[HEADER_SIZE + 8..len].copy_from_slice(id.as_bytes());
                Ok(len)
            }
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
            WAIT_GONE if p.is_empty() => Ok(Self::WaitGone),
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
            GET_RIGHTS => installed_id(p).map(|id| Self::Rights { id }),
            SET_RIGHTS => {
                let [has] = words(p)?;
                Ok(Self::SetRights {
                    id: installed_id(&p[8..])?,
                    has: known_rights(has)?,
                })
            }
            GET_APP if p.len() == 8 => Ok(Self::App {
                index: words::<1>(p)?[0],
            }),
            NEXT | END | WAIT_GONE | GET_APP => Err(DecodeError::Length),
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
                if job.serial == 0 || !job.request.valid(&job.texts) || !job.info.valid() {
                    return Err(DecodeError::Value);
                }
                let parts = [
                    job.texts.name,
                    job.texts.label,
                    job.texts.filter,
                    job.info.id,
                    job.info.label,
                ]
                .map(str::as_bytes);
                let total: usize = parts.iter().map(|t| t.len()).sum();
                let len = header(output, PROTOCOL, VERSION, JOB, 0, 40 + total)?;
                let flags = job.request.kind as u64
                    | u64::from(job.request.write) << 32
                    | u64::from(job.request.multiple) << 33;
                let lengths = parts[..3]
                    .iter()
                    .enumerate()
                    .fold(0u64, |acc, (i, t)| acc | (t.len() as u64) << (16 * i))
                    | (parts[3].len() as u64) << 48
                    | (parts[4].len() as u64) << 56;
                put(
                    output,
                    HEADER_SIZE,
                    &[
                        job.serial,
                        job.app,
                        flags,
                        lengths,
                        u64::from(job.info.grants),
                    ],
                );
                let mut at = HEADER_SIZE + 40;
                for part in parts {
                    output[at..at + part.len()].copy_from_slice(part);
                    at += part.len();
                }
                Ok(len)
            }
            Self::Page(info) | Self::AskHome(info) => {
                let is_question = matches!(self, Self::AskHome(_));
                if !info.valid() || is_question && !info.is_installed() {
                    return Err(DecodeError::Value);
                }
                encode_info(
                    if is_question { ASK_HOME } else { PAGE },
                    &[],
                    &info,
                    output,
                )
            }
            Self::List => header(output, PROTOCOL, VERSION, LIST, 0, 0),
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
                let [serial, app, flags, lengths, grants] = words(p)?;
                let kind = u32::try_from(flags & 0xffff_ffff)
                    .ok()
                    .and_then(PickKind::from_op)
                    .ok_or(DecodeError::Value)?;
                if flags >> 34 != 0 || serial == 0 {
                    return Err(DecodeError::Value);
                }
                let grants = u32::try_from(grants).map_err(|_| DecodeError::Value)?;
                let mut text = &p[40..];
                let mut take = |len: usize| {
                    let (head, rest) = text.split_at_checked(len).ok_or(DecodeError::Length)?;
                    text = rest;
                    core::str::from_utf8(head).map_err(|_| DecodeError::Value)
                };
                let texts = PickTexts {
                    name: take(lengths as u16 as usize)?,
                    label: take((lengths >> 16) as u16 as usize)?,
                    filter: take((lengths >> 32) as u16 as usize)?,
                };
                let info = AppInfo {
                    id: take((lengths >> 48) as u8 as usize)?,
                    label: take((lengths >> 56) as u8 as usize)?,
                    grants,
                };
                if !text.is_empty() {
                    return Err(DecodeError::Length);
                }
                let request = PickRequest {
                    kind,
                    write: flags >> 32 & 1 != 0,
                    multiple: flags >> 33 & 1 != 0,
                };
                if !request.valid(&texts) || !info.valid() {
                    return Err(DecodeError::Value);
                }
                Ok(Self::Job(Job {
                    serial,
                    app,
                    request,
                    texts,
                    info,
                }))
            }
            PAGE | ASK_HOME => {
                let info = decode_info(p)?;
                match packet.op {
                    PAGE => Ok(Self::Page(info)),
                    _ if info.is_installed() => Ok(Self::AskHome(info)),
                    _ => Err(DecodeError::Value),
                }
            }
            LIST if p.is_empty() => Ok(Self::List),
            APP_GONE if p.len() == 8 => Ok(Self::AppGone(words::<1>(p)?[0])),
            LIST | APP_GONE => Err(DecodeError::Length),
            _ => Err(DecodeError::Value),
        }
    }

    /// Whether the event carries exactly one capability: a window
    /// endpoint for a dialog or a page.
    pub fn takes_capability(&self) -> bool {
        match self {
            Self::Job(job) => job.request.kind.shows_dialog(),
            Self::Page(_) | Self::AskHome(_) | Self::List => true,
            Self::AppGone(_) => false,
        }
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

/// The answer to `RIGHTS`: what the app asks for, and what it has of that.
pub fn encode_rights([asks, has]: [u8; 2], output: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(output, PROTOCOL, VERSION, RIGHTS, 0, 16)?;
    put(output, HEADER_SIZE, &[asks.into(), has.into()]);
    Ok(len)
}

/// `None`: nobody knows.
pub fn decode_rights(bytes: &[u8]) -> Result<Option<[u8; 2]>, DecodeError> {
    let packet = packet(bytes)?;
    if packet.op != RIGHTS {
        return decode_answer(bytes).map(|_| None);
    }
    if packet.payload.len() != 16 {
        return Err(DecodeError::Length);
    }
    own_rights(words(packet.payload)?).map(Some)
}

fn own_rights(words: [u64; 2]) -> Result<[u8; 2], DecodeError> {
    let [asks, has] = words.map(known_rights);
    let (asks, has) = (asks?, has?);
    let said = crate::installed::rights::SAID_HOME;
    if asks & said != 0 || has & !(asks | said) != 0 {
        return Err(DecodeError::Value);
    }
    Ok([asks, has])
}

/// The answer to `APP`. `rights`: what it asks for and what it has of that, which for one of Toren's own is 0.
pub fn encode_app(
    info: &AppInfo<'_>,
    rights: [u8; 2],
    output: &mut [u8],
) -> Result<usize, DecodeError> {
    if !info.valid() {
        return Err(DecodeError::Value);
    }
    encode_info(APP, &rights.map(u64::from), info, output)
}

/// `None`: there are no more.
pub fn decode_app(bytes: &[u8]) -> Result<Option<(AppInfo<'_>, [u8; 2])>, DecodeError> {
    let packet = packet(bytes)?;
    if packet.op != APP {
        return decode_answer(bytes).map(|_| None);
    }
    let rights = own_rights(words(packet.payload)?)?;
    let info = decode_info(&packet.payload[16..])?;
    if !info.is_installed() && rights != [0; 2] {
        return Err(DecodeError::Value);
    }
    Ok(Some((info, rights)))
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

    const NOTES: AppInfo<'static> = AppInfo {
        id: "notepad",
        label: "Anteckningar",
        grants: 0b1100,
    };

    #[test]
    fn jobs_pages_and_app_exits_round_trip() {
        round_trip_event(Event::AppGone(7));
        round_trip_event(Event::Page(NOTES));
        round_trip_event(Event::Job(Job {
            serial: 3,
            app: 9,
            request: PickRequest::open_file(false, true),
            texts: PickTexts {
                name: "",
                label: "Text files",
                filter: "txt md",
            },
            info: NOTES,
        }));
        round_trip_event(Event::Job(Job {
            serial: 4,
            app: 9,
            request: PickRequest::recent_files(),
            texts: PickTexts::NONE,
            info: NOTES,
        }));
        round_trip_event(Event::Job(Job {
            serial: 5,
            app: 9,
            request: PickRequest::app_data(),
            texts: PickTexts::NONE,
            info: NOTES,
        }));
        let longest = "x".repeat(pick::MAX_PICK_NAME_BYTES);
        let label = "l".repeat(pick::MAX_FILTER_LABEL_BYTES);
        let filter = ["abcdefg"; 8].join(" ");
        let id = [".", &"a".repeat(MAX_APP_ID_BYTES - 1)].concat();
        let app_label = "\u{e5}".repeat(MAX_APP_LABEL_BYTES / 2);
        let longest_job = Event::Job(Job {
            serial: u64::MAX,
            app: 1,
            request: PickRequest::save_file(),
            texts: PickTexts {
                name: &longest,
                label: &label,
                filter: &filter,
            },
            info: AppInfo {
                id: &id,
                label: &app_label,
                grants: u32::MAX,
            },
        });
        round_trip_event(longest_job);
        let mut out = [0; MAX_ENCODED];
        // Every text at its longest fits (the filter here is one byte short).
        assert_eq!(longest_job.encode(&mut out), Ok(MAX_ENCODED - 1));
        // Only a dialog brings a window.
        assert!(!Event::AppGone(1).takes_capability());
        assert!(Event::Page(NOTES).takes_capability());
    }

    #[test]
    fn app_ids_and_labels_are_checked() {
        let mut out = [0; MAX_ENCODED];
        for bad in [
            AppInfo { id: "", ..NOTES },
            AppInfo {
                id: "Notes",
                ..NOTES
            },
            AppInfo { id: "a/b", ..NOTES },
            AppInfo {
                id: "abcdefghijklmnopqrstuvwxy",
                ..NOTES
            },
            AppInfo {
                id: "org.kde/a",
                ..NOTES
            },
            AppInfo { label: "", ..NOTES },
            AppInfo {
                label: "a\nb",
                ..NOTES
            },
        ] {
            assert!(Event::Page(bad).encode(&mut out).is_err(), "{bad:?}");
        }
        assert!(!NOTES.is_installed());
        let mines = AppInfo {
            id: "io.github.Some-one.Mines_2",
            ..NOTES
        };
        assert!(mines.is_installed() && Event::Page(mines).encode(&mut out).is_ok());
        let len = Event::AskHome(mines).encode(&mut out).unwrap();
        assert_eq!(Event::decode(&out[..len]), Ok(Event::AskHome(mines)));
        // Toren's own apps are not asked about.
        assert!(Event::AskHome(NOTES).encode(&mut out).is_err());
        assert_eq!(app_label("abc"), "abc");
        let long = "\u{e5}".repeat(40);
        assert_eq!(app_label(&long).len(), 64);
        let odd = ["a", &long].concat();
        assert_eq!(app_label(&odd).len(), 63);
    }

    #[test]
    fn requests_round_trip_and_bad_ones_are_refused() {
        let mut out = [0; MAX_ENCODED];
        for request in [
            Request::Next,
            Request::WaitGone,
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
            info: NOTES,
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
    fn rights_there_and_back() {
        let mut out = [0; MAX_ENCODED];
        let id = "org.mozilla.firefox";
        for request in [Request::Rights { id }, Request::SetRights { id, has: 5 }] {
            let len = request.encode(&mut out).unwrap();
            assert_eq!(Request::decode(&out[..len]), Ok(request));
            assert!(!request.takes_capability());
        }
        // One of Toren's own, nothing, and a path.
        for id in ["notepad", "", "a.b/c"] {
            for request in [Request::Rights { id }, Request::SetRights { id, has: 0 }] {
                let len = request.encode(&mut out).unwrap();
                assert_eq!(Request::decode(&out[..len]), Err(DecodeError::Value));
            }
        }
        let len = Request::SetRights { id, has: 16 }.encode(&mut out).unwrap();
        assert_eq!(Request::decode(&out[..len]), Err(DecodeError::Value));
        let len = encode_rights([5, 12], &mut out).unwrap();
        assert_eq!(decode_rights(&out[..len]), Ok(Some([5, 12])));
        let len = encode_rights([5, 2], &mut out).unwrap();
        assert_eq!(decode_rights(&out[..len]), Err(DecodeError::Value));
        let len = encode_answer(Err(Failure::Unknown), &mut out).unwrap();
        assert_eq!(decode_rights(&out[..len]), Ok(None));
    }

    #[test]
    fn the_list_there_and_back() {
        let mut out = [0; MAX_ENCODED];
        round_trip_event(Event::List);
        assert!(Event::List.takes_capability());
        let request = Request::App { index: 300 };
        let len = request.encode(&mut out).unwrap();
        assert_eq!(Request::decode(&out[..len]), Ok(request));
        let id = [".", &"a".repeat(MAX_APP_ID_BYTES - 1)].concat();
        let label = "l".repeat(MAX_APP_LABEL_BYTES);
        let longest = AppInfo {
            id: &id,
            label: &label,
            grants: 0,
        };
        for (info, rights) in [(NOTES, [0, 0]), (longest, [7, 15])] {
            let len = encode_app(&info, rights, &mut out).unwrap();
            assert_eq!(decode_app(&out[..len]), Ok(Some((info, rights))));
            for cut in 0..len {
                assert!(decode_app(&out[..cut]).is_err());
            }
        }
        // It has something that it does not ask for, and one of Toren's own has none of these.
        for (info, rights) in [(longest, [1, 2]), (NOTES, [1, 1])] {
            let len = encode_app(&info, rights, &mut out).unwrap();
            assert_eq!(decode_app(&out[..len]), Err(DecodeError::Value));
        }
        let len = encode_answer(Err(Failure::Unknown), &mut out).unwrap();
        assert_eq!(decode_app(&out[..len]), Ok(None));
    }

    #[test]
    fn decoding_garbage_never_panics() {
        let mut out = [0; MAX_ENCODED];
        let len = Event::Page(NOTES).encode(&mut out).unwrap();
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
