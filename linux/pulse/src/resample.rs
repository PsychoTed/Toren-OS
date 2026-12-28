// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changes the rate of a sound to [`RATE`], with a windowed sinc: each frame is a weighted sum of the ones around its
//! moment. What the new rate cannot carry is taken away too. As in `user/toren-audio`, but in whole numbers.

use crate::RATE;
use crate::format::Wide;
use alloc::vec::Vec;

/// So many frames of the program's on each side count, when its rate is not above ours.
const HALF: u32 = 32;
/// Weights between two frames. Between those a straight line is close enough.
const STEPS: u32 = 512;
const OURS: u64 = RATE as u64;
/// 1 as a weight.
const ONE_BITS: u32 = 24;

// `WEIGHTS`: from the middle on, so the other half is the same.
include!(concat!(env!("OUT_DIR"), "/weights"));

pub struct Resampler {
    rate: u32,
    /// Frames of the program's that are still needed. The first is `reach() - 1` before the one at or before our moment.
    waiting: Vec<Wide>,
    /// Our moment past that one, in 1/[`RATE`] of a frame of the program's.
    past: u32,
}

impl Resampler {
    /// `rate`: 1 to [`crate::format::MAX_RATE`].
    pub fn new(rate: u32) -> Resampler {
        let mut new = Resampler {
            rate: rate.max(1),
            waiting: Vec::new(),
            past: 0,
        };
        new.restart();
        new
    }

    /// There is silence before what comes next.
    pub fn restart(&mut self) {
        self.waiting.clear();
        self.past = 0;
        self.waiting.resize(self.before(), [0; 2]);
    }

    /// Go on with another rate.
    pub fn set_rate(&mut self, rate: u32) {
        if rate == self.rate {
            return;
        }
        let old = self.before();
        self.rate = rate.max(1);
        let new = self.before();
        if new > old {
            let silence = core::iter::repeat_n([0; 2], new.saturating_sub(old));
            self.waiting.splice(..0, silence);
        } else {
            let extra = old.saturating_sub(new).min(self.waiting.len());
            self.waiting.drain(..extra);
        }
        if self.rate == RATE {
            self.past = 0;
        }
    }

    /// How many frames of the program's on each side count. Above our rate the filter closes lower, and gets longer.
    fn reach(&self) -> u32 {
        let times = u64::from(self.rate.max(RATE));
        let reach = u64::from(HALF).saturating_mul(times);
        u32::try_from(reach.div_ceil(u64::from(RATE))).unwrap_or(u32::MAX)
    }

    fn before(&self) -> usize {
        match self.rate == RATE {
            true => 0,
            false => self.reach().saturating_sub(1) as usize,
        }
    }

    /// How many frames of the program's it needs before it can give `count`.
    pub fn needs(&self, count: usize) -> usize {
        let Some(last) = count.checked_sub(1) else {
            return 0;
        };
        let last = u64::try_from(last).unwrap_or(u64::MAX);
        let moment = u64::from(self.past).saturating_add(last.saturating_mul(self.rate.into()));
        let at = moment.checked_div(RATE.into()).unwrap_or(0);
        let window = match self.rate == RATE {
            true => 1,
            false => self.reach().saturating_mul(2),
        };
        let end = at.saturating_add(window.into());
        usize::try_from(end)
            .unwrap_or(usize::MAX)
            .saturating_sub(self.waiting.len())
    }

    pub fn take(&mut self, frames: impl IntoIterator<Item = Wide>) {
        self.waiting.extend(frames);
    }

    /// Give as many frames as there is enough for, each to `put`.
    pub fn give(&mut self, count: usize, mut put: impl FnMut(Wide)) -> usize {
        if self.rate == RATE {
            let count = count.min(self.waiting.len());
            self.waiting.drain(..count).for_each(put);
            return count;
        }
        let window = self.reach().saturating_mul(2) as usize;
        // From one frame of the program's to the next, in steps of the weights, with 16 bits after the point.
        let one = u64::from(STEPS) << 16;
        let open = u64::from(RATE).min(self.rate.into());
        let step = one.saturating_mul(open).checked_div(self.rate.into());
        let step = step.unwrap_or(one);
        let mut at = 0usize;
        let mut given = 0usize;
        while given < count {
            let end = at.saturating_add(window);
            let Some(around) = self.waiting.get(at..end) else {
                break;
            };
            put(self.sum(around, step));
            given = given.saturating_add(1);
            let moment = u64::from(self.past).saturating_add(self.rate.into());
            at = at.saturating_add((moment / OURS) as usize);
            self.past = (moment % OURS) as u32;
        }
        self.waiting.drain(..at.min(self.waiting.len()));
        given
    }

    fn sum(&self, around: &[Wide], step: u64) -> Wide {
        let (before, after) = around
            .split_at_checked(around.len() / 2)
            .unwrap_or_default();
        // The last of `before` is at our moment or before it.
        let past = step.wrapping_mul(self.past.into()) / OURS;
        let mut sums = [0i64; 2];
        let mut side = |frames: &mut dyn Iterator<Item = &Wide>, mut place: u64| {
            for frame in frames {
                let weight = weight(place);
                for (sum, sample) in sums.iter_mut().zip(frame) {
                    *sum = sum.wrapping_add(i64::from(*sample).wrapping_mul(weight));
                }
                place = place.wrapping_add(step);
            }
        };
        side(&mut before.iter().rev(), past);
        side(&mut after.iter(), step.wrapping_sub(past));
        sums.map(|sum| {
            // A longer filter adds up more.
            let scaled = i128::from(sum).wrapping_mul(step.into()) >> (ONE_BITS + 25);
            scaled.clamp(i32::MIN.into(), i32::MAX.into()) as i32
        })
    }
}

/// So far from the middle, in steps with 16 bits after the point.
fn weight(place: u64) -> i64 {
    let at = (place >> 16) as usize;
    let Some([this, next]) = WEIGHTS.get(at..).and_then(|rest| rest.first_chunk()) else {
        return 0;
    };
    let (this, next) = (i64::from(*this), i64::from(*next));
    let part = (place & 0xffff) as i64;
    this.wrapping_add(next.wrapping_sub(this).wrapping_mul(part) >> 16)
}
