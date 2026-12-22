// SPDX-License-Identifier: MIT OR Apache-2.0
//! The terminal's text: a grid of cells with the shell's colours, and the
//! lines that scrolled off the top. It honours exactly what the kernel's
//! console honours (`kernel/src/terminal.rs`, `console.rs`): SGR colours,
//! `ESC [ 2 J`, the sequences that move the cursor or erase, `\n`, `\r`, `\t` (to the next multiple of 4) and backspace
//! (one cell back, erased); every other escape and control character is
//! dropped. A line wraps when a character comes after its last column.

/// Enough for a full-screen window on a 1920 x 1080 output at 100 % (8 x 16
/// pixel cells); a larger window shows the background past the grid.
pub const MAX_COLS: usize = 240;
pub const MAX_ROWS: usize = 68;
/// Lines kept, the visible ones included.
pub const LINES: usize = 256;

/// The console's colours; the window maps them to its theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Color {
    #[default]
    Normal,
    Bright,
    Dim,
    Green,
    Cyan,
    Yellow,
    Red,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub color: Color,
}

pub const BLANK: Cell = Cell {
    ch: ' ',
    color: Color::Normal,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Escape {
    None,
    /// After ESC.
    Start,
    /// After `ESC [`: up to 16 parameter bytes.
    Params,
    /// One that is not honoured, up to its last character.
    Unknown,
}

pub struct Screen {
    lines: [[Cell; MAX_COLS]; LINES],
    /// The ring slot after the last line.
    end: usize,
    pub cols: usize,
    pub rows: usize,
    /// Cursor; `cy` counts from the top visible row, `cx` may equal `cols`
    /// (the next character wraps first).
    cx: usize,
    cy: usize,
    color: Color,
    /// Rows the view is moved up into the scrollback.
    scroll: usize,
    /// Lines ever written to, so the scrollback stops at the first one.
    used: usize,
    escape: Escape,
    params: [u8; 16],
    nparams: usize,
}

impl Screen {
    pub const fn new() -> Self {
        Self {
            lines: [[BLANK; MAX_COLS]; LINES],
            end: 0,
            cols: 80,
            rows: 24,
            cx: 0,
            cy: 0,
            color: Color::Normal,
            scroll: 0,
            used: 24,
            escape: Escape::None,
            params: [0; 16],
            nparams: 0,
        }
    }

    /// Ring slot of visible row `row` (0 = top), `back` rows scrolled up.
    fn slot(&self, row: usize, back: usize) -> usize {
        (self.end + 2 * LINES - self.rows - back + row) % LINES
    }

    fn line(&mut self, row: usize) -> &mut [Cell; MAX_COLS] {
        let slot = self.slot(row, 0);
        &mut self.lines[slot]
    }

    /// Feed shell output.
    pub fn write(&mut self, text: &str) {
        for ch in text.chars() {
            self.put(ch);
        }
        self.scroll = 0;
    }

    fn put(&mut self, ch: char) {
        match self.escape {
            Escape::Start => {
                self.escape = if ch == '[' {
                    Escape::Params
                } else {
                    Escape::None
                };
                self.nparams = 0;
                return;
            }
            Escape::Params => {
                if ch.is_ascii_digit() || ch == ';' {
                    if self.nparams < self.params.len() {
                        self.params[self.nparams] = ch as u8;
                        self.nparams += 1;
                    } else {
                        self.escape = Escape::Unknown;
                    }
                    return;
                }
                if matches!(ch, ' '..='?') {
                    self.escape = Escape::Unknown;
                    return;
                }
                self.escape = Escape::None;
                let params = core::str::from_utf8(&self.params[..self.nparams]).unwrap_or("");
                match ch {
                    'm' => self.color = sgr(params, self.color),
                    'J' if params == "2" => self.clear(),
                    _ => {
                        let mut all = params.split(';').map(|p| p.parse().unwrap_or(0));
                        let numbers = [all.next().unwrap_or(0), all.next().unwrap_or(0)];
                        self.control(ch, numbers);
                    }
                }
                return;
            }
            Escape::Unknown => {
                if !matches!(ch, ' '..='?') {
                    self.escape = Escape::None;
                }
                return;
            }
            Escape::None => {}
        }
        match ch {
            '\x1b' => self.escape = Escape::Start,
            '\n' => self.newline(),
            '\r' => self.cx = 0,
            '\t' => {
                for _ in 0..4 - self.cx % 4 {
                    self.put(' ');
                }
            }
            '\x08' => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.cols - 1;
                }
                let (cx, cy) = (self.cx, self.cy);
                self.line(cy)[cx] = BLANK;
            }
            ch if ch.is_control() => {}
            ch => {
                if self.cx >= self.cols {
                    self.newline();
                }
                let (cx, cy, color) = (self.cx, self.cy, self.color);
                self.line(cy)[cx] = Cell {
                    ch: display_char(ch),
                    color,
                };
                self.cx += 1;
            }
        }
    }

    /// Move the cursor or erase, as `Console::control` in the kernel. 0 stands for a number that is
    /// left out. After the last column the cursor counts as being on it.
    fn control(&mut self, what: char, [n1, n2]: [usize; 2]) {
        let (right, bottom) = (self.cols - 1, self.rows - 1);
        let (x, y) = (self.cx.min(right), self.cy);
        let n = n1.max(1);
        (self.cx, self.cy) = match what {
            'A' => (x, y.saturating_sub(n)),
            'B' => (x, y.saturating_add(n).min(bottom)),
            'C' => (x.saturating_add(n).min(right), y),
            'D' => (x.saturating_sub(n), y),
            'G' => ((n - 1).min(right), y),
            'd' => (x, (n - 1).min(bottom)),
            'H' | 'f' => ((n2.max(1) - 1).min(right), (n - 1).min(bottom)),
            'J' if n1 < 2 => (x, y),
            'K' if n1 <= 2 => (x, y),
            _ => return,
        };
        // A line keeps what a wider window showed: it goes too.
        let erased = match n1 {
            0 => x..MAX_COLS,
            1 => 0..x + 1,
            _ => 0..MAX_COLS,
        };
        if matches!(what, 'J' | 'K') {
            self.line(y)[erased].fill(BLANK);
        }
        if what == 'J' {
            let rows = if n1 == 0 { y + 1..self.rows } else { 0..y };
            for row in rows {
                self.line(row).fill(BLANK);
            }
        }
    }

    fn newline(&mut self) {
        self.cx = 0;
        if self.cy + 1 < self.rows {
            self.cy += 1;
        } else {
            self.push_line();
        }
    }

    /// A new blank line at the bottom; the top one moves to the scrollback.
    fn push_line(&mut self) {
        self.lines[self.end] = [BLANK; MAX_COLS];
        self.end = (self.end + 1) % LINES;
        self.used = (self.used + 1).min(LINES);
    }

    /// `ESC [ 2 J`: the screen moves into the scrollback, as on a terminal
    /// with history; the cursor goes to the top left.
    fn clear(&mut self) {
        let keep = self.cy + 1;
        for _ in 0..keep {
            self.push_line();
        }
        for row in 0..self.rows {
            *self.line(row) = [BLANK; MAX_COLS];
        }
        self.cx = 0;
        self.cy = 0;
    }

    /// New size in cells. The cursor's line stays on screen: growing shows
    /// more scrollback above, shrinking drops blank rows below the cursor
    /// first, then moves the top rows into the scrollback.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS));
        if rows > self.rows {
            let grow = (rows - self.rows).min(self.used.saturating_sub(self.rows));
            self.cy += grow;
            // Rows that never held text join at the bottom.
            for _ in grow..rows - self.rows {
                self.push_line();
                self.used -= 1;
            }
        } else if rows < self.rows {
            let shrink = self.rows - rows;
            let below = self.rows - 1 - self.cy;
            let drop = shrink.min(below);
            // Remove blank rows under the cursor from the bottom.
            self.end = (self.end + LINES - drop) % LINES;
            for row in 0..drop {
                let slot = (self.end + row) % LINES;
                self.lines[slot] = [BLANK; MAX_COLS];
            }
            self.cy -= shrink - drop;
            self.used = self.used.saturating_sub(drop);
        }
        self.rows = rows;
        self.used = self.used.max(rows);
        self.cols = cols;
        self.cx = self.cx.min(cols);
        self.scroll = 0;
    }

    /// Move the view a page up (into the scrollback) or down. True if it
    /// moved.
    pub fn scroll_by(&mut self, up: bool) -> bool {
        let before = self.scroll;
        let page = self.rows.saturating_sub(1).max(1);
        let most = self.used.saturating_sub(self.rows);
        self.scroll = if up {
            (self.scroll + page).min(most)
        } else {
            self.scroll.saturating_sub(page)
        };
        self.scroll != before
    }

    /// Visible cell, as the view shows it.
    pub fn cell(&self, row: usize, col: usize) -> Cell {
        self.lines[self.slot(row, self.scroll)][col]
    }

    /// Cursor position in the view, `None` while scrolled up.
    pub fn cursor(&self) -> Option<(usize, usize)> {
        (self.scroll == 0).then_some((self.cx.min(self.cols - 1), self.cy))
    }
}

/// The cells `update` drew lie in these columns and rows, the ends excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changed {
    pub left: usize,
    pub top: usize,
    pub right: usize,
    pub bottom: usize,
}

/// What a window's buffer shows, to draw only the cells that differ from
/// the screen: a typed character is one or two of thousands.
pub struct Shown {
    /// `None` where the buffer holds nothing known.
    cells: [[Option<Cell>; MAX_COLS]; MAX_ROWS],
    cursor: Option<(usize, usize)>,
    empty: bool,
}

impl Shown {
    pub const fn new() -> Self {
        Self {
            cells: [[None; MAX_COLS]; MAX_ROWS],
            cursor: None,
            empty: true,
        }
    }

    /// Another buffer, or other colours: draw everything next time.
    pub fn forget(&mut self) {
        self.empty = true;
    }

    /// Nothing is drawn yet: the next update draws every cell.
    pub fn is_empty(&self) -> bool {
        self.empty
    }

    /// Call `draw` with the row, the column, the character and whether the
    /// cursor is under it, for each cell that is not up to date.
    pub fn update(
        &mut self,
        screen: &Screen,
        mut draw: impl FnMut(usize, usize, Cell, bool),
    ) -> Option<Changed> {
        if core::mem::take(&mut self.empty) {
            for row in &mut self.cells {
                row.fill(None);
            }
            self.cursor = None;
        }
        let cursor = screen.cursor();
        let moved = cursor != self.cursor;
        let mut changed: Option<Changed> = None;
        for row in 0..screen.rows {
            for column in 0..screen.cols {
                let cell = screen.cell(row, column);
                let here = Some((column, row));
                if self.cells[row][column] == Some(cell)
                    && !(moved && (cursor == here || self.cursor == here))
                {
                    continue;
                }
                self.cells[row][column] = Some(cell);
                draw(row, column, cell, cursor == here);
                let c = changed.get_or_insert(Changed {
                    left: column,
                    top: row,
                    right: column + 1,
                    bottom: row + 1,
                });
                c.left = c.left.min(column);
                c.right = c.right.max(column + 1);
                c.bottom = row + 1;
            }
        }
        self.cursor = cursor;
        changed
    }
}

/// The colour an SGR parameter list leaves: the last colour code wins, as
/// in the kernel's console.
fn sgr(params: &str, _old: Color) -> Color {
    let mut color = Color::Normal;
    for p in params.split(';') {
        color = match p {
            "" | "0" | "39" => Color::Normal,
            "1" | "97" | "37" => Color::Bright,
            "2" | "90" => Color::Dim,
            "32" | "92" => Color::Green,
            "36" | "96" => Color::Cyan,
            "33" | "93" => Color::Yellow,
            "31" | "91" => Color::Red,
            _ => color,
        };
    }
    color
}

// Unicode general categories Cf, Zl and Zp: invisible format characters
// show as '?', so text cannot hide in the window. Keep the shaping joiners.
fn display_char(ch: char) -> char {
    if matches!(
        ch,
        '\u{00ad}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}'
            | '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}' | '\u{180e}'
            | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}'
    ) {
        '?'
    } else {
        ch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::boxed::Box;

    fn screen(cols: usize, rows: usize) -> Box<Screen> {
        let mut s = Box::new(Screen::new());
        s.resize(cols, rows);
        s
    }

    fn row(s: &Screen, r: usize) -> String {
        (0..s.cols)
            .map(|c| s.cell(r, c).ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    #[test]
    fn text_newlines_colours_and_clear() {
        let mut s = screen(20, 4);
        s.write("\x1b[92mtoren:/> \x1b[0mls\n");
        assert_eq!(row(&s, 0), "toren:/> ls");
        assert_eq!(s.cell(0, 0).color, Color::Green);
        assert_eq!(s.cell(0, 9).color, Color::Normal);
        assert_eq!(s.cursor(), Some((0, 1)));
        s.write("\x1b[1;97mx\x1b[2Jy");
        assert_eq!(row(&s, 0), "y");
        assert_eq!(s.cell(0, 0).color, Color::Bright);
        assert_eq!(s.cursor(), Some((1, 0)));
        // The cleared screen is in the scrollback.
        s.scroll_by(true);
        assert!((0..4).any(|r| row(&s, r) == "toren:/> ls"));
    }

    #[test]
    fn wrap_backspace_tab_and_dropped_escapes() {
        let mut s = screen(4, 3);
        s.write("abcde");
        assert_eq!((row(&s, 0).as_str(), row(&s, 1).as_str()), ("abcd", "e"));
        s.write("\x08\x08");
        assert_eq!(row(&s, 1), "");
        assert_eq!(row(&s, 0), "abc");
        s.write("\r\x1b[?25h\x1b(\x07\tz");
        assert_eq!(row(&s, 0), "");
        assert_eq!(row(&s, 1), "z");
        s.write("\u{200b}");
        assert_eq!(row(&s, 1), "z?");
    }

    #[test]
    fn moves_the_cursor_and_erases() {
        let mut s = screen(12, 4);
        let rows = |s: &Screen| [row(s, 0), row(s, 1), row(s, 2), row(s, 3)];
        // As `console_scrollback` in the kernel's self-tests.
        s.write("1\n2\n3\x1b[A\x1b[2Cx\x1b[9B\x1b[99Dy\x1b[1;99Hz\x1b[2;2f-\x1b[3d\x1b[5G+");
        assert_eq!(rows(&s), ["1          z", "2- x", "3   +", "y"]);
        assert_eq!(s.cursor(), Some((5, 2)));
        s.write("\x1b[0;0H\x1b[99C\x1b[99B\x1b[?25l\x1b[1;2;3;4;5;6;7;8;9A\x1b[7n");
        assert_eq!(s.cursor(), Some((11, 3)));
        assert_eq!(row(&s, 3), "y");
        s.write("\x1b[2;2H\x1b[1K\x1b[3;5H\x1b[J");
        assert_eq!(rows(&s), ["1          z", "   x", "3", ""]);
        s.write("\x1b[2;9H\x1b[1J\x1b[3H\x1b[2K12345678901\x1b[2D\x1b[K");
        assert_eq!(rows(&s), ["", "", "123456789", ""]);
        assert_eq!(s.cursor(), Some((9, 2)));
    }

    #[test]
    fn scrolls_and_keeps_bounded_history() {
        let mut s = screen(10, 3);
        for i in 0..LINES + 50 {
            s.write(&format!("{i}\n"));
        }
        assert_eq!(row(&s, 1), format!("{}", LINES + 49));
        for _ in 0..LINES {
            s.scroll_by(true);
        }
        assert_eq!(s.cursor(), None);
        assert_eq!(row(&s, 0), format!("{}", LINES + 49 - (LINES - 2)));
        s.write("");
        assert!(s.cursor().is_some());
    }

    #[test]
    fn an_update_draws_only_what_changed() {
        let mut s = screen(20, 4);
        let mut shown = Box::new(Shown::new());
        // What the buffer holds, drawn cell by cell.
        let mut buffer = vec![None; 80];
        let mut update = |s: &Screen, shown: &mut Shown| {
            let mut drawn = 0;
            let changed = shown.update(s, |row, column, cell, cursor| {
                buffer[row * 20 + column] = Some((cell, cursor));
                drawn += 1;
            });
            for row in 0..4 {
                for column in 0..20 {
                    assert_eq!(
                        buffer[row * 20 + column],
                        Some((s.cell(row, column), s.cursor() == Some((column, row))))
                    );
                }
            }
            (drawn, changed)
        };
        let whole = Changed {
            left: 0,
            top: 0,
            right: 20,
            bottom: 4,
        };
        s.write("ls\n> ");
        assert_eq!(update(&s, &mut shown), (80, Some(whole)));
        assert_eq!(update(&s, &mut shown), (0, None));
        // A typed character: its cell and the cursor's new one.
        s.write("x");
        let typed = Changed {
            left: 2,
            top: 1,
            right: 4,
            bottom: 2,
        };
        assert_eq!(update(&s, &mut shown), (2, Some(typed)));
        // A backspace: the same two.
        s.write("\x08");
        assert_eq!(update(&s, &mut shown), (2, Some(typed)));
        // A colour alone is a change.
        s.write("\rl\x1b[91m>\r");
        assert_eq!(update(&s, &mut shown).0, 3);
        // Scrolling and the scrollback view.
        s.write("\n\n\n\n");
        update(&s, &mut shown);
        assert!(s.scroll_by(true));
        update(&s, &mut shown);
        assert!(!s.scroll_by(true));
        assert!(s.scroll_by(false));
        update(&s, &mut shown);
        shown.forget();
        assert!(shown.is_empty());
        assert_eq!(update(&s, &mut shown), (80, Some(whole)));
    }

    #[test]
    fn resize_keeps_the_cursor_line() {
        let mut s = screen(20, 10);
        s.write("a\nb\nc");
        assert_eq!(s.cursor(), Some((1, 2)));
        s.resize(20, 3);
        assert_eq!(row(&s, 2), "c");
        assert_eq!(s.cursor(), Some((1, 2)));
        s.resize(20, 2);
        assert_eq!((row(&s, 0).as_str(), row(&s, 1).as_str()), ("b", "c"));
        s.resize(20, 10);
        assert_eq!((row(&s, 0).as_str(), row(&s, 2).as_str()), ("a", "c"));
        assert_eq!(s.cursor(), Some((1, 2)));
        s.resize(5, 10);
        s.write("xyzw");
        assert_eq!(row(&s, 2), "cxyzw");
    }
}
