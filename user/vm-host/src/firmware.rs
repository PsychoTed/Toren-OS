// SPDX-License-Identifier: MIT OR Apache-2.0
//! Gives Linux the firmware that a network card needs, when its driver asks for it. All files together would not fit into
//! the guest's memory.
//!
//! The port `firmware` carries, from the guest: the length of a file's name (a byte) and the name, as Linux knows it. To the
//! guest: the file's length (`u32`, big-endian) and the file, compressed with zstd. Length 0: there is no such file.
//!
//! The files are in a `cpio` archive ("newc") that comes with the guest, each named with `.zst` at the end.

use crate::memory::Memory;
use crate::port::Port;

/// Before the name in the archive: a mark and 13 numbers of eight hexadecimal digits.
const HEADER: usize = 110;
const MARK: &[u8] = b"070701";
const END: &[u8] = b"TRAILER!!!";
const ENDING: &[u8] = b".zst";
const NAME_MAX: usize = u8::MAX as usize;

struct Answer<'a> {
    length: [u8; 4],
    file: &'a [u8],
    /// Of both together.
    sent: usize,
}

pub struct Firmware<'a> {
    archive: &'a [u8],
    /// The length and the name, as far as they have come.
    asked: [u8; 1 + NAME_MAX],
    filled: usize,
    answer: Option<Answer<'a>>,
}

impl<'a> Firmware<'a> {
    pub fn new(archive: &'a [u8]) -> Self {
        Self {
            archive,
            asked: [0; 1 + NAME_MAX],
            filled: 0,
            answer: None,
        }
    }

    /// Moves what waits.
    pub fn exchange(&mut self, port: &mut Port, ram: &mut impl Memory) {
        port.control(ram);
        if !port.opened() {
            // The next program that opens it starts from the beginning.
            (self.filled, self.answer) = (0, None);
            return;
        }
        loop {
            if let Some(answer) = &mut self.answer {
                let rest = match answer.length.get(answer.sent..) {
                    Some(rest) if !rest.is_empty() => rest,
                    _ => &answer.file[answer.sent - answer.length.len()..],
                };
                if !rest.is_empty() {
                    match port.send(ram, rest) {
                        0 => return,
                        sent => answer.sent += sent,
                    }
                    continue;
                }
                self.answer = None;
            }
            let wanted = 1 + if self.filled == 0 {
                0
            } else {
                usize::from(self.asked[0])
            };
            let came = port.receive(ram, &mut self.asked[self.filled..wanted]);
            self.filled += came;
            if self.filled == 1 + usize::from(self.asked[0]) && self.filled > 0 {
                let file = find(self.archive, &self.asked[1..self.filled]).unwrap_or(&[]);
                self.answer = Some(Answer {
                    length: (file.len() as u32).to_be_bytes(),
                    file,
                    sent: 0,
                });
                self.filled = 0;
            } else if came == 0 {
                return;
            }
        }
    }
}

/// The file `name` with [`ENDING`] in the archive.
fn find<'a>(archive: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut at = 0usize;
    loop {
        let header = archive.get(at..)?.get(..HEADER)?;
        if !header.starts_with(MARK) {
            return None;
        }
        let number = |index: usize| {
            let digits = &header[MARK.len() + 8 * index..][..8];
            usize::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()
        };
        let (length, name_length) = (number(6)?, number(11)?);
        let name_at = at + HEADER;
        let file_at = name_at.checked_add(name_length)?.next_multiple_of(4);
        // Ends with a zero.
        let found = archive.get(name_at..)?.get(..name_length.checked_sub(1)?)?;
        if found == END {
            return None;
        }
        let file = archive.get(file_at..)?.get(..length)?;
        if found.strip_suffix(ENDING) == Some(name) {
            return Some(file);
        }
        at = (file_at + length).next_multiple_of(4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::tests::Guest;

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, file) in files.iter().chain(&[("TRAILER!!!", &[][..])]) {
            out.extend(MARK);
            for index in 0..13 {
                let number = match index {
                    6 => file.len(),
                    11 => name.len() + 1,
                    _ => 0,
                };
                out.extend(format!("{number:08X}").bytes());
            }
            out.extend(name.bytes());
            out.push(0);
            out.resize(out.len().next_multiple_of(4), 0);
            out.extend(*file);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out.resize(out.len().next_multiple_of(4096), 0);
        out
    }

    #[test]
    fn files_are_found_by_name() {
        let archive = archive(&[
            ("a.bin.zst", b"first"),
            ("maker/b.bin.zst", b"second!"),
            ("LICENCE", b"terms"),
        ]);
        assert_eq!(find(&archive, b"a.bin"), Some(&b"first"[..]));
        assert_eq!(find(&archive, b"maker/b.bin"), Some(&b"second!"[..]));
        for other in [&b"b.bin"[..], b"", b"a.bin.zst", b"LICENCE", b"TRAILER!!!"] {
            assert_eq!(find(&archive, other), None);
        }
        // Whatever is wrong with an archive, nothing is read outside it.
        for end in 0..archive.len() {
            find(&archive[..end], b"maker/b.bin");
        }
        for at in 0..HEADER {
            let mut broken = archive.clone();
            broken[at] = b'F';
            find(&broken, b"maker/b.bin");
        }
        assert_eq!(find(&[], b"a.bin"), None);
    }

    #[test]
    fn the_guest_asks_and_gets_the_file_in_pieces() {
        let long: Vec<u8> = (0..900).map(|n| n as u8).collect();
        let archive = archive(&[("long.zst", &long)]);
        let mut guest = Guest::new("firmware");
        let mut firmware = Firmware::new(&archive);
        guest.open();
        // The request in two parts, and right behind it one for a file that is not there.
        guest.write(b"\x04lo");
        firmware.exchange(&mut guest.port, &mut guest.ram);
        guest.write(b"ng\x05other");
        let heard = [(); 3].map(|()| guest.room());
        firmware.exchange(&mut guest.port, &mut guest.ram);
        assert_eq!(guest.heard(heard[0], 4), 900u32.to_be_bytes());
        assert_eq!(guest.heard(heard[1], 900), long);
        assert_eq!(guest.heard(heard[2], 5), [0; 5]);
        // Without a buffer the answer waits for the next one.
        guest.write(b"\x04long");
        firmware.exchange(&mut guest.port, &mut guest.ram);
        let heard = guest.room();
        firmware.exchange(&mut guest.port, &mut guest.ram);
        assert_eq!(guest.heard(heard, 4), 900u32.to_be_bytes());
    }
}
