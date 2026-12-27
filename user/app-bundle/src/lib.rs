// SPDX-License-Identifier: MIT OR Apache-2.0
//! The apps that come with Toren, in one file: everything that [`toren_packages`] asks a server for when it installs them.
//! The installer hands it out as if it were that server ([`Bundle`] is a [`Server`]). So the apps are checked, unpacked and
//! put in their places by the same code as those from the app library, which updates them later as it does any other.
//!
//! Nothing here is trusted: Flathub's signature is checked when the apps are installed.
//!
//! | | |
//! |---|---|
//! | [`MAGIC`] | |
//! | `u64` | When it was made, in seconds since 1970 |
//! | `u32` | How long the next is |
//! | text | The apps' ids, a line each |
//! | `u32` | How many files there are |
//! | for each | `u64` its size, `u16` how long its name is, and the name |
//! | | The files, in the same order |
//!
//! Numbers are little-endian. What comes after the last file is ignored.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
#![cfg_attr(test, allow(clippy::arithmetic_side_effects, clippy::indexing_slicing))]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use toren_packages::{Error, Result, Server};

pub const MAGIC: &[u8; 16] = b"TOREN-APPS-1\0\0\0\0";

/// What [`Server::get`] fails with when there is no such file, as a web server does.
pub const NOT_FOUND: u32 = 404;
/// The same when the file is longer than what was asked for.
pub const TOO_LONG: u32 = 413;

#[derive(Debug, PartialEq, Eq)]
pub struct Bundle<'a> {
    /// When it was made, in seconds since 1970.
    pub made: u64,
    ids: &'a str,
    files: BTreeMap<&'a str, &'a [u8]>,
}

impl<'a> Bundle<'a> {
    /// `None`: it is not whole.
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        let mut rest = bytes.strip_prefix(MAGIC)?;
        let made = u64::from_le_bytes(take(&mut rest)?);
        let len = u32::from_le_bytes(take(&mut rest)?);
        let ids = text(&mut rest, len as usize)?;
        let count = u32::from_le_bytes(take(&mut rest)?);
        let mut names = Vec::new();
        for _ in 0..count {
            let size = u64::from_le_bytes(take(&mut rest)?);
            let len = u16::from_le_bytes(take(&mut rest)?);
            let name = text(&mut rest, len.into())?;
            names.push((name, usize::try_from(size).ok()?));
        }
        let mut files = BTreeMap::new();
        for (name, size) in names {
            let (file, after) = rest.split_at_checked(size)?;
            rest = after;
            files.insert(name, file);
        }
        Some(Bundle { made, ids, files })
    }

    /// The ids of the apps.
    pub fn apps(&self) -> impl Iterator<Item = &'a str> {
        self.ids.lines()
    }
}

fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (first, after) = rest.split_first_chunk()?;
    *rest = after;
    Some(*first)
}

fn text<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a str> {
    let (first, after) = rest.split_at_checked(len)?;
    *rest = after;
    core::str::from_utf8(first).ok()
}

impl Server for &Bundle<'_> {
    fn get(
        &mut self,
        path: &str,
        most: u64,
        give: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        // So that whoever watches sees that it goes on.
        const PIECE: usize = 1 << 20;
        let file = self.files.get(path).ok_or(Error::Server(NOT_FOUND))?;
        if file.len() as u64 > most {
            return Err(Error::Server(TOO_LONG));
        }
        file.chunks(PIECE).try_for_each(give)
    }
}

/// What stands before the files, for whoever makes a bundle. `None`: something does not fit.
pub fn header(made: u64, ids: &[&str], files: &[(&str, u64)]) -> Option<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    out.extend(made.to_le_bytes());
    let ids = ids.join("\n");
    out.extend(u32::try_from(ids.len()).ok()?.to_le_bytes());
    out.extend(ids.as_bytes());
    out.extend(u32::try_from(files.len()).ok()?.to_le_bytes());
    for (name, size) in files {
        out.extend(size.to_le_bytes());
        out.extend(u16::try_from(name.len()).ok()?.to_le_bytes());
        out.extend(name.as_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made() -> Vec<u8> {
        let ids = ["org.example.Hello", "org.example.Other"];
        let mut bytes = header(7, &ids, &[("a/b", 3), ("empty", 0), ("c", 2)]).unwrap();
        bytes.extend(b"abcde");
        bytes
    }

    fn get(bundle: &Bundle<'_>, path: &str, most: u64) -> Result<Vec<u8>> {
        let mut all = Vec::new();
        let mut server = bundle;
        server.get(path, most, &mut |piece| {
            all.extend(piece);
            Ok(())
        })?;
        Ok(all)
    }

    #[test]
    fn a_bundle_hands_out_its_files() {
        let mut bytes = made();
        // The rest of a page.
        bytes.extend([0; 100]);
        let bundle = Bundle::parse(&bytes).unwrap();
        assert_eq!(bundle.made, 7);
        assert!(bundle.apps().eq(["org.example.Hello", "org.example.Other"]));
        assert_eq!(get(&bundle, "a/b", 3).unwrap(), b"abc");
        assert_eq!(get(&bundle, "empty", 0).unwrap(), b"");
        assert_eq!(get(&bundle, "c", 10).unwrap(), b"de");
        assert_eq!(get(&bundle, "a/b", 2), Err(Error::Server(TOO_LONG)));
        assert_eq!(get(&bundle, "b", 9), Err(Error::Server(NOT_FOUND)));
    }

    #[test]
    fn a_bundle_that_is_cut_off_is_none() {
        let bytes = made();
        for end in 0..bytes.len() {
            assert_eq!(Bundle::parse(&bytes[..end]), None, "{end}");
        }
        assert!(Bundle::parse(&bytes).is_some());
        // More files than there is room for, and names that are not text.
        let mut many = header(7, &[], &[]).unwrap();
        let at = many.len() - 4;
        many[at..].fill(0xff);
        assert_eq!(Bundle::parse(&many), None);
        let mut name = header(7, &[], &[("x", 0)]).unwrap();
        *name.last_mut().unwrap() = 0xff;
        assert_eq!(Bundle::parse(&name), None);
    }
}
