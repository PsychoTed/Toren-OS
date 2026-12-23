// SPDX-License-Identifier: MIT OR Apache-2.0
//! What Linux prints, as lines for our log. It could print anything, so only plain ASCII gets through.
//! The log can be saved and shown to others, so what tells one network card, base station or USB
//! device from all others is hidden (ADR-0046 section 2).

/// Fits the hardware log, with `linux: ` in front.
pub const MAX: usize = 190;

pub struct Lines {
    line: [u8; MAX],
    length: usize,
}

impl Lines {
    pub const fn new() -> Self {
        Self {
            line: [0; MAX],
            length: 0,
        }
    }

    /// Adds a byte. When it ends a line, or the line is full, the line goes to `print`.
    pub fn push(&mut self, byte: u8, print: impl FnOnce(&str)) {
        match byte {
            b'\n' => {
                print(str::from_utf8(&self.line[..self.length]).unwrap_or(""));
                self.length = 0;
            }
            b' '..=b'~' | b'\t' => {
                self.line[self.length] = if byte == b'\t' { b' ' } else { byte };
                self.length += 1;
                if self.length == MAX {
                    self.push(b'\n', print);
                }
            }
            _ => {}
        }
    }
}

/// Puts `x` over the last half of every network address (`00:11:22:33:44:55`; the first half is
/// the maker's), and over a USB device's serial number.
fn hide(line: &mut [u8]) {
    const ADDRESS: usize = 17;
    const SERIAL: &[u8] = b"SerialNumber: ";
    for at in 0..line.len().saturating_sub(ADDRESS - 1) {
        let address = &mut line[at..at + ADDRESS];
        let is_one = address.iter().enumerate().all(|(i, byte)| match i % 3 {
            2 => matches!(byte, b':' | b'-'),
            _ => byte.is_ascii_hexdigit(),
        });
        if is_one {
            for (i, byte) in address.iter_mut().enumerate().skip(ADDRESS / 2) {
                if i % 3 != 2 {
                    *byte = b'x';
                }
            }
        }
    }
    if let Some(at) = line.windows(SERIAL.len()).position(|w| w == SERIAL) {
        line[at + SERIAL.len()..].fill(b'x');
    }
}

/// The latest lines, in order, until somebody wants them. The oldest make room.
pub struct Held<'a> {
    bytes: &'a mut [u8],
    /// Where the oldest line starts, and how many bytes there are. Every line ends with a newline.
    start: usize,
    length: usize,
    lost: usize,
}

impl<'a> Held<'a> {
    /// `bytes` has room for a line of [`MAX`] at least.
    pub fn new(bytes: &'a mut [u8]) -> Self {
        Self {
            bytes,
            start: 0,
            length: 0,
            lost: 0,
        }
    }

    /// Keeps `line`, at most [`MAX`] bytes of it, without what [`hide`] hides.
    pub fn push(&mut self, line: &str) {
        let mut copy = [0; MAX];
        let line = &line.as_bytes()[..line.len().min(MAX)];
        let copy = &mut copy[..line.len()];
        copy.copy_from_slice(line);
        hide(copy);
        let line = &*copy;
        while self.length + line.len() + 1 > self.bytes.len() {
            if self.pop(&mut [0; MAX]).is_none() {
                return;
            }
            self.lost += 1;
        }
        for byte in line.iter().copied().chain(*b"\n") {
            let at = (self.start + self.length) % self.bytes.len();
            self.bytes[at] = byte;
            self.length += 1;
        }
    }

    /// Empties it into `print`, which hears first how many lines are gone.
    pub fn take(&mut self, mut print: impl FnMut(core::fmt::Arguments<'_>)) {
        let lost = core::mem::take(&mut self.lost);
        if lost > 0 {
            print(format_args!("({lost} earlier lines are gone)"));
        }
        let mut line = [0; MAX];
        while let Some(length) = self.pop(&mut line) {
            print(format_args!(
                "{}",
                str::from_utf8(&line[..length]).unwrap_or("")
            ));
        }
    }

    /// Moves the oldest line into `line`. Its length, without the newline.
    fn pop(&mut self, line: &mut [u8; MAX]) -> Option<usize> {
        let mut length = 0;
        while self.length > 0 {
            let byte = self.bytes[self.start];
            self.start = (self.start + 1) % self.bytes.len();
            self.length -= 1;
            if byte == b'\n' {
                return Some(length);
            }
            if let Some(place) = line.get_mut(length) {
                *place = byte;
                length += 1;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(input: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut lines = Lines::new();
        for byte in input {
            lines.push(*byte, |line| out.push(line.to_string()));
        }
        out
    }

    #[test]
    fn only_plain_text_gets_through() {
        assert_eq!(
            lines(b"one\r\n\x1b[31mtwo\xff\xc3\xa5\tx\nrest"),
            ["one", "[31mtwo x"]
        );
    }

    #[test]
    fn addresses_and_serial_numbers_are_hidden() {
        let mut bytes = [0; 400];
        let mut held = Held::new(&mut bytes);
        for line in lines(
            b"wlan0: joined 00:1a:2B:3c:4d:5e (try 1) 00-11-22-33-44-55\n\
                  usb 1-1: SerialNumber: 0123AB\n\
                  usb 1-1: New USB device strings: Mfr=1, Product=2, SerialNumber=3\n\
                  10:20:30 pci 0000:00:14.0\n",
        ) {
            held.push(&line);
        }
        assert_eq!(
            taken(&mut held),
            [
                "wlan0: joined 00:1a:2B:xx:xx:xx (try 1) 00-11-22-xx-xx-xx",
                "usb 1-1: SerialNumber: xxxxxx",
                "usb 1-1: New USB device strings: Mfr=1, Product=2, SerialNumber=3",
                "10:20:30 pci 0000:00:14.0",
            ]
        );
    }

    fn taken(held: &mut Held<'_>) -> Vec<String> {
        let mut out = Vec::new();
        held.take(|line| out.push(line.to_string()));
        out
    }

    #[test]
    fn the_latest_lines_are_held_until_taken() {
        let mut bytes = [0; 12];
        let mut held = Held::new(&mut bytes);
        assert!(taken(&mut held).is_empty());
        held.push("one");
        held.push("");
        assert_eq!(taken(&mut held), ["one", ""]);
        for line in ["two", "three", "four"] {
            held.push(line);
        }
        assert_eq!(
            taken(&mut held),
            ["(1 earlier lines are gone)", "three", "four"]
        );
        assert!(taken(&mut held).is_empty());
        held.push("longer than all of it");
        held.push("five");
        assert_eq!(taken(&mut held), ["five"]);
    }

    #[test]
    fn a_long_line_is_cut_in_pieces() {
        let out = lines(&[b'a'; 2 * MAX + 1]);
        assert_eq!(out.iter().map(String::len).collect::<Vec<_>>(), [MAX, MAX]);
    }
}
