// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]
#![forbid(unsafe_code)]

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header, u64_at};

pub const PROTOCOL: u16 = 2;
pub const VERSION: u16 = 1;
pub const MAX_ENCODED: usize = HEADER_SIZE + 7 * 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Damage {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Damage {
    fn valid(self) -> bool {
        self.width != 0
            && self.height != 0
            && self.x.checked_add(self.width).is_some()
            && self.y.checked_add(self.height).is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Key {
    Tab = 1,
    ShiftTab = 2,
    Enter = 3,
    Space = 4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Connect,
    Connected,
    Configure {
        width: u32,
        height: u32,
    },
    DrawNext,
    Hidden,
    Submit {
        frame: u64,
        buffer: u64,
        damage: Damage,
    },
    Presented {
        frame: u64,
        monotonic_ns: u64,
    },
    Discarded {
        frame: u64,
    },
    Released {
        frame: u64,
    },
    Input(Key),
    PeerLost,
    Reconnect,
    ClientBudgetAvailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Message {
    pub generation: u64,
    pub event: Event,
}

impl Message {
    /// Encode directly into the ABI IPC buffer. Version 1 has no attachments.
    pub fn write_ipc(self, message: &mut libtoren::Message<'_>) -> Result<(), DecodeError> {
        if message.caps().next().is_some() {
            return Err(DecodeError::Value);
        }
        let length = self.encode(message.buffer_mut())?;
        message.set_len(length).map_err(|_| DecodeError::Length)
    }

    pub fn read_ipc(message: &libtoren::Message<'_>) -> Result<Self, DecodeError> {
        if message.caps().next().is_some() {
            return Err(DecodeError::Value);
        }
        Self::decode(message.bytes())
    }

    pub fn encode(self, output: &mut [u8]) -> Result<usize, DecodeError> {
        let mut words = [0; 7];
        words[0] = self.generation;
        let (op, count) = match self.event {
            Event::Connect => (1, 1),
            Event::Connected => (2, 1),
            Event::Configure { width, height } if width != 0 && height != 0 => {
                words[1] = pair(width, height);
                (3, 2)
            }
            Event::DrawNext => (4, 1),
            Event::Hidden => (5, 1),
            Event::Submit {
                frame,
                buffer,
                damage,
            } if frame != 0 && buffer != 0 && damage.valid() => {
                // word 3 reserves an IPC attachment reference for the memory-object capability.
                words[1..7].copy_from_slice(&[
                    frame,
                    buffer,
                    0,
                    pair(damage.x, damage.y),
                    pair(damage.width, damage.height),
                    0,
                ]);
                (6, 7)
            }
            Event::Presented {
                frame,
                monotonic_ns,
            } if frame != 0 => {
                words[1] = frame;
                words[2] = monotonic_ns;
                (7, 3)
            }
            Event::Discarded { frame } if frame != 0 => {
                words[1] = frame;
                (8, 2)
            }
            Event::Released { frame } if frame != 0 => {
                words[1] = frame;
                (9, 2)
            }
            Event::Input(key) => {
                words[1] = key as u64;
                (10, 2)
            }
            Event::PeerLost => (11, 1),
            Event::Reconnect => (12, 1),
            Event::ClientBudgetAvailable => (13, 1),
            _ => return Err(DecodeError::Value),
        };
        let len = header(output, PROTOCOL, VERSION, op, 0, count * 8)?;
        for (out, word) in output[HEADER_SIZE..len]
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(words)
        {
            out.copy_from_slice(&word.to_le_bytes());
        }
        Ok(len)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let packet = Packet::decode(bytes)?;
        if packet.protocol != PROTOCOL {
            return Err(DecodeError::Protocol);
        }
        if packet.version != VERSION {
            return Err(DecodeError::Version);
        }
        if packet.flags != 0 {
            return Err(DecodeError::Flags);
        }
        let count = match packet.op {
            1 | 2 | 4 | 5 | 11 | 12 | 13 => 1,
            3 | 8 | 9 | 10 => 2,
            7 => 3,
            6 => 7,
            _ => return Err(DecodeError::Operation),
        };
        if packet.payload.len() != count * 8 {
            return Err(DecodeError::Length);
        }
        let word = |index: usize| u64_at(packet.payload, index * 8).ok_or(DecodeError::Length);
        let generation = word(0)?;
        let event = match packet.op {
            1 => Event::Connect,
            2 => Event::Connected,
            3 => {
                let (width, height) = split(word(1)?);
                if width == 0 || height == 0 {
                    return Err(DecodeError::Value);
                }
                Event::Configure { width, height }
            }
            4 => Event::DrawNext,
            5 => Event::Hidden,
            6 => {
                let frame = nonzero(word(1)?)?;
                let buffer = nonzero(word(2)?)?;
                let memory_object_attachment = word(3)?;
                if memory_object_attachment != 0 || word(6)? != 0 {
                    return Err(DecodeError::Value);
                }
                let (x, y) = split(word(4)?);
                let (width, height) = split(word(5)?);
                let damage = Damage {
                    x,
                    y,
                    width,
                    height,
                };
                if !damage.valid() {
                    return Err(DecodeError::Value);
                }
                Event::Submit {
                    frame,
                    buffer,
                    damage,
                }
            }
            7 => Event::Presented {
                frame: nonzero(word(1)?)?,
                monotonic_ns: word(2)?,
            },
            8 => Event::Discarded {
                frame: nonzero(word(1)?)?,
            },
            9 => Event::Released {
                frame: nonzero(word(1)?)?,
            },
            10 => Event::Input(match word(1)? {
                1 => Key::Tab,
                2 => Key::ShiftTab,
                3 => Key::Enter,
                4 => Key::Space,
                _ => return Err(DecodeError::Value),
            }),
            11 => Event::PeerLost,
            12 => Event::Reconnect,
            13 => Event::ClientBudgetAvailable,
            _ => return Err(DecodeError::Operation),
        };
        Ok(Self { generation, event })
    }
}

fn pair(lo: u32, hi: u32) -> u64 {
    u64::from(lo) | (u64::from(hi) << 32)
}
fn split(word: u64) -> (u32, u32) {
    (word as u32, (word >> 32) as u32)
}
fn nonzero(value: u64) -> Result<u64, DecodeError> {
    if value == 0 {
        Err(DecodeError::Value)
    } else {
        Ok(value)
    }
}
