// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user types to a Linux program: one page that the launcher writes and the runtimes of the
//! programs read, and in which they say what is wanted of the terminal. The launcher also writes there how much
//! memory the machine has, which the programs cannot ask the kernel for.

use core::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

/// How many bytes can wait. A power of two, so that the counts can wrap.
const SIZE: usize = 2048;

/// The longest that [`Input::give_document`] takes: an app's id and a path with a file's name, which have at most 255 bytes.
const DOCUMENT: usize = 544;
/// The longest name of a file, and so of an app's folder, which is its id.
pub const NAME: usize = 255;
/// The argument of an app's program that stands for the path in [`Input::give_document`], if there is one when it starts.
pub const FILE: &str = "%f";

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
    /// How many processors the machine has, by the launcher, before the programs start. 0: it does not know.
    processors: AtomicU32,
    bytes: [AtomicU8; SIZE],
    /// How long [`Self::document`] is. 0: the launcher can write there. Else the runtime can read it.
    document_len: AtomicU32,
    document: [AtomicU8; DOCUMENT],
    /// The id of the app that the programs belong to, and zeros. By the launcher, before they start.
    app: [AtomicU8; NAME],
    /// What its folder in the user's Downloads is called, and zeros. By the launcher too, before they start.
    downloads: [AtomicU8; NAME],
}

// The page that both sides map.
const _: () = assert!(size_of::<Input>() <= 4096);

/// A file of the user's that an app is to open.
pub struct Document {
    bytes: [u8; DOCUMENT],
    id: usize,
    len: usize,
}

impl Document {
    /// The app's id.
    pub fn id(&self) -> &[u8] {
        &self.bytes[..self.id]
    }

    /// Where the app finds the file.
    pub fn path(&self) -> &[u8] {
        self.bytes[self.id..self.len].get(1..).unwrap_or_default()
    }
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
            processors: AtomicU32::new(0),
            bytes: [const { AtomicU8::new(0) }; SIZE],
            document_len: AtomicU32::new(0),
            document: [const { AtomicU8::new(0) }; DOCUMENT],
            app: [const { AtomicU8::new(0) }; NAME],
            downloads: [const { AtomicU8::new(0) }; NAME],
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

    /// The launcher's side, before the programs start.
    pub fn set_processors(&self, count: u32) {
        self.processors.store(count, Ordering::Relaxed);
    }

    /// The runtime's side: how many processors the machine has, at least one. Later the programs can have changed it.
    pub fn processors(&self) -> u32 {
        self.processors.load(Ordering::Relaxed).max(1)
    }

    /// The launcher's side, before the programs start.
    pub fn set_app(&self, id: &str) {
        for (to, byte) in self.app.iter().zip(id.bytes()) {
            to.store(byte, Ordering::Relaxed);
        }
    }

    /// The runtime's side: the app's id, a name without a `/`, if it has one. Later the programs can have changed it.
    pub fn app<'a>(&self, buf: &'a mut [u8; NAME]) -> Option<&'a [u8]> {
        for (to, byte) in buf.iter_mut().zip(&self.app) {
            *to = byte.load(Ordering::Relaxed);
        }
        let id = buf.split(|byte| *byte == 0).next()?;
        let fits = |byte: &u8| byte.is_ascii_alphanumeric() || b"._-+".contains(byte);
        (!id.is_empty() && !id.starts_with(b".") && id.iter().all(fits)).then_some(id)
    }

    /// The launcher's side, before the programs start.
    pub fn set_downloads(&self, name: &str) {
        for (to, byte) in self.downloads.iter().zip(name.bytes()) {
            to.store(byte, Ordering::Relaxed);
        }
    }

    /// The runtime's side: what the app's folder in the user's Downloads is called, if it has one. Later the programs can have
    /// changed it.
    pub fn downloads<'a>(&self, buf: &'a mut [u8; NAME]) -> Option<&'a str> {
        for (to, byte) in buf.iter_mut().zip(&self.downloads) {
            *to = byte.load(Ordering::Relaxed);
        }
        let name = core::str::from_utf8(buf.split(|byte| *byte == 0).next()?).ok()?;
        (!name.is_empty()).then_some(name)
    }

    /// The launcher's side: a file of the user's that the app is to open, as the app's id, a line feed and the path where the
    /// app finds it. `false`: it does not fit, or the last one was not taken yet.
    pub fn give_document(&self, id: &str, path: &str) -> bool {
        let len = id.len().saturating_add(1).saturating_add(path.len());
        if len > DOCUMENT || self.document_len.load(Ordering::Acquire) != 0 {
            return false;
        }
        let bytes = id
            .bytes()
            .chain(core::iter::once(b'\n'))
            .chain(path.bytes());
        for (to, byte) in self.document.iter().zip(bytes) {
            to.store(byte, Ordering::Relaxed);
        }
        self.document_len.store(len as u32, Ordering::Release);
        true
    }

    /// The runtime's side: take it. The programs can write here too, so it is only for them to go by.
    pub fn take_document(&self) -> Option<Document> {
        let len = self.document_len.load(Ordering::Acquire) as usize;
        let from = self.document.get(..len).filter(|from| !from.is_empty())?;
        let mut bytes = [0; DOCUMENT];
        for (to, byte) in bytes.iter_mut().zip(from) {
            *to = byte.load(Ordering::Relaxed);
        }
        self.document_len.store(0, Ordering::Release);
        let id = bytes[..len].iter().position(|byte| *byte == b'\n')?;
        Some(Document { bytes, id, len })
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
    fn the_folder_for_downloads_is_told() {
        let mut buf = [0; NAME];
        for name in ["Hello World", "Påsk", &"x".repeat(NAME)] {
            let input = Input::new();
            assert_eq!(input.downloads(&mut buf), None);
            input.set_downloads(name);
            assert_eq!(input.downloads(&mut buf), Some(name));
        }
    }

    #[test]
    fn one_document_at_a_time() {
        let input = Input::new();
        assert!(input.take_document().is_none());
        assert!(input.give_document("a.b.C", "/picked/1/a b.txt"));
        assert!(!input.give_document("a.b.C", "/picked/2/c"));
        let taken = input.take_document().unwrap();
        assert_eq!(
            (taken.id(), taken.path()),
            (&b"a.b.C"[..], &b"/picked/1/a b.txt"[..])
        );
        assert!(input.take_document().is_none());
        let long = "x".repeat(255);
        assert!(input.give_document(&long, &["/picked/4294967295/", &long].concat()));
        assert!(input.take_document().is_some());
        assert!(!input.give_document(&long, &long.repeat(2)));
        // What the programs write there does no harm.
        input.document_len.store(u32::MAX, Ordering::Relaxed);
        assert!(input.take_document().is_none());
    }

    #[test]
    fn the_app() {
        let mut buf = [0; NAME];
        for (id, expected) in [
            ("", None),
            ("org.a.B-c_2", Some(&b"org.a.B-c_2"[..])),
            ("../x", None),
            ("a/b", None),
        ] {
            let input = Input::new();
            input.set_app(id);
            assert_eq!(input.downloads(&mut [0; NAME]), None);
            assert_eq!(input.app(&mut buf), expected, "{id}");
        }
        let (input, long) = (Input::new(), "x".repeat(300));
        input.set_app(&long);
        assert_eq!(input.app(&mut buf), Some(&long.as_bytes()[..NAME]));
    }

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
    fn processors() {
        let input = Input::new();
        assert_eq!(input.processors(), 1);
        input.set_processors(16);
        assert_eq!(input.processors(), 16);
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
