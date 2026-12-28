// SPDX-License-Identifier: MIT OR Apache-2.0
//! `sound`: the volume, and a tone for hearing whether there is sound (docs/SOUND.md).

use super::settings::SAVE_NS;
use super::{NORMAL, RED, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{Deadline, Endpoint, Error, clock_get};
use toren_settings::{Batch, Client, Value};
use toren_sound::{FRAMES, RATE, Stream, Volume, set_volume, volume};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// The stream's two objects.
const WINDOWS: [u64; 2] = [0x18_0000_0000, 0x18_1000_0000];
const SECONDS: u32 = 5;
/// Nobody takes the sound: the controller's driver is gone, or never plays.
const SILENCE_NS: u64 = 20_000_000_000;

impl Shell {
    /// `sound`: how loud it is; `sound <0-100>`, `sound off` and `sound on`; `sound test`: plays a tone.
    pub(super) fn sound(&mut self, args: &str) {
        let Some(service) = self.sound.map(Endpoint) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoSound));
            return;
        };
        let Ok((now, there)) = volume(service) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SoundBroken));
            return;
        };
        let args = args.trim();
        let wanted = match args {
            "" => now,
            "off" => Volume { muted: true, ..now },
            "on" => Volume {
                muted: false,
                ..now
            },
            "test" => return self.sound_test(service),
            number => match number.parse() {
                Ok(percent @ 0..=100) => Volume {
                    percent,
                    muted: false,
                },
                _ => {
                    out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SoundUsage));
                    return;
                }
            },
        };
        if wanted != now && set_volume(service, wanted).is_err() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SoundBroken));
            return;
        }
        let kept = wanted == now || self.keep_volume(wanted);
        out!(self, "{} {} %", self.t(Msg::SoundVolume), wanted.percent);
        if wanted.muted {
            out!(self, ", {}", self.t(Msg::SoundOff));
        }
        out!(self, "\n");
        if !there {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoSound));
        }
        if !kept {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SettingsFailed));
        }
    }

    /// For the next start. True without settings, too: then nothing is kept, and nobody expects it.
    fn keep_volume(&self, volume: Volume) -> bool {
        let values = [
            Value::SoundVolume(volume.percent),
            Value::SoundMuted(volume.muted),
        ];
        let Some(settings) = self.settings else {
            return true;
        };
        Batch::new(&values).is_ok_and(|batch| {
            let settings = Client(Endpoint(settings));
            settings.set_batch(batch, Self::deadline(SAVE_NS)).is_ok()
        })
    }

    fn sound_test(&mut self, service: Endpoint) {
        out!(self, "{}\n", self.t(Msg::SoundTest));
        if play_tone(service).is_err() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SoundBroken));
        }
    }
}

fn play_tone(service: Endpoint) -> Result<(), Error> {
    let mut stream = Stream::open(service, WINDOWS)?;
    let mut place = 0;
    let end = SECONDS * RATE;
    let mut heard = (0, clock_get()?);
    loop {
        while place < end {
            let mut part = [[0; 2]; 480];
            for (at, frame) in part.iter_mut().enumerate() {
                *frame = tone(place + at as u32);
            }
            let written = stream.write(&part)? as u32;
            place += written;
            if written < part.len() as u32 {
                break;
            }
        }
        if place >= end {
            stream.end()?;
        }
        let taken = place - stream.queued()?;
        if taken >= end {
            return Ok(());
        }
        let now = clock_get()?;
        if taken != heard.0 {
            heard = (taken, now);
        } else if now - heard.1 > SILENCE_NS {
            return Err(Error::TimedOut);
        }
        // Often enough: that is a third of what waits.
        match stream.wait(Deadline::At(
            now + u64::from(FRAMES / 3) * 1_000_000_000 / u64::from(RATE),
        )) {
            Ok(()) | Err(Error::TimedOut) => {}
            Err(error) => return Err(error),
        }
    }
}

/// 440 Hz at the left and 660 Hz at the right, not loud. tools/driver-vm/sound-tone.py finds them in a recording.
fn tone(frame: u32) -> [i16; 2] {
    // Both frequencies have whole steps in a wave of 2400.
    [22, 33].map(|step| wave(frame % 2400 * step % 2400))
}

/// A sine by Bhaskara's formula, which is wrong by less than two in a thousand.
fn wave(at: u32) -> i16 {
    const HALF: i64 = 1200;
    let x = i64::from(at) % HALF;
    let part = x * (HALF - x);
    let value = (8000 * 16 * part / (5 * HALF * HALF - 4 * part)) as i16;
    if i64::from(at) >= HALF { -value } else { value }
}
