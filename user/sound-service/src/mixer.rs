// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mixer: a period of every stream, added up and made as loud as the user wants.

use crate::protocol::Volume;
use crate::ring::{Broken, ENDED, FRAMES, Frame, RATE, Reader, Writer};

/// Programs that play at the same time.
pub const STREAMS: usize = 16;
/// Periods that wait for the controller's driver, which has some more with the controller.
const AHEAD: u32 = 2;
/// The controller goes on for so long without any sound: starting it takes a while, and can be heard.
const REST: u32 = 5 * RATE;
/// Mixed at a time.
const PART: usize = 256;
/// Loudness 1.
const FULL: i64 = 1 << 24;

/// What the ear takes for `percent` of full loudness: the third power. 50 % is 18 dB below full.
fn gain(volume: Volume) -> i64 {
    if volume.muted {
        return 0;
    }
    i64::from(volume.percent).pow(3) * FULL / 1_000_000
}

pub struct Mixer {
    /// The loudness of the last frame. It moves to that of the volume over a part, or a step could be heard.
    gain: i64,
    /// Frames of nothing since the last sound.
    quiet: u32,
    running: bool,
}

/// What became of a stream.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Fate {
    /// Nothing was taken from it.
    #[default]
    Waits,
    /// Its program can write more.
    Took,
    /// It has ended, or its program broke the protocol.
    Over,
}

impl Mixer {
    pub fn new(volume: Volume) -> Self {
        Self {
            gain: gain(volume),
            quiet: 0,
            running: false,
        }
    }

    /// The controller should run.
    pub fn running(&self) -> bool {
        self.running
    }

    /// Another controller, which does not run yet.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Fills up what waits for the controller, which takes `period` frames at a time. `true`: there is something new for
    /// its driver.
    pub fn mix(
        &mut self,
        (streams, silent): (&mut [Option<Reader>; STREAMS], &[bool; STREAMS]),
        fates: &mut [Fate; STREAMS],
        volume: Volume,
        out: &mut Writer,
        period: u32,
    ) -> Result<bool, Broken> {
        let mut sound = false;
        for (stream, fate) in streams.iter().zip(fates.iter_mut()) {
            let Some(stream) = stream else { continue };
            match stream.waiting() {
                Ok(0) if stream.flags() & ENDED != 0 => *fate = Fate::Over,
                Ok(0) => {}
                Ok(_) => sound = true,
                Err(Broken) => *fate = Fate::Over,
            }
        }
        if !self.running {
            if !sound {
                return Ok(false);
            }
            (self.running, self.quiet, self.gain) = (true, 0, gain(volume));
        }
        let mut left = (AHEAD * period).min(FRAMES).saturating_sub(out.queued()?);
        // Whole periods, so that a program that comes a little later is not cut into.
        left -= left % period;
        if left == 0 {
            return Ok(false);
        }
        while left > 0 {
            let length = PART.min(left as usize);
            let part = &mut [[0; 2]; PART][..length];
            let heard = self.part((&mut *streams, silent), fates, volume, part);
            self.quiet = if heard {
                0
            } else {
                self.quiet.saturating_add(length as u32)
            };
            out.write(part)?;
            left -= length as u32;
        }
        if self.quiet >= REST {
            self.running = false;
        }
        Ok(true)
    }

    /// Up to [`PART`] frames. `false`: nobody had any.
    fn part(
        &mut self,
        (streams, silent): (&mut [Option<Reader>; STREAMS], &[bool; STREAMS]),
        fates: &mut [Fate; STREAMS],
        volume: Volume,
        out: &mut [Frame],
    ) -> bool {
        let mut sum = [[0i32; 2]; PART];
        let mut heard = false;
        let streams = streams.iter_mut().zip(silent);
        for ((stream, silent), fate) in streams.zip(fates.iter_mut()) {
            let Some(stream) = stream.as_mut().filter(|_| *fate != Fate::Over) else {
                continue;
            };
            let mut sound = [[0; 2]; PART];
            match stream.read(&mut sound[..out.len()]) {
                Ok(0) => {}
                Ok(count) => {
                    // Also a silent one: the controller is the clock that it plays by.
                    heard = true;
                    *fate = Fate::Took;
                    if *silent {
                        continue;
                    }
                    for (sum, frame) in sum.iter_mut().zip(&sound[..count]) {
                        sum[0] += i32::from(frame[0]);
                        sum[1] += i32::from(frame[1]);
                    }
                }
                Err(Broken) => *fate = Fate::Over,
            }
        }
        let (from, to, length) = (self.gain, gain(volume), out.len() as i64);
        for (at, (out, sum)) in out.iter_mut().zip(&sum).enumerate() {
            let gain = from + (to - from) * (at as i64 + 1) / length;
            *out = sum.map(|sample| {
                // To the nearest. More than fits stays at the edge.
                let loud = (i64::from(sample) * gain + FULL / 2) >> 24;
                loud.clamp(i16::MIN.into(), i16::MAX.into()) as i16
            });
        }
        self.gain = to;
        heard
    }
}
