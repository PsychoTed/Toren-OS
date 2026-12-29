// SPDX-License-Identifier: MIT OR Apache-2.0
//! What goes through the pipe `graphics` between `vm-host` and the graphics guest (docs/DRIVER_VM.md, "How a program's
//! drawing reaches the guest"). Each message has a [`Head`] of a fixed size. Two kinds have bytes after it: the commands of
//! [`ToGuest::Submit`] and the capset of [`FromGuest::Ready`]. All numbers are little-endian.
//!
//! The guest is untrusted. What it says decides when addresses may be used again and what a program is told, never what the guest
//! can reach.

/// Bytes that may follow a head.
pub const MORE_MAX: usize = 4096;

/// A message without what follows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub kind: u32,
    /// `vm-host` gives them out, and none twice while the guest runs. Not 0.
    pub connection: u32,
    pub number: u32,
    pub detail: u32,
    pub first: u64,
    pub second: u64,
}

impl Head {
    pub const SIZE: usize = 32;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let mut out = [0; Self::SIZE];
        let (words, longs) = out.split_at_mut(16);
        let values = [self.kind, self.connection, self.number, self.detail];
        for (bytes, value) in words.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            *bytes = value.to_le_bytes();
        }
        for (bytes, value) in longs
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip([self.first, self.second])
        {
            *bytes = value.to_le_bytes();
        }
        out
    }

    pub fn decode(bytes: &[u8; Self::SIZE]) -> Self {
        let word = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| bytes[at + i]));
        let long = |at: usize| u64::from(word(at)) | u64::from(word(at + 4)) << 32;
        Self {
            kind: word(0),
            connection: word(4),
            number: word(8),
            detail: word(12),
            first: long(16),
            second: long(24),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToGuest {
    /// Start a render process.
    Begin { connection: u32 },
    /// Kill it. Answered with [`FromGuest::Dropped`] for each of its areas and then [`FromGuest::Ended`].
    End { connection: u32 },
    /// The memory from `start` on is there.
    Area {
        connection: u32,
        number: u32,
        /// For the card, and otherwise for the renderer itself.
        card: bool,
        start: u64,
        size: u64,
    },
    /// Let go of an area. Answered with [`FromGuest::Dropped`], which can take as long as the program's other objects use it.
    Drop { connection: u32, number: u32 },
    /// `length` bytes of commands follow. Answered with [`FromGuest::Done`] when they have been carried out.
    Submit {
        connection: u32,
        timeline: u32,
        length: u32,
        fence: u64,
    },
}

impl ToGuest {
    pub fn encode(self) -> [u8; Head::SIZE] {
        let head = Head::default();
        match self {
            Self::Begin { connection } => Head {
                kind: 1,
                connection,
                ..head
            },
            Self::End { connection } => Head {
                kind: 2,
                connection,
                ..head
            },
            Self::Area {
                connection,
                number,
                card,
                start,
                size,
            } => Head {
                kind: 3,
                connection,
                number,
                detail: card.into(),
                first: start,
                second: size,
            },
            Self::Drop { connection, number } => Head {
                kind: 4,
                connection,
                number,
                ..head
            },
            Self::Submit {
                connection,
                timeline,
                length,
                fence,
            } => Head {
                kind: 5,
                connection,
                number: timeline,
                detail: length,
                first: fence,
                ..head
            },
        }
        .encode()
    }

    pub fn decode(bytes: &[u8; Head::SIZE]) -> Option<Self> {
        let Head {
            kind,
            connection,
            number,
            detail,
            first,
            second,
        } = Head::decode(bytes);
        Some(match kind {
            1 => Self::Begin { connection },
            2 => Self::End { connection },
            3 if detail <= 1 => Self::Area {
                connection,
                number,
                card: detail == 1,
                start: first,
                size: second,
            },
            4 => Self::Drop { connection, number },
            5 if detail as usize <= MORE_MAX => Self::Submit {
                connection,
                timeline: number,
                length: detail,
                fence: first,
            },
            _ => return None,
        })
    }

    /// Bytes that follow.
    pub fn more(self) -> usize {
        match self {
            Self::Submit { length, .. } => length as usize,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FromGuest {
    /// Once, before everything else. `length` bytes follow: what the renderer can do (Venus's `capset`).
    Ready {
        length: u32,
    },
    /// Nothing in the guest uses the area any more, not even the card. Its addresses may be used again.
    Dropped {
        connection: u32,
        number: u32,
    },
    /// The commands with this fence have been carried out, and all before them in the timeline.
    Done {
        connection: u32,
        timeline: u32,
        fence: u64,
    },
    /// The render process has ended by itself. [`ToGuest::End`] is still needed.
    Lost {
        connection: u32,
    },
    Ended {
        connection: u32,
    },
    /// All the memory that the guest has of its own and what it could still use, in bytes. Now and then.
    Memory {
        total: u64,
        available: u64,
    },
}

impl FromGuest {
    pub fn encode(self) -> [u8; Head::SIZE] {
        let head = Head::default();
        match self {
            Self::Ready { length } => Head {
                kind: 1,
                detail: length,
                ..head
            },
            Self::Dropped { connection, number } => Head {
                kind: 2,
                connection,
                number,
                ..head
            },
            Self::Done {
                connection,
                timeline,
                fence,
            } => Head {
                kind: 3,
                connection,
                number: timeline,
                first: fence,
                ..head
            },
            Self::Lost { connection } => Head {
                kind: 4,
                connection,
                ..head
            },
            Self::Ended { connection } => Head {
                kind: 5,
                connection,
                ..head
            },
            Self::Memory { total, available } => Head {
                kind: 6,
                first: total,
                second: available,
                ..head
            },
        }
        .encode()
    }

    pub fn decode(bytes: &[u8; Head::SIZE]) -> Option<Self> {
        let Head {
            kind,
            connection,
            number,
            detail,
            first,
            second,
        } = Head::decode(bytes);
        Some(match kind {
            1 if detail as usize <= MORE_MAX => Self::Ready { length: detail },
            2 => Self::Dropped { connection, number },
            3 => Self::Done {
                connection,
                timeline: number,
                fence: first,
            },
            4 => Self::Lost { connection },
            5 => Self::Ended { connection },
            6 => Self::Memory {
                total: first,
                available: second,
            },
            _ => return None,
        })
    }

    /// Bytes that follow.
    pub fn more(self) -> usize {
        match self {
            Self::Ready { length } => length as usize,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_pipe() {
        let connection = 0x0102_0304;
        for message in [
            ToGuest::Begin { connection },
            ToGuest::End { connection },
            ToGuest::Area {
                connection,
                number: 9,
                card: true,
                start: 5 << 32,
                size: 0x1_2345_6000,
            },
            ToGuest::Drop {
                connection,
                number: 9,
            },
            ToGuest::Submit {
                connection,
                timeline: 3,
                length: 256,
                fence: u64::MAX,
            },
        ] {
            assert_eq!(ToGuest::decode(&message.encode()), Some(message));
        }
        for message in [
            FromGuest::Ready { length: 160 },
            FromGuest::Dropped {
                connection,
                number: 9,
            },
            FromGuest::Done {
                connection,
                timeline: 63,
                fence: 1 << 40,
            },
            FromGuest::Lost { connection },
            FromGuest::Ended { connection },
            FromGuest::Memory {
                total: 5 << 30,
                available: 7,
            },
        ] {
            assert_eq!(FromGuest::decode(&message.encode()), Some(message));
        }
    }

    #[test]
    fn nonsense_is_no_message() {
        let bad = |kind, detail| {
            Head {
                kind,
                detail,
                ..Head::default()
            }
            .encode()
        };
        for bytes in [bad(0, 0), bad(6, 0), bad(3, 2), bad(5, MORE_MAX as u32 + 1)] {
            assert_eq!(ToGuest::decode(&bytes), None);
        }
        for bytes in [bad(0, 0), bad(7, 0), bad(1, MORE_MAX as u32 + 1)] {
            assert_eq!(FromGuest::decode(&bytes), None);
        }
    }
}
