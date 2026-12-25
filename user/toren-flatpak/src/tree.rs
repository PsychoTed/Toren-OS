// SPDX-License-Identifier: MIT OR Apache-2.0
//! Goes through the folders of a commit.

use crate::variant::Value;
use crate::{Checksum, Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

const BAD: Error = Error::Malformed("folder");
const DEPTH: usize = 64;
/// The largest runtimes have some 60,000. One small folder that is named in itself many times could make billions.
const ENTRIES: usize = 400_000;
const NAME_MAX: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Folder,
    /// A file or a symbolic link. The object says which.
    File(Checksum),
}

/// Calls `visit` with the path of each entry, without a `/` in front, and always with a folder before what is in it.
/// `folder` finds the object of a folder. Names that lead elsewhere are refused, and so are two that are the same: a link
/// and a folder with one name would send files to where the link leads.
pub fn walk<'a>(
    root: &Checksum,
    folder: impl Fn(&Checksum) -> Option<&'a [u8]>,
    mut visit: impl FnMut(&str, Entry) -> Result<()>,
) -> Result<()> {
    let mut left = ENTRIES;
    let mut ahead = Vec::from([(String::new(), *root, 0)]);
    while let Some((path, checksum, depth)) = ahead.pop() {
        let data = folder(&checksum).ok_or(Error::Malformed("a folder is missing"))?;
        let [files, folders] = Value::new("(a(say)a(sayay))", checksum.check(data)?).fields()?;
        let mut names = Vec::new();
        for file in files.items()? {
            let [name, checksum] = file?.fields()?;
            let name = check(name.text()?)?;
            left = left.checked_sub(1).ok_or(Error::TooLarge)?;
            names.push(name);
            visit(
                &join(&path, name),
                Entry::File(Checksum::from_value(&checksum)?),
            )?;
        }
        for inner in folders.items()? {
            let [name, checksum, _] = inner?.fields()?;
            let name = check(name.text()?)?;
            left = left.checked_sub(1).ok_or(Error::TooLarge)?;
            if depth == DEPTH {
                return Err(Error::TooLarge);
            }
            names.push(name);
            let path = join(&path, name);
            visit(&path, Entry::Folder)?;
            ahead.push((
                path,
                Checksum::from_value(&checksum)?,
                depth.saturating_add(1),
            ));
        }
        names.sort_unstable();
        if names.array_windows().any(|[a, b]| a == b) {
            return Err(BAD);
        }
    }
    Ok(())
}

fn check(name: &str) -> Result<&str> {
    let bad = name.is_empty() || name == "." || name == ".." || name.contains('/');
    if bad || name.len() > NAME_MAX {
        return Err(BAD);
    }
    Ok(name)
}

fn join(folder: &str, name: &str) -> String {
    let slash = if folder.is_empty() { "" } else { "/" };
    [folder, slash, name].concat()
}
