// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a program's sound is written as, and how it becomes two sides.

use crate::RATE;
use crate::wire::Properties;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A sample of each side. The loudest is 1 << [`ONE_BITS`], and there is room above it.
pub type Wide = [i32; 2];
const ONE_BITS: u32 = 23;
const LOUDEST: i64 = (1 << 26) - 1;

pub const MAX_RATE: u32 = 768_000;
pub const MAX_CHANNELS: u8 = 32;

/// How a sample is written, as the protocol numbers it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Format(pub u8);

const U8: u8 = 0;
const S16: u8 = 3;
const S16_BIG: u8 = 4;
const F32: u8 = 5;
const F32_BIG: u8 = 6;
const S32: u8 = 7;
const S32_BIG: u8 = 8;
const S24: u8 = 9;
const S24_BIG: u8 = 10;
const S24_IN_32: u8 = 11;
const S24_IN_32_BIG: u8 = 12;

const FORMATS: [(u8, &str); 11] = [
    (U8, "u8"),
    (S16, "s16le"),
    (S16_BIG, "s16be"),
    (F32, "float32le"),
    (F32_BIG, "float32be"),
    (S32, "s32le"),
    (S32_BIG, "s32be"),
    (S24, "s24le"),
    (S24_BIG, "s24be"),
    (S24_IN_32, "s24-32le"),
    (S24_IN_32_BIG, "s24-32be"),
];

impl Format {
    /// Bytes in a sample. `None`: we cannot read it.
    pub fn size(self) -> Option<usize> {
        match self.0 {
            U8 => Some(1),
            S16 | S16_BIG => Some(2),
            S24 | S24_BIG => Some(3),
            F32 | F32_BIG | S32 | S32_BIG | S24_IN_32 | S24_IN_32_BIG => Some(4),
            _ => None,
        }
    }

    /// Every byte of a sample that is silent.
    pub fn silence(self) -> u8 {
        if self.0 == U8 { 0x80 } else { 0 }
    }

    /// `bytes`: one sample.
    fn read(self, bytes: &[u8]) -> i32 {
        // From the highest byte on.
        let mut order = [0; 4];
        let is_big = matches!(
            self.0,
            S16_BIG | F32_BIG | S32_BIG | S24_BIG | S24_IN_32_BIG
        );
        for (to, i) in order.iter_mut().zip(0..bytes.len()) {
            let at = if is_big {
                i
            } else {
                bytes.len().wrapping_sub(i).wrapping_sub(1)
            };
            *to = bytes.get(at).copied().unwrap_or(0);
        }
        let number = i32::from_be_bytes(order);
        match self.0 {
            U8 => (number ^ i32::MIN) >> 8,
            F32 | F32_BIG => float(number as u32),
            S24_IN_32 | S24_IN_32_BIG => number << 8 >> 8,
            _ => number >> 8,
        }
    }
}

/// A floating point number, taken apart by hand: the service has no floating point.
fn float(bits: u32) -> i32 {
    let digits = i64::from(bits & 0x7f_ffff | 0x80_0000);
    let size = match bits >> 23 & 0xff {
        // No number at all, or without end.
        0xff => 0,
        exponent @ 127.. => {
            let up = exponent.wrapping_sub(127);
            digits.checked_shl(up.min(8)).unwrap_or(0).min(LOUDEST)
        }
        exponent => {
            let down = 127u32.wrapping_sub(exponent);
            let half = 1i64.checked_shl(down.wrapping_sub(1)).unwrap_or(0);
            digits.wrapping_add(half).checked_shr(down).unwrap_or(0)
        }
    };
    let size = size as i32;
    if bits >> 31 == 1 {
        size.wrapping_neg()
    } else {
        size
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spec {
    pub format: Format,
    pub channels: u8,
    pub rate: u32,
}

/// What the loudspeakers take.
pub const OURS: Spec = Spec {
    format: Format(S16),
    channels: 2,
    rate: RATE,
};

impl Spec {
    /// Bytes in a frame. `None`: we cannot play it.
    pub fn frame(&self) -> Option<usize> {
        let fits =
            (1..=MAX_CHANNELS).contains(&self.channels) && (1..=MAX_RATE).contains(&self.rate);
        let size = self.format.size().filter(|_| fits)?;
        size.checked_mul(self.channels.into())
    }

    /// Whole frames that take so many microseconds, in bytes.
    pub fn bytes(&self, microseconds: u64) -> u32 {
        let frames = u64::from(self.rate).saturating_mul(microseconds) / 1_000_000;
        let bytes = frames.saturating_mul(self.frame().unwrap_or(1) as u64);
        u32::try_from(bytes).unwrap_or(u32::MAX)
    }

    pub fn microseconds(&self, bytes: u64) -> u64 {
        let second = u64::from(self.rate).saturating_mul(self.frame().unwrap_or(1) as u64);
        let all = bytes.saturating_mul(1_000_000);
        all.checked_div(second).unwrap_or(0)
    }
}

/// Where the loudspeaker for each channel would be, as the protocol numbers it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Map(pub Vec<u8>);

const PLACES: [&str; 12] = [
    "mono",
    "front-left",
    "front-right",
    "front-center",
    "rear-center",
    "rear-left",
    "rear-right",
    "lfe",
    "front-left-of-center",
    "front-right-of-center",
    "side-left",
    "side-right",
];
/// After those come 32 without a place.
const FIRST_TOP: u8 = 44;
const TOP_PLACES: [&str; 7] = [
    "top-center",
    "top-front-left",
    "top-front-right",
    "top-front-center",
    "top-rear-left",
    "top-rear-right",
    "top-rear-center",
];

fn place_name(place: u8) -> String {
    let top = place.checked_sub(FIRST_TOP);
    if let Some(name) = PLACES.get(usize::from(place)) {
        (*name).into()
    } else if let Some(name) = top.and_then(|top| TOP_PLACES.get(usize::from(top))) {
        (*name).into()
    } else {
        format!("aux{}", place.saturating_sub(PLACES.len() as u8))
    }
}

/// Of 1 << 16: 3 dB down.
const LOWER: i64 = 46_341;
const FULL: i64 = 1 << 16;

impl Map {
    /// As usual for so many channels.
    pub fn usual(channels: u8) -> Map {
        let places: &[u8] = match channels {
            1 => &[0],
            2 => &[1, 2],
            3 => &[1, 2, 7],
            4 => &[1, 2, 5, 6],
            5 => &[1, 2, 3, 5, 6],
            6 => &[1, 2, 3, 7, 5, 6],
            7 => &[1, 2, 3, 7, 4, 10, 11],
            8 => &[1, 2, 3, 7, 5, 6, 10, 11],
            _ => return Map((12..44).take(channels.into()).collect()),
        };
        Map(places.to_vec())
    }

    pub fn is_for(&self, channels: u8) -> bool {
        let known = FIRST_TOP.saturating_add(TOP_PLACES.len() as u8);
        self.0.len() == usize::from(channels) && self.0.iter().all(|place| *place < known)
    }

    /// How much of each channel goes to the left and to the right, of 1 << 16. All channels at their loudest are not too loud
    /// together.
    pub fn sides(&self) -> Vec<[i64; 2]> {
        let mut last = 0u8;
        let mut sides: Vec<[i64; 2]> = self
            .0
            .iter()
            .map(|place| match place {
                0 => [FULL, FULL],
                1 => [FULL, 0],
                2 => [0, FULL],
                3 | 4 | 44 | 47 | 50 => [LOWER, LOWER],
                5 | 8 | 10 | 45 | 48 => [LOWER, 0],
                6 | 9 | 11 | 46 | 49 => [0, LOWER],
                // Small loudspeakers cannot play it, and it is in the others too.
                7 => [0, 0],
                // Nobody knows. One left, one right.
                _ => {
                    last ^= 1;
                    if last == 1 { [FULL, 0] } else { [0, FULL] }
                }
            })
            .collect();
        for side in 0..2 {
            let part = |both: &[i64; 2]| both.get(side).copied().unwrap_or(0);
            let all = sides.iter().map(part).fold(0, i64::saturating_add);
            if all > FULL {
                for both in &mut sides {
                    if let Some(part) = both.get_mut(side) {
                        *part = part.saturating_mul(FULL).checked_div(all).unwrap_or(0);
                    }
                }
            }
        }
        sides
    }
}

/// 0 dB.
pub const NORMAL: u32 = 1 << 16;

/// What to multiply with for a volume of the protocol's, of 1 << 16. The loudness goes with the third power, and at most 8 times
/// as loud is possible.
pub fn gain(volume: u32) -> i64 {
    let volume = u64::from(volume.min(NORMAL.saturating_mul(2)));
    (volume.saturating_mul(volume).saturating_mul(volume) >> 32) as i64
}

/// How a stream's channels become two sides. A change of the volume goes over 5 ms, so that it does not click.
pub struct Mixer {
    spec: Spec,
    now: Vec<[i64; 2]>,
    then: Vec<[i64; 2]>,
}

/// 1 / 240 of the whole, at 48000 frames a second.
const STEP: i64 = FULL / 240;

impl Mixer {
    /// With `sides` from [`Map::sides`] and a [`gain`] for each channel.
    pub fn new(spec: Spec) -> Mixer {
        Mixer {
            spec,
            now: Vec::new(),
            then: Vec::new(),
        }
    }

    pub fn set(&mut self, sides: &[[i64; 2]], gains: impl Iterator<Item = i64>, at_once: bool) {
        let sides = sides.iter().zip(gains);
        self.then = sides
            .map(|(both, gain)| both.map(|part| part.saturating_mul(gain) >> 16))
            .collect();
        if at_once || self.now.len() != self.then.len() {
            self.now = self.then.clone();
        }
    }

    /// `frame`: one of the program's.
    pub fn read(&mut self, frame: &[u8]) -> Wide {
        let size = self.spec.format.size().unwrap_or(1);
        let mut sums = [0i64; 2];
        let weights = self.now.iter_mut().zip(&self.then);
        for (bytes, (now, then)) in frame.chunks_exact(size.max(1)).zip(weights) {
            let sample = i64::from(self.spec.format.read(bytes));
            for (sum, (now, then)) in sums.iter_mut().zip(now.iter_mut().zip(then)) {
                *sum = sum.wrapping_add(sample.wrapping_mul(*now) >> 16);
                let left = then.wrapping_sub(*now);
                *now = now.wrapping_add(left.clamp(STEP.wrapping_neg(), STEP));
            }
        }
        sums.map(|sum| sum.clamp(LOUDEST.wrapping_neg(), LOUDEST) as i32)
    }
}

/// As the loudspeakers take it.
pub fn narrow(sum: i64) -> i16 {
    let rounded = sum.saturating_add(1 << (ONE_BITS - 16)) >> (ONE_BITS - 15);
    rounded.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

const SAMPLE_FORMAT: &[u8] = b"format.sample_format";
const RATE_NAME: &[u8] = b"format.rate";
const CHANNELS: &[u8] = b"format.channels";
const CHANNEL_MAP: &[u8] = b"format.channel_map";

/// What is chosen of a format that leaves something open: values in JSON, each one of them, a list, or from `min` to `max`.
pub fn choose(properties: &Properties) -> Option<(Spec, Map)> {
    let value = |name: &[u8]| {
        let found = properties.iter().find(|(known, _)| known == name)?;
        let text = core::str::from_utf8(&found.1).ok()?;
        Some(text.trim_end_matches('\0').trim())
    };
    let texts = |name| {
        let text = value(name).unwrap_or_default();
        text.split('"').skip(1).step_by(2)
    };
    let number = |name: &[u8], ours: u32| {
        let Some(text) = value(name) else {
            return Some(ours);
        };
        let numbers = text.split(|c: char| !c.is_ascii_digit());
        let mut numbers = numbers.filter_map(|number| number.parse::<u32>().ok());
        if text.starts_with('{') {
            let (one, other) = (numbers.next()?, numbers.next()?);
            return Some(ours.clamp(one.min(other), one.max(other)));
        }
        let first = numbers.next()?;
        Some(if numbers.any(|n| n == ours) {
            ours
        } else {
            first
        })
    };
    let known = |name: &str| FORMATS.iter().find(|(_, known)| *known == name);
    let format = match value(SAMPLE_FORMAT) {
        Some(_) => Format(texts(SAMPLE_FORMAT).find_map(known)?.0),
        None => OURS.format,
    };
    let spec = Spec {
        format,
        channels: u8::try_from(number(CHANNELS, OURS.channels.into())?).ok()?,
        rate: number(RATE_NAME, RATE)?,
    };
    spec.frame()?;
    let named = texts(CHANNEL_MAP).next().map(|names| {
        let places = names.split(',');
        let place = |name: &str| (0..=50).find(|place| place_name(*place) == name.trim());
        Map(places.map(|name| place(name).unwrap_or(u8::MAX)).collect())
    });
    let map = named.filter(|map| map.is_for(spec.channels));
    Some((spec, map.unwrap_or_else(|| Map::usual(spec.channels))))
}

/// How a program is told what was chosen.
pub fn describe(spec: &Spec, map: &Map) -> Properties {
    let format = FORMATS.iter().find(|(number, _)| *number == spec.format.0);
    let names: Vec<String> = map.0.iter().map(|place| place_name(*place)).collect();
    let text = |value: String| format!("{value}\0").into_bytes();
    vec![
        (CHANNELS.to_vec(), text(format!("{}", spec.channels))),
        (
            CHANNEL_MAP.to_vec(),
            text(format!("\"{}\"", names.join(","))),
        ),
        (RATE_NAME.to_vec(), text(format!("{}", spec.rate))),
        (
            SAMPLE_FORMAT.to_vec(),
            text(format!("\"{}\"", format.map_or("", |(_, name)| name))),
        ),
    ]
}
