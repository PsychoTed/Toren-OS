// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a program says about its question, in the words of the desktop's dialog, and the answer.

use alloc::string::String;
use alloc::vec::Vec;

/// What to ask for.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Question {
    pub saves: bool,
    /// The proposed name, for a file to save.
    pub name: String,
    pub filter: Filter,
}

/// One kind of files that a program lets the user choose from.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Filter {
    pub label: String,
    /// In small letters, without the dot. Empty: all files.
    pub endings: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Answer {
    /// A whole Linux path.
    File(Vec<u8>),
    Cancelled,
    /// Nobody could be asked.
    Failed,
}

impl Filter {
    /// `patterns` is like `*.txt;*.log`. The dialog knows files by their endings only. One that shows too few files is worse
    /// than one that shows all.
    pub fn new(label: &[u16], patterns: &[u16]) -> Filter {
        let patterns = String::from_utf16_lossy(patterns);
        let all = patterns.split(';').map(str::trim).filter(|p| !p.is_empty());
        let endings: Option<Vec<String>> = all
            .map(|pattern| {
                let ending = pattern.strip_prefix("*.")?;
                let is_plain = !ending.is_empty() && !ending.contains(['*', '?', '/', '\\', '.']);
                is_plain.then(|| ending.to_lowercase())
            })
            .collect();
        Filter {
            label: String::from_utf16_lossy(label),
            endings: endings.unwrap_or_default(),
        }
    }

    /// The one with this number, from 1 on, of a list as in `OPENFILENAME`: a label and patterns for each, and an empty text at
    /// the end.
    ///
    /// The first if there is no such number.
    pub fn of_list(list: &[u16], number: u32) -> Filter {
        let mut texts = list.split(|unit| *unit == 0);
        let mut all = core::iter::from_fn(|| {
            let label = texts.next().filter(|label| !label.is_empty())?;
            Some((label, texts.next()?))
        });
        let Some(first) = all.next() else {
            return Filter::default();
        };
        let skipped = (number as usize).checked_sub(2);
        let (label, patterns) = skipped.and_then(|n| all.nth(n)).unwrap_or(first);
        Filter::new(label, patterns)
    }
}

/// The last part of a path, as a name for a file.
pub fn file_name(path: &[u16]) -> String {
    let path = String::from_utf16_lossy(path);
    let name = path.rsplit(['\\', '/', ':']).next().unwrap_or_default();
    // Some programs propose a pattern instead of a name.
    match name.contains(['*', '?', '"', '<', '>', '|']) {
        true => String::new(),
        false => name.into(),
    }
}

/// `name` as the program would save it when the user changes nothing: with `ending` if it has none.
pub fn with_ending(name: String, ending: &[u16]) -> String {
    let ending = String::from_utf16_lossy(ending);
    let ending = ending.trim_start_matches('.');
    match name.is_empty() || name.contains('.') || ending.is_empty() {
        true => name,
        false => [&name, ".", ending].concat(),
    }
}

/// A command for a program that reads its arguments as those of Microsoft's C library do.
pub fn command<'a>(args: impl IntoIterator<Item = &'a str>) -> Vec<u16> {
    let mut command = Vec::new();
    for arg in args {
        if !command.is_empty() {
            command.push(u16::from(b' '));
        }
        command.push(u16::from(b'"'));
        let mut slashes = 0usize;
        for unit in arg.encode_utf16().filter(|unit| *unit != 0) {
            if unit == u16::from(b'"') {
                // Those before it count double, and one more is for itself.
                command.extend(core::iter::repeat_n(
                    u16::from(b'\\'),
                    slashes.saturating_add(1),
                ));
            }
            slashes = match unit == u16::from(b'\\') {
                true => slashes.saturating_add(1),
                false => 0,
            };
            command.push(unit);
        }
        command.extend(core::iter::repeat_n(u16::from(b'\\'), slashes));
        command.push(u16::from(b'"'));
    }
    command.push(0);
    command
}

/// What `ask` wrote.
pub fn answer(data: &[u8]) -> Answer {
    match data.split_first() {
        Some((b'0', file)) if !file.is_empty() => Answer::File(file.into()),
        Some((b'1', _)) => Answer::Cancelled,
        _ => Answer::Failed,
    }
}

/// Where the name begins in a path, and what is after its last dot: 0 if there is no dot, as `OPENFILENAME` wants it.
pub fn offsets(path: &[u16]) -> (usize, usize) {
    let is = |c: u8| move |unit: &u16| *unit == u16::from(c);
    let name = path
        .iter()
        .rposition(is(b'\\'))
        .map_or(0, |at| at.saturating_add(1));
    let dot = path.iter().rposition(is(b'.')).filter(|dot| *dot >= name);
    (name, dot.map_or(0, |at| at.saturating_add(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn filters() {
        let list = wide("Text å\0*.txt; *.LOG\0All\0*.*\0Odd\0read*.me;*.c\0\0");
        let of = |number| Filter::of_list(&list, number);
        assert_eq!(of(1).label, "Text å");
        assert_eq!(of(1).endings, ["txt", "log"]);
        assert_eq!((of(0), of(9)), (of(1), of(1)));
        assert_eq!(of(2).label, "All");
        assert!(of(2).endings.is_empty() && of(3).endings.is_empty());
        for bad in ["", "\0", "a", "a\0"] {
            let filter = Filter::of_list(&wide(bad), 1);
            assert!(filter.endings.is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn names() {
        for (path, name) in [
            (r"C:\a b\c.txt", "c.txt"),
            ("å", "å"),
            ("*.txt", ""),
            (r"C:\", ""),
            ("", ""),
        ] {
            assert_eq!(file_name(&wide(path)), name);
        }
        for (name, ending, whole) in [
            ("new 1", "txt", "new 1.txt"),
            ("a.b", "txt", "a.b"),
            ("a", ".txt", "a.txt"),
            ("a", "", "a"),
            ("", "txt", ""),
        ] {
            assert_eq!(with_ending(name.into(), &wide(ending)), whole);
        }
        assert_eq!(offsets(&wide(r"T:\1.2\a.b.txt")), (7, 11));
        assert_eq!(offsets(&wide(r"T:\1.2\a")), (7, 0));
    }

    #[test]
    fn a_command() {
        let command = |args: &[&str]| {
            let command = super::command(args.iter().copied());
            String::from_utf16(&command).unwrap()
        };
        assert_eq!(command(&["a b", "", r"c\"]), "\"a b\" \"\" \"c\\\\\"\0");
        assert_eq!(command(&[r#"a"b"#, r#"\"å"#]), "\"a\\\"b\" \"\\\\\\\"å\"\0");
    }

    #[test]
    fn answers() {
        assert_eq!(answer(b"0/a \xff"), Answer::File(b"/a \xff".into()));
        assert_eq!(answer(b"1"), Answer::Cancelled);
        for bad in [&b"2"[..], b"", b"0", b"/a"] {
            assert_eq!(answer(bad), Answer::Failed);
        }
    }
}
