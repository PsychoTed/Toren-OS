// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user types to a Linux program: one page that the launcher writes and the runtime reads.

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

/// How many bytes can wait. A power of two, so that the counts can wrap.
const SIZE: usize = 2048;

/// Shared, at the start of a zeroed page. Both sides can write anything here at any time.
#[repr(C)]
pub struct Input {
    /// Bytes ever written, by the launcher.
    written: AtomicU32,
    /// Bytes ever read, by the runtime.
    read: AtomicU32,
    /// Not 0: nothing more comes after what is written.
    ended: AtomicU32,
    bytes: [AtomicU8; SIZE],
}

impl Input {
    /// A page that is not shared.
    #[cfg(test)]
    fn new() -> Input {
        Input {
            written: AtomicU32::new(0),
            read: AtomicU32::new(0),
            ended: AtomicU32::new(0),
            bytes: [const { AtomicU8::new(0) }; SIZE],
        }
    }

    fn byte(&self, count: u32) -> Option<&AtomicU8> {
        self.bytes.get(count as usize % SIZE)
    }

    /// Whether a read would not wait: there is something, or there never will be.
    pub fn is_ready(&self) -> bool {
        self.ended.load(Ordering::Acquire) != 0
            || self.written.load(Ordering::Acquire) != self.read.load(Ordering::Relaxed)
    }

    /// The runtime's side: up to one line, as a terminal gives it. 0 if there is nothing.
    pub fn read(&self, buf: &mut [u8]) -> usize {
        let written = self.written.load(Ordering::Acquire);
        let mut at = self.read.load(Ordering::Relaxed);
        let mut len = 0_usize;
        for to in buf {
            if at == written {
                break;
            }
            *to = self.byte(at).map_or(0, |b| b.load(Ordering::Relaxed));
            at = at.wrapping_add(1);
            len = len.saturating_add(1);
            if *to == b'\n' {
                break;
            }
        }
        self.read.store(at, Ordering::Release);
        len
    }
}

/// The launcher's side. It keeps its own count: the program can write to the page.
#[derive(Default)]
pub struct Writer {
    written: u32,
}

impl Writer {
    /// How many bytes wait. The program can make this wrong, but not larger than the page has.
    fn waiting(&self, input: &Input) -> usize {
        let waiting = self
            .written
            .wrapping_sub(input.read.load(Ordering::Acquire));
        (waiting as usize).min(SIZE)
    }

    pub fn room(&self, input: &Input) -> usize {
        SIZE.saturating_sub(self.waiting(input))
    }

    /// Write all of it, or nothing if there is no room.
    pub fn write(&mut self, input: &Input, data: &[u8]) -> bool {
        if self.room(input) < data.len() {
            return false;
        }
        for byte in data {
            if let Some(to) = input.byte(self.written) {
                to.store(*byte, Ordering::Relaxed);
            }
            self.written = self.written.wrapping_add(1);
        }
        input.written.store(self.written, Ordering::Release);
        true
    }

    /// Nothing more comes.
    pub fn end(&self, input: &Input) {
        input.ended.store(1, Ordering::Release);
    }

    /// Take back what a program that has ended did not read, from the start. Returns the length.
    pub fn take_back(&self, input: &Input, buf: &mut [u8]) -> usize {
        let waiting = self.waiting(input);
        let from = self.written.wrapping_sub(waiting as u32);
        let mut len = 0_usize;
        for (i, to) in (0..waiting as u32).zip(buf) {
            *to = input
                .byte(from.wrapping_add(i))
                .map_or(0, |b| b.load(Ordering::Relaxed));
            len = len.saturating_add(1);
        }
        len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let (input, mut writer) = (Input::new(), Writer::default());
        let mut buf = [0; 10];
        assert!(!input.is_ready());
        assert_eq!(input.read(&mut buf), 0);
        assert!(writer.write(&input, b"one\ntwo and more\n"));
        assert!(input.is_ready());
        let mut next = || {
            let n = input.read(&mut buf);
            buf[..n].to_vec()
        };
        assert_eq!(next(), b"one\n");
        assert_eq!(next(), b"two and mo");
        assert_eq!(next(), b"re\n");
        assert_eq!(next(), b"");
        assert!(!input.is_ready());
        writer.end(&input);
        assert!(input.is_ready());
        assert_eq!(next(), b"");
    }

    #[test]
    fn full_and_around_the_end() {
        let (input, mut writer) = (Input::new(), Writer::default());
        // So that the counts wrap as well.
        writer.written = u32::MAX - 100;
        input.written.store(writer.written, Ordering::Relaxed);
        input.read.store(writer.written, Ordering::Relaxed);
        let mut buf = [0; SIZE];
        for round in 100..120_u8 {
            assert!(writer.write(&input, &[round; 1500]));
            assert!(!writer.write(&input, &[0; 549]));
            assert_eq!(writer.room(&input), 548);
            assert_eq!(input.read(&mut buf), 1500);
            assert_eq!(buf[..1500], [round; 1500]);
        }
    }

    #[test]
    fn taken_back() {
        let (input, mut writer) = (Input::new(), Writer::default());
        assert!(writer.write(&input, b"used\nleft\n"));
        assert_eq!(input.read(&mut [0; 100]), 5);
        let mut buf = [0; 100];
        assert_eq!(writer.take_back(&input, &mut buf), 5);
        assert_eq!(&buf[..5], b"left\n");
        assert_eq!(writer.take_back(&input, &mut buf[..2]), 2);
    }

    /// The program writes what it likes to the page.
    #[test]
    fn hostile_counts() {
        let (input, mut writer) = (Input::new(), Writer::default());
        let mut buf = [0; 2 * SIZE];
        for read in [1, 5000, u32::MAX, 0x8000_0000] {
            input.read.store(read, Ordering::Relaxed);
            assert!(writer.room(&input) <= SIZE);
            assert!(writer.take_back(&input, &mut buf) <= SIZE);
            let _ = writer.write(&input, b"text");
        }
    }
}
