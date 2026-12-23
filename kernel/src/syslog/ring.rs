// SPDX-License-Identifier: MIT OR Apache-2.0
//! A log's lines in a fixed buffer. The first ones, from the start of the machine, stay for good;
//! after them the newest push the oldest out. Pure logic, also compiled for the build host
//! (tools/kernel-host-tests).

/// The longest text of one record in bytes; a longer line becomes several records.
pub const MAX_TEXT: usize = 200;
/// The longest source name kept.
pub const MAX_SOURCE: usize = 24;
/// Time u64, pid u32, source length u8, text length u8.
const HEADER: usize = 14;
/// The smallest buffer that holds any record.
pub const MIN_BUFFER: usize = HEADER + MAX_SOURCE + MAX_TEXT;
/// The first lines get at most one part in this many of the buffer.
const FIRST_PART: usize = 4;

/// What a program's line shows instead of the value of `serial="..."`.
const SERIAL: &[u8] = b"serial=\"";
const HIDDEN: &str = "(hidden)";

/// Where the records are in a buffer that the caller keeps and always passes in the same.
pub struct Ring {
    /// How many bytes at the front of the buffer, and how many records, that stay for good. Both are
    /// 0 until `full`, when no more fit there. What follows is about the rest of the buffer.
    head: usize,
    head_lines: u64,
    full: bool,
    /// The oldest record, and how many bytes all records take.
    start: usize,
    used: usize,
    /// How many records came before the oldest, and how many there have been. A record's number is one
    /// more than how many came before it (and an empty ring is all zeros, so it takes no room in
    /// the kernel's file).
    first: u64,
    next: u64,
    /// The newest record, while its line has not ended.
    open: Option<Open>,
}

#[derive(Clone, Copy)]
struct Open {
    at: usize,
    pid: u32,
    len: usize,
}

/// One record, copied out.
pub struct Line {
    pub seq: u64,
    pub time_ms: u64,
    pub pid: u32,
    source: ([u8; MAX_SOURCE], usize),
    text: ([u8; MAX_TEXT], usize),
}

impl Line {
    pub fn source(&self) -> &str {
        core::str::from_utf8(&self.source.0[..self.source.1]).unwrap_or("?")
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.text.0[..self.text.1]).unwrap_or("?")
    }
}

/// Who writes, and when.
#[derive(Clone, Copy)]
pub struct Origin<'a> {
    pub time_ms: u64,
    /// 0 is the kernel.
    pub pid: u32,
    pub source: &'a str,
}

impl Ring {
    pub const fn new() -> Ring {
        Ring { head: 0, head_lines: 0, full: false, start: 0, used: 0, first: 0, next: 0, open: None }
    }

    /// The number of the next line to come.
    pub fn next(&self) -> u64 {
        self.next + 1
    }

    /// Add `text`, which can hold several lines or a part of one: a part goes on the same line as
    /// the part before it if nobody else wrote in between. Escape sequences and control characters
    /// are left out, and so are empty lines and the value of `serial="..."`.
    pub fn write(&mut self, buf: &mut [u8], from: Origin, text: &str) {
        let mut piece = [0u8; MAX_TEXT];
        let mut len = 0;
        let mut matched = 0;
        let mut hiding = false;
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\n' => {
                    self.append(buf, from, &piece[..len]);
                    self.open = None;
                    (len, matched, hiding) = (0, 0, false);
                    continue;
                }
                '\x1b' => {
                    skip_escape(&mut chars);
                    continue;
                }
                '"' if hiding => hiding = false,
                _ if hiding || (c.is_control() && c != '\t') => continue,
                _ => {}
            }
            // Room for the character, and for `HIDDEN` after it.
            if len + 4 + HIDDEN.len() > MAX_TEXT {
                self.append(buf, from, &piece[..len]);
                len = 0;
            }
            let c = if c == '\t' { ' ' } else { c };
            len += c.encode_utf8(&mut piece[len..]).len();
            matched = match SERIAL.get(matched) {
                Some(&b) if c == b as char => matched + 1,
                _ => usize::from(c == 's'),
            };
            if matched == SERIAL.len() {
                piece[len..len + HIDDEN.len()].copy_from_slice(HIDDEN.as_bytes());
                len += HIDDEN.len();
                matched = 0;
                hiding = true;
            }
        }
        self.append(buf, from, &piece[..len]);
    }

    /// Every line from number `seq` on, oldest first. The numbers have a gap where lines are gone.
    pub fn read(&self, buf: &[u8], seq: u64, f: &mut dyn FnMut(&Line)) {
        let (head, rest) = buf.split_at(self.head);
        Self::read_part(head, 0, 0..self.head_lines, seq, f);
        Self::read_part(rest, self.start, self.first..self.next, seq, f);
    }

    fn read_part(buf: &[u8], mut at: usize, lines: core::ops::Range<u64>, seq: u64, f: &mut dyn FnMut(&Line)) {
        for n in lines {
            let line = get(buf, at, n + 1);
            at = (at + HEADER + line.source.1 + line.text.1) % buf.len();
            if line.seq >= seq {
                f(&line);
            }
        }
    }

    fn append(&mut self, buf: &mut [u8], from: Origin, text: &[u8]) {
        if text.is_empty() || buf.len() < MIN_BUFFER {
            return;
        }
        let mut end = from.source.len().min(MAX_SOURCE);
        while !from.source.is_char_boundary(end) {
            end -= 1;
        }
        let source = &from.source.as_bytes()[..end];
        let size = HEADER + source.len() + text.len();
        let room = if buf.len() < 2 * MIN_BUFFER { 0 } else { buf.len() / FIRST_PART };
        if !self.full && self.used + size > room {
            // What is there stays, but for a line that has not ended: it begins the rest.
            let rest = self.open.map_or(self.used, |open| open.at);
            self.first = self.next - u64::from(self.open.is_some());
            (self.head, self.head_lines, self.full) = (rest, self.first, true);
            self.used -= rest;
            self.open = self.open.map(|open| Open { at: 0, ..open });
        }
        let buf = &mut buf[self.head..];
        if let Some(open) = self.open
            && open.pid == from.pid
            && open.len + text.len() <= MAX_TEXT
        {
            // Never the open one itself: with this text it still fits in `MIN_BUFFER`.
            self.make_room(buf, text.len());
            let len = open.len + text.len();
            put(buf, open.at + HEADER - 1, &[len as u8]);
            put(buf, self.start + self.used, text);
            self.used += text.len();
            self.open = Some(Open { len, ..open });
            return;
        }
        self.make_room(buf, size);
        let at = (self.start + self.used) % buf.len();
        put(buf, at, &from.time_ms.to_le_bytes());
        put(buf, at + 8, &from.pid.to_le_bytes());
        put(buf, at + 12, &[source.len() as u8, text.len() as u8]);
        put(buf, at + HEADER, source);
        put(buf, at + HEADER + source.len(), text);
        self.used += size;
        self.next += 1;
        self.open = Some(Open { at, pid: from.pid, len: text.len() });
    }

    fn make_room(&mut self, buf: &[u8], size: usize) {
        while self.first < self.next && self.used + size > buf.len() {
            let line = get(buf, self.start, 0);
            let old = HEADER + line.source.1 + line.text.1;
            self.start = (self.start + old) % buf.len();
            self.used -= old;
            self.first += 1;
        }
    }
}

/// The rest of an escape sequence whose `ESC` is read: up to the final byte after `[`, else one
/// character.
fn skip_escape(chars: &mut core::str::Chars) {
    if chars.next() == Some('[') {
        for c in chars.by_ref() {
            if ('@'..='~').contains(&c) {
                break;
            }
        }
    }
}

fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
    let size = buf.len();
    for (i, &b) in bytes.iter().enumerate() {
        buf[(at + i) % size] = b;
    }
}

fn take(buf: &[u8], at: usize, out: &mut [u8]) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = buf[(at + i) % buf.len()];
    }
}

fn get(buf: &[u8], at: usize, seq: u64) -> Line {
    let (mut time, mut pid, mut lens) = ([0; 8], [0; 4], [0; 2]);
    take(buf, at, &mut time);
    take(buf, at + 8, &mut pid);
    take(buf, at + 12, &mut lens);
    let (source_len, text_len) = (usize::from(lens[0]), usize::from(lens[1]));
    let mut line = Line {
        seq,
        time_ms: u64::from_le_bytes(time),
        pid: u32::from_le_bytes(pid),
        source: ([0; MAX_SOURCE], source_len),
        text: ([0; MAX_TEXT], text_len),
    };
    take(buf, at + HEADER, &mut line.source.0[..source_len]);
    take(buf, at + HEADER + source_len, &mut line.text.0[..text_len]);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    const KERNEL: Origin = Origin { time_ms: 7, pid: 0, source: "kernel" };
    const DRIVER: Origin = Origin { time_ms: 9, pid: 3, source: "ahci-driver" };

    fn lines(ring: &Ring, buf: &[u8], seq: u64) -> Vec<(u64, u32, String, String)> {
        let mut all = Vec::new();
        ring.read(buf, seq, &mut |l| all.push((l.seq, l.pid, l.source().into(), l.text().into())));
        all
    }

    fn texts(ring: &Ring, buf: &[u8]) -> Vec<String> {
        lines(ring, buf, 0).into_iter().map(|l| l.3).collect()
    }

    #[test]
    fn parts_join_into_lines_unless_another_writes_between() {
        let (mut ring, mut buf) = (Ring::new(), [0; 1024]);
        for part in ["a ", "b", "\n", "\n", "c\nd"] {
            ring.write(&mut buf, KERNEL, part);
        }
        ring.write(&mut buf, DRIVER, "driver\n");
        ring.write(&mut buf, KERNEL, "e\n");
        let got = lines(&ring, &buf, 2);
        assert_eq!(texts(&ring, &buf), ["a b", "c", "d", "driver", "e"]);
        assert_eq!(got[0], (2, 0, "kernel".into(), "c".into()));
        assert_eq!(got[2], (4, 3, "ahci-driver".into(), "driver".into()));
        assert_eq!(ring.next(), 6);
    }

    #[test]
    fn escapes_controls_and_serial_numbers_are_left_out() {
        let (mut ring, mut buf) = (Ring::new(), [0; 1024]);
        ring.write(&mut buf, KERNEL, "\x1b[1;91mred\x1b[0m\x07\r å\tb\n");
        ring.write(&mut buf, DRIVER, "disk model=\"M\" sserial=\"S3 X\" size=1\n");
        ring.write(&mut buf, DRIVER, "serial=\"never closed\nnext\n");
        ring.write(&mut buf, DRIVER, "\x1b[");
        assert_eq!(
            texts(&ring, &buf),
            ["red å b", "disk model=\"M\" sserial=\"(hidden)\" size=1", "serial=\"(hidden)", "next"]
        );
    }

    #[test]
    fn a_long_line_is_split_and_loses_nothing() {
        let (mut ring, mut buf) = (Ring::new(), [0; 4096]);
        let long: String = "åäö1".chars().cycle().take(500).collect();
        ring.write(&mut buf, KERNEL, &long);
        assert_eq!(texts(&ring, &buf).concat(), long);
        // A serial number at any place in it stays hidden.
        for pad in 0..MAX_TEXT + 20 {
            let (mut ring, mut buf) = (Ring::new(), [0; 4096]);
            ring.write(&mut buf, DRIVER, &format!("{}serial=\"SECRET\" end\n", "x".repeat(pad)));
            let all = texts(&ring, &buf).concat();
            assert!(!all.contains("SECRET") && all.ends_with("serial=\"(hidden)\" end"), "{pad}: {all}");
        }
    }

    #[test]
    fn the_first_lines_stay_and_then_the_oldest_go_at_every_buffer_size() {
        for size in [0, 1, MIN_BUFFER - 1] {
            let (mut ring, mut buf) = (Ring::new(), vec![0; size]);
            ring.write(&mut buf, KERNEL, "no room\n");
            assert_eq!(ring.next(), 1);
        }
        for size in MIN_BUFFER..6 * MIN_BUFFER {
            let (mut ring, mut buf) = (Ring::new(), vec![0; size]);
            let mut all = Vec::new();
            for i in 0..200usize {
                let text = format!("{i}:{}", "y".repeat(i * 7 % 190));
                // In two parts, so an open record grows while old ones go.
                let (a, b) = text.split_at(text.len() / 2);
                let from = if i % 3 == 0 { DRIVER } else { KERNEL };
                ring.write(&mut buf, from, a);
                ring.write(&mut buf, from, b);
                ring.write(&mut buf, from, "\n");
                all.push(text);
                let kept = lines(&ring, &buf, 0);
                let first = kept.iter().zip(1..).take_while(|(l, n)| l.0 == *n).count();
                let (head, tail) = kept.split_at(first);
                assert!(head.iter().zip(&all).all(|(l, text)| l.3 == *text), "size {size}, line {i}");
                assert!(kept.last().is_some_and(|l| l.0 == i as u64 + 1), "size {size}, line {i}");
                for (l, next) in tail.iter().zip(tail.iter().skip(1)) {
                    assert_eq!(l.0 + 1, next.0, "size {size}, line {i}: only one gap");
                }
                assert!(tail.iter().all(|l| l.3 == all[l.0 as usize - 1]), "size {size}, line {i}");
                assert_eq!(ring.next(), i as u64 + 2);
            }
            // The first line is there still, unless the buffer is too small to be split.
            assert_eq!(texts(&ring, &buf)[0] == all[0], size >= 2 * MIN_BUFFER, "size {size}");
        }
    }
}
