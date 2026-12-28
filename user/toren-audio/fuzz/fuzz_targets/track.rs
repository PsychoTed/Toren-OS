// SPDX-License-Identifier: MIT OR Apache-2.0
//! Any bytes as a file: it is refused, or it plays to its end, and a seek gives what playing up to there gives.
#![no_main]

use libfuzzer_sys::fuzz_target;
use toren_audio::{Frame, ReadError, Source, Track};

struct Bytes(Vec<u8>);

impl Source for Bytes {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError> {
        let from = usize::try_from(offset).ok().and_then(|o| self.0.get(o..));
        let from = from.unwrap_or(&[]);
        let count = from.len().min(buf.len());
        buf[..count].copy_from_slice(&from[..count]);
        Ok(count)
    }
}

fn rest(track: &mut Track) -> usize {
    let mut part: [Frame; 1000] = [[0; 2]; 1000];
    let mut all = 0;
    loop {
        let count = track.read(&mut part).unwrap();
        all += count;
        if count < part.len() {
            return all;
        }
    }
}

fuzz_target!(|data: &[u8]| {
    // The last two bytes say where to go.
    let Some((file, at)) = data.split_last_chunk::<2>() else {
        return;
    };
    let Ok(mut track) = Track::open(Bytes(file.to_vec())) else {
        return;
    };
    let all = rest(&mut track);
    assert!(track.length().exact);
    assert_eq!(track.length().frames, all as u64);
    assert_eq!(track.position(), all as u64);
    let at = usize::from(u16::from_le_bytes(*at)) % (all + 1);
    track.seek(at as u64).unwrap();
    assert_eq!(rest(&mut track), all - at);
});
