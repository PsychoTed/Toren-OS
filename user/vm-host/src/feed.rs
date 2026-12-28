// SPDX-License-Identifier: MIT OR Apache-2.0
//! What `sound-service` mixes, on its way to the guest (docs/SOUND.md). The guest plays only while the service has something
//! to play, so that the controller and the computer can rest.

use crate::memory::Memory;
use crate::port::Port;
use crate::sound_link::{FRAME, Format, Report};
use crate::sound_pipe::{Stream, Summary, Tally};
use crate::sound_ring::{Broken, PLAYING, Reader};

/// 10 ms, and two of them in the controller's buffer. On the first real computer shorter ones were not late less often.
pub const FORMAT: Format = Format {
    period: 480,
    periods: 2,
};
const PERIOD: usize = FORMAT.period as usize;
/// The guest says something at least this often while it plays, or it hangs. Its start takes longer.
const SILENCE_NS: u64 = 5_000_000_000;
const START_NS: u64 = 60_000_000_000;
/// Before the next attempt after the guest could not play.
const PAUSE_NS: u64 = 5_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    Rests(Summary),
    /// Linux's error number, or 0 if it made no sense.
    Failed(u32),
    /// It says nothing any more.
    Hangs,
}

pub struct Feed {
    stream: Stream,
    tally: Tally,
    /// When the guest last said something, or was asked to play.
    heard: u64,
    started: bool,
    /// Nothing is tried before.
    pause: u64,
    /// A period on its way: a part of it may already be with the guest.
    part: [u8; PERIOD * FRAME],
    length: usize,
    /// Where in the stream the part begins.
    begin: usize,
}

impl Feed {
    pub fn new() -> Self {
        Self {
            stream: Stream::new(),
            tally: Tally::new(),
            heard: 0,
            started: false,
            pause: 0,
            part: [0; PERIOD * FRAME],
            length: 0,
            begin: 0,
        }
    }

    /// Moves what waits. Without the service there is no `sound`. Call it at least now and then.
    pub fn exchange(
        &mut self,
        port: &mut Port,
        ram: &mut impl Memory,
        sound: Option<&mut Reader>,
        now: u64,
    ) -> Result<Option<News>, Broken> {
        port.control(ram);
        let waiting = match &sound {
            Some(sound) => sound.waiting()? > 0,
            None => false,
        };
        let wanted = waiting
            || sound
                .as_ref()
                .is_some_and(|sound| sound.flags() & PLAYING != 0);
        if self.stream.is_closed() {
            if !waiting || now < self.pause {
                return Ok(None);
            }
            (self.heard, self.started) = (now, false);
        } else if !wanted {
            self.stream.close(port);
            return Ok(Some(News::Rests(self.tally.result())));
        }
        if self.stream.offer(port, ram, FORMAT) {
            self.tally = Tally::new();
            (self.length, self.begin) = (0, 0);
        }
        let limit = if self.started { SILENCE_NS } else { START_NS };
        if !self.stream.is_closed() && now.saturating_sub(self.heard) > limit {
            return Ok(Some(News::Hangs));
        }
        if !self.stream.plays(port) {
            return Ok(None);
        }
        while let Some(report) = self.stream.report(port, ram) {
            self.heard = now;
            match report {
                Some(Report::Started) => self.started = true,
                Some(Report::Played {
                    late,
                    missed,
                    starved,
                }) => self.tally.count(late, missed, starved),
                failed => {
                    self.stream.close(port);
                    self.pause = now.saturating_add(PAUSE_NS);
                    return Ok(Some(News::Failed(match failed {
                        Some(Report::Failed(error)) => error,
                        _ => 0,
                    })));
                }
            }
        }
        let Some(sound) = sound else { return Ok(None) };
        let mut broken = false;
        let (part, length, begin) = (&mut self.part, &mut self.length, &mut self.begin);
        self.stream.send(port, ram, |place, out| {
            if place == *begin + *length {
                let mut frames = [[0; 2]; PERIOD];
                let count = sound.read(&mut frames).unwrap_or_else(|Broken| {
                    broken = true;
                    0
                });
                for (bytes, [left, right]) in
                    part.as_chunks_mut::<FRAME>().0.iter_mut().zip(&frames)
                {
                    let ([l0, l1], [r0, r1]) = (left.to_le_bytes(), right.to_le_bytes());
                    *bytes = [l0, l1, r0, r1];
                }
                (*begin, *length) = (place, count * FRAME);
            }
            let piece = &part[place - *begin..*length];
            let piece = &piece[..piece.len().min(out.len())];
            out[..piece.len()].copy_from_slice(piece);
            piece.len()
        });
        if broken { Err(Broken) } else { Ok(None) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::tests::Guest;
    use crate::sound_ring::{BYTES, Writer};

    fn pair() -> (Writer, Reader) {
        let [a, b] = [(); 2].map(|()| {
            Box::leak(vec![0u64; BYTES / 8].into_boxed_slice())
                .as_mut_ptr()
                .cast::<u8>()
        });
        // SAFETY: both are zeroed, `BYTES` long, and stay.
        unsafe { (Writer::new(a, b), Reader::new(b, a)) }
    }

    #[test]
    fn sound_reaches_the_guest_in_order_and_then_it_rests() {
        let (mut writer, mut reader) = pair();
        let (mut feed, mut guest) = (Feed::new(), Guest::new("sound"));
        let mut exchange = |guest: &mut Guest, reader: &mut Reader, now| {
            feed.exchange(&mut guest.port, &mut guest.ram, Some(reader), now)
        };
        // Nothing to play: our end stays closed, however long it takes.
        assert_eq!(exchange(&mut guest, &mut reader, 1 << 40), Ok(None));
        let sound: Vec<[i16; 2]> = (0..1000).map(|n| [n, -n]).collect();
        writer.write(&sound).unwrap();
        writer.set_flags(PLAYING);
        let now = 2 << 40;
        assert_eq!(exchange(&mut guest, &mut reader, now), Ok(None));
        guest.open();
        let mut got = Vec::new();
        loop {
            let at = guest.room();
            let before = reader.waiting().unwrap();
            exchange(&mut guest, &mut reader, now).unwrap();
            let length = guest.used();
            if length == 0 {
                break;
            }
            got.extend_from_slice(guest.heard(at, length));
            assert!(before >= reader.waiting().unwrap());
        }
        assert_eq!(got[..Format::SIZE], FORMAT.encode());
        let bytes: Vec<u8> = sound
            .iter()
            .flat_map(|[l, r]| [l.to_le_bytes(), r.to_le_bytes()].concat())
            .collect();
        assert!(got[Format::SIZE..] == bytes);

        let played = Report::Played {
            late: 48,
            missed: 0,
            starved: 0,
        };
        guest.write(&Report::Started.encode());
        guest.write(&played.encode());
        assert_eq!(exchange(&mut guest, &mut reader, now), Ok(None));
        writer.set_flags(0);
        assert!(matches!(
            exchange(&mut guest, &mut reader, now),
            Ok(Some(News::Rests(Summary {
                played: 1,
                mean: 1000,
                ..
            })))
        ));
        guest.close();
        assert_eq!(exchange(&mut guest, &mut reader, now), Ok(None));
    }

    #[test]
    fn a_guest_that_hangs_or_cannot_play_is_found() {
        let (mut writer, mut reader) = pair();
        writer.write(&[[1, 1]; 960]).unwrap();
        let (mut feed, mut guest) = (Feed::new(), Guest::new("sound"));
        let mut exchange = |guest: &mut Guest, now| {
            feed.exchange(&mut guest.port, &mut guest.ram, Some(&mut reader), now)
        };
        assert_eq!(exchange(&mut guest, 7), Ok(None));
        guest.open();
        guest.write(&Report::Failed(19).encode());
        assert_eq!(exchange(&mut guest, 8), Ok(Some(News::Failed(19))));
        guest.close();
        // Not at once again.
        assert_eq!(exchange(&mut guest, 9), Ok(None));
        let again = 8 + PAUSE_NS;
        assert_eq!(exchange(&mut guest, again), Ok(None));
        assert_eq!(exchange(&mut guest, again + START_NS), Ok(None));
        assert_eq!(
            exchange(&mut guest, again + START_NS + 1),
            Ok(Some(News::Hangs))
        );
    }
}
