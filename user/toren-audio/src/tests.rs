// SPDX-License-Identifier: MIT OR Apache-2.0
//! The MP3 files in `samples/` are two seconds of 440 Hz at the left and 660 Hz at the right, made with LAME 3.100.

use crate::{Frame, Length, RATE, ReadError, Refused, Source, Track};
use std::f64::consts::PI;

struct Bytes(Vec<u8>);

impl Source for Bytes {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError> {
        let from = self.0.get(offset as usize..).unwrap_or(&[]);
        let count = from.len().min(buf.len());
        buf[..count].copy_from_slice(&from[..count]);
        Ok(count)
    }
}

const CBR: &[u8] = include_bytes!("../samples/cbr-24000.mp3");
const VBR: &[u8] = include_bytes!("../samples/vbr-44100.mp3");
const MONO: &[u8] = include_bytes!("../samples/mono-22050.mp3");

fn open(bytes: &[u8]) -> Result<Track, Refused> {
    Track::open(Bytes(bytes.to_vec()))
}

fn rest(track: &mut Track) -> Vec<Frame> {
    let mut all = Vec::new();
    // No round number, so that the pieces do not fit the decoders'.
    let mut part = [[0; 2]; 777];
    loop {
        let count = track.read(&mut part).unwrap();
        all.extend_from_slice(&part[..count]);
        if count < part.len() {
            return all;
        }
    }
}

fn wav(tag: u16, bits: u16, channels: u16, rate: u32, sound: &[u8]) -> Vec<u8> {
    let frame = channels * bits.div_ceil(8);
    let mut file = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0".to_vec();
    file.extend(tag.to_le_bytes());
    file.extend(channels.to_le_bytes());
    file.extend(rate.to_le_bytes());
    file.extend((rate * u32::from(frame)).to_le_bytes());
    file.extend(frame.to_le_bytes());
    file.extend(bits.to_le_bytes());
    file.extend(b"data");
    file.extend((sound.len() as u32).to_le_bytes());
    file.extend(sound);
    file
}

/// A tone in 16 bits, the same at both sides.
fn tone(rate: u32, frequency: f64, seconds: f64) -> Vec<u8> {
    let one = |i| (20_000.0 * (2.0 * PI * frequency * f64::from(i) / f64::from(rate)).sin()) as i16;
    (0..(f64::from(rate) * seconds) as u32)
        .flat_map(|i| [one(i), one(i)])
        .flat_map(i16::to_le_bytes)
        .collect()
}

/// How strong a frequency is at one side, as the amplitude of a sine.
fn strength(sound: &[Frame], side: usize, frequency: f64) -> f64 {
    let (mut re, mut im, mut all) = (0.0, 0.0, 0.0);
    for (i, frame) in sound.iter().enumerate() {
        let window = 1.0 - (2.0 * PI * (i as f64 + 0.5) / sound.len() as f64).cos();
        let angle = 2.0 * PI * frequency * i as f64 / f64::from(RATE);
        re += window * f64::from(frame[side]) * angle.cos();
        im += window * f64::from(frame[side]) * angle.sin();
        all += window;
    }
    2.0 * re.hypot(im) / all
}

/// What is left at one side when the best sine of this frequency is taken away, in decibels below it.
fn noise(sound: &[Frame], side: usize, frequency: f64) -> f64 {
    let angle = |i: usize| 2.0 * PI * frequency * i as f64 / f64::from(RATE);
    let x = |i: usize| f64::from(sound[i][side]);
    let (mut cc, mut ss, mut cs, mut xc, mut xs) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..sound.len() {
        let (s, c) = angle(i).sin_cos();
        (cc, ss, cs) = (cc + c * c, ss + s * s, cs + c * s);
        (xc, xs) = (xc + x(i) * c, xs + x(i) * s);
    }
    let det = cc * ss - cs * cs;
    let (a, b) = ((xc * ss - xs * cs) / det, (xs * cc - xc * cs) / det);
    let left: f64 = (0..sound.len())
        .map(|i| (x(i) - a * angle(i).cos() - b * angle(i).sin()).powi(2))
        .sum();
    10.0 * (left / sound.len() as f64 / ((a * a + b * b) / 2.0)).log10()
}

#[test]
fn sound_at_our_rate_comes_through_unchanged() {
    let samples: Vec<i16> = (0..9000u32).map(|i| (i * 7919) as i16).collect();
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut track = open(&wav(1, 16, 2, RATE, &bytes)).unwrap();
    assert_eq!(
        track.length(),
        Length {
            frames: 4500,
            exact: true
        }
    );
    let sound = rest(&mut track);
    assert_eq!(sound.as_flattened(), samples);
    assert_eq!(track.position(), 4500);
    track.seek(4000).unwrap();
    assert_eq!(rest(&mut track), sound[4000..]);
}

#[test]
fn every_kind_of_sample_is_read() {
    let half: [(u16, u16, Vec<u8>); 6] = [
        (1, 8, vec![192]),
        (1, 16, 16384i16.to_le_bytes().to_vec()),
        (1, 24, vec![0, 0, 0x40]),
        (1, 32, 0x4000_0000i32.to_le_bytes().to_vec()),
        (3, 32, 0.5f32.to_le_bytes().to_vec()),
        (3, 64, 0.5f64.to_le_bytes().to_vec()),
    ];
    for (tag, bits, sample) in half {
        let mut track = open(&wav(tag, bits, 1, RATE, &sample.repeat(3))).unwrap();
        assert_eq!(rest(&mut track), [[16384; 2]; 3], "{tag} {bits}");
    }
    // Louder than the loudest, and no number at all.
    let odd = [2.0f32, -2.0, f32::NAN, f32::INFINITY];
    let odd: Vec<u8> = odd.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut track = open(&wav(3, 32, 2, RATE, &odd)).unwrap();
    assert_eq!(rest(&mut track), [[32767, -32768], [0, 0]]);
}

#[test]
fn the_long_form_of_the_format_is_read() {
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0\xfe\xff\x01\0\x80\xbb\0\0\0\0\0\0\x02\0\x10\0\x16\0\x10\0\0\0\0\0".to_vec();
    file.extend(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71data\0\0\0\0\x01\0\x02\0\x03");
    // The length 0 of a file that was never finished, and half a sample at the end.
    assert_eq!(rest(&mut open(&file).unwrap()), [[1, 1], [2, 2]]);
}

#[test]
fn other_rates_keep_the_tone_and_add_no_other() {
    for (rate, worst) in [
        (8_000, -80.0),
        (22_050, -85.0),
        (32_000, -85.0),
        (44_100, -85.0),
        (44_101, -85.0),
        (88_200, -85.0),
        (96_000, -85.0),
        (192_000, -85.0),
        (384_000, -85.0),
    ] {
        let mut track = open(&wav(1, 16, 2, rate, &tone(rate, 1000.0, 0.5))).unwrap();
        let length = track.length().frames;
        let sound = rest(&mut track);
        assert_eq!(sound.len() as u64, length);
        assert!(length.abs_diff(24_000) <= 6, "{rate}: {length}");
        let middle = &sound[2000..22_000];
        assert!(
            (strength(middle, 0, 1000.0) - 20_000.0).abs() < 20.0,
            "{rate}"
        );
        let noise = noise(middle, 1, 1000.0);
        assert!(noise < worst, "{rate}: {noise}");
    }
}

#[test]
fn high_tones_stay_and_too_high_ones_go() {
    let play = |rate, frequency| {
        let mut track = open(&wav(1, 16, 2, rate, &tone(rate, frequency, 0.5))).unwrap();
        rest(&mut track)[2000..22_000].to_vec()
    };
    let high = play(44_100, 19_000.0);
    assert!((strength(&high, 0, 19_000.0) - 20_000.0).abs() < 200.0);
    // Its mirror image at 25100 Hz, which is 22900 here.
    assert!(strength(&high, 0, 22_900.0) < 2.0);
    // 30 kHz would come back as 18.
    let gone = play(96_000, 30_000.0);
    assert!(gone.iter().flatten().all(|s| s.abs() <= 2));
}

#[test]
fn a_seek_gives_the_same_as_playing_up_to_there() {
    for rate in [22_050, 44_100, 96_000, 384_000] {
        let file = wav(1, 16, 2, rate, &tone(rate, 700.0, 0.3));
        let all = rest(&mut open(&file).unwrap());
        for at in [0, 1, 20, 1000, 9999, 14_399] {
            let mut track = open(&file).unwrap();
            track.seek(at).unwrap();
            assert_eq!(track.position(), at);
            assert_eq!(rest(&mut track), all[at as usize..], "{rate} {at}");
        }
        let mut track = open(&file).unwrap();
        for past in [14_400, 14_430, 1 << 40, u64::MAX] {
            track.seek(past).unwrap();
            assert!(rest(&mut track).is_empty(), "{rate} {past}");
        }
    }
}

#[test]
fn mp3_files_have_the_length_and_the_tones_that_went_in() {
    for (file, right, half) in [
        (CBR, 660.0, false),
        (VBR, 660.0, false),
        (MONO, 440.0, true),
    ] {
        let mut track = open(file).unwrap();
        let sound = rest(&mut track);
        assert_eq!(
            track.length(),
            Length {
                frames: sound.len() as u64,
                exact: true
            }
        );
        let tones = [
            strength(&sound[4000..90_000], 0, 440.0),
            strength(&sound[4000..90_000], 1, right),
        ];
        // LAME makes some files a little quieter.
        let loud = if half { 5_700.0 } else { 11_700.0 };
        assert!(tones.iter().all(|t| (t - loud).abs() < 320.0), "{tones:?}");
        // The mono file was made without the first frame that says how much silence LAME added.
        if !half {
            assert_eq!(sound.len(), 96_000);
            // The tone starts at the start, not after the silence that the encoder adds.
            assert!(
                sound[15..40].iter().all(|f| f[0] > 6000),
                "{:?}",
                &sound[..40]
            );
        }
    }
}

#[test]
fn a_seek_in_an_mp3_file_gives_the_same_sound() {
    for file in [CBR, VBR, MONO] {
        let all = rest(&mut open(file).unwrap());
        for at in [0usize, 500, 30_000, 61_234, 95_000] {
            let mut track = open(file).unwrap();
            track.seek(at as u64).unwrap();
            let part = rest(&mut track);
            assert_eq!(part.len(), all.len() - at);
            let off = part
                .iter()
                .zip(&all[at..])
                .map(|(a, b)| a[0].abs_diff(b[0]))
                .max();
            assert!(off <= Some(1), "{at}: {off:?}");
        }
        let mut track = open(file).unwrap();
        track.seek(1 << 40).unwrap();
        assert!(rest(&mut track).is_empty());
    }
}

#[test]
fn tags_and_junk_are_passed_over() {
    let plain = rest(&mut open(MONO).unwrap());
    // A tag with a picture that has the start of a frame in it, some zeros, and the old tag at the end.
    let mut file = b"ID3\x04\0\0\0\0\x02\x04".to_vec();
    file.extend([0xff, 0xfb, 0x90, 0x64].repeat(65));
    file.extend([0; 300]);
    file.extend(MONO);
    file.extend(b"TAG");
    file.extend([b' '; 125]);
    assert_eq!(rest(&mut open(&file).unwrap()), plain);
    // Bytes that got lost in the middle cost a frame or two, and not the rest.
    let mut file = MONO.to_vec();
    file.drain(3000..3050);
    let sound = rest(&mut open(&file).unwrap());
    assert!(sound.len() < plain.len() && sound.len() > plain.len() - 5 * 1152 * 2);
}

#[test]
fn the_length_of_an_mp3_file_is_estimated_before_it_is_known() {
    // Four minutes. The mono file says nothing about its length.
    let file = MONO.repeat(120);
    let mut track = open(&file).unwrap();
    let guess = track.length();
    assert!(!guess.exact);
    let sound = rest(&mut track).len() as u64;
    assert_eq!(
        track.length(),
        Length {
            frames: sound,
            exact: true
        }
    );
    assert!(
        guess.frames.abs_diff(sound) < sound / 20,
        "{guess:?} {sound}"
    );
}

#[test]
fn other_files_are_refused() {
    let refused = |bytes: &[u8]| open(bytes).err();
    let text = b"This is text. ".repeat(20_000);
    assert_eq!(refused(&text), Some(Refused::Kind));
    assert_eq!(refused(b""), Some(Refused::Kind));
    assert_eq!(refused(b"ID3\x04\0\0\0\0\0\x01a"), Some(Refused::Damaged));
    assert_eq!(refused(b"RIFF\0\0\0\0WAVE"), Some(Refused::Damaged));
    assert_eq!(
        refused(&wav(1, 16, 2, RATE, b"abc")),
        Some(Refused::Damaged)
    );
    assert_eq!(
        refused(&wav(1, 16, 0, RATE, b"abcd")),
        Some(Refused::Unsupported)
    );
    assert_eq!(
        refused(&wav(1, 16, 6, RATE, &[0; 60])),
        Some(Refused::Unsupported)
    );
    assert_eq!(
        refused(&wav(1, 12, 2, RATE, &[0; 60])),
        Some(Refused::Unsupported)
    );
    assert_eq!(
        refused(&wav(1, 16, 2, 0, &[0; 60])),
        Some(Refused::Unsupported)
    );
    assert_eq!(
        refused(&wav(85, 16, 2, RATE, &[0; 60])),
        Some(Refused::Unsupported)
    );
}

#[test]
fn a_damaged_file_never_stops_the_program() {
    // Some bytes changed at a time, always the same ones.
    let mut random = 1u32;
    let mut next = |below: usize| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 8) as usize % below
    };
    let sources = [
        CBR.to_vec(),
        VBR.to_vec(),
        MONO.to_vec(),
        wav(1, 24, 2, 44_100, &[7; 6000]),
    ];
    for round in 0..60 {
        let mut file = sources[round % sources.len()].clone();
        for _ in 0..=next(8) {
            let near = if next(2) == 0 { 200 } else { file.len() };
            let at = next(near);
            file[at] = next(256) as u8;
        }
        file.truncate(next(file.len()) + 1);
        if let Ok(mut track) = open(&file) {
            track.seek(next(100_000) as u64).unwrap();
            rest(&mut track);
            track.seek(0).unwrap();
            rest(&mut track);
        }
    }
}
