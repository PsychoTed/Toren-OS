// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finds the icon of a Windows program: which file a shortcut (`.lnk`) takes it from, and where in a `.exe` or `.ico` it is. What
//! is there, a PNG or a bitmap, is for `user/image-decoder`. All of it is a stranger's: nothing here trusts a number in it.
//!
//! From Microsoft's descriptions of the formats: [MS-SHLLINK] for shortcuts and "PE Format" for programs.

use core::ops::Range;

/// The size that is wanted, in pixels. A larger one is better than a smaller one.
const EDGE: u32 = 64;
/// The most icons that a group is looked through for, and the most entries in a folder of a program's resources.
const MOST: usize = 64;

/// Reads from the file at a place, and fills the buffer or fails.
pub trait Read {
    fn read(&mut self, at: u64, out: &mut [u8]) -> Option<()>;

    fn u16(&mut self, at: u64) -> Option<u16> {
        let mut bytes = [0; 2];
        self.read(at, &mut bytes)?;
        Some(u16::from_le_bytes(bytes))
    }

    fn u32(&mut self, at: u64) -> Option<u32> {
        let mut bytes = [0; 4];
        self.read(at, &mut bytes)?;
        Some(u32::from_le_bytes(bytes))
    }
}

/// Where a shortcut takes its icon from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Place {
    path: [u8; Self::LONGEST],
    len: usize,
    /// Which icon in the file, from 0 on, or a number with a minus before it: the one with that number for a name.
    pub index: i32,
}

impl Place {
    const LONGEST: usize = 260;

    /// The path in `C:`, with `/` between the names.
    pub fn path(&self) -> &str {
        core::str::from_utf8(&self.path[..self.len]).unwrap_or_default()
    }

    /// `None`: it is not on `C:`, or has a character that is no text.
    fn new(chars: impl Iterator<Item = Option<char>>, index: i32) -> Option<Self> {
        let mut text = [0; Self::LONGEST];
        let mut len = 0;
        for c in chars {
            let c = match c? {
                '\\' => '/',
                c if c.is_control() => return None,
                c => c,
            };
            let to = text.get_mut(len..len + c.len_utf8())?;
            c.encode_utf8(to);
            len += c.len_utf8();
        }
        let text = core::str::from_utf8(&text[..len]).ok()?;
        /// What installers write for folders that can be elsewhere in another Windows.
        const NAMES: [(&str, &str); 6] = [
            ("c:/", ""),
            ("%systemdrive%/", ""),
            ("%systemroot%/", "windows/"),
            ("%windir%/", "windows/"),
            ("%programfiles%/", "Program Files/"),
            ("%programfiles(x86)%/", "Program Files (x86)/"),
        ];
        let (folder, rest) = NAMES.iter().find_map(|(name, folder)| {
            let start = text.get(..name.len())?;
            start
                .eq_ignore_ascii_case(name)
                .then(|| (folder, &text[name.len()..]))
        })?;
        if rest.is_empty() || rest.split('/').any(|name| matches!(name, "" | "." | "..")) {
            return None;
        }
        let mut path = [0; Self::LONGEST];
        let end = folder.len() + rest.len();
        path.get_mut(..folder.len())?
            .copy_from_slice(folder.as_bytes());
        path.get_mut(folder.len()..end)?
            .copy_from_slice(rest.as_bytes());
        Some(Self {
            path,
            len: end,
            index,
        })
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..)?.first_chunk()?;
    Some(u16::from_le_bytes(*bytes).into())
}

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*bytes) as usize)
}

fn wide(bytes: &[u8]) -> impl Iterator<Item = Option<char>> + '_ {
    let units = bytes.as_chunks::<2>().0.iter();
    let units = units.map(|unit| u16::from_le_bytes(*unit));
    char::decode_utf16(units.take_while(|unit| *unit != 0)).map(Result::ok)
}

/// One of the code pages before Unicode, of which only ASCII is the same in all.
fn narrow(bytes: &[u8]) -> impl Iterator<Item = Option<char>> + '_ {
    let text = bytes.iter().take_while(|byte| **byte != 0);
    text.map(|byte| byte.is_ascii().then_some(char::from(*byte)))
}

/// The place that the shortcut names for its icon, or else the program that it starts.
pub fn place(link: &[u8]) -> Option<Place> {
    let (program, icon) = places(link)?;
    icon.or(program)
}

/// The program that the shortcut starts.
pub fn program(link: &[u8]) -> Option<Place> {
    places(link)?.0
}

/// The program that the shortcut starts, and where it has its icon if it says so.
fn places(link: &[u8]) -> Option<(Option<Place>, Option<Place>)> {
    const HEAD: usize = 76;
    const TARGET: usize = 1;
    const INFO: usize = 2;
    const TEXTS: [usize; 4] = [4, 8, 16, 32];
    const ICON: usize = 64;
    const UNICODE: usize = 128;
    if u32_at(link, 0)? != HEAD {
        return None;
    }
    let flags = u32_at(link, 20)?;
    let index = u32_at(link, 56)? as u32 as i32;
    let mut at = HEAD;
    if flags & TARGET != 0 {
        at += 2 + u16_at(link, at)?;
    }
    let mut program = None;
    if flags & INFO != 0 {
        let len = u32_at(link, at)?;
        let info = link.get(at..at.checked_add(len)?)?;
        program = program_in(info);
        at += len;
    }
    let size = if flags & UNICODE != 0 { 2 } else { 1 };
    for text in TEXTS {
        if flags & text != 0 {
            at += 2 + size * u16_at(link, at)?;
        }
    }
    let icon = (flags & ICON != 0).then(|| {
        let len = size * u16_at(link, at)?;
        let text = link.get(at + 2..)?.get(..len)?;
        match size {
            2 => Place::new(wide(text), index),
            _ => Place::new(narrow(text), index),
        }
    });
    Some((program, icon.flatten()))
}

/// The path of the program, in the part of a shortcut about where it is.
fn program_in(info: &[u8]) -> Option<Place> {
    /// The flag for a path on a disk of the computer.
    const LOCAL: usize = 1;
    /// With the fields for the path in Unicode.
    const LONG_HEAD: usize = 0x24;
    if u32_at(info, 8)? & LOCAL == 0 {
        return None;
    }
    let text = |field| info.get(u32_at(info, field)?..);
    let own = if u32_at(info, 4)? >= LONG_HEAD {
        text(28).and_then(|text| Place::new(wide(text), 0))
    } else {
        None
    };
    own.or_else(|| Place::new(narrow(text(16)?), 0))
}

/// Where the picture of the icon is in the file.
pub fn icon(file: &mut impl Read, index: i32) -> Option<Range<u64>> {
    if file.u16(0)? == 0 {
        return in_icon_file(file);
    }
    let resources = Resources::new(file)?;
    let group = resources.find(file, 14, index)?;
    // Before the entries: 0, 1, and how many there are.
    let count = usize::from(file.u16(group.start + 4)?).min(MOST);
    let mut best = None;
    for number in 0..count as u64 {
        let mut entry = [0; 14];
        let at = group.start + 6 + 14 * number;
        if at + 14 > group.end {
            break;
        }
        file.read(at, &mut entry)?;
        let id = u16::from_le_bytes([entry[12], entry[13]]);
        better(&mut best, &entry, id);
    }
    let (_, id) = best?;
    resources.find(file, 3, -i32::from(id))
}

fn in_icon_file(file: &mut impl Read) -> Option<Range<u64>> {
    if file.u16(2)? != 1 {
        return None;
    }
    let count = usize::from(file.u16(4)?).min(MOST);
    let mut best = None;
    for number in 0..count as u64 {
        let mut entry = [0; 16];
        file.read(6 + 16 * number, &mut entry)?;
        let place = u32_at(&entry, 8).zip(u32_at(&entry, 12));
        better(&mut best, &entry, place);
    }
    let (len, start) = best?.1?;
    Some(start as u64..start as u64 + len as u64)
}

/// Take this one of a group's icons if it suits better than the best so far: first its size, and then how many colours it has.
fn better<T>(best: &mut Option<((bool, u32, u32), T)>, entry: &[u8], what: T) {
    // 0 is 256.
    let edge = (u32::from(entry[0]).wrapping_sub(1) & 0xff) + 1;
    let bits = u32::from(u16::from_le_bytes([entry[6], entry[7]]));
    let is_small = edge < EDGE;
    let away = edge.abs_diff(EDGE);
    let rank = (is_small, away, u32::MAX - bits);
    if best.as_ref().is_none_or(|(other, _)| rank < *other) {
        *best = Some((rank, what));
    }
}

/// The part of a program with its pictures and texts: folders of three levels, for the kind, the name and the language.
struct Resources {
    /// Where it begins, in the file and in the memory of the program.
    at: u64,
    address: u32,
    len: u32,
}

impl Resources {
    fn new(file: &mut impl Read) -> Option<Self> {
        if file.u16(0)? != u16::from_le_bytes(*b"MZ") {
            return None;
        }
        let head = u64::from(file.u32(60)?);
        if file.u32(head)? != u32::from_le_bytes(*b"PE\0\0") {
            return None;
        }
        let sections = u64::from(file.u16(head + 6)?).min(96);
        let options = head + 24;
        let sections_at = options + u64::from(file.u16(head + 20)?);
        // The list of the parts begins later in a program for 64 bits.
        let parts = match file.u16(options)? {
            0x10b => 96,
            0x20b => 112,
            _ => return None,
        };
        // The third one.
        let address = file.u32(options + parts + 16)?;
        for number in 0..sections {
            let section = sections_at + 40 * number;
            let [start, len, at] = [12, 16, 20].map(|field| file.u32(section + field));
            let (start, len, at) = (start?, len?, at?);
            if let Some(inside) = address.checked_sub(start)
                && inside < len
            {
                return Some(Self {
                    at: u64::from(at) + u64::from(inside),
                    address,
                    len: len - inside,
                });
            }
        }
        None
    }

    /// `index`: as in [`Place`].
    fn find(&self, file: &mut impl Read, kind: u32, index: i32) -> Option<Range<u64>> {
        const FOLDER: u32 = 1 << 31;
        let kinds = self.entry(file, 0, -i32::try_from(kind).ok()?)?;
        let names = self.entry(file, kinds.checked_sub(FOLDER)?, index)?;
        let mut data = self.entry(file, names.checked_sub(FOLDER)?, 0)?;
        if data & FOLDER != 0 || data >= self.len {
            return None;
        }
        data = u32::try_from(self.at + u64::from(data)).ok()?;
        let start = file.u32(data.into())?.checked_sub(self.address)?;
        let len = file.u32(u64::from(data) + 4)?;
        if start.checked_add(len)? > self.len {
            return None;
        }
        let start = self.at + u64::from(start);
        Some(start..start + u64::from(len))
    }

    /// Where an entry of the folder at `folder` leads: the one at `index`, or the one whose number is that without the minus.
    fn entry(&self, file: &mut impl Read, folder: u32, index: i32) -> Option<u32> {
        if folder >= self.len {
            return None;
        }
        let folder = self.at + u64::from(folder);
        let named = usize::from(file.u16(folder + 12)?);
        let count = named + usize::from(file.u16(folder + 14)?);
        let entry = |number: usize| folder + 16 + 8 * number as u64;
        if let Ok(index) = usize::try_from(index) {
            return (index < count).then(|| file.u32(entry(index) + 4))?;
        }
        // Those with a number come after those with a name. There can be many icons.
        for number in named..count.min(named + 32 * MOST) {
            if file.u32(entry(number))? == index.unsigned_abs() {
                return file.u32(entry(number) + 4);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Read for &[u8] {
        fn read(&mut self, at: u64, out: &mut [u8]) -> Option<()> {
            let from = self.get(usize::try_from(at).ok()?..)?;
            out.copy_from_slice(from.get(..out.len())?);
            Some(())
        }
    }

    fn put(out: &mut Vec<u8>, at: usize, words: &[u32]) {
        out.resize(out.len().max(at + 4 * words.len()), 0);
        for (number, word) in words.iter().enumerate() {
            out[at + 4 * number..][..4].copy_from_slice(&word.to_le_bytes());
        }
    }

    fn wide_text(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// A shortcut to `program`, with `icon` as the place of its icon.
    fn shortcut(program: &str, icon: Option<(&str, i32)>) -> Vec<u8> {
        let mut link = vec![];
        let flags = 1 | 2 | 4 | 128 | if icon.is_some() { 64 } else { 0 };
        put(&mut link, 0, &[76]);
        put(&mut link, 20, &[flags]);
        put(&mut link, 56, &[icon.map_or(0, |icon| icon.1) as u32]);
        link.resize(76, 0);
        link.extend([3, 0, 9, 9, 9]);
        let mut info = vec![];
        let len = 28 + program.len() as u32 + 1;
        put(&mut info, 0, &[len, 28, 1, 0, 28, 0, len - 1]);
        info.extend(program.bytes());
        info.push(0);
        link.extend(info);
        for text in ["a name"].into_iter().chain(icon.map(|icon| icon.0)) {
            link.extend((text.encode_utf16().count() as u16).to_le_bytes());
            link.extend(wide_text(text));
        }
        link
    }

    #[test]
    fn a_shortcut_names_its_icon_or_its_program() {
        let link = shortcut(r"C:\Program Files\Notepad++\notepad++.exe", None);
        let found = place(&link).unwrap();
        assert_eq!(found.path(), "Program Files/Notepad++/notepad++.exe");
        assert_eq!(found.index, 0);
        for len in 0..link.len() {
            // Cut short it can still be known, but never goes wrong.
            place(&link[..len]);
        }
        let other = shortcut(r"C:\a.exe", Some((r"C:\b.ico", 0)));
        assert_eq!(super::program(&other).unwrap().path(), "a.exe");
        assert_eq!(place(&other).unwrap().path(), "b.ico");
        let icon = |path| place(&shortcut(r"C:\a.exe", Some((path, -5)))).unwrap();
        let found = icon(r"%ProgramFiles%\Räksmörgås\b.ico");
        assert_eq!(found.path(), "Program Files/Räksmörgås/b.ico");
        assert_eq!(found.index, -5);
        // What is not on `C:`, or leads out of it: the program's own.
        for path in [
            r"D:\b.ico",
            r"C:\..\..\b.ico",
            "b.ico",
            "",
            r"C:\",
            r"\\server\b.ico",
        ] {
            assert_eq!(icon(path).path(), "a.exe", "{path}");
        }
        assert_eq!(place(&shortcut(r"Z:\home\a.exe", None)), None);
        assert_eq!(place(b"not a shortcut"), None);
    }

    /// A program with one group of icons, whose number is 7: of 16, 256 and 48 pixels.
    fn program(options: u32, parts: usize) -> Vec<u8> {
        const FOLDER: u32 = 1 << 31;
        const AT: usize = 0x400;
        const ADDRESS: u32 = 0x3000;
        let mut file = b"MZ".to_vec();
        put(&mut file, 60, &[0x80]);
        put(&mut file, 0x80, &[u32::from_le_bytes(*b"PE\0\0"), 1 << 16]);
        put(&mut file, 0x80 + 20, &[240]);
        put(&mut file, 0x98, &[options]);
        put(&mut file, 0x98 + parts + 16, &[ADDRESS]);
        put(&mut file, 0x98 + 240 + 8, &[0, ADDRESS, 0x400, AT as u32]);
        // Two kinds, then the names in each, and then one language for each of those.
        let folder = |file: &mut Vec<u8>, at: usize, entries: &[u32]| {
            let count = entries.len() as u32 / 2;
            put(file, AT + at + 12, &[count << 16]);
            put(file, AT + at + 16, entries);
        };
        folder(&mut file, 0, &[3, FOLDER | 0x40, 14, FOLDER | 0x80]);
        let icons = [1, FOLDER | 0xa0, 2, FOLDER | 0xc0, 3, FOLDER | 0xe0];
        folder(&mut file, 0x40, &icons);
        folder(&mut file, 0x80, &[7, FOLDER | 0x100]);
        for (number, at) in [0xa0, 0xc0, 0xe0, 0x100].into_iter().enumerate() {
            let data = 0x120 + 16 * number as u32;
            folder(&mut file, at, &[1033, data]);
            let what = [ADDRESS + 0x200 + 0x40 * number as u32, 0x30];
            put(&mut file, AT + data as usize, &what);
        }
        let mut group = vec![0, 0, 1, 0, 3, 0];
        for (edge, id) in [(16, 1), (0, 2), (48, 3)] {
            group.extend([edge, edge, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, id, 0]);
        }
        file.resize(AT + 0x400, 0);
        file[AT + 0x2c0..][..group.len()].copy_from_slice(&group);
        file
    }

    #[test]
    fn the_icon_in_a_program() {
        for (options, parts) in [(0x10b, 96), (0x20b, 112)] {
            let file = program(options, parts);
            // The one of 256 pixels: larger than what is wanted is better than smaller.
            let right = Some(0x640..0x670);
            assert_eq!(icon(&mut &file[..], 0), right);
            assert_eq!(icon(&mut &file[..], -7), right);
            assert_eq!(icon(&mut &file[..], 1), None);
            assert_eq!(icon(&mut &file[..], -8), None);
            assert_eq!(icon(&mut &file[..], i32::MIN), None);
            // Whatever is changed in it, nothing goes wrong.
            for at in 0..file.len() {
                for value in [0, 0x7f, 0xff] {
                    let mut file = file.clone();
                    file[at] = value;
                    icon(&mut &file[..], 0);
                    icon(&mut &file[..], -7);
                }
            }
            for len in 0..file.len() {
                icon(&mut &file[..len], 0);
            }
        }
        assert_eq!(icon(&mut &b"MZ"[..], 0), None);
    }

    #[test]
    fn the_icon_in_a_file_of_icons() {
        let mut file = vec![0, 0, 1, 0, 3, 0];
        for (edge, bits, start) in [(64, 8, 100), (64, 32, 200), (128, 32, 300)] {
            file.extend([edge, edge, 0, 0, 1, 0, bits, 0, 10, 0, 0, 0]);
            file.extend(u32::to_le_bytes(start));
        }
        assert_eq!(icon(&mut &file[..], 0), Some(200..210));
        // A picture for the pointer.
        file[2] = 2;
        assert_eq!(icon(&mut &file[..], 0), None);
    }
}
