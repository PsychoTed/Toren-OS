// SPDX-License-Identifier: MIT OR Apache-2.0
//! The line editor, the history and Tab completion: no system calls, so
//! they are tested on the host.

/// Longest line, in bytes.
pub const LINE_MAX: usize = 200;
/// Lines the history keeps.
pub const HISTORY: usize = 16;

/// Editing keys (libtoren `keys`, docs/ABI.md "Console keys").
pub mod keys {
    pub const BASE: u32 = 0x11_0000;
    pub const ENTER: u32 = BASE + 1;
    pub const BACKSPACE: u32 = BASE + 2;
    pub const TAB: u32 = BASE + 3;
    pub const CTRL_C: u32 = BASE + 4;
    pub const CTRL_L: u32 = BASE + 5;
    pub const UP: u32 = BASE + 6;
    pub const DOWN: u32 = BASE + 7;
}

#[derive(Clone, Copy)]
pub struct Line {
    buf: [u8; LINE_MAX],
    len: usize,
}

impl Line {
    pub const EMPTY: Line = Line {
        buf: [0; LINE_MAX],
        len: 0,
    };

    pub fn as_str(&self) -> &str {
        // Only whole characters are ever pushed.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn push(&mut self, c: char) -> bool {
        let n = c.len_utf8();
        if self.len + n > LINE_MAX {
            return false;
        }
        c.encode_utf8(&mut self.buf[self.len..]);
        self.len += n;
        true
    }

    pub fn pop(&mut self) -> bool {
        match self.as_str().chars().next_back() {
            Some(c) => {
                self.len -= c.len_utf8();
                true
            }
            None => false,
        }
    }

    pub fn chars(&self) -> usize {
        self.as_str().chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

pub struct History {
    lines: [Line; HISTORY],
    /// Lines ever added.
    count: usize,
}

impl History {
    pub const fn new() -> Self {
        History {
            lines: [Line::EMPTY; HISTORY],
            count: 0,
        }
    }

    /// Add a line; empty lines and a repeat of the last one are skipped.
    pub fn add(&mut self, line: &Line) {
        if line.is_empty() || (self.count > 0 && self.get(self.count - 1) == Some(line.as_str())) {
            return;
        }
        self.lines[self.count % HISTORY] = *line;
        self.count += 1;
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn oldest(&self) -> usize {
        self.count.saturating_sub(HISTORY)
    }

    pub fn get(&self, i: usize) -> Option<&str> {
        (self.oldest()..self.count)
            .contains(&i)
            .then(|| self.lines[i % HISTORY].as_str())
    }
}

/// What a key did to the line, for the screen.
#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// Nothing to show.
    None,
    /// Show this character at the end.
    Echo(char),
    /// Erase the last character.
    Erase,
    /// Erase this many characters, then show the whole new line.
    Replace(usize),
    /// The line is done (Enter).
    Done,
    /// The line was dropped (Ctrl+C).
    Cancel,
    /// Clear the screen and show the prompt and line again (Ctrl+L).
    Redraw,
    /// Complete the line (Tab).
    Complete,
}

pub struct Editor {
    pub line: Line,
    /// Position in the history while browsing it.
    pos: usize,
}

impl Editor {
    pub fn new(history: &History) -> Self {
        Editor {
            line: Line::EMPTY,
            pos: history.count(),
        }
    }

    pub fn key(&mut self, key: u32, history: &History) -> Edit {
        match key {
            keys::ENTER => Edit::Done,
            keys::CTRL_C => Edit::Cancel,
            keys::CTRL_L => Edit::Redraw,
            keys::TAB => Edit::Complete,
            keys::BACKSPACE => {
                if self.line.pop() {
                    Edit::Erase
                } else {
                    Edit::None
                }
            }
            keys::UP => {
                if self.pos > history.oldest() {
                    self.pos -= 1;
                    self.show(history)
                } else {
                    Edit::None
                }
            }
            keys::DOWN => {
                if self.pos < history.count() {
                    self.pos += 1;
                    self.show(history)
                } else {
                    Edit::None
                }
            }
            _ => match char::from_u32(key) {
                Some(c) if !c.is_control() && self.line.push(c) => Edit::Echo(c),
                _ => Edit::None,
            },
        }
    }

    fn show(&mut self, history: &History) -> Edit {
        let erase = self.line.chars();
        self.line = Line::EMPTY;
        for c in history.get(self.pos).unwrap_or("").chars() {
            self.line.push(c);
        }
        Edit::Replace(erase)
    }
}

/// What a key typed to a running program does.
#[derive(Debug, PartialEq, Eq)]
pub enum Typing {
    None,
    Echo(char),
    Erase,
    /// Enter: the program gets the line and a line feed.
    Line,
    /// Ctrl+D: the program gets what there is, without a line feed. Nothing means the end.
    Send,
}

/// A line typed to a running program, as a terminal on Linux collects it: the program gets it when
/// it is finished, and until then it can be corrected.
pub fn type_to_program(line: &mut Line, key: u32) -> Typing {
    match key {
        keys::ENTER => Typing::Line,
        CTRL_D => Typing::Send,
        keys::BACKSPACE if line.pop() => Typing::Erase,
        // One column on the screen, so that it can be erased like any other.
        keys::TAB if line.push('\t') => Typing::Echo(' '),
        _ => match char::from_u32(key) {
            Some(c) if !c.is_control() && line.push(c) => Typing::Echo(c),
            _ => Typing::None,
        },
    }
}

/// Not a console key yet: the kernel drops it.
const CTRL_D: u32 = 4;

/// Tab completion of a command name.
#[derive(Debug, PartialEq, Eq)]
pub enum Completion<'a> {
    None,
    /// One match: the characters to add (with a space after them).
    One(&'a str),
    /// Several matches.
    Many,
}

pub fn complete<'a>(text: &str, names: impl Iterator<Item = &'a str>) -> Completion<'a> {
    if text.is_empty() || text.contains(' ') {
        return Completion::None;
    }
    let mut found = None;
    let mut matches = 0;
    for name in names.filter(|n| n.starts_with(text)) {
        matches += 1;
        found = Some(name);
    }
    match (matches, found) {
        (1, Some(name)) => Completion::One(&name[text.len()..]),
        (0, _) => Completion::None,
        _ => Completion::Many,
    }
}

/// Split a line into the command name (lower case: DOS names are
/// case-insensitive, so are these) and its arguments. `None` when the line
/// is empty or the name is longer than `out`.
pub fn split<'a>(input: &'a str, out: &'a mut [u8; 32]) -> Option<(&'a str, &'a str)> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let (name, args) = match input.split_once(char::is_whitespace) {
        Some((n, a)) => (n, a.trim()),
        None => (input, ""),
    };
    let dst = out.get_mut(..name.len())?;
    for (d, s) in dst.iter_mut().zip(name.bytes()) {
        *d = s.to_ascii_lowercase();
    }
    // Lower-casing ASCII bytes keeps UTF-8 valid.
    Some((core::str::from_utf8(dst).ok()?, args))
}

/// `a.b.c.d` in decimal, without leading zeros (other systems read those as octal).
pub fn ipv4(text: &str) -> Option<[u8; 4]> {
    let mut parts = text.split('.');
    let mut address = [0; 4];
    for byte in &mut address {
        let part = parts.next()?;
        let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !digits || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *byte = part.parse().ok()?;
    }
    parts.next().is_none().then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(e: &mut Editor, h: &History, text: &str) {
        for c in text.chars() {
            e.key(c as u32, h);
        }
    }

    #[test]
    fn edits_and_history() {
        let mut h = History::new();
        let mut e = Editor::new(&h);
        typed(&mut e, &h, "ls /");
        assert_eq!(e.key(keys::BACKSPACE, &h), Edit::Erase);
        assert_eq!(e.line.as_str(), "ls ");
        h.add(&e.line);
        h.add(&e.line);
        assert_eq!(h.count(), 1);
        let mut line = Line::EMPTY;
        "echo hi".chars().for_each(|c| assert!(line.push(c)));
        h.add(&line);
        let mut e = Editor::new(&h);
        typed(&mut e, &h, "x");
        assert_eq!(e.key(keys::UP, &h), Edit::Replace(1));
        assert_eq!(e.line.as_str(), "echo hi");
        assert_eq!(e.key(keys::UP, &h), Edit::Replace(7));
        assert_eq!(e.line.as_str(), "ls ");
        assert_eq!(e.key(keys::UP, &h), Edit::None);
        e.key(keys::DOWN, &h);
        assert_eq!(e.key(keys::DOWN, &h), Edit::Replace(7));
        assert_eq!(e.line.as_str(), "");
        assert_eq!(e.key(keys::DOWN, &h), Edit::None);
    }

    #[test]
    fn line_is_bounded_and_utf8() {
        let mut l = Line::EMPTY;
        while l.push('ö') {}
        assert_eq!(l.as_str().len(), LINE_MAX);
        assert!(l.pop());
        assert_eq!(l.chars(), LINE_MAX / 2 - 1);
        let h = History::new();
        let mut e = Editor::new(&h);
        assert_eq!(e.key(0x07, &h), Edit::None);
        assert_eq!(e.key(0xD800, &h), Edit::None);
        assert_eq!(e.key(keys::BASE + 99, &h), Edit::None);
    }

    #[test]
    fn history_keeps_the_newest() {
        let mut h = History::new();
        for i in 0..(HISTORY + 3) {
            let mut l = Line::EMPTY;
            for c in i.to_string().chars() {
                l.push(c);
            }
            h.add(&l);
        }
        assert_eq!(h.oldest(), 3);
        assert_eq!(h.get(2), None);
        assert_eq!(h.get(3), Some("3"));
    }

    #[test]
    fn completes_names() {
        let names = ["ls", "lsblk", "lang", "echo"];
        assert_eq!(complete("ec", names.into_iter()), Completion::One("ho"));
        assert_eq!(complete("ls", names.into_iter()), Completion::Many);
        assert_eq!(complete("x", names.into_iter()), Completion::None);
        assert_eq!(complete("ls /", names.into_iter()), Completion::None);
    }

    #[test]
    fn splits_commands() {
        let mut buf = [0; 32];
        assert_eq!(split("  DIR   /docs  ", &mut buf), Some(("dir", "/docs")));
        let mut buf = [0; 32];
        assert_eq!(split("   ", &mut buf), None);
        let mut buf = [0; 32];
        assert_eq!(split(&"x".repeat(33), &mut buf), None);
        let mut buf = [0; 32];
        assert_eq!(split("Ä", &mut buf), Some(("Ä", "")));
    }

    #[test]
    fn typed_to_a_program() {
        let mut line = Line::EMPTY;
        let mut key = |k| type_to_program(&mut line, k);
        assert_eq!(key('å'.into()), Typing::Echo('å'));
        assert_eq!(key(keys::TAB), Typing::Echo(' '));
        assert_eq!(key(keys::BACKSPACE), Typing::Erase);
        assert_eq!(key('b'.into()), Typing::Echo('b'));
        for ignored in [keys::UP, keys::CTRL_L, 7, u32::MAX] {
            assert_eq!(key(ignored), Typing::None);
        }
        assert_eq!(key(keys::ENTER), Typing::Line);
        assert_eq!(key(CTRL_D), Typing::Send);
        assert_eq!(line.as_str(), "åb");
        let mut line = Line::EMPTY;
        assert_eq!(type_to_program(&mut line, keys::BACKSPACE), Typing::None);
        for _ in 0..LINE_MAX {
            assert_eq!(type_to_program(&mut line, 'x'.into()), Typing::Echo('x'));
        }
        assert_eq!(type_to_program(&mut line, 'x'.into()), Typing::None);
        assert_eq!(type_to_program(&mut line, keys::TAB), Typing::None);
    }

    #[test]
    fn ipv4_addresses() {
        assert_eq!(ipv4("10.0.2.255"), Some([10, 0, 2, 255]));
        for wrong in [
            "",
            "10.0.2",
            "10.0.2.256",
            "10.0.2.2.",
            "10.0.02.2",
            "+1.0.0.1",
            "a.b.c.d",
        ] {
            assert_eq!(ipv4(wrong), None, "{wrong}");
        }
    }
}
