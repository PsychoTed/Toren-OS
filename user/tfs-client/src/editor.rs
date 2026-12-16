// SPDX-License-Identifier: MIT OR Apache-2.0

pub const COLS: usize = 24;
pub const ROWS: usize = 5;
pub const MAX_COLS: usize = 120;
pub const MAX_ROWS: usize = 40;
const HISTORY: usize = 64;
const LINE: usize = 1024;

pub struct Editor {
    line: [u8; LINE],
    len: usize,
    cursor: usize,
    history: [[char; MAX_COLS]; HISTORY],
    lengths: [u8; HISTORY],
    soft: [bool; HISTORY],
    pub cols: usize,
    pub rows: usize,
    tail: usize,
    count: usize,
    column: usize,
    scroll: usize,
    shifts: u8,
    controls: u8,
    alt: bool,
    altgr: bool,
    swedish: bool,
}

impl Editor {
    pub const fn new() -> Self {
        Self {
            line: [0; LINE],
            len: 0,
            cursor: 0,
            history: [[' '; MAX_COLS]; HISTORY],
            lengths: [0; HISTORY],
            soft: [false; HISTORY],
            cols: COLS,
            rows: ROWS,
            tail: 0,
            count: 0,
            column: 0,
            scroll: 0,
            shifts: 0,
            controls: 0,
            alt: false,
            altgr: false,
            swedish: false,
        }
    }

    pub fn key(&mut self, code: u16, pressed: bool) -> bool {
        match code {
            0 => {
                self.shifts = 0;
                self.controls = 0;
                self.alt = false;
                self.altgr = false;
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
            0x1d | 0x11d => {
                let mask = if code == 0x1d { 1 } else { 2 };
                if pressed {
                    self.controls |= mask;
                } else {
                    self.controls &= !mask;
                }
                return false;
            }
            0x38 => {
                self.alt = pressed;
                return false;
            }
            0x138 => {
                self.altgr = pressed;
                return false;
            }
            _ if !pressed || self.alt => return false,
            _ if self.altgr => {
                if self.swedish
                    && self.controls == 0
                    && let Some(ch) = swedish(code, false, true)
                {
                    self.insert(ch);
                    self.scroll = 0;
                }
                return false;
            }
            0x2e if self.controls != 0 => self.clear_line(),
            _ if self.controls != 0 => return false,
            0x1c | 0x11c => return true,
            0x14b => self.cursor = self.previous_char(),
            0x14d => self.cursor += self.next_char_len(),
            0x147 => self.cursor = 0,
            0x14f => self.cursor = self.len,
            0x149 => {
                self.scroll = self
                    .history_rows()
                    .saturating_sub(self.rows - 1)
                    .min(self.scroll + self.rows - 1);
                return false;
            }
            0x151 => {
                self.scroll = self.scroll.saturating_sub(self.rows - 1);
                return false;
            }
            0x0e if self.cursor > 0 => {
                self.cursor = self.previous_char();
                self.delete();
            }
            0x153 => self.delete(),
            _ => {
                let shifted = self.shifts != 0;
                let ch = if self.swedish {
                    swedish(code, shifted, false)
                } else {
                    ascii(code, shifted).map(char::from)
                };
                if let Some(ch) = ch {
                    self.insert(ch);
                }
            }
        }
        self.scroll = 0;
        false
    }

    pub fn set_swedish(&mut self) {
        self.swedish = true;
    }

    fn line(&self) -> &str {
        core::str::from_utf8(&self.line[..self.len])
            .expect("the editor inserts complete UTF-8 characters")
    }

    fn previous_char(&self) -> usize {
        self.line()[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(offset, _)| offset)
    }

    fn next_char_len(&self) -> usize {
        self.line()[self.cursor..]
            .chars()
            .next()
            .map_or(0, char::len_utf8)
    }

    fn insert(&mut self, ch: char) {
        let size = ch.len_utf8();
        if self.len + size <= LINE {
            self.line
                .copy_within(self.cursor..self.len, self.cursor + size);
            ch.encode_utf8(&mut self.line[self.cursor..self.cursor + size]);
            self.cursor += size;
            self.len += size;
        }
    }

    fn delete(&mut self) {
        let size = self.next_char_len();
        if size != 0 {
            self.line
                .copy_within(self.cursor + size..self.len, self.cursor);
            self.len -= size;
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
        core::str::from_utf8(line).expect("input is UTF-8")
    }

    pub fn output(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                self.newline(false);
            } else {
                if self.column == MAX_COLS {
                    self.newline(true);
                }
                self.history[self.tail][self.column] = display_char(ch);
                self.column += 1;
            }
        }
    }

    fn newline(&mut self, soft: bool) {
        self.lengths[self.tail] = self.column as u8;
        self.soft[self.tail] = soft;
        self.tail = (self.tail + 1) % HISTORY;
        self.count = (self.count + 1).min(HISTORY - 1);
        self.history[self.tail].fill(' ');
        self.column = 0;
    }

    pub fn finish_output(&mut self) {
        if self.column != 0 {
            self.newline(false);
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.cols = cols;
        self.rows = rows;
        self.scroll = self
            .scroll
            .min(self.history_rows().saturating_sub(rows - 1));
    }

    fn history_rows(&self) -> usize {
        self.visit_history(|_, _, _| {})
    }

    /// Lay out stored text anew at the current column count. Only explicit
    /// newlines end logical lines; storage chunks can split them anywhere.
    fn visit_history(&self, mut cell: impl FnMut(usize, usize, char)) -> usize {
        let first = (self.tail + HISTORY - self.count) % HISTORY;
        let (mut row, mut col) = (0, 0);
        for offset in 0..self.count {
            let index = (first + offset) % HISTORY;
            for &ch in &self.history[index][..usize::from(self.lengths[index])] {
                if col == self.cols {
                    row += 1;
                    col = 0;
                }
                cell(row, col, ch);
                col += 1;
            }
            if !self.soft[index] || offset + 1 == self.count {
                row += 1;
                col = 0;
            }
        }
        row
    }

    pub fn screen_into(&self, screen: &mut [[char; MAX_COLS]; MAX_ROWS]) -> Option<usize> {
        screen[..self.rows].fill([' '; MAX_COLS]);
        let end = self.history_rows().saturating_sub(self.scroll);
        let start = end.saturating_sub(self.rows - 1);
        let padding = (self.rows - 1) - (end - start);
        self.visit_history(|row, col, ch| {
            if (start..end).contains(&row) {
                screen[padding + row - start][col] = ch;
            }
        });

        let column = self.line()[..self.cursor].chars().count() + 2;
        let start = column.saturating_sub(self.cols - 1);
        let text = "$ ".chars().chain(self.line().chars()).skip(start);
        for (cell, ch) in screen[self.rows - 1][..self.cols].iter_mut().zip(text) {
            *cell = ch;
        }
        (self.scroll == 0).then_some(column - start)
    }

    #[cfg(test)]
    pub fn screen(&self) -> ([[char; MAX_COLS]; MAX_ROWS], Option<usize>) {
        let mut screen = [[' '; MAX_COLS]; MAX_ROWS];
        let cursor = self.screen_into(&mut screen);
        (screen, cursor)
    }
}

// Unicode general categories Cf, Zl and Zp. Keep the two shaping joiners.
fn display_char(ch: char) -> char {
    if ch.is_control()
        || matches!(
            ch,
            '\u{00ad}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}'
                | '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}' | '\u{180e}'
                | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}'
        )
    {
        '?'
    } else {
        ch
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

// Set-1 Swedish layout, matching the console keymap.
fn swedish(code: u16, shift: bool, altgr: bool) -> Option<char> {
    if altgr {
        return match code {
            0x03 => Some('@'),
            0x04 => Some('£'),
            0x05 => Some('$'),
            0x08 => Some('{'),
            0x09 => Some('['),
            0x0a => Some(']'),
            0x0b => Some('}'),
            0x0c => Some('\\'),
            0x1b => Some('~'),
            0x56 => Some('|'),
            _ => None,
        };
    }
    let (normal, shifted, offset) = match code {
        0x02..=0x0d => ("1234567890+´", "!\"#¤%&/()=?`", 0x02),
        0x10..=0x1b => ("qwertyuiopå¨", "QWERTYUIOPÅ^", 0x10),
        0x1e..=0x29 => ("asdfghjklöä§", "ASDFGHJKLÖÄ½", 0x1e),
        0x2b..=0x35 => ("'zxcvbnm,.-", "*ZXCVBNM;:_", 0x2b),
        0x39 => return Some(' '),
        0x56 => return Some(if shift { '>' } else { '<' }),
        _ => return None,
    };
    (if shift { shifted } else { normal })
        .chars()
        .nth(usize::from(code - offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflow_wraps_existing_text_and_preserves_explicit_breaks() {
        let mut editor = Editor::new();
        editor.resize(80, 5);
        let text = "abcdefghijklmnopqrstuvwxyz0123456789";
        editor.output(text);
        editor.output("\nnext\n");
        assert!(editor.screen().0[2][..36].iter().copied().eq(text.chars()));
        editor.resize(24, 5);
        let (screen, _) = editor.screen();
        assert!(screen[1][..24].iter().copied().eq(text[..24].chars()));
        assert!(screen[2][..12].iter().copied().eq(text[24..].chars()));
        assert_eq!(&screen[3][..4], &['n', 'e', 'x', 't']);
        editor.resize(80, 5);
        assert!(editor.screen().0[2][..36].iter().copied().eq(text.chars()));
    }

    #[test]
    fn wide_terminal_keeps_the_file_listing_on_one_row() {
        let mut editor = Editor::new();
        editor.cols = 80;
        editor.rows = 25;
        let listing = "-rw-r--r--  1 user users 4096 Dec 16 long-file-name.txt";
        editor.output(listing);
        editor.finish_output();
        let (screen, cursor) = editor.screen();
        assert!(
            screen[23][..listing.len()]
                .iter()
                .copied()
                .eq(listing.chars())
        );
        assert_eq!(screen[24][..2], ['$', ' ']);
        assert_eq!(cursor, Some(2));
    }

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
    fn file_output_removes_controls_independently_of_the_font() {
        let mut editor = Editor::new();
        editor.output(
            "a\x1b\u{0085}\u{202e}\u{200b}\u{2066}\u{00ad}\u{e0061}\u{2029}\u{200c}\u{200d}\nb",
        );
        editor.finish_output();
        let (screen, _) = editor.screen();
        assert_eq!(
            &screen[ROWS - 3][..11],
            &[
                'a', '?', '?', '?', '?', '?', '?', '?', '?', '\u{200c}', '\u{200d}'
            ]
        );
        assert_eq!(screen[ROWS - 2][0], 'b');
    }

    #[test]
    fn full_input_scrolls_horizontally_and_ignores_unmapped_scancodes() {
        let mut editor = Editor::new();
        for _ in 0..LINE {
            editor.key(0x1e, true);
        }
        editor.key(0x130, true);
        editor.key(0x30, true);
        let (screen, cursor) = editor.screen();
        assert_eq!(cursor, Some(COLS - 1));
        assert_eq!(&screen[ROWS - 1][..COLS - 1], &['a'; COLS - 1]);
        editor.key(0x147, true);
        let (screen, cursor) = editor.screen();
        assert_eq!(cursor, Some(2));
        assert_eq!(&screen[ROWS - 1][..3], &['$', ' ', 'a']);
        assert_eq!(editor.take_line(&mut [0; LINE]).as_bytes(), &[b'a'; LINE]);
    }

    #[test]
    fn swedish_altgr_types_symbols_and_utf8_edits_by_character() {
        let mut editor = Editor::new();
        editor.set_swedish();
        editor.key(0x138, true);
        for code in [0x03, 0x04, 0x05, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x56, 0x1b] {
            editor.key(code, true);
        }
        editor.key(0x138, false);
        assert_eq!(editor.take_line(&mut [0; LINE]), "@£${[]}\\|~");

        editor.key(0x1a, true);
        editor.key(0x27, true);
        editor.key(0x14b, true);
        editor.key(0x0e, true);
        assert_eq!(editor.screen().1, Some(2));
        assert_eq!(editor.take_line(&mut [0; LINE]), "ö");

        for _ in 0..LINE - 1 {
            editor.key(0x1e, true);
        }
        editor.key(0x1a, true);
        assert_eq!(editor.take_line(&mut [0; LINE]).len(), LINE - 1);
    }

    #[test]
    fn either_alt_suppresses_text_and_input_reset_clears_both() {
        let mut editor = Editor::new();
        editor.key(0x38, true);
        editor.key(0x1e, true);
        assert!(!editor.key(0x1c, true));
        editor.key(0x138, true);
        editor.key(0x38, false);
        editor.key(0x30, true);
        editor.key(0x138, false);
        editor.key(0x2e, true);
        assert_eq!(editor.take_line(&mut [0; LINE]), "c");

        editor.key(0x38, true);
        editor.key(0x138, true);
        editor.key(0, false);
        editor.key(0x20, true);
        assert_eq!(editor.take_line(&mut [0; LINE]), "d");
    }

    #[test]
    fn ctrl_c_cancels_the_line_and_other_ctrl_combinations_are_ignored() {
        let mut editor = Editor::new();
        editor.key(0x1e, true);
        editor.key(0x11d, true);
        editor.key(0x2e, true);
        editor.key(0x20, true);
        assert!(!editor.key(0x1c, true));
        editor.key(0x11d, false);
        editor.key(0x30, true);
        assert_eq!(editor.take_line(&mut [0; LINE]), "b");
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
