// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use libtoren::{Deadline, Endpoint, Error, Message, wire::Packet};

pub const SCHEMA: u32 = 1;
const PROTOCOL: u16 = 5;
const VERSION: u16 = 1;
pub const BUFFER: usize = 32;
pub const MAX_WATCH_NS: u64 = 10_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Key {
    Language = 0,
    Theme = 1,
    LayoutLocked = 2,
    RepeatDelay = 3,
    ClockPosition = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    System,
    User,
    Desktop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Swedish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Night,
    Day,
    HighContrast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Language(Language),
    Theme(Theme),
    LayoutLocked(bool),
    RepeatDelay(u16),
    ClockPosition(Option<(u16, u16)>),
}

impl Key {
    pub const ALL: [Self; 5] = [
        Self::Language,
        Self::Theme,
        Self::LayoutLocked,
        Self::RepeatDelay,
        Self::ClockPosition,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Language => "locale.language",
            Self::Theme => "theme.selected",
            Self::LayoutLocked => "desktop.layout_locked",
            Self::RepeatDelay => "input.repeat_delay_ms",
            Self::ClockPosition => "desktop.clock_position",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.name() == name)
    }

    pub fn scope(self) -> Scope {
        match self {
            Self::Language => Scope::System,
            Self::LayoutLocked | Self::ClockPosition => Scope::Desktop,
            _ => Scope::User,
        }
    }

    pub const fn default_value(self) -> Value {
        match self {
            Self::Language => Value::Language(Language::English),
            Self::Theme => Value::Theme(Theme::Night),
            Self::LayoutLocked => Value::LayoutLocked(false),
            Self::RepeatDelay => Value::RepeatDelay(400),
            Self::ClockPosition => Value::ClockPosition(None),
        }
    }

    fn decode(number: u32) -> Option<Self> {
        Self::ALL.get(number as usize).copied()
    }

    fn value(self, raw: u32) -> Option<Value> {
        Some(match (self, raw) {
            (Self::Language, 0) => Value::Language(Language::English),
            (Self::Language, 1) => Value::Language(Language::Swedish),
            (Self::Theme, 0) => Value::Theme(Theme::Night),
            (Self::Theme, 1) => Value::Theme(Theme::Day),
            (Self::Theme, 2) => Value::Theme(Theme::HighContrast),
            (Self::LayoutLocked, 0 | 1) => Value::LayoutLocked(raw == 1),
            (Self::ClockPosition, 0) => Value::ClockPosition(None),
            (Self::ClockPosition, packed) => {
                let x = packed as u16;
                let y = (packed >> 16) as u16;
                if y == 0 {
                    return None;
                }
                Value::ClockPosition(Some((x, y - 1)))
            }
            (Self::RepeatDelay, 100..=2000) => Value::RepeatDelay(raw as u16),
            _ => return None,
        })
    }

    pub fn parse(self, text: &str) -> Option<Value> {
        let raw = match (self, text) {
            (Self::Language, "en") | (Self::Theme, "night") | (Self::LayoutLocked, "false") => 0,
            (Self::Language, "sv") | (Self::Theme, "day") | (Self::LayoutLocked, "true") => 1,
            (Self::Theme, "high-contrast") => 2,
            (Self::ClockPosition, "docked") => 0,
            (Self::ClockPosition, position) => {
                let (x, y) = position.split_once(',')?;
                let y: u16 = y.parse().ok()?;
                return if y < u16::MAX {
                    Some(Value::ClockPosition(Some((x.parse().ok()?, y))))
                } else {
                    None
                };
            }
            (Self::RepeatDelay, number) => number.parse().ok()?,
            _ => return None,
        };
        self.value(raw)
    }
}

impl Value {
    pub fn key(self) -> Key {
        match self {
            Self::Language(_) => Key::Language,
            Self::Theme(_) => Key::Theme,
            Self::LayoutLocked(_) => Key::LayoutLocked,
            Self::RepeatDelay(_) => Key::RepeatDelay,
            Self::ClockPosition(_) => Key::ClockPosition,
        }
    }

    fn raw(self) -> u32 {
        match self {
            Self::Language(language) => language as u32,
            Self::Theme(theme) => theme as u32,
            Self::LayoutLocked(locked) => u32::from(locked),
            Self::RepeatDelay(ms) => u32::from(ms),
            Self::ClockPosition(position) => position.map_or(0, |(x, y)| {
                (u32::from(y.saturating_add(1)) << 16) | u32::from(x)
            }),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Language(Language::English) => text.write_str("en"),
            Self::Language(Language::Swedish) => text.write_str("sv"),
            Self::Theme(Theme::Night) => text.write_str("night"),
            Self::Theme(Theme::Day) => text.write_str("day"),
            Self::Theme(Theme::HighContrast) => text.write_str("high-contrast"),
            Self::LayoutLocked(value) => value.fmt(text),
            Self::RepeatDelay(value) => value.fmt(text),
            Self::ClockPosition(None) => text.write_str("docked"),
            Self::ClockPosition(Some((x, y))) => write!(text, "{x},{y}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Get(Key),
    Set(Value),
    Watch { after: u64, until: u64 },
}

impl Request {
    /// The receiving endpoint determines the authority, never the request.
    pub fn authorize(self, desktop: bool) -> Result<Self, Error> {
        let allowed = match self {
            Self::Set(value) => (value.key().scope() == Scope::Desktop) == desktop,
            Self::Get(key) => !desktop || key.scope() == Scope::Desktop,
            Self::Watch { .. } => !desktop,
        };
        allowed.then_some(self).ok_or(Error::InvalidArgument)
    }

    fn op(self) -> u32 {
        match self {
            Self::Get(_) => 1,
            Self::Set(_) => 2,
            Self::Watch { .. } => 3,
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let packet = packet(bytes)?;
        match (packet.op, packet.payload) {
            (1, [a, b, c, d]) => Key::decode(u32::from_le_bytes([*a, *b, *c, *d]))
                .map(Self::Get)
                .ok_or(Error::InvalidArgument),
            (2, [key @ .., a, b, c, d]) if key.len() == 4 => {
                let key = Key::decode(u32::from_le_bytes(key.try_into().unwrap()))
                    .ok_or(Error::InvalidArgument)?;
                key.value(u32::from_le_bytes([*a, *b, *c, *d]))
                    .map(Self::Set)
                    .ok_or(Error::InvalidArgument)
            }
            (3, payload) if payload.len() == 16 => Ok(Self::Watch {
                after: u64::from_le_bytes(payload[..8].try_into().unwrap()),
                until: u64::from_le_bytes(payload[8..].try_into().unwrap()),
            }),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn write(self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        let len = match self {
            Self::Get(key) => {
                buf[16..20].copy_from_slice(&(key as u32).to_le_bytes());
                4
            }
            Self::Set(value) => {
                if matches!(value, Value::ClockPosition(Some((_, u16::MAX)))) {
                    return Err(Error::InvalidArgument);
                }
                buf[16..20].copy_from_slice(&(value.key() as u32).to_le_bytes());
                buf[20..24].copy_from_slice(&value.raw().to_le_bytes());
                8
            }
            Self::Watch { after, until } => {
                buf[16..24].copy_from_slice(&after.to_le_bytes());
                buf[24..32].copy_from_slice(&until.to_le_bytes());
                16
            }
        };
        header(buf, self.op(), len)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Status {
    Ok = 0,
    Malformed = 1,
    Storage = 2,
    Busy = 3,
    Expired = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: Status,
    pub revision: u64,
    pub value: Option<Value>,
}

impl Reply {
    pub fn write(self, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
        buf[16..20].copy_from_slice(&(self.status as u32).to_le_bytes());
        buf[20..28].copy_from_slice(&self.revision.to_le_bytes());
        let len = if let Some(value) = self.value {
            buf[28..32].copy_from_slice(&value.raw().to_le_bytes());
            16
        } else {
            12
        };
        header(buf, 4, len)
    }

    fn decode(bytes: &[u8], key: Option<Key>) -> Result<Self, Error> {
        let packet = packet(bytes)?;
        if packet.op != 4 || !matches!(packet.payload.len(), 12 | 16) {
            return Err(Error::InvalidArgument);
        }
        let p = packet.payload;
        let status = match u32::from_le_bytes(p[..4].try_into().unwrap()) {
            0 => Status::Ok,
            1 => Status::Malformed,
            2 => Status::Storage,
            3 => Status::Busy,
            4 => Status::Expired,
            _ => return Err(Error::InvalidArgument),
        };
        let value = match (key, status, p.len()) {
            (Some(key), Status::Ok, 16) => Some(
                key.value(u32::from_le_bytes(p[12..].try_into().unwrap()))
                    .ok_or(Error::InvalidArgument)?,
            ),
            (Some(_), Status::Ok, _) | (_, _, 16) => return Err(Error::InvalidArgument),
            _ => None,
        };
        Ok(Self {
            status,
            revision: u64::from_le_bytes(p[4..12].try_into().unwrap()),
            value,
        })
    }
}

fn packet(bytes: &[u8]) -> Result<Packet<'_>, Error> {
    let packet = Packet::decode(bytes).map_err(|_| Error::InvalidArgument)?;
    if packet.protocol == PROTOCOL && packet.version == VERSION && packet.flags == 0 {
        Ok(packet)
    } else {
        Err(Error::InvalidArgument)
    }
}

fn header(buf: &mut [u8; BUFFER], op: u32, len: usize) -> Result<usize, Error> {
    libtoren::wire::header(buf, PROTOCOL, VERSION, op, 0, len).map_err(|_| Error::InvalidArgument)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientError {
    Ipc(Error),
    Service(Status),
}

impl From<Error> for ClientError {
    fn from(error: Error) -> Self {
        Self::Ipc(error)
    }
}

#[derive(Clone, Copy)]
pub struct Client(pub Endpoint);

impl Client {
    pub fn get(self, key: Key, deadline: Deadline) -> Result<(Value, u64), ClientError> {
        let reply = self.call(Request::Get(key), Some(key), deadline)?;
        Ok((reply.value.ok_or(Error::InvalidArgument)?, reply.revision))
    }

    pub fn set(self, value: Value, deadline: Deadline) -> Result<u64, ClientError> {
        Ok(self.call(Request::Set(value), None, deadline)?.revision)
    }

    /// Wait for a new revision with one IPC call. The absolute deadline
    /// must be within MAX_WATCH_NS of the server's current monotonic time.
    pub fn watch(self, revision: u64, until: u64) -> Result<u64, ClientError> {
        Ok(self
            .call(
                Request::Watch {
                    after: revision,
                    until,
                },
                None,
                Deadline::At(until),
            )?
            .revision)
    }

    fn call(
        self,
        request: Request,
        key: Option<Key>,
        deadline: Deadline,
    ) -> Result<Reply, ClientError> {
        let mut bytes = [0; BUFFER];
        let len = request.write(&mut bytes)?;
        let mut message = Message::new(&mut bytes)?;
        message.set_len(len)?;
        self.0.call(&mut message, deadline)?;
        if message.caps().next().is_some() {
            for handle in message.caps() {
                let _ = handle.close();
            }
            return Err(Error::InvalidArgument.into());
        }
        let reply = Reply::decode(message.bytes(), key)?;
        if reply.status == Status::Ok {
            Ok(reply)
        } else {
            Err(ClientError::Service(reply.status))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_position_has_distinct_docked_and_floating_encodings() {
        let mut bytes = [0; BUFFER];
        for value in [
            Value::ClockPosition(None),
            Value::ClockPosition(Some((0, 0))),
            Value::ClockPosition(Some((u16::MAX, u16::MAX - 1))),
        ] {
            let request = Request::Set(value);
            let len = request.write(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert!(request.authorize(false).is_err());
        }
        assert!(
            Request::Set(Value::ClockPosition(Some((0, u16::MAX))))
                .write(&mut bytes)
                .is_err()
        );
    }

    #[test]
    fn desktop_writes_require_the_scoped_endpoint() {
        let desktop = Request::Set(Value::LayoutLocked(true));
        let general = Request::Set(Value::Theme(Theme::Day));
        assert!(desktop.authorize(false).is_err());
        assert_eq!(desktop.authorize(true), Ok(desktop));
        assert!(general.authorize(true).is_err());
        assert_eq!(general.authorize(false), Ok(general));
        assert!(Request::Get(Key::Theme).authorize(true).is_err());
        assert!(
            Request::Watch { after: 0, until: 1 }
                .authorize(true)
                .is_err()
        );
    }

    #[test]
    fn watch_carries_revision_and_absolute_deadline() {
        let mut buffer = [0; BUFFER];
        let watch = Request::Watch {
            after: 12,
            until: 300,
        };
        let len = watch.write(&mut buffer).unwrap();
        assert_eq!(Request::decode(&buffer[..len]), Ok(watch));
        assert!(Request::decode(&buffer[..len - 1]).is_err());
        let reply = Reply {
            status: Status::Ok,
            revision: 13,
            value: None,
        };
        let len = reply.write(&mut buffer).unwrap();
        assert_eq!(Reply::decode(&buffer[..len], None), Ok(reply));
    }

    #[test]
    fn typed_round_trips_and_out_of_scope_values() {
        let mut bytes = [0; BUFFER];
        for key in Key::ALL {
            let value = key.default_value();
            assert_eq!(Key::from_name(key.name()), Some(key));
            assert_eq!(key.value(value.raw()), Some(value));
            for request in [Request::Get(key), Request::Set(value)] {
                let len = request.write(&mut bytes).unwrap();
                assert_eq!(Request::decode(&bytes[..len]), Ok(request));
                assert!(Request::decode(&bytes[..len - 1]).is_err());
            }
        }
        assert!(Key::RepeatDelay.parse("99").is_none());
        assert!(Key::Theme.parse("arbitrary-file.png").is_none());
    }
}
