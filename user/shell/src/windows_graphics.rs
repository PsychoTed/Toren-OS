// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finds out whether a Windows program draws with Direct3D, which decides if Proton runs it or Wine. By the libraries that it names:
//! those that Windows loads with it, and those that it loads when they are first used. All of it is a stranger's: nothing here
//! trusts a number in it.
//!
//! From Microsoft's description "PE Format".

use crate::windows_icon::Read;

/// The most libraries of one kind that are looked at. Large programs have some hundred.
const MOST: u64 = 512;
/// The longest name of a library that is told, with its ending.
const LONGEST: usize = 64;

/// Whether the library is Direct3D. Not `d3dcompiler_47.dll` and `d3dx9_43.dll`: a program brings those itself, and uses the others
/// beside them.
pub fn is_direct3d(library: &str) -> bool {
    const NAMES: [&str; 8] = [
        "d3d8",
        "d3d9",
        "d3d10",
        "d3d10_1",
        "d3d10core",
        "d3d11",
        "d3d12",
        "dxgi",
    ];
    let stem = library.rsplit_once('.');
    let stem = stem.filter(|(_, ending)| ending.eq_ignore_ascii_case("dll"));
    stem.is_some_and(|(stem, _)| NAMES.iter().any(|name| name.eq_ignore_ascii_case(stem)))
}

/// Files of which a game made with Unity has one in its folder `<name>_Data`: those before Unity 5, those since, and those with all
/// in one compressed file.
pub const UNITY: [&str; 3] = ["mainData", "globalgamemanagers", "data.unity3d"];

/// The name of the program `file` without its ending. A game made with Unity has its data beside it in a folder with that name and
/// `_Data`. Unity loads Direct3D by name while it runs, so neither the game nor `UnityPlayer.dll` names it (seen in 2019.4), and the
/// oldest games have no such library either.
pub fn unity_name(file: &str) -> Option<&str> {
    let (name, ending) = file.rsplit_once('.')?;
    (!name.is_empty() && ending.eq_ignore_ascii_case("exe")).then_some(name)
}

/// Tell `see` the libraries that the program or library `file` names, until it answers `true`. `None`: the file is no program, or
/// damaged. What was told until then is right.
pub fn libraries(file: &mut impl Read, mut see: impl FnMut(&str) -> bool) -> Option<bool> {
    /// Which part of the program lists them, how long each entry is, and where in it the name's place is.
    const LISTS: [(u32, u64, u64); 2] = [(1, 20, 12), (13, 32, 4)];
    let sections = Sections::new(file)?;
    for (part, size, name) in LISTS {
        let Some(address) = sections.part(file, part)? else {
            continue;
        };
        let list = sections.place(file, address)?;
        for number in 0..MOST {
            let entry = list + size * number;
            let name = file.u32(entry + name)?;
            // The last entry is empty.
            if name == 0 {
                break;
            }
            // Very old programs have addresses in memory here, from before they are moved. They have no Direct3D that Proton knows.
            if part == 13 && file.u32(entry)? & 1 == 0 {
                break;
            }
            let at = sections.place(file, name)?;
            let mut text = [0; LONGEST];
            let mut len = 0;
            // One byte at a time, since the file can end right after it.
            while let Some(byte) = text.get_mut(len) {
                file.read(at + len as u64, core::slice::from_mut(byte))?;
                if *byte == 0 {
                    break;
                }
                len += 1;
            }
            // One that is longer, or no text, is none that anybody asks for.
            if len < LONGEST
                && let Ok(text) = core::str::from_utf8(&text[..len])
                && see(text)
            {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// Where the parts of a program are in its file.
struct Sections {
    at: u64,
    count: u64,
    /// The list of the parts, and how many there are.
    parts: u64,
    parts_count: u32,
}

impl Sections {
    fn new(file: &mut impl Read) -> Option<Self> {
        if file.u16(0)? != u16::from_le_bytes(*b"MZ") {
            return None;
        }
        let head = u64::from(file.u32(60)?);
        if file.u32(head)? != u32::from_le_bytes(*b"PE\0\0") {
            return None;
        }
        let options = head + 24;
        // The list of the parts begins later in a program for 64 bits.
        let parts = match file.u16(options)? {
            0x10b => options + 96,
            0x20b => options + 112,
            _ => return None,
        };
        Some(Self {
            at: options + u64::from(file.u16(head + 20)?),
            count: u64::from(file.u16(head + 6)?).min(96),
            parts,
            parts_count: file.u32(parts - 4)?,
        })
    }

    /// The address of the part, or `None` inside if the program has no such part.
    fn part(&self, file: &mut impl Read, number: u32) -> Option<Option<u32>> {
        if number >= self.parts_count {
            return Some(None);
        }
        let address = file.u32(self.parts + 8 * u64::from(number))?;
        Some((address != 0).then_some(address))
    }

    /// Where in the file the address is.
    fn place(&self, file: &mut impl Read, address: u32) -> Option<u64> {
        for number in 0..self.count {
            let section = self.at + 40 * number;
            let [start, len, at] = [12, 16, 20].map(|field| file.u32(section + field));
            if let Some(inside) = address.checked_sub(start?)
                && inside < len?
            {
                return Some(u64::from(at?) + u64::from(inside));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, at: usize, words: &[u32]) {
        out.resize(out.len().max(at + 4 * words.len()), 0);
        for (number, word) in words.iter().enumerate() {
            out[at + 4 * number..][..4].copy_from_slice(&word.to_le_bytes());
        }
    }

    /// A program that loads `first` with it and `later` when they are used.
    fn program(options: u32, parts: usize, first: &[&str], later: &[&str]) -> Vec<u8> {
        const AT: usize = 0x400;
        const ADDRESS: u32 = 0x3000;
        let mut file = b"MZ".to_vec();
        put(&mut file, 60, &[0x80]);
        put(&mut file, 0x80, &[u32::from_le_bytes(*b"PE\0\0"), 1 << 16]);
        put(&mut file, 0x80 + 20, &[240]);
        put(&mut file, 0x98, &[options]);
        put(&mut file, 0x98 + parts - 4, &[16]);
        put(&mut file, 0x98 + 240 + 8, &[0, ADDRESS, 0x600, AT as u32]);
        let mut texts = 0x300;
        for (part, at, size, field, names) in [(1, 0, 20, 12, first), (13, 0x180, 32, 4, later)] {
            if names.is_empty() {
                continue;
            }
            put(&mut file, 0x98 + parts + 8 * part, &[ADDRESS + at as u32]);
            for (number, name) in names.iter().enumerate() {
                let entry = AT + at + size * number;
                put(&mut file, entry, &[1]);
                put(&mut file, entry + field, &[ADDRESS + texts as u32]);
                file.resize(file.len().max(AT + texts), 0);
                file.splice(AT + texts.., name.bytes().chain([0]));
                texts += name.len() + 1;
            }
        }
        file.resize(AT + 0x600, 0);
        file
    }

    fn all(file: &[u8]) -> Option<Vec<String>> {
        let mut found = vec![];
        let ended = libraries(&mut &file[..], |name| {
            found.push(name.into());
            false
        })?;
        assert!(!ended);
        Some(found)
    }

    #[test]
    fn what_a_program_loads() {
        for (options, parts) in [(0x10b, 96), (0x20b, 112)] {
            let first = ["KERNEL32.dll", "UnityPlayer.dll"];
            let file = program(options, parts, &first, &["D3D11.dll"]);
            let names = ["KERNEL32.dll", "UnityPlayer.dll", "D3D11.dll"];
            assert_eq!(all(&file).unwrap(), names);
            assert_eq!(libraries(&mut &file[..], is_direct3d), Some(true));
            let file = program(options, parts, &first, &[]);
            assert_eq!(libraries(&mut &file[..], is_direct3d), Some(false));
            assert_eq!(all(&program(options, parts, &[], &[])).unwrap(), [""; 0]);
        }
        assert_eq!(all(b"MZ"), None);
        assert_eq!(all(b"PK\x03\x04"), None);
    }

    #[test]
    fn a_damaged_program_does_no_harm() {
        let file = program(0x20b, 112, &["a.dll", "d3d9.dll"], &["dxgi.dll"]);
        for at in 0..file.len() {
            for value in [0, 0x7f, 0xff] {
                let mut file = file.clone();
                file[at] = value;
                all(&file);
            }
            all(&file[..at]);
        }
        // A name without an end.
        let long = "x".repeat(200);
        assert_eq!(all(&program(0x20b, 112, &[&long], &[])).unwrap(), [""; 0]);
    }

    #[test]
    fn names_of_direct3d() {
        for good in ["d3d9.dll", "D3D11.DLL", "dxgi.dll", "d3d10_1.dll"] {
            assert!(is_direct3d(good), "{good}");
        }
        for bad in [
            "d3dcompiler_47.dll",
            "d3dx9_43.dll",
            "d3d9",
            "ad3d9.dll",
            "d3d9.exe",
            "",
            "opengl32.dll",
        ] {
            assert!(!is_direct3d(bad), "{bad}");
        }
    }

    #[test]
    fn names_of_unity() {
        assert_eq!(unity_name("Game.exe"), Some("Game"));
        assert_eq!(unity_name("My game 1.2.EXE"), Some("My game 1.2"));
        for bad in ["Game", "Game.dll", ".exe", "", "Game.exe.lnk"] {
            assert_eq!(unity_name(bad), None, "{bad}");
        }
    }

    /// `PROGRAMS`: files to look into, with a space between.
    #[test]
    #[ignore = "needs programs"]
    fn real_programs() {
        for path in std::env::var("PROGRAMS").unwrap().split(' ') {
            let file = std::fs::read(path).unwrap();
            println!(
                "{path}: {:?} {:?}",
                libraries(&mut &file[..], is_direct3d),
                all(&file)
            );
        }
    }
}
