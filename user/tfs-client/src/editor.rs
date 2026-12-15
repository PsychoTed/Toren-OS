// SPDX-License-Identifier: MIT OR Apache-2.0

pub const COLS: usize = 24;
pub const ROWS: usize = 5;
const HISTORY: usize = 64;
const LINE: usize = 1024;

pub struct Editor {
    line: [u8; LINE],
    len: usize,
    cursor: usize,
    history: [[char; COLS]; HISTORY],
    tail: usize,
    count: usize,
    column: usize,
    scroll: usize,
    shifts: u8,
}

impl Editor {
    pub const fn new() -> Self {
        Self {
            line: [0; LINE],
            len: 0,
            cursor: 0,
            history: [[' '; COLS]; HISTORY],
            tail: 0,
            count: 0,
            column: 0,
            scroll: 0,
            shifts: 0,
        }
    }

    pub fn key(&mut self, code: u16, pressed: bool) -> bool {
        match code {
            0 => {
                self.shifts = 0;
                self.clear_line();
            }
            0x2a | 0x36 => {
                let mask = if code == 0x2a { 1 } else { 2 };
                if pressed {
                    self.shifts |= mask
                } else {
                    self.shifts &= !mask
                }
                return false;
            }
            _ if !pressed => return false,
            0x1c | 0x11c => return true,
            0x14b => self.cursor = self.cursor.saturating_sub(1),
            0x14d => self.cursor = self.len.min(self.cursor + 1),
            0x147 => self.cursor = 0,
            0x14f => self.cursor = self.len,
            0x149 => {
                self.scroll = self
                    .count
                    .saturating_sub(ROWS - 1)
                    .min(self.scroll + ROWS - 1);
                return false;
            }
            0x151 => {
                self.scroll = self.scroll.saturating_sub(ROWS - 1);
                return false;
            }
            0x0e if self.cursor > 0 => {
                self.cursor -= 1;
                self.delete();
            }
            0x153 => self.delete(),
            _ => {
                if let Some(byte) = ascii(code, self.shifts != 0)
                    && self.len < LINE
                {
                    self.line
                        .copy_within(self.cursor..self.len, self.cursor + 1);
                    self.line[self.cursor] = byte;
                    self.cursor += 1;
                    self.len += 1;
                }
            }
        }
        self.scroll = 0;
        false
    }

    fn delete(&mut self) {
        if self.cursor < self.len {
            self.line
                .copy_within(self.cursor + 1..self.len, self.cursor);
            self.len -= 1;
        }
    }

    pub fn clear_line(&mut self) {
        self.len = 0;
        self.cursor = 0;
        self.scroll = 0;
    }

    pub fn take_line<'a>(&mut self, buffer: &'a mut [u8; LINE]) -> &'a str {
        let line = &mut buffer[..self.len];
        line.copy_from_slice(&self.line[..self.len]);
        self.clear_line();
        core::str::from_utf8(line).expect("input is ASCII")
    }

    pub fn output(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                self.newline();
            } else {
                if self.column == COLS {
                    self.newline();
                }
                self.history[self.tail][self.column] = if ch.is_control() { '?' } else { ch };
                self.column += 1;
            }
        }
    }

    fn newline(&mut self) {
        self.tail = (self.tail + 1) % HISTORY;
        self.count = (self.count + 1).min(HISTORY - 1);
        self.history[self.tail].fill(' ');
        self.column = 0;
    }

    pub fn finish_output(&mut self) {
        if self.column != 0 {
            self.newline();
        }
    }

    pub fn screen(&self) -> ([[char; COLS]; ROWS], Option<usize>) {
        let mut screen = [[' '; COLS]; ROWS];
        let count = (self.count - self.scroll).min(ROWS - 1);
        for back in 0..count {
            let index = (self.tail + HISTORY - 1 - self.scroll - back) % HISTORY;
            screen[ROWS - 2 - back] = self.history[index];
        }

        let start = (self.cursor + 2).saturating_sub(COLS - 1);
        let prompt = b"$ ";
        let text = prompt.iter().chain(&self.line[..self.len]).skip(start);
        for (cell, &byte) in screen[ROWS - 1].iter_mut().zip(text) {
            *cell = char::from(byte);
        }
        (
            screen,
            (self.scroll == 0).then_some(self.cursor + 2 - start),
        )
    }
}

fn ascii(code: u16, shift: bool) -> Option<u8> {
    let (keys, offset) = match code {
        0x02..=0x0d => (
            if shift {
                &b"!@#$%^&*()_+"[..]
            } else {
                b"1234567890-="
            },
            0x02,
        ),
        0x10..=0x1b => (
            if shift {
                &b"QWERTYUIOP{}"[..]
            } else {
                b"qwertyuiop[]"
            },
            0x10,
        ),
        0x1e..=0x29 => (
            if shift {
                &b"ASDFGHJKL:\"~"[..]
            } else {
                b"asdfghjkl;'`"
            },
            0x1e,
        ),
        0x2b..=0x35 => (
            if shift {
                &b"|ZXCVBNM<>?"[..]
            } else {
                b"\\zxcvbnm,./"
            },
            0x2b,
        ),
        0x39 => return Some(b' '),
        _ => return None,
    };
    keys.get(usize::from(code - offset)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_and_deletes_at_the_cursor() {
        let mut editor = Editor::new();
        for code in [0x1e, 0x2e, 0x14b, 0x30, 0x153, 0x14f, 0x2a, 0x20] {
            assert!(!editor.key(code, true));
        }
        assert!(editor.key(0x1c, true));
        assert_eq!(editor.take_line(&mut [0; LINE]), "abD");
        editor.clear_line();
        editor.key(0, false);
        editor.key(0x1e, true);
        assert_eq!(editor.take_line(&mut [0; LINE]), "a");
    }

    #[test]
    fn scrollback_is_bounded_and_keeps_recent_output() {
        let mut editor = Editor::new();
        for _ in 0..HISTORY * 2 {
            editor.output("old\n");
        }
        editor.output("hi");
        editor.finish_output();
        assert_eq!(editor.screen().0[ROWS - 2][..2], ['h', 'i']);
        editor.key(0x149, true);
        assert_eq!(editor.screen().0[ROWS - 2][..3], ['o', 'l', 'd']);
        editor.key(0x151, true);
        assert_eq!(editor.screen().0[ROWS - 2][..2], ['h', 'i']);
    }
}
