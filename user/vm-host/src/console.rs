// SPDX-License-Identifier: MIT OR Apache-2.0
//! What Linux prints, as lines for our log. It could print anything, so only plain ASCII gets through.

const MAX: usize = 200;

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
    fn a_long_line_is_cut_in_pieces() {
        let out = lines(&[b'a'; 2 * MAX + 1]);
        assert_eq!(out.iter().map(String::len).collect::<Vec<_>>(), [MAX, MAX]);
    }
}
