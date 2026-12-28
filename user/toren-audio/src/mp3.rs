// SPDX-License-Identifier: MIT OR Apache-2.0
//! MP3 files. Such a file is a row of frames, each with a header that says how long it is, and nothing says for sure how
//! many there are or where one of them starts. So the headers are read a good way ahead of the sound: after a few
//! seconds of playing the whole file is known, and until then its length is estimated. `nanomp3-core` does the decoding,
//! and gets one frame at a time.

use crate::{Buffered, Decoder, Length, ReadError, Refused, Source};
use alloc::{boxed::Box, vec::Vec};
use nanomp3_core::{Channels, MAX_SAMPLES_PER_FRAME};

/// A frame is at most 1441 bytes, and [`CHAIN`] of them are looked at together.
const ROOM: usize = 16 * 1024;
const AHEAD_ROOM: usize = 64 * 1024;
/// Only so many frames in a row are the start of an MP3 file: the pattern of a header is found in other data too.
const CHAIN: usize = 3;
/// Where the first frame may be, after the tags.
const JUNK_MAX: u64 = 128 * 1024;
/// Bytes that are looked through, for headers, each time a frame is played: far more than are played.
const AHEAD: u64 = 64 * 1024;
/// Every so many frames their place in the file is kept.
const MARK: u64 = 16;
/// Frames that are decoded before the one that is wanted, since a frame may use up to 511 bytes of those before it, and
/// the filters remember one.
const BEFORE: u64 = 10;
/// What a decoder adds at the start (minimp3's as the others').
const DECODER_DELAY: u64 = 529;
const TAGS: usize = 16;

/// What a frame's header says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Header {
    /// 3: MPEG 1, 2: MPEG 2, 0: MPEG 2.5.
    version: u8,
    rate: u32,
    /// Bytes of the frame, with the header.
    size: usize,
    mono: bool,
}

impl Header {
    fn read(bytes: &[u8]) -> Option<Self> {
        let [a, b, c, d] = *bytes.first_chunk()?;
        let (version, layer) = (b >> 3 & 3, b >> 1 & 3);
        let (bitrate, rate) = (usize::from(c >> 4), usize::from(c >> 2 & 3));
        // Layer 3. The bitrates 0 (unknown) and 15, the rate 3 and the emphasis 2 are not used.
        if a != 0xff || b >> 5 != 7 || version == 1 || layer != 1 || rate == 3 || d & 3 == 2 {
            return None;
        }
        let high = version == 3;
        let bitrates: [u32; 14] = if high {
            [
                32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ]
        } else {
            [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
        };
        let bitrate = *bitrates.get(bitrate.checked_sub(1)?)?;
        let rate = [44_100, 48_000, 32_000][rate]
            >> match version {
                3 => 0,
                2 => 1,
                _ => 2,
            };
        let slot = if high { 144_000 } else { 72_000 };
        Some(Self {
            version,
            rate,
            size: (slot * bitrate / rate) as usize + usize::from(c >> 1 & 1),
            mono: d >> 6 == 3,
        })
    }

    /// Sound frames in it.
    fn sound(self) -> u64 {
        if self.version == 3 { 1152 } else { 576 }
    }

    /// Whether a frame with the header `other` can be in the same file.
    fn goes_with(self, other: Self) -> bool {
        self.version == other.version && self.rate == other.rate
    }
}

/// A frame's place in the file.
#[derive(Clone, Copy)]
struct Place {
    at: u64,
    size: usize,
}

impl Place {
    fn end(self) -> u64 {
        self.at + self.size as u64
    }
}

/// The first frame at `from` or after it, before `until`. `first`: what the file's first frame said.
fn find(
    source: &mut dyn Source,
    buffer: &mut Buffered,
    from: u64,
    until: u64,
    first: Option<Header>,
) -> Result<Option<(Place, Header)>, ReadError> {
    let mut at = from;
    // Right after a frame comes the next one, almost always.
    if let Some(first) = first
        && let Some(header) = Header::read(buffer.get(source, at, 4)?)
        && header.goes_with(first)
        && at + header.size as u64 <= source.size()
    {
        let size = header.size;
        return Ok(Some((Place { at, size }, header)));
    }
    while at < until {
        let bytes = buffer.get(source, at, ROOM)?;
        if bytes.len() < 4 {
            break;
        }
        // Not the last part of what was read, unless it is the end of the file.
        let whole = at + bytes.len() as u64 == source.size();
        let room = if whole {
            bytes.len()
        } else {
            bytes.len().min(ROOM / 2)
        };
        let candidates = (0..room).take_while(|&start| at + (start as u64) < until);
        for start in candidates {
            let Some(header) = Header::read(&bytes[start..]) else {
                continue;
            };
            if first.is_none_or(|f| f.goes_with(header)) && chain(&bytes[start..], header, whole) {
                let place = Place {
                    at: at + start as u64,
                    size: header.size,
                };
                return Ok(Some((place, header)));
            }
        }
        at += room as u64;
    }
    Ok(None)
}

/// Whether [`CHAIN`] frames follow on each other here, or as many as there are up to the end of the file.
fn chain(bytes: &[u8], first: Header, whole: bool) -> bool {
    let mut at = 0;
    for _ in 0..CHAIN {
        match bytes.get(at..).map(Header::read) {
            Some(Some(header)) if header.goes_with(first) => at += header.size,
            // Nothing after a frame that fits, or a tag.
            _ => {
                return whole
                    && at > 0
                    && (at == bytes.len() || is_tag(&bytes[at.min(bytes.len())..]));
            }
        }
    }
    at <= bytes.len()
}

/// What programs put after the sound.
fn is_tag(bytes: &[u8]) -> bool {
    bytes.starts_with(b"TAG") || bytes.starts_with(b"APETAGEX")
}

/// Past the tags at the start (ID3 version 2), which can hold a picture of several megabytes.
fn after_tags(source: &mut dyn Source) -> Result<u64, ReadError> {
    let mut at = 0u64;
    for _ in 0..TAGS {
        let mut head = [0; 10];
        let count = source.read_at(at, &mut head)?;
        match head {
            // The length has seven bits a byte. The flag says that the header comes again at the end.
            [b'I', b'D', b'3', _, _, flags, a, b, c, d]
                if count == head.len() && (a | b | c | d) < 0x80 =>
            {
                let length = [a, b, c, d]
                    .iter()
                    .fold(0, |sum, &byte| sum << 7 | u64::from(byte));
                at += 10 + length + if flags & 0x10 != 0 { 10 } else { 0 };
            }
            _ => break,
        }
    }
    Ok(at)
}

/// What the program that made the file wrote in its first frame, which then has no sound.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Info {
    /// Frames after this one.
    frames: Option<u64>,
    /// Silence at the start and at the end that is not the sound's own: added to fill up the frames.
    delay: u64,
    padding: u64,
}

impl Info {
    fn read(frame: &[u8], header: Header) -> Option<Self> {
        let side = match (header.version == 3, header.mono) {
            (true, false) => 32,
            (true, true) | (false, false) => 17,
            (false, true) => 9,
        };
        let info = frame.get(4 + side..)?;
        if !info.starts_with(b"Xing") && !info.starts_with(b"Info") {
            return None;
        }
        let word = |at: usize| Some(u32::from_be_bytes(*info.get(at..)?.first_chunk()?));
        let flags = word(4)?;
        let mut at = 8;
        let mut new = Self::default();
        if flags & 1 != 0 {
            new.frames = word(at).filter(|&n| n > 0).map(u64::from);
            at += 4;
        }
        // The size, a table for seeking and the quality.
        at += [(2, 4), (4, 100), (8, 4)]
            .iter()
            .filter(|(bit, _)| flags & bit != 0)
            .map(|(_, size)| size)
            .sum::<usize>();
        // The program's name, and two numbers of 12 bits.
        if let Some(tag) = info.get(at..at + 24)
            && tag[0] != 0
        {
            let both = u32::from_be_bytes([0, tag[21], tag[22], tag[23]]);
            new.delay = u64::from(both >> 12) + DECODER_DELAY;
            new.padding = u64::from(both & 0xfff).saturating_sub(DECODER_DELAY);
        }
        Some(new)
    }
}

/// What is known of where the frames are.
struct Index {
    /// The places of the frames 0, [`MARK`], 2 * [`MARK`] and so on.
    marks: Vec<Place>,
    /// Frames found so far, and where the next one is looked for.
    frames: u64,
    next: u64,
    done: bool,
    buffer: Buffered,
}

impl Index {
    /// The next frame's place, if there is one.
    fn step(&mut self, source: &mut dyn Source, first: Header) -> Result<(), ReadError> {
        let until = source.size();
        match find(source, &mut self.buffer, self.next, until, Some(first))? {
            Some((place, _)) => {
                if self.frames.is_multiple_of(MARK) {
                    self.marks.push(place);
                }
                self.frames += 1;
                self.next = place.end();
            }
            None => self.done = true,
        }
        Ok(())
    }
}

pub struct Mp3<S> {
    source: S,
    first: Header,
    info: Info,
    /// Where the frames with sound start.
    start: u64,
    index: Index,
    decoder: Box<nanomp3_core::Decoder>,
    sound: Vec<f32>,
    buffer: Buffered,
    /// Where the next frame to decode is looked for, and its number.
    at: u64,
    frame: u64,
    /// Frames of sound that are still to be thrown away.
    skip: u64,
    /// The next frame of sound to give.
    position: u64,
}

impl<S: Source> Mp3<S> {
    pub fn open(mut source: S) -> Result<Self, Refused> {
        let mut buffer = Buffered::new(ROOM);
        let from = after_tags(&mut source)?;
        let (place, first) =
            find(&mut source, &mut buffer, from, from + JUNK_MAX, None)?.ok_or(if from > 0 {
                Refused::Damaged
            } else {
                Refused::Kind
            })?;
        let info = Info::read(buffer.get(&mut source, place.at, place.size)?, first);
        let start = info.map_or(place.at, |_| place.end());
        let mut new = Self {
            source,
            first,
            info: info.unwrap_or_default(),
            start,
            index: Index {
                marks: Vec::new(),
                frames: 0,
                next: start,
                done: false,
                buffer: Buffered::new(AHEAD_ROOM),
            },
            decoder: Box::default(),
            sound: alloc::vec![0.0; MAX_SAMPLES_PER_FRAME],
            buffer,
            at: start,
            frame: 0,
            skip: 0,
            position: 0,
        };
        new.index.step(&mut new.source, first)?;
        if new.index.frames == 0 {
            return Err(Refused::Damaged);
        }
        new.seek(0)?;
        Ok(new)
    }

    /// The end of the sound, when that is known.
    fn end(&self) -> Option<u64> {
        let frames = match self.index.done {
            true => self.index.frames,
            false => self.info.frames?,
        };
        let all = frames * self.first.sound();
        Some(all.saturating_sub(self.info.delay + self.info.padding))
    }

    fn look_ahead(&mut self) -> Result<(), ReadError> {
        let until = self.index.next.saturating_add(AHEAD);
        while !self.index.done && self.index.next < until {
            self.index.step(&mut self.source, self.first)?;
        }
        Ok(())
    }
}

impl<S: Source> Decoder for Mp3<S> {
    fn rate(&self) -> u32 {
        self.first.rate
    }

    fn length(&self) -> Length {
        let frames = self.end().unwrap_or_else(|| {
            // As if the rest were like the part that has been seen.
            let seen = u128::from(self.index.next - self.start).max(1);
            let all = u128::from(self.source.size() - self.start);
            let frames = u128::from(self.index.frames) * all / seen;
            frames as u64 * self.first.sound()
        });
        Length {
            frames,
            exact: self.index.done,
        }
    }

    fn seek(&mut self, frame: u64) -> Result<(), ReadError> {
        let sound = self.first.sound();
        let wanted = frame.saturating_add(self.info.delay);
        let from = (wanted / sound).saturating_sub(BEFORE);
        while !self.index.done && self.index.frames <= from {
            self.index.step(&mut self.source, self.first)?;
        }
        let from = from.min(self.index.frames - 1);
        // There is a mark for every frame that has been found.
        let mark = self.index.marks[(from / MARK) as usize];
        (self.at, self.frame) = (mark.at, from / MARK * MARK);
        *self.decoder = nanomp3_core::Decoder::new();
        self.skip = wanted - self.frame * sound;
        self.position = frame;
        Ok(())
    }

    fn read(&mut self, out: &mut Vec<[f32; 2]>) -> Result<(), ReadError> {
        while out.is_empty() {
            self.look_ahead()?;
            let left = self
                .end()
                .map_or(u64::MAX, |end| end.saturating_sub(self.position));
            let size = self.source.size();
            let found = find(
                &mut self.source,
                &mut self.buffer,
                self.at,
                size,
                Some(self.first),
            )?;
            let Some((place, _)) = found.filter(|_| left > 0) else {
                break;
            };
            self.at = place.end();
            self.frame += 1;
            let sound = self.first.sound();
            let bytes = self.buffer.get(&mut self.source, place.at, place.size)?;
            // A frame that cannot be decoded is as long as the others, and silent. The first ones after a seek are, too.
            let decoded = self.decoder.decode(bytes, &mut self.sound).1.ok();
            let skip = self.skip.min(sound);
            self.skip -= skip;
            let wanted = (sound - skip).min(left);
            out.extend((skip..skip + wanted).map(|i| match decoded {
                Some(info) if i < info.samples_produced as u64 => {
                    let i = i as usize;
                    match info.channels {
                        Channels::Mono => [self.sound[i]; 2],
                        Channels::Stereo => [self.sound[2 * i], self.sound[2 * i + 1]],
                    }
                }
                _ => [0.0; 2],
            }));
            self.position += wanted;
        }
        Ok(())
    }
}
