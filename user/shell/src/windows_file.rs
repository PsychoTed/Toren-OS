// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a Windows program from a file is called while Wine runs it.

use core::fmt::{Result, Write};

/// What the file is, as the end of its name. By its first bytes: the name has only said whom to ask.
pub fn kind(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"MZ") {
        Some(".exe")
    } else if head.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        Some(".msi")
    } else {
        None
    }
}

/// Write `name` as Windows can have it, with the ending `kind`.
pub fn file_name(out: &mut impl Write, name: &str, kind: &str) -> Result {
    let at = name.len().checked_sub(kind.len());
    let at = at.filter(|&at| name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(kind));
    let stem = name[..at.unwrap_or(name.len())].trim_matches([' ', '.']);
    let allowed = |c: &char| {
        !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    };
    let mut allowed = stem.chars().filter(allowed).peekable();
    // Windows would read `con.exe` as the name of a device.
    if allowed.peek().is_none() || is_device(stem) {
        out.write_str("program")?;
    }
    allowed.try_for_each(|c| out.write_char(c))?;
    out.write_str(kind)
}

/// Also with something after a point, as `con.old`.
fn is_device(stem: &str) -> bool {
    let word = stem.split('.').next().unwrap_or(stem).trim_end();
    let is = |names: &[&str], word: &str| names.iter().any(|name| word.eq_ignore_ascii_case(name));
    let port = word.strip_suffix(|c: char| c.is_ascii_digit());
    is(&["con", "prn", "aux", "nul"], word) || port.is_some_and(|port| is(&["com", "lpt"], port))
}

/// Where programs are in their `C:` whose windows Wine can only show with an X server (ADR-0077). Steam draws its windows in another
/// program than the one that has them, and Wine cannot do that in Wayland.
pub const NEED_X11: [&str; 1] = ["Program Files (x86)/Steam/steam.exe"];

/// Whether the file of that name, as the user fetched it, installs one of those, or is one. Browsers write a number after a name
/// that they have saved before.
pub fn needs_x11(name: &str) -> bool {
    const NAMES: [&str; 2] = ["SteamSetup", "steam.exe"];
    NAMES.iter().any(|known| {
        let start = name.get(..known.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(known))
    })
}

/// Write the name of a program's folder, from that of its file: at most 24 of `a-z`, `0-9` and `-` (ADR-0038 section 4a).
/// `number`: 1, or a higher one if there is one with that name.
pub fn make_id(out: &mut impl Write, name: &str, number: u32) -> Result {
    /// With room for `-` and three digits. More than that many get longer names.
    const LONGEST: usize = 20;
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut len = 0;
    let mut gap = false;
    for c in stem.chars() {
        if !c.is_ascii_alphanumeric() {
            gap = len > 0;
            continue;
        }
        if len + usize::from(gap) >= LONGEST {
            break;
        }
        if core::mem::take(&mut gap) {
            out.write_char('-')?;
            len += 1;
        }
        out.write_char(c.to_ascii_lowercase())?;
        len += 1;
    }
    if len == 0 {
        out.write_str("program")?;
    }
    if number > 1 {
        write!(out, "-{number}")?;
    }
    Ok(())
}

/// Whether the name or the path is of a shortcut that can be started: Wine reads its path from a line.
pub fn is_shortcut(path: &str) -> bool {
    let is_kind = path
        .rsplit_once('.')
        .is_some_and(|(_, kind)| kind.eq_ignore_ascii_case("lnk"));
    is_kind && !path.contains(char::is_control) && path.split('/').all(|name| name != "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_needs_an_x_server() {
        for name in [
            "SteamSetup.exe",
            "steamsetup (1).exe",
            "SteamSetup(2).EXE",
            "Steam.exe",
        ] {
            assert!(needs_x11(name), "{name}");
        }
        for name in [
            "",
            "Steam",
            "steamworld.exe",
            "my SteamSetup.exe",
            "Ste\u{e5}m.exe",
        ] {
            assert!(!needs_x11(name), "{name}");
        }
        assert!(
            NEED_X11
                .iter()
                .all(|path| needs_x11(path.rsplit('/').next().unwrap()))
        );
    }

    #[test]
    fn names() {
        let own = |name, kind| {
            let mut out = String::new();
            file_name(&mut out, name, kind).unwrap();
            out
        };
        for (name, wanted) in [
            ("npp Installer.exe", "npp Installer.exe"),
            ("Räkna.EXE", "Räkna.exe"),
            // The end was cut off, or never there.
            ("a very long na", "a very long na.exe"),
            ("å", "å.exe"),
            ("a: \"b\".exe", "a b.exe"),
            (".exe", "program.exe"),
            ("..", "program.exe"),
            ("", "program.exe"),
            ("CON.exe", "programCON.exe"),
            ("com1.old.exe", "programcom1.old.exe"),
            ("console.exe", "console.exe"),
            ("com.exe", "com.exe"),
        ] {
            assert_eq!(own(name, ".exe"), wanted);
        }
        assert_eq!(own("a.exe", ".msi"), "a.exe.msi");
    }

    #[test]
    fn folders() {
        let own = |name, number| {
            let mut out = String::new();
            make_id(&mut out, name, number).unwrap();
            out
        };
        for (name, wanted) in [
            ("npp.8.9.9.1.Installer.x64.exe", "npp-8-9-9-1-installe"),
            ("7z2606-x64.exe", "7z2606-x64"),
            ("Räkna  ut (1).exe", "r-kna-ut-1"),
            ("aaaaaaaaaaaaaaaaaaa.bbb.exe", "aaaaaaaaaaaaaaaaaaa"),
            ("..å.exe", "program"),
            ("", "program"),
        ] {
            assert_eq!(own(name, 1), wanted);
        }
        assert_eq!(own("a.exe", 2), "a-2");
    }

    #[test]
    fn shortcuts() {
        for good in ["a.lnk", "Start Menu/Å b.LNK", ".lnk"] {
            assert!(is_shortcut(good), "{good}");
        }
        for bad in [
            "lnk",
            "a.exe",
            "",
            "a\n.lnk",
            "../a.lnk",
            "b/../a.lnk",
            "a.lnk/b",
        ] {
            assert!(!is_shortcut(bad), "{bad}");
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(kind(b"MZ\x90"), Some(".exe"));
        assert_eq!(kind(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1\0"), Some(".msi"));
        for other in [&b""[..], b"M", b"\x7fELF", b"\xd0\xcf\x11\xe0"] {
            assert_eq!(kind(other), None);
        }
    }
}
