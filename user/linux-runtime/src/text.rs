// SPDX-License-Identifier: MIT OR Apache-2.0
//! Linux programs write bytes and the console takes text.

use alloc::string::String;
use alloc::vec::Vec;

/// One output stream, with the start of a character whose end was not written yet.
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
        let text = String::from_utf8_lossy(&self.0).into_owned();
        self.0 = rest;
        text
    }

    /// What is left when the program ends.
    pub fn finish(&mut self) -> String {
        String::from_utf8_lossy(&core::mem::take(&mut self.0)).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
