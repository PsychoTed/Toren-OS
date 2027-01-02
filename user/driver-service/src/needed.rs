// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which packages that the system lists are for a device of this computer.

use alloc::string::String;
use alloc::vec::Vec;
use libtoren::{Error, PackageState};
use toren_drivers::{PACKAGES, Package};
use toren_gui_proto::drivers::{Kind, NAME};

/// A package for a device here. Its list is long, and is read again when it is needed.
#[derive(Debug, Eq, PartialEq)]
pub struct Needed {
    pub index: u64,
    pub name: String,
    pub kind: Kind,
    /// Its device could not be lent, and is asked for again only when the user wants it.
    pub refused: bool,
}

/// What the kernel says about a package, and its list. `None`: there is no such package.
pub type Said = Result<Option<(PackageState, Vec<u8>)>, Error>;

pub fn package(text: &[u8]) -> Option<Package<'_>> {
    toren_drivers::packages(core::str::from_utf8(text).ok()?).next()
}

/// All of them, or an error. The kernel starts this service only if there is one, so none at all is an error too, and not "nothing to do".
pub fn needed(mut query: impl FnMut(u64) -> Said) -> Result<Vec<Needed>, Error> {
    let mut all = Vec::new();
    for index in 0..PACKAGES as u64 {
        // One of a kind that this kernel does not start: later ones can be there.
        let Some((state, text)) = query(index)? else {
            continue;
        };
        if state == PackageState::NotNeeded {
            continue;
        }
        let package = package(&text).filter(|package| package.name.len() <= NAME);
        let package = package.ok_or(Error::NotSupported)?;
        all.push(Needed {
            index,
            name: package.name.into(),
            kind: match package.guest {
                "graphics" => Kind::Graphics,
                "sound" => Kind::Sound,
                "network" => Kind::Network,
                _ => Kind::Other,
            },
            refused: false,
        });
    }
    if all.is_empty() {
        return Err(Error::NotSupported);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;

    fn listed(name: &str, guest: &str, state: PackageState) -> Said {
        let sha = "ab".repeat(48);
        let text = format!(
            "package {name} {guest}\nfile linux 4096 {sha} a\nfile ramdisk 4096 {sha} b\ndriver x\n"
        );
        Ok(Some((state, text.into_bytes())))
    }

    #[test]
    fn all_that_a_device_needs() {
        let all = needed(|index| match index {
            0 => listed("one", "graphics", PackageState::CanStart),
            1 => listed("two", "sound", PackageState::NotNeeded),
            3 => listed("four", "sound", PackageState::Runs),
            _ => Ok(None),
        });
        let all: Vec<_> = (all.unwrap().into_iter())
            .map(|one| (one.index, one.name, one.kind))
            .collect();
        let expected = [
            (0, "one".into(), Kind::Graphics),
            (3, "four".into(), Kind::Sound),
        ];
        assert_eq!(all, expected);
    }

    #[test]
    fn an_error_is_not_an_empty_list() {
        for error in [Error::NoMemory, Error::InvalidArgument] {
            let some = needed(|index| match index {
                0 => listed("one", "graphics", PackageState::CanStart),
                _ => Err(error),
            });
            assert_eq!(some, Err(error));
        }
        assert!(needed(|_| Ok(None)).is_err());
        assert!(needed(|_| Ok(Some((PackageState::CanStart, b"?".to_vec())))).is_err());
    }
}
