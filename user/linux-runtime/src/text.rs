// SPDX-License-Identifier: MIT OR Apache-2.0
//! Linux programs write bytes and the console takes text.

use alloc::string::String;
use alloc::vec::Vec;

/// One output stream, with the start of a character or an escape sequence whose end was not written yet.
#[derive(Default)]
pub struct Output(Vec<u8>);

impl Output {
    /// The text that is complete after `data`. Bytes that are no text become U+FFFD.
    pub fn write(&mut self, data: &[u8]) -> String {
        self.0.extend_from_slice(data);
        let keep = match self.0.utf8_chunks().last() {
            Some(last)
                if core::str::from_utf8(last.invalid()).is_err_and(|e| e.error_len().is_none()) =>
            {
                last.invalid().len()
            }
            _ => 0,
        };
        let rest = self.0.split_off(self.0.len() - keep);
        let mut text = String::from_utf8_lossy(&self.0).into_owned();
        // The console takes a sequence only whole.
        let started = text.rfind('\x1b').and_then(|at| text.get(at..));
        let held = started.filter(|s| is_started(s)).map_or(0, str::len);
        self.0 = text.split_off(text.len() - held).into_bytes();
        self.0.extend(rest);
        text
    }

    /// What is left when the program ends.
    pub fn finish(&mut self) -> String {
        String::from_utf8_lossy(&core::mem::take(&mut self.0)).into_owned()
    }
}

/// Whether `text`, from an ESC on, is the start of `ESC [ parameters final`. One that is longer than any that the
/// console honours is not held back.
fn is_started(text: &str) -> bool {
    match text.as_bytes() {
        [_] => true,
        [_, b'[', parameters @ ..] => {
            parameters.len() <= 32 && parameters.iter().all(|b| matches!(b, b' '..=b'?'))
        }
        _ => false,
    }
}

/// `text` for the console: Backspace only moves the cursor, as on Linux. The console's own erases.
pub fn for_console(text: &str) -> String {
    text.replace('\x08', "\x1b[D")
}

/// A program's `name` as Toren takes it (`libtoren::own_label`), at most `longest` characters: `?` for each character that is not printable
/// ASCII. Never empty, or the program would keep the name of the one that it was before `execve`.
pub fn label(name: &[u8], longest: usize) -> String {
    let is_start = |byte: &&u8| !matches!(byte, 0x80..=0xbf);
    let name = name.trim_ascii().iter().filter(is_start);
    let mut label: String = name
        .map(|&byte| match byte {
            b' '..=b'~' => char::from(byte),
            _ => '?',
        })
        .take(longest)
        .collect();
    label.truncate(label.trim_end().len());
    if label.is_empty() {
        label.push('?');
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_program_has_a_label() {
        let label = |name: &[u8]| label(name, 32);
        assert_eq!(label(b"Web Content"), "Web Content");
        assert_eq!(label("räksmörgås".as_bytes()), "r?ksm?rg?s");
        // Cut in the middle of a character, as Linux does.
        assert_eq!(label(b"14 characters.\xc3"), "14 characters.?");
        assert_eq!(label(b" a\n\x1b[1mb "), "a??[1mb");
        for nothing in [&b""[..], b"  ", b"\x80"] {
            assert_eq!(label(nothing), "?");
        }
        let cut = [[b'x'; 31].as_slice(), b" y"].concat();
        assert_eq!(label(&cut), "x".repeat(31));
    }

    #[test]
    fn sequences_can_come_in_pieces() {
        let mut out = Output::default();
        assert_eq!(out.write(b"a\x1b"), "a");
        assert_eq!(out.write(b"[1;"), "");
        assert_eq!(out.write(b"2H\xc3"), "\x1b[1;2H");
        assert_eq!(out.write(b"\xa5\x1b[3"), "å");
        assert_eq!(out.write(b"mb\x1bc"), "\x1b[3mb\x1bc");
        let long = [b"\x1b[", [b'1'; 33].as_slice()].concat();
        assert_eq!(out.write(&long).len(), 35);
        assert_eq!(out.write(b"\x1b["), "");
        assert_eq!(out.finish(), "\x1b[");
        assert_eq!(for_console("ab\x08c"), "ab\x1b[Dc");
    }

    #[test]
    fn characters_can_come_in_pieces() {
        let mut out = Output::default();
        assert_eq!(out.write(b"a\xc3"), "a");
        assert_eq!(out.write(b"\xa5b"), "åb");
        assert_eq!(out.write(b"\xf0\x9f"), "");
        assert_eq!(out.write(b"\x98"), "");
        assert_eq!(out.write(b"\x80!"), "😀!");
        assert_eq!(out.write(b"\xffx\xc3"), "\u{fffd}x");
        assert_eq!(out.write(b"y"), "\u{fffd}y");
        assert_eq!(out.finish(), "");
        assert_eq!(out.write(b"\xe2\x82"), "");
        assert_eq!(out.finish(), "\u{fffd}");
    }
}
