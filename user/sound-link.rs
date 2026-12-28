// SPDX-License-Identifier: MIT OR Apache-2.0
//! What goes through the pipe `sound` between Toren and the sound guest (ADR-0071). All numbers are little-endian.
//!
//! Toren opens the pipe and sends one [`Format`], then the sound: whole periods, as signed 16-bit samples, left and
//! right in turn. The guest answers with [`Report`]s: one when it has started and one for each period played. Toren
//! sends the `periods` of the buffer and one more, and then one for each report, so nothing piles up. Closing the pipe
//! ends the stream.

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Bytes of a sample for both channels.
pub const FRAME: usize = 2 * CHANNELS;
/// Limits of a stream. The shortest period is 1.33 ms.
pub const PERIOD_MIN: u32 = 64;
pub const PERIOD_MAX: u32 = 4096;
pub const PERIODS_MIN: u32 = 2;
pub const PERIODS_MAX: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    /// Frames between two interrupts.
    pub period: u32,
    /// Periods in the controller's buffer.
    pub periods: u32,
}

impl Format {
    pub const SIZE: usize = 12;
    const VERSION: u32 = 1;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let mut out = [0; Self::SIZE];
        for (bytes, value) in
            out.as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([Self::VERSION, self.period, self.periods])
        {
            *bytes = value.to_le_bytes();
        }
        out
    }

    pub fn decode(bytes: &[u8; Self::SIZE]) -> Option<Self> {
        let [version, period, periods] = words(bytes);
        (version == Self::VERSION
            && (PERIOD_MIN..=PERIOD_MAX).contains(&period)
            && (PERIODS_MIN..=PERIODS_MAX).contains(&periods))
        .then_some(Self { period, periods })
    }

    pub const fn period_bytes(self) -> usize {
        self.period as usize * FRAME
    }
}

/// What the guest says. It is untrusted: the numbers are for showing and for pacing, never for sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    /// The controller plays.
    Started,
    /// Another period has been played.
    Played {
        /// Frames that the controller had gone on when the guest's program ran.
        late: u32,
        /// Times so far that the controller ran out of sound because the program came too late.
        missed: u32,
        /// Periods so far that were silent because Toren's sound was not there.
        starved: u32,
    },
    /// The stream cannot go on, with Linux's error number.
    Failed(u32),
}

impl Report {
    pub const SIZE: usize = 16;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let values = match self {
            Self::Started => [1, 0, 0, 0],
            Self::Played {
                late,
                missed,
                starved,
            } => [2, late, missed, starved],
            Self::Failed(error) => [3, error, 0, 0],
        };
        let mut out = [0; Self::SIZE];
        for (bytes, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            *bytes = value.to_le_bytes();
        }
        out
    }

    pub fn decode(bytes: &[u8; Self::SIZE]) -> Option<Self> {
        match words(bytes) {
            [1, 0, 0, 0] => Some(Self::Started),
            [2, late, missed, starved] => Some(Self::Played {
                late,
                missed,
                starved,
            }),
            [3, error, 0, 0] => Some(Self::Failed(error)),
            _ => None,
        }
    }
}

fn words<const N: usize>(bytes: &[u8]) -> [u32; N] {
    let mut out = [0; N];
    for (value, bytes) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *value = u32::from_le_bytes(*bytes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_pipe() {
        let format = Format {
            period: 64,
            periods: 2,
        };
        assert_eq!(Format::decode(&format.encode()), Some(format));
        assert_eq!(format.period_bytes(), 256);
        for report in [
            Report::Started,
            Report::Played {
                late: 3,
                missed: 0x0102_0304,
                starved: 7,
            },
            Report::Failed(19),
        ] {
            assert_eq!(Report::decode(&report.encode()), Some(report));
        }
    }

    #[test]
    fn nonsense_is_refused() {
        for (at, value) in [(0, 2), (4, 63), (5, 0xff), (8, 1), (8, 9), (11, 1)] {
            let mut bytes = Format {
                period: 64,
                periods: 2,
            }
            .encode();
            bytes[at] = value;
            assert_eq!(Format::decode(&bytes), None, "{at}");
        }
        assert_eq!(Report::decode(&[0; 16]), None);
        assert_eq!(Report::decode(&[0xff; 16]), None);
    }
}
