// SPDX-License-Identifier: MIT OR Apache-2.0
//! One sound that a program plays: what it has sent, and what of it has been played.

use crate::FRAMES_TOGETHER;
use crate::format::{Map, Mixer, Spec, Wide, gain};
use crate::resample::Resampler;
use crate::wire::Properties;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// The most that waits for one stream, as with PulseAudio.
const MOST: u32 = 4 << 20;
/// What a program that does not say gets, in microseconds: as with PulseAudio.
const USUAL_TARGET: u64 = 2_000_000;
const USUAL_LEAST: u64 = 20_000;
/// Less than this would run dry between two looks.
const SHORTEST_TARGET: u64 = 40_000;

const NEVER: u64 = u64::MAX;

/// In bytes, and whole frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Buffering {
    /// More than this cannot wait.
    pub most: u32,
    /// So much should.
    pub target: u32,
    /// It begins with so much. With 0 it never waits, and what comes too late is not heard.
    pub start: u32,
    /// The program is asked for no less at a time.
    pub least: u32,
}

impl Buffering {
    /// What it can be. `u32::MAX` leaves the choice to us.
    pub fn fit(self, spec: &Spec) -> Buffering {
        let frame = u32::try_from(spec.frame().unwrap_or(1)).unwrap_or(1).max(1);
        let whole = |bytes: u32| {
            let rest = bytes.checked_rem(frame).unwrap_or(0);
            bytes.saturating_sub(rest).max(frame)
        };
        let or = |bytes: u32, usual: u64| match bytes {
            0 | u32::MAX => spec.bytes(usual),
            bytes => bytes,
        };
        let shortest = spec.bytes(SHORTEST_TARGET);
        let most = self.most.min(MOST).max(shortest.min(MOST));
        let most = most.next_multiple_of(frame);
        let target = whole(or(self.target, USUAL_TARGET).max(shortest)).min(most);
        let least = whole(or(self.least, USUAL_LEAST).min(target / 2));
        let latest = target
            .saturating_sub(least)
            .saturating_add(frame)
            .min(target);
        let start = match self.start {
            0 => 0,
            start => whole(start.min(latest)),
        };
        Buffering {
            most,
            target,
            start,
            least,
        }
    }
}

/// What the program has to be told after a [`Stream::mix`].
#[derive(Debug, Default, Eq, PartialEq)]
pub struct News {
    pub has_started: bool,
    /// It ran dry there.
    pub is_dry: Option<i64>,
    /// The answer to this request.
    pub is_drained: Option<u32>,
}

pub struct Stream {
    /// For all programs.
    pub index: u32,
    /// Of its program.
    pub channel: u32,
    pub spec: Spec,
    pub map: Map,
    pub properties: Properties,
    /// One for each channel.
    volume: Vec<u32>,
    is_muted: bool,
    sides: Vec<[i64; 2]>,
    mixer: Mixer,
    resampler: Resampler,
    pub buffering: Buffering,
    /// The bytes from `read` on.
    waiting: VecDeque<u8>,
    /// Where the program writes, and where we are, in bytes since the beginning.
    pub write: i64,
    pub read: i64,
    /// What it was asked for and has not sent.
    asked: i64,
    is_corked: bool,
    /// It has to wait until there is enough to begin.
    is_filling: bool,
    /// It has begun, and what it sends is played at once.
    is_heard: bool,
    /// It was told that it ran dry.
    is_dry: bool,
    /// Since it began, or since it ran dry, in bytes. [`NEVER`]: it has not begun.
    pub played: u64,
    pub missed: u64,
    /// The request to say when all was played.
    drain: Option<u32>,
    /// Frames of ours until the last that the program sent is heard.
    left: usize,
}

impl Stream {
    pub fn new(index: u32, channel: u32, (spec, map): (Spec, Map), buffering: Buffering) -> Stream {
        let mut new = Stream {
            index,
            channel,
            spec,
            sides: map.sides(),
            map,
            properties: Properties::new(),
            volume: Vec::new(),
            is_muted: false,
            mixer: Mixer::new(spec),
            resampler: Resampler::new(spec.rate),
            buffering,
            waiting: VecDeque::new(),
            write: 0,
            read: 0,
            asked: buffering.target.into(),
            is_corked: false,
            is_filling: buffering.start > 0,
            is_heard: false,
            is_dry: false,
            played: 0,
            missed: NEVER,
            drain: None,
            left: 0,
        };
        new.set_volume(&[crate::format::NORMAL]);
        new
    }

    /// One for each channel, or one for all.
    pub fn set_volume(&mut self, volume: &[u32]) -> bool {
        let channels = usize::from(self.spec.channels);
        self.volume = match volume {
            [one] => core::iter::repeat_n(*one, channels).collect(),
            each if each.len() == channels => each.to_vec(),
            _ => return false,
        };
        self.level();
        true
    }

    pub fn volume(&self) -> &[u32] {
        &self.volume
    }

    pub fn set_muted(&mut self, is_muted: bool) {
        self.is_muted = is_muted;
        self.level();
    }

    pub fn is_muted(&self) -> bool {
        self.is_muted
    }

    fn level(&mut self) {
        let is_muted = self.is_muted;
        let gains = self.volume.iter();
        let gains = gains.map(|volume| if is_muted { 0 } else { gain(*volume) });
        self.mixer.set(&self.sides, gains, !self.is_heard);
    }

    fn frame(&self) -> usize {
        self.spec.frame().unwrap_or(1).max(1)
    }

    /// `offset` from where `seek` says. `None`: that cannot be. `Some(false)`: there was no room.
    pub fn write(&mut self, offset: i64, seek: u32, data: &[u8]) -> Option<bool> {
        let frame = i64::try_from(self.frame()).ok()?;
        let len = i64::try_from(data.len()).ok()?;
        if offset.checked_rem(frame) != Some(0) || len.checked_rem(frame) != Some(0) {
            return None;
        }
        let from = match seek {
            0 => self.write,
            1 => 0,
            2 => self.read,
            3 => self.end(),
            _ => return None,
        };
        let at = from.checked_add(offset)?;
        let end = at.checked_add(len)?;
        // A jump to a place does not count as sent, but one from where it was does.
        let sent = if seek == 0 {
            end.saturating_sub(self.write)
        } else {
            len
        };
        self.asked = self.asked.saturating_sub(sent);
        self.write = end;
        if end.saturating_sub(self.read) > self.buffering.most.into() {
            return Some(false);
        }
        // What is too late.
        let late = usize::try_from(self.read.saturating_sub(at)).unwrap_or(0);
        let data = data.get(late..).unwrap_or_default();
        let place = usize::try_from(at.saturating_sub(self.read)).unwrap_or(0);
        if self.waiting.len() < place && !data.is_empty() {
            self.waiting.resize(place, self.spec.format.silence());
        }
        // Over what is there, and after it.
        let known = self.waiting.len().saturating_sub(place).min(data.len());
        let (over, new) = data.split_at_checked(known).unwrap_or_default();
        for (to, from) in self.waiting.iter_mut().skip(place).zip(over) {
            *to = *from;
        }
        self.waiting.extend(new);
        Some(true)
    }

    fn end(&self) -> i64 {
        let waiting = i64::try_from(self.waiting.len()).unwrap_or(i64::MAX);
        self.read.saturating_add(waiting)
    }

    /// How much more the program should send.
    pub fn ask(&mut self) -> Option<u32> {
        let ahead = self.write.saturating_sub(self.read);
        let target = i64::from(self.buffering.target);
        let missing = target.saturating_sub(ahead).saturating_sub(self.asked);
        if missing < self.buffering.least.into() {
            return None;
        }
        self.asked = self.asked.saturating_add(missing);
        u32::try_from(missing).ok()
    }

    pub fn is_corked(&self) -> bool {
        self.is_corked
    }

    pub fn cork(&mut self, is_corked: bool) {
        self.is_corked = is_corked;
        if is_corked {
            self.stop();
        }
    }

    fn stop(&mut self) {
        self.is_heard = false;
        self.resampler.restart();
        (self.played, self.missed) = (0, NEVER);
    }

    /// Forget what was not played yet.
    pub fn flush(&mut self) {
        self.waiting.clear();
        self.write = self.read;
        self.resampler.restart();
        self.fill();
    }

    /// Wait until there is enough again.
    pub fn fill(&mut self) {
        self.is_filling = self.buffering.start > 0;
    }

    /// Begin with what there is.
    pub fn trigger(&mut self) {
        self.is_filling = false;
    }

    /// `false`: all was played already.
    pub fn drain(&mut self, request: u32) -> bool {
        if self.waiting.is_empty() && self.left == 0 {
            return false;
        }
        self.drain = Some(request);
        self.trigger();
        true
    }

    pub fn set_buffering(&mut self, buffering: Buffering) {
        self.buffering = buffering;
        if buffering.start == 0 {
            self.is_filling = false;
        }
    }

    pub fn set_rate(&mut self, rate: u32) {
        self.spec.rate = rate;
        self.resampler.set_rate(rate);
    }

    /// It has something to play now, or something to wait for.
    pub fn is_active(&self) -> bool {
        if self.is_corked {
            return false;
        }
        let is_enough = self.waiting.len() >= self.buffering.start as usize;
        let plays = !self.waiting.is_empty() && (!self.is_filling || is_enough);
        plays || self.is_heard || self.drain.is_some()
    }

    pub fn is_playing(&self) -> bool {
        self.is_heard && !self.is_corked
    }

    /// Add the next frames to `sums`. They are heard `delay` frames after the first of them would be.
    pub fn mix(&mut self, sums: &mut [[i64; 2]], delay: usize) -> News {
        let mut news = News::default();
        let count = sums.len();
        if self.is_corked {
            return news;
        }
        self.left = self.left.saturating_sub(count);
        if self.is_filling && self.waiting.len() >= self.buffering.start as usize {
            self.is_filling = false;
        }
        if !self.is_filling && !self.waiting.is_empty() && !self.is_heard {
            self.is_heard = true;
            self.is_dry = false;
            (self.played, self.missed) = (0, 0);
            news.has_started = true;
        }
        let frame = self.frame();
        if self.is_heard {
            let wanted = self.resampler.needs(count).saturating_mul(frame);
            let there = wanted.min(self.waiting.len());
            self.take(there);
            self.played = self.played.saturating_add(there as u64);
            let missing = wanted.saturating_sub(there);
            if missing > 0 {
                if self.drain.is_none() && !self.is_dry {
                    news.is_dry = Some(self.read);
                }
                self.is_dry = true;
                let silence = missing.checked_div(frame).unwrap_or(0);
                self.resampler.take((0..silence).map(|_| [0; 2]));
                if self.buffering.start > 0 {
                    self.is_heard = false;
                    self.is_filling = true;
                    (self.played, self.missed) = (0, 0);
                } else {
                    // Time goes on without it.
                    self.read = self.read.saturating_add(missing as i64);
                    self.played = self.played.saturating_add(missing as u64);
                }
            } else {
                self.is_dry = false;
            }
            if there > 0 {
                self.left = delay.saturating_add(count);
            }
        } else if self.missed != NEVER {
            let silent = count.saturating_mul(frame) as u64;
            self.missed = self.missed.saturating_add(silent);
        }
        // Also when it has just run dry: the last frames count some more after them.
        let mut sums = sums.iter_mut();
        self.resampler.give(count, |wide| {
            if let Some(sum) = sums.next() {
                for (sum, sample) in sum.iter_mut().zip(wide) {
                    *sum = sum.saturating_add(sample.into());
                }
            }
        });
        if self.waiting.is_empty() && self.left == 0 {
            news.is_drained = self.drain.take();
        }
        news
    }

    /// Give so many bytes to the resampler.
    fn take(&mut self, len: usize) {
        let frame = self.frame();
        let mut bytes = [0; FRAMES_TOGETHER];
        let together = bytes
            .len()
            .checked_div(frame)
            .unwrap_or(0)
            .saturating_mul(frame);
        let mut left = len;
        while left > 0 {
            let now = left.min(together);
            let Some(part) = bytes.get_mut(..now).filter(|part| !part.is_empty()) else {
                return;
            };
            for (to, from) in part.iter_mut().zip(self.waiting.drain(..now)) {
                *to = from;
            }
            let mixer = &mut self.mixer;
            let frames = part.chunks_exact(frame);
            let wide: &mut dyn Iterator<Item = Wide> = &mut frames.map(|frame| mixer.read(frame));
            self.resampler.take(wide);
            left = left.saturating_sub(now);
        }
        self.read = self.read.saturating_add(len as i64);
    }
}
