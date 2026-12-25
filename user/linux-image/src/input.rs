// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user types to a Linux program: one page that the launcher writes and the runtimes of the
//! programs read, and in which they say what is wanted of the terminal. The launcher also writes there how much
//! memory the machine has, which the programs cannot ask the kernel for.

use core::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

/// How many bytes can wait. A power of two, so that the counts can wrap.
const SIZE: usize = 2048;

/// The bit that the launcher raises in the notification of the programs' service when it has written.
pub const KEYS: u64 = 1;

/// Shared, at the start of a zeroed page. Both sides can write anything here at any time.
#[repr(C)]
pub struct Input {
    /// Bytes ever written, by the launcher.
    written: AtomicU32,
    /// Bytes ever read, by the runtime.
    read: AtomicU32,
    /// Not 0: nothing more comes after what is written.
    ended: AtomicU32,
    /// [`Mode`], by the runtime.
    mode: AtomicU32,
    /// Of the machine and what programs can still get, in bytes, by the launcher.
    memory: [AtomicU64; 2],
    bytes: [AtomicU8; SIZE],
}

/// What differs from a terminal that collects lines, shows them and is interrupted with Ctrl+C.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Mode {
    /// Each key goes to the program at once.
    pub raw: bool,
    /// What is typed is not shown.
    pub silent: bool,
    /// Ctrl+C is a key.
    pub no_interrupt: bool,
    /// Enter gives a carriage return.
    pub enter_return: bool,
}

impl Input {
    /// A page that is not shared.
    #[cfg(test)]
    fn new() -> Input {
        Input {
            written: AtomicU32::new(0),
            read: AtomicU32::new(0),
            ended: AtomicU32::new(0),
            mode: AtomicU32::new(0),
            memory: [const { AtomicU64::new(0) }; 2],
            bytes: [const { AtomicU8::new(0) }; SIZE],
        }
    }

    fn byte(&self, count: u32) -> Option<&AtomicU8> {
        self.bytes.get(count as usize % SIZE)
    }

    /// The launcher's side: the machine's memory and what programs can still get, in bytes. Programs that the user
    /// started can write here too, so it is only for them to go by.
    pub fn set_memory(&self, memory: [u64; 2]) {
        for (to, bytes) in self.memory.iter().zip(memory) {
            to.store(bytes, Ordering::Relaxed);
        }
    }

    /// The runtime's side. What is left is never more than there is.
    pub fn memory(&self) -> [u64; 2] {
        let [total, left] = self.memory.each_ref().map(|m| m.load(Ordering::Relaxed));
        [total, left.min(total)]
    }

    /// Whether a read would not wait: there is something, or there never will be.
    pub fn is_ready(&self) -> bool {
        self.ended.load(Ordering::Acquire) != 0
            || self.written.load(Ordering::Acquire) != self.read.load(Ordering::Relaxed)
    }

    pub fn mode(&self) -> Mode {
        let bits = self.mode.load(Ordering::Acquire);
        let [raw, silent, no_interrupt, enter_return] = [1, 2, 4, 8].map(|bit| bits & bit != 0);
        Mode {
            raw,
            silent,
            no_interrupt,
            enter_return,
        }
    }

    /// The runtime's side: for the keys that the launcher gets from now on.
    pub fn set_mode(&self, mode: Mode) {
        let bits = u32::from(mode.raw)
            | u32::from(mode.silent) << 1
            | u32::from(mode.no_interrupt) << 2
            | u32::from(mode.enter_return) << 3;
        self.mode.store(bits, Ordering::Release);
    }

    /// The runtime's side: drop what was not read.
    pub fn drop_waiting(&self) {
        let written = self.written.load(Ordering::Acquire);
        self.read.store(written, Ordering::Release);
    }

    /// The runtime's side: up to one line, as a terminal gives it. 0 if there is nothing. When several
    /// programs read, each byte goes to one of them.
    pub fn read(&self, buf: &mut [u8]) -> usize {
        loop {
            let from = self.read.load(Ordering::Acquire);
            let written = self.written.load(Ordering::Acquire);
            let mut at = from;
            let mut len = 0_usize;
            for to in &mut *buf {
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
            let taken = self
                .read
                .compare_exchange(from, at, Ordering::AcqRel, Ordering::Relaxed);
            if taken.is_ok() {
                return len;
            }
        }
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
    fn modes_and_dropped_input() {
        let (input, mut writer) = (Input::new(), Writer::default());
        assert_eq!(input.mode(), Mode::default());
        for bits in 0..16 {
            let mode = Mode {
                raw: bits & 1 != 0,
                silent: bits & 2 != 0,
                no_interrupt: bits & 4 != 0,
                enter_return: bits & 8 != 0,
            };
            input.set_mode(mode);
            assert_eq!(input.mode(), mode);
        }
        assert!(writer.write(&input, b"old"));
        input.drop_waiting();
        assert!(!input.is_ready());
        assert!(writer.write(&input, b"new"));
        let mut buf = [0; 10];
        assert_eq!(input.read(&mut buf), 3);
        assert_eq!(&buf[..3], b"new");
    }

    #[test]
    fn memory() {
        let input = Input::new();
        assert_eq!(input.memory(), [0, 0]);
        input.set_memory([8 << 30, 5 << 30]);
        assert_eq!(input.memory(), [8 << 30, 5 << 30]);
        input.set_memory([1 << 30, 2 << 30]);
        assert_eq!(input.memory(), [1 << 30, 1 << 30]);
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
