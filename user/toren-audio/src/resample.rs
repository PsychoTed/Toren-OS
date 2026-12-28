// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changes the rate of a sound to [`RATE`], with a windowed sinc: each frame is a weighted sum of the ones around its
//! moment. What the new rate cannot carry is taken away first, so that it does not come back as other tones.

use crate::{Frame, RATE};
use alloc::vec::Vec;
use core::f64::consts::PI;

/// Frames of the file that make one of ours, when the file's rate is not above ours.
const TAPS: usize = 64;
/// Moments between two frames that the table has weights for. Between them a straight line is close enough: less than -100 dB.
const STEPS: usize = 512;
/// The Kaiser window's shape: about 90 dB down outside, which is where 16 bits end.
const SHAPE: f64 = 9.0;

pub struct Resampler {
    rate: u32,
    /// `None` when nothing has to be changed.
    table: Option<Table>,
    /// Frames of the file that are still needed. The first is `taps / 2 - 1` before the frame at or before our moment.
    waiting: Vec<[f32; 2]>,
    /// Our moment past that frame, in 1/[`RATE`] of a frame of the file.
    past: u32,
    /// Frames of the file to throw away before the next is taken.
    skip: usize,
    /// Frames of the file taken since the start, with those before a [`start_at`](Self::start_at).
    taken: u64,
    /// The frame to give next, and, when the file has ended, the one after the last.
    next: u64,
    last: Option<u64>,
}

struct Table {
    taps: usize,
    steps: usize,
    /// `taps` weights for each step and for the one after the last.
    weights: Vec<f32>,
}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        let table = (rate != RATE).then(|| Table::new(rate));
        let mut new = Self {
            rate,
            table,
            waiting: Vec::new(),
            past: 0,
            skip: 0,
            taken: 0,
            next: 0,
            last: None,
        };
        new.start_at(0);
        new
    }

    /// How many frames of ours so many of the file's are.
    pub fn after(&self, frames: u64) -> u64 {
        (u128::from(frames) * u128::from(RATE)).div_ceil(u128::from(self.rate)) as u64
    }

    /// The next frame to give is this one. Answers which of the file's to go on with.
    pub fn start_at(&mut self, frame: u64) -> u64 {
        let moment = u128::from(frame) * u128::from(self.rate);
        let whole = (moment / u128::from(RATE)) as u64;
        self.past = (moment % u128::from(RATE)) as u32;
        self.next = frame;
        self.last = None;
        self.skip = 0;
        self.waiting.clear();
        // Silence before the first.
        let before = self.table.as_ref().map_or(0, |t| t.taps / 2 - 1) as u64;
        self.waiting
            .resize(before.saturating_sub(whole) as usize, [0.0; 2]);
        self.taken = whole.saturating_sub(before);
        self.taken
    }

    pub fn take(&mut self, sound: &[[f32; 2]]) {
        self.taken += sound.len() as u64;
        self.waiting.extend_from_slice(sound);
    }

    /// The file has no more. `false`: and nothing is left to give either.
    pub fn finish(&mut self) -> bool {
        let last = self.after(self.taken);
        if self.last.replace(last).is_some() {
            return false;
        }
        // Silence after the last, as far as the last of ours reaches.
        let after = self.table.as_ref().map_or(0, |t| t.taps);
        self.waiting.resize(self.waiting.len() + after, [0.0; 2]);
        self.next < last
    }

    /// As many frames as there is enough for.
    pub fn give(&mut self, out: &mut [Frame]) -> usize {
        let left = self.last.map_or(u64::MAX, |l| l.saturating_sub(self.next));
        let room = out.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let out = &mut out[..room];
        let (count, used) = match &self.table {
            None => {
                let count = room.min(self.waiting.len());
                for (to, from) in out.iter_mut().zip(&self.waiting[..count]) {
                    *to = from.map(sample);
                }
                (count, count)
            }
            Some(table) => {
                let (mut count, mut at) = (0, self.skip);
                for to in out {
                    let Some(around) = self.waiting.get(at..at + table.taps) else {
                        break;
                    };
                    *to = table.sum(around, self.past).map(sample);
                    let moment = u64::from(self.past) + u64::from(self.rate);
                    at += (moment / u64::from(RATE)) as usize;
                    self.past = (moment % u64::from(RATE)) as u32;
                    count += 1;
                }
                (count, at)
            }
        };
        // `used` can lie past what there is when the file's rate is far above ours.
        let gone = used.min(self.waiting.len());
        self.waiting.drain(..gone);
        self.skip = used - gone;
        self.next += count as u64;
        count
    }
}

impl Table {
    fn new(rate: u32) -> Self {
        // From a higher rate the filter closes lower and gets longer, and changes more slowly from step to step.
        let times = (rate.div_ceil(RATE) as usize).max(1);
        let (taps, steps) = (TAPS * times, STEPS / times);
        let open = (f64::from(RATE) / f64::from(rate)).min(1.0);
        let half = (taps / 2) as f64;
        let mut weights = Vec::with_capacity(taps * (steps + 1));
        for step in 0..=steps {
            let past = step as f64 / steps as f64;
            let start = weights.len();
            for tap in 0..taps {
                let x = tap as f64 - (half - 1.0) - past;
                let window = (1.0 - (x / half) * (x / half)).max(0.0);
                let window = bessel(SHAPE * libm::sqrt(window)) / bessel(SHAPE);
                let sinc = match x * open * PI {
                    0.0 => 1.0,
                    angle => libm::sin(angle) / angle,
                };
                weights.push((open * sinc * window) as f32);
            }
            // Each step lets a constant through unchanged.
            let sum: f32 = weights[start..].iter().sum();
            weights[start..].iter_mut().for_each(|w| *w /= sum);
        }
        Self {
            taps,
            steps,
            weights,
        }
    }

    fn sum(&self, around: &[[f32; 2]], past: u32) -> [f32; 2] {
        let step = past as u64 * self.steps as u64;
        let (step, part) = (step / u64::from(RATE), step % u64::from(RATE));
        let part = part as f32 / RATE as f32;
        let start = step as usize * self.taps;
        let (here, next) = self.weights[start..start + 2 * self.taps].split_at(self.taps);
        // Four sums side by side, which the compiler does at once where it can.
        let mut sums = [[0.0f32; 2]; 4];
        let weights = here.as_chunks::<4>().0.iter().zip(next.as_chunks::<4>().0);
        for (frames, (here, next)) in around.as_chunks::<4>().0.iter().zip(weights) {
            for i in 0..4 {
                let weight = here[i] + (next[i] - here[i]) * part;
                sums[i][0] += frames[i][0] * weight;
                sums[i][1] += frames[i][1] * weight;
            }
        }
        let [a, b, c, d] = sums;
        [a[0] + b[0] + c[0] + d[0], a[1] + b[1] + c[1] + d[1]]
    }
}

/// The modified Bessel function of order 0, by its series.
fn bessel(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / 2.0 / f64::from(k)) * (x / 2.0 / f64::from(k));
        sum += term;
    }
    sum
}

/// Rounds to the nearest. What is too loud stays at the loudest, and what is no number is silence.
fn sample(x: f32) -> i16 {
    let x = x * 32768.0;
    (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i16
}
