// SPDX-License-Identifier: MIT OR Apache-2.0
//! Linux programs' sound: the sound server that they connect to, in the service that they share. As with their windows
//! (`windows.rs`), a thread of its own that starts with the first program that connects, and nothing that a program could use
//! itself.
//!
//! `linux/pulse` knows PulseAudio's protocol, and mixes what all programs of the command play. It goes to Toren's sound service
//! as one stream (docs/SOUND.md), which is only there while something plays.

use super::SOUND;
use super::lock::new_notification;
use super::service::{SERVICE, Service, start_thread};
use alloc::format;
use alloc::vec::Vec;
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, clock_get, debug_write};
use toren_linux::shared::{FromProgram, Served};
use toren_linux::{HostError, Server};
use toren_pulse::{Frame, Program, RATE, Sound};
use toren_sound::Stream;

/// In the notification that the thread waits for: a program did something. The sound service raises another bit.
pub const PROGRAMS: u64 = 1;
/// So often in a row a program is read before the others get their turn.
const TURNS: usize = 16;
/// Frames that are mixed at once: as many as the sound service takes.
const PERIOD: usize = 480;
/// This much is kept ready for the sound service: enough for a thread that other programs keep waiting.
const AHEAD: usize = 6 * PERIOD;
/// From the sound service to the loudspeakers (docs/SOUND.md).
const BEYOND: usize = 6 * PERIOD;
/// How long there is silence before the stream ends, in nanoseconds. A new one takes a moment.
const PAUSE: u64 = 2_000_000_000;
/// How long the sound service may take nothing: then there is nothing to play on now, and programs go on without.
const STUCK: u64 = 2_000_000_000;
/// And how long until it is tried again.
const AGAIN: u64 = 5_000_000_000;

libtoren::thread_entry!("linux_sound_entry", serve);

unsafe extern "C" {
    fn linux_sound_entry();
}

/// Start the thread. The answer is what to raise when [`PROGRAMS`] did something.
pub fn start(service: Endpoint) -> Result<Notification, Error> {
    let events = new_notification()?;
    let arg = u64::from(service.0.raw()) | u64::from(events.0.raw()) << 32;
    // SAFETY: the service has no other thread in this place, and this one never ends.
    unsafe { start_thread(3, linux_sound_entry as *const () as u64, arg)? };
    Ok(events)
}

/// Work with what the programs share.
fn with_service<R>(work: impl FnOnce(&mut Service) -> R) -> R {
    let mut service = SERVICE.take();
    let result = work(&mut service);
    service.wake_others();
    result
}

extern "C" fn serve(arg: u64) -> ! {
    let handles = [arg as u32, (arg >> 32) as u32].map(Handle::from_raw);
    let [Ok(service), Ok(events)] = handles else {
        super::fail("the sound server has no capabilities");
    };
    let events = Notification(events);
    let mut output = Output::new(Endpoint(service), events);
    let mut sound = Sound::new();
    let mut programs: Vec<(Served, Program)> = Vec::new();
    loop {
        let mut again = false;
        while let Some(program) = with_service(|service| service.group.accept_for(Server::Sound)) {
            let number = sound.connect(program.program());
            programs.push((program, number));
        }
        for (program, number) in &programs {
            sound.set_delay(output.delay());
            match receive(&mut sound, program, *number) {
                Ok(more) => again |= more,
                Err(_) => sound.end(*number),
            }
        }
        let until = output.play(&mut sound);
        // Those who are gone can leave something to say to the others.
        loop {
            for (program, number) in &programs {
                if send(&mut sound, program, *number).is_err() {
                    sound.end(*number);
                }
            }
            let has_ended = |(_, number): &mut (Served, Program)| sound.has_ended(*number);
            let ended: Vec<_> = programs.extract_if(.., has_ended).collect();
            if ended.is_empty() {
                break;
            }
            for (program, number) in ended {
                sound.disconnect(number);
                with_service(|service| service.group.disconnect(program));
            }
        }
        // It stays raised for what came since.
        let _ = events.wait(if again { Deadline::Now } else { until });
    }
}

/// Returns whether there can be more.
fn receive(sound: &mut Sound, program: &Served, number: Program) -> Result<bool, HostError> {
    let mut data = [0; 16 << 10];
    for _ in 0..TURNS {
        if sound.has_ended(number) {
            return Ok(false);
        }
        let received = with_service(|service| {
            let received = service.group.receive_from(program, &mut data);
            match received {
                FromProgram::Data(len, files) => {
                    // Nothing in the protocol that programs are offered sends files.
                    for file in files.into_iter().flatten() {
                        service.group.release_sent_file(file);
                    }
                    Ok(len)
                }
                FromProgram::Nothing => Ok(0),
                FromProgram::End => Err(HostError::Broken),
            }
        });
        match received? {
            0 => return Ok(false),
            len => sound.receive(number, data.get(..len).unwrap_or_default()),
        }
    }
    Ok(true)
}

fn send(sound: &mut Sound, program: &Served, number: Program) -> Result<(), HostError> {
    while !sound.output(number).is_empty() {
        let output = sound.output(number);
        match with_service(|service| service.group.send_to(program, output, &[]))? {
            0 => break,
            len => sound.sent(number, len),
        }
    }
    Ok(())
}

/// Where the sound goes.
struct Output {
    service: Endpoint,
    events: Notification,
    to: To,
    /// When something last played.
    played: u64,
}

enum To {
    /// Nothing plays.
    Nowhere,
    Service {
        stream: Stream,
        /// What waited there at the last look, and since when.
        queued: usize,
        since: u64,
    },
    /// There is nothing to play on. Programs hear nothing of it, and their sound goes by the clock. So a video goes on.
    Clock {
        /// Until here it was taken.
        at: u64,
        /// When to try the service again.
        until: u64,
    },
}

fn frames(ns: u64) -> usize {
    (ns / 1000 * u64::from(RATE) / 1_000_000) as usize
}

fn time(frames: usize) -> u64 {
    frames as u64 * 1_000_000_000 / u64::from(RATE)
}

fn now() -> u64 {
    clock_get().unwrap_or(0)
}

impl Output {
    fn new(service: Endpoint, events: Notification) -> Output {
        Output {
            service,
            events,
            to: To::Nowhere,
            played: 0,
        }
    }

    /// How long it takes until what is mixed next is heard, in frames.
    fn delay(&self) -> usize {
        match &self.to {
            // As in `open`.
            To::Nowhere => AHEAD + BEYOND,
            To::Service { queued, since, .. } => {
                // The service takes a period at a time, and the loudspeakers go on meanwhile.
                let gone = frames(now().saturating_sub(*since)).min(PERIOD);
                queued + BEYOND - gone
            }
            To::Clock { at, .. } => {
                (AHEAD + BEYOND).saturating_sub(frames(now().saturating_sub(*at)))
            }
        }
    }

    /// A stream, with silence to begin with: so nobody has to have a lot of sound ready at once.
    fn open(&self, now: u64) -> To {
        let opened = Stream::open_with(self.service, SOUND, self.events);
        let filled = opened.and_then(|mut stream| {
            stream.write(&[[0; 2]; AHEAD])?;
            Ok(stream)
        });
        match filled {
            Ok(stream) => To::Service {
                stream,
                queued: AHEAD,
                since: now,
            },
            Err(e) => self.without(now, &format!("{e:?}")),
        }
    }

    fn without(&self, now: u64, why: &str) -> To {
        let _ = debug_write(&format!("linux: nothing to play sound on ({why})\n"));
        To::Clock {
            at: now,
            until: now.saturating_add(AGAIN),
        }
    }

    /// Mix what has to be ready now. Returns when to come back without a reason, if at all.
    fn play(&mut self, sound: &mut Sound) -> Deadline {
        let now = now();
        if sound.is_active() {
            self.played = now;
            match self.to {
                To::Nowhere => self.to = self.open(now),
                To::Clock { until, .. } if until <= now => self.to = self.open(now),
                _ => {}
            }
        } else if now.saturating_sub(self.played) >= PAUSE {
            // Only silence is left in it.
            self.to = To::Nowhere;
        }
        let mut part: [Frame; PERIOD] = [[0; 2]; PERIOD];
        let lost = match &mut self.to {
            To::Nowhere => return Deadline::Never,
            To::Clock { at, .. } => {
                while now.saturating_sub(*at) >= time(PERIOD) {
                    *at += time(PERIOD);
                    sound.set_delay(AHEAD + BEYOND);
                    sound.mix(&mut part);
                }
                return Deadline::At(at.saturating_add(time(PERIOD)));
            }
            To::Service {
                stream,
                queued,
                since,
            } => match fill(stream, sound, &mut part) {
                Ok((left, filled)) => {
                    // It took something, or was given something after it had taken all.
                    if left != *queued {
                        *since = now;
                    }
                    *queued = filled;
                    if now.saturating_sub(*since) < STUCK {
                        return Deadline::At(now.saturating_add(STUCK));
                    }
                    "it takes nothing".into()
                }
                Err(e) => format!("{e:?}"),
            },
        };
        self.to = self.without(now, &lost);
        Deadline::Now
    }
}

/// Returns how much of what was there is left, and how much is there now.
fn fill(
    stream: &mut Stream,
    sound: &mut Sound,
    part: &mut [Frame; PERIOD],
) -> Result<(usize, usize), Error> {
    let left = stream.queued()? as usize;
    let mut queued = left;
    while queued < AHEAD {
        sound.set_delay(queued + BEYOND);
        sound.mix(part);
        stream.write(part)?;
        queued += PERIOD;
    }
    Ok((left, queued))
}
