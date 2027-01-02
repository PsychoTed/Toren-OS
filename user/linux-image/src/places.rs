// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folders that a Linux program sees as one tree of files: what the shell says about them in the arguments for the
//! runtime and for the service that its programs share.
//!
//! One word: the number of the first folder, which is `/`, and then the others in it, such as
//! `1f,usr:2a:r,home:30`. Numbers are in base 16, and `r` is for a folder that the program can only read.

use core::fmt::{self, Display, Formatter};

/// The capabilities for the folders, in this order.
pub const GRANTS: [&str; MOST] = [
    "files", "files-1", "files-2", "files-3", "files-4", "files-5", "files-6",
];
/// The first one too. Every process of the command has a capability for each.
pub const MOST: usize = 7;

/// Where an installed app sees its own files, its runtime and its data, which is the user's.
pub const APP: &str = "app";
pub const RUNTIME: &str = "usr";
pub const HOME: &str = "home";
/// The app's own folder in the user's Downloads, if it asked for that folder.
pub const DOWNLOADS: &str = "downloads";
/// All of the user's files, if the app can have them: closed as long as the user does not let it.
pub const USER: &str = "user";
/// The programs that draw with the graphics card (Mesa), if the app draws with it and has none of its own. Wine always has them, and draws
/// with the processor.
pub const GRAPHICS: &str = "graphics";
/// The places with what came from a repository.
pub const INSTALLED: [&str; 3] = [APP, RUNTIME, GRAPHICS];

/// Where in the first folder is what an app wrote since its last start from the desktop, which shows nobody that text: a folder,
/// one in it, and the file.
pub const LOG: [&str; 3] = ["var", "log", "app.txt"];

/// What a program finds beside its files, in the number that the runtime gets: windows on the desktop, and sound.
pub const HAS_WINDOWS: u64 = 1;
pub const HAS_SOUND: u64 = 2;

/// The last file of a `C:` that is whole, beside it in Wine's folder [`PREFIX`]: for which version of Wine it was made.
pub const WINDOWS_VERSION: &str = "toren-version";
/// Proton's Wine as the app's program, by its path in the app: Flathub has Proton in a folder with files of its own beside it.
pub const PROTON: &str = "/app/files/lib/wine/x86_64-unix/wine";
/// Wine's folder in [`HOME`].
pub const PREFIX: &str = ".wine";

/// A folder in the first one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Place<'a> {
    pub name: &'a str,
    pub root: u64,
    pub to_read: bool,
}

impl Display for Place<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let end = if self.to_read { ":r" } else { "" };
        write!(f, ",{}:{:x}{end}", self.name, self.root)
    }
}

/// The number of the first folder, and the others: `None` for one that is not written as it should be.
pub fn read(word: &str) -> Option<(u64, impl Iterator<Item = Option<Place<'_>>>)> {
    let mut parts = word.split(',');
    let root = u64::from_str_radix(parts.next()?, 16).ok()?;
    Some((root, parts.map(place)))
}

fn place(text: &str) -> Option<Place<'_>> {
    let (name, rest) = text.split_once(':')?;
    let (root, to_read) = match rest.split_once(':') {
        Some((root, "r")) => (root, true),
        Some(_) => return None,
        None => (rest, false),
    };
    let root = u64::from_str_radix(root, 16).ok()?;
    (!name.is_empty()).then_some(Place {
        name,
        root,
        to_read,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec::Vec;

    #[test]
    fn what_is_written_is_read() {
        let place = |name, root, to_read| Place {
            name,
            root,
            to_read,
        };
        let places = [place("usr", 0x2a, true), place("home", u64::MAX, false)];
        let word = format!("1f{}{}", places[0], places[1]);
        assert_eq!(word, "1f,usr:2a:r,home:ffffffffffffffff");
        let (root, read_places) = read(&word).unwrap();
        assert_eq!(root, 0x1f);
        assert_eq!(read_places.collect::<Vec<_>>(), places.map(Some));
        assert_eq!(read("0").unwrap().1.count(), 0);
    }

    #[test]
    fn other_words() {
        assert!(read("").is_none());
        assert!(read("x,usr:1").is_none());
        for bad in ["1,", "1,usr", "1,usr:", "1,:1", "1,usr:1:w", "1,usr:1:r:"] {
            let (_, mut places) = read(bad).unwrap();
            assert_eq!(places.next(), Some(None), "{bad}");
        }
    }
}
