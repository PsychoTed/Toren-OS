// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reads WAV and MP3 files as Toren's sound: 48000 frames a second, a signed 16-bit sample for the left and one for the
//! right (docs/SOUND.md). A file is data from anywhere, so everything in it is checked, and it is read a piece at a
//! time: a long recording takes no more memory than a short one.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod mp3;
mod resample;
#[cfg(test)]
mod tests;
mod wav;

use alloc::boxed::Box;
use alloc::vec::Vec;
use resample::Resampler;

/// One sample for the left and one for the right.
pub type Frame = [i16; 2];
/// Frames a second of what [`Track::read`] gives.
pub const RATE: u32 = 48_000;
/// What a file may have.
const RATES: core::ops::RangeInclusive<u32> = 8_000..=384_000;

/// Where the bytes of a file come from.
pub trait Source {
    fn size(&self) -> u64;
    /// Fills `buf` from `offset`, and answers how much there was.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError>;
}

/// The file could not be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// Neither a WAV nor an MP3 file.
    Kind,
    /// A WAV or MP3 file of a sort that we do not play.
    Unsupported,
    /// It says what it is, but there is nothing in it to play.
    Damaged,
    Read,
}

impl From<ReadError> for Refused {
    fn from(_: ReadError) -> Self {
        Self::Read
    }
}

/// How long a track is, in frames at [`RATE`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Length {
    pub frames: u64,
    /// Not until the whole file has been looked through can the length of some MP3 files be known.
    pub exact: bool,
}

/// What a file has, before its rate is changed: samples from -1 to 1.
trait Decoder {
    fn rate(&self) -> u32;
    /// Frames at its own rate, as in [`Length`].
    fn length(&self) -> Length;
    /// The next [`read`](Self::read) starts at this frame.
    fn seek(&mut self, frame: u64) -> Result<(), ReadError>;
    /// Adds the next frames to `out`. None: the end.
    fn read(&mut self, out: &mut Vec<[f32; 2]>) -> Result<(), ReadError>;
}

/// A file that is being played.
pub struct Track {
    decoder: Box<dyn Decoder>,
    resampler: Resampler,
    decoded: Vec<[f32; 2]>,
    position: u64,
}

impl Track {
    pub fn open(source: impl Source + 'static) -> Result<Self, Refused> {
        let mut source = source;
        let mut start = [0; 12];
        let count = source.read_at(0, &mut start)?;
        let decoder: Box<dyn Decoder> = match &start[..count] {
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E'] => {
                Box::new(wav::Wav::open(source)?)
            }
            _ => Box::new(mp3::Mp3::open(source)?),
        };
        let resampler = Resampler::new(decoder.rate());
        Ok(Self {
            decoder,
            resampler,
            decoded: Vec::new(),
            position: 0,
        })
    }

    pub fn length(&self) -> Length {
        let Length { frames, exact } = self.decoder.length();
        Length {
            frames: self.resampler.after(frames),
            exact,
        }
    }

    /// The frame that [`read`](Self::read) gives next.
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Goes to a frame, or to the end when there is no such frame.
    pub fn seek(&mut self, frame: u64) -> Result<(), ReadError> {
        // Sounds the same as if it had been played up to here.
        let first = self.resampler.start_at(frame);
        self.decoded.clear();
        self.position = frame;
        self.decoder.seek(first)
    }

    /// The next frames, as many as `out` has room for. Fewer: the track ends there.
    pub fn read(&mut self, out: &mut [Frame]) -> Result<usize, ReadError> {
        let mut done = 0;
        while done < out.len() {
            let given = self.resampler.give(&mut out[done..]);
            done += given;
            if given == 0 {
                self.decoded.clear();
                self.decoder.read(&mut self.decoded)?;
                if self.decoded.is_empty() && !self.resampler.finish() {
                    break;
                }
                self.resampler.take(&self.decoded);
            }
        }
        self.position += done as u64;
        Ok(done)
    }
}

/// A piece of a file in memory, so that many small reads are few large ones.
struct Buffered {
    bytes: Vec<u8>,
    /// Where in the file `bytes` starts, and how many of them are the file's.
    at: u64,
    filled: usize,
}

impl Buffered {
    fn new(room: usize) -> Self {
        Self {
            bytes: alloc::vec![0; room],
            at: 0,
            filled: 0,
        }
    }

    /// `count` bytes from `offset`, or fewer at the end of the file. `count` is at most the room.
    fn get(
        &mut self,
        source: &mut dyn Source,
        offset: u64,
        count: usize,
    ) -> Result<&[u8], ReadError> {
        let inside = offset
            .checked_sub(self.at)
            .and_then(|o| usize::try_from(o).ok())
            .filter(|start| start + count <= self.filled);
        let start = match inside {
            Some(start) => start,
            None => {
                self.filled = 0;
                self.at = offset;
                self.filled = source.read_at(offset, &mut self.bytes)?;
                0
            }
        };
        Ok(&self.bytes[start..self.filled.min(start + count)])
    }
}
