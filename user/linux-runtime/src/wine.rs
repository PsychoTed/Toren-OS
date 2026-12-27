// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an app that is Wine gets besides what every app gets (`app.rs`): Toren's colours and font for the Windows programs
//! in it, and a start that ends with the last of them. Nothing here depends on who built that Wine.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use linux_image::places::HOME;
use toren_linux::{Files, HostError, Kind, Node};
use toren_settings::Palette;

/// The program of such an app.
const WINE: &[u8] = b"/app/bin/wine";
/// The first program ends the app, and an installer often starts what it installed as its last step. So a shell waits for all
/// Windows programs. The first start of all makes the user's `C:`. Wine itself waits only five minutes for that, and then starts
/// the program without the files that are still missing, so it is a step of its own here. From the Apps menu there is no
/// program to start, so there Wine shows its own window with the files.
const START: [&[u8]; 4] = [
    b"/usr/bin/sh",
    b"-c",
    b"[ -e \"$HOME/.wine/system.reg\" ] || { wine wineboot --init; wineserver -w; }
[ $# -gt 0 ] || set -- explorer
wine \"$@\"
status=$?
wineserver -w
exit $status",
    b"wine",
];

/// No notes about what Wine itself lacks, of which there are many. And no question at the first start whether to fetch
/// Wine's parts for .NET and for web pages, which are packages of their own.
pub const ENVIRONMENT: [&[u8]; 2] = [b"WINEDEBUG=fixme-all", b"WINEDLLOVERRIDES=mscoree,mshtml="];

/// Where Wine keeps a user's Windows, if nobody says anything else, and what that has in it.
const PREFIX: &[u8] = b".wine";
const REGISTRY: &[u8] = b"user.reg";
const NEW_REGISTRY: &[u8] = b"user.reg.toren";
const FONTS: [&[u8]; 3] = [b"drive_c", b"windows", b"Fonts"];
const FONT_FILE: &[u8] = b"NotoSans-Regular.ttf";
/// The family that the file says it is.
const FONT_NAME: &str = "Noto Sans";

pub fn is_wine(name: &[u8]) -> bool {
    name == WINE
}

/// The arguments for the start of a Windows program, from those that begin with [`WINE`].
pub fn arguments<'a>(args: &[&'a [u8]]) -> Vec<&'a [u8]> {
    let given = args.iter().skip(1);
    START.iter().chain(given).copied().collect()
}

/// The colours from the word that the shell wrote.
pub fn colours(word: &str) -> Option<Palette> {
    let mut bytes = [0; Palette::BYTES];
    let (pairs, []) = word.as_bytes().as_chunks::<2>() else {
        return None;
    };
    if pairs.len() != bytes.len() {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(pairs) {
        let digit = |at: usize| char::from(pair[at]).to_digit(16);
        *byte = (digit(0)? * 16 + digit(1)?) as u8;
    }
    Some(Palette::from_bytes(&bytes))
}

/// Give Windows programs Toren's look, before the first of them starts. Without an error or a change if the user's Windows
/// has it already.
pub fn prepare(files: &mut impl Files, palette: &Palette, font: &[u8]) -> Result<(), HostError> {
    let root = files.root();
    let home = files.lookup(root, HOME.as_bytes())?.0;
    let prefix = folder(files, home, PREFIX)?;
    let mut fonts = prefix;
    for name in FONTS {
        fonts = folder(files, fonts, name)?;
    }
    let there = files.lookup(fonts, FONT_FILE);
    if there.map_or(0, |(_, about)| about.size) != font.len() as u64 {
        replace(files, fonts, FONT_FILE, font)?;
    }
    let old = match files.lookup(prefix, REGISTRY) {
        Ok((_, about)) if about.kind != Kind::File || about.size > wine_look::LONGEST => {
            return Ok(());
        }
        Ok((file, about)) => read(files, file, about.size)?,
        Err(HostError::NotFound) => Vec::new(),
        Err(e) => return Err(e),
    };
    let Ok(old) = String::from_utf8(old) else {
        return Ok(());
    };
    let Some(new) = wine_look::apply(&old, palette, FONT_NAME) else {
        return Ok(());
    };
    replace(files, prefix, NEW_REGISTRY, new.as_bytes())?;
    // In one step, so that the user's settings are never half there.
    files.rename(prefix, NEW_REGISTRY, prefix, REGISTRY)
}

fn folder(files: &mut impl Files, above: Node, name: &[u8]) -> Result<Node, HostError> {
    match files.lookup(above, name) {
        Ok((node, about)) if about.kind == Kind::Folder => Ok(node),
        // Such as a link: then somebody else decides how it looks.
        Ok(_) => Err(HostError::NotSupported),
        Err(HostError::NotFound) => files.create(above, name, Kind::Folder, 0o755),
        Err(e) => Err(e),
    }
}

fn read(files: &mut impl Files, file: Node, size: u64) -> Result<Vec<u8>, HostError> {
    let mut bytes = vec![0; size as usize];
    let mut len = 0;
    while let Some(rest) = bytes.get_mut(len..).filter(|rest| !rest.is_empty()) {
        match files.read_file(file, len as u64, rest)? {
            0 => break,
            more => len += more,
        }
    }
    bytes.truncate(len);
    Ok(bytes)
}

/// A new file, instead of one that may be there.
fn replace(
    files: &mut impl Files,
    folder: Node,
    name: &[u8],
    bytes: &[u8],
) -> Result<(), HostError> {
    match files.remove(folder, name) {
        Ok(()) | Err(HostError::NotFound) => {}
        Err(e) => return Err(e),
    }
    let file = files.create(folder, name, Kind::File, 0o644)?;
    let mut at = 0;
    while let Some(rest) = bytes.get(at..).filter(|rest| !rest.is_empty()) {
        at += files.write_file(file, at as u64, rest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_linux::ram::Tree;
    use toren_settings::NIGHT;

    fn find(files: &mut Tree, path: &str) -> Option<Vec<u8>> {
        let mut node = files.root();
        let mut size = 0;
        for name in path.split('/') {
            let (next, about) = files.lookup(node, name.as_bytes()).ok()?;
            (node, size) = (next, about.size);
        }
        Some(read(files, node, size).unwrap())
    }

    #[test]
    fn a_new_user_and_one_with_settings() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        prepare(&mut files, &NIGHT, b"a font").unwrap();
        let registry = find(&mut files, "home/.wine/user.reg").unwrap();
        assert!(registry.starts_with(b"WINE REGISTRY Version 2\n"));
        let font = "home/.wine/drive_c/windows/Fonts/NotoSans-Regular.ttf";
        assert_eq!(find(&mut files, font).unwrap(), b"a font");

        // The user has changed something since.
        let prefix = files.lookup(home, PREFIX).unwrap().0;
        let own = [&registry[..], b"\n[Own] 1\n\"Is\"=\"kept\"\n"].concat();
        replace(&mut files, prefix, REGISTRY, &own).unwrap();
        prepare(&mut files, &NIGHT, b"a font").unwrap();
        assert_eq!(find(&mut files, "home/.wine/user.reg").unwrap(), own);

        // Another theme.
        let other = Palette {
            surface: [1, 2, 3],
            ..NIGHT
        };
        prepare(&mut files, &other, b"a newer font").unwrap();
        let text = String::from_utf8(find(&mut files, "home/.wine/user.reg").unwrap()).unwrap();
        assert!(text.contains("\"Menu\"=\"1 2 3\"") && text.contains("\"Is\"=\"kept\""));
        assert_eq!(find(&mut files, font).unwrap(), b"a newer font");
        assert_eq!(find(&mut files, "home/.wine/user.reg.toren"), None);
    }

    #[test]
    fn what_is_not_ours_stays() {
        let mut files = Tree::new(|| 0);
        let root = files.root();
        let home = files.create(root, b"home", Kind::Folder, 0o755).unwrap();
        files.create_link(home, PREFIX, b"/elsewhere").unwrap();
        assert!(prepare(&mut files, &NIGHT, b"a font").is_err());
        files.remove(home, PREFIX).unwrap();
        let prefix = files.create(home, PREFIX, Kind::Folder, 0o755).unwrap();
        for own in [&b"REGEDIT4\n"[..], b"WINE REGISTRY Version 2\n\xff"] {
            replace(&mut files, prefix, REGISTRY, own).unwrap();
            prepare(&mut files, &NIGHT, b"a font").unwrap();
            assert_eq!(find(&mut files, "home/.wine/user.reg").unwrap(), own);
        }
    }

    #[test]
    fn words() {
        let word: String = NIGHT.to_bytes().map(|b| alloc::format!("{b:02x}")).concat();
        assert_eq!(colours(&word), Some(NIGHT));
        for bad in ["-", "", &word[1..], &word[2..], &word.replace("10", "+1")] {
            assert_eq!(colours(bad), None, "{bad}");
        }
        let args = arguments(&[WINE, b"a.exe", b"-x"]);
        assert_eq!(args[3..], [&b"wine"[..], b"a.exe", b"-x"]);
    }
}
