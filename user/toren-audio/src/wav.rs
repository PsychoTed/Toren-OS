// SPDX-License-Identifier: MIT OR Apache-2.0
//! WAV files: samples as they are, in whole numbers of 8, 16, 24 or 32 bits or as floating point, mono or stereo.

use crate::{Buffered, Decoder, Length, RATES, ReadError, Refused, Source};
use alloc::vec::Vec;

const WHOLE: u16 = 1;
const FLOAT: u16 = 3;
/// What the samples are is said further on.
const EXTENSIBLE: u16 = 0xfffe;
/// What the rest of that name is for the kinds above.
const NAME: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
const READ_FRAMES: usize = 1024;
/// Two samples of 64 bits.
const FRAME_MAX: usize = 16;
/// Pieces of the file before the sound. More than any program writes, and an end for a file that has nothing else.
const CHUNKS: usize = 1000;

#[derive(Clone, Copy)]
enum Kind {
    U8,
    I16,
    I24,
    I32,
    F32,
    F64,
}

#[derive(Clone, Copy)]
struct Format {
    kind: Kind,
    channels: usize,
    rate: u32,
}

pub struct Wav<S> {
    source: S,
    format: Format,
    /// Where the sound starts, and how many frames it has.
    start: u64,
    frames: u64,
    next: u64,
    buffer: Buffered,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

impl Kind {
    fn bytes(self) -> usize {
        match self {
            Kind::U8 => 1,
            Kind::I16 => 2,
            Kind::I24 => 3,
            Kind::I32 | Kind::F32 => 4,
            Kind::F64 => 8,
        }
    }

    fn sample(self, bytes: &[u8]) -> f32 {
        match (self, bytes) {
            (Kind::U8, &[a]) => (f32::from(a) - 128.0) / 128.0,
            (Kind::I16, &[a, b]) => f32::from(i16::from_le_bytes([a, b])) / 32768.0,
            (Kind::I24, &[a, b, c]) => i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0,
            (Kind::I32, &[a, b, c, d]) => i32::from_le_bytes([a, b, c, d]) as f32 / 2_147_483_648.0,
            (Kind::F32, &[a, b, c, d]) => finite(f32::from_le_bytes([a, b, c, d])),
            (Kind::F64, &[a, b, c, d, e, f, g, h]) => {
                finite(f64::from_le_bytes([a, b, c, d, e, f, g, h]) as f32)
            }
            _ => 0.0,
        }
    }
}

/// One sample that is no number would silence all those around it when the rate is changed.
fn finite(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-8.0, 8.0)
    } else {
        0.0
    }
}

impl Format {
    /// The chunk `fmt `.
    fn read(bytes: &[u8]) -> Result<Self, Refused> {
        let field = |at| u16_at(bytes, at).ok_or(Refused::Damaged);
        let mut tag = field(0)?;
        let channels = usize::from(field(2)?);
        let rate = u32_at(bytes, 4).ok_or(Refused::Damaged)?;
        let (frame, bits) = (usize::from(field(12)?), field(14)?);
        if tag == EXTENSIBLE {
            tag = field(24)?;
            if bytes.get(26..40) != Some(&NAME) {
                return Err(Refused::Unsupported);
            }
        }
        let kind = match (tag, bits) {
            (WHOLE, 8) => Kind::U8,
            (WHOLE, 16) => Kind::I16,
            (WHOLE, 24) => Kind::I24,
            (WHOLE, 32) => Kind::I32,
            (FLOAT, 32) => Kind::F32,
            (FLOAT, 64) => Kind::F64,
            _ => return Err(Refused::Unsupported),
        };
        if !matches!(channels, 1 | 2) || !RATES.contains(&rate) {
            return Err(Refused::Unsupported);
        }
        if frame != kind.bytes() * channels {
            return Err(Refused::Damaged);
        }
        Ok(Self {
            kind,
            channels,
            rate,
        })
    }

    fn bytes(self) -> usize {
        self.kind.bytes() * self.channels
    }
}

impl<S: Source> Wav<S> {
    pub fn open(mut source: S) -> Result<Self, Refused> {
        let size = source.size();
        let mut format = None;
        let mut at = 12;
        for _ in 0..CHUNKS {
            let mut head = [0; 8];
            if source.read_at(at, &mut head)? < head.len() {
                break;
            }
            at += head.len() as u64;
            let length = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
            match (&head[..4], format) {
                (b"fmt ", _) => {
                    let mut bytes = [0; 40];
                    let count = (length as usize).min(bytes.len());
                    let count = source.read_at(at, &mut bytes[..count])?;
                    format = Some(Format::read(&bytes[..count])?);
                }
                (b"data", Some(format)) => {
                    // A program that was interrupted, or wrote to a pipe, did not write the right length.
                    let length = match length {
                        0 => u64::MAX,
                        length => length,
                    };
                    let frames = length.min(size.saturating_sub(at)) / format.bytes() as u64;
                    if frames == 0 {
                        break;
                    }
                    return Ok(Self {
                        source,
                        format,
                        start: at,
                        frames,
                        next: 0,
                        buffer: Buffered::new(READ_FRAMES * FRAME_MAX),
                    });
                }
                _ => {}
            }
            // A chunk of an odd length has a byte after it.
            at += length + length % 2;
        }
        Err(Refused::Damaged)
    }
}

impl<S: Source> Decoder for Wav<S> {
    fn rate(&self) -> u32 {
        self.format.rate
    }

    fn length(&self) -> Length {
        Length {
            frames: self.frames,
            exact: true,
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), ReadError> {
        self.next = frame.min(self.frames);
        Ok(())
    }

    fn read(&mut self, out: &mut Vec<[f32; 2]>) -> Result<(), ReadError> {
        let frame = self.format.bytes();
        let count = (self.frames - self.next).min(READ_FRAMES as u64) as usize;
        let at = self.start + self.next * frame as u64;
        let bytes = self.buffer.get(&mut self.source, at, count * frame)?;
        let kind = self.format.kind;
        for frame in bytes.chunks_exact(frame) {
            let (left, right) = frame.split_at(kind.bytes());
            let left = kind.sample(left);
            let right = if right.is_empty() {
                left
            } else {
                kind.sample(right)
            };
            out.push([left, right]);
        }
        self.next += (bytes.len() / frame) as u64;
        Ok(())
    }
}
