// SPDX-License-Identifier: MIT OR Apache-2.0
//! The apps' pictures in one file: a head that says where each is, and then the pictures, PNG files as they came from the
//! server. The head is its length (`u64`, little-endian) and a line for each picture, sorted by id: `<id> <checksum> <length>`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

/// The length in front of the lines.
pub const FRONT: usize = 8;

/// One picture. Its place counts from the beginning of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    pub id: String,
    pub checksum: String,
    pub place: Range<usize>,
}

/// How long the lines are, from the first [`FRONT`] bytes.
pub fn head(front: &[u8]) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(*front.first_chunk()?)).ok()
}

/// What the lines say. `size` is that of the whole file: a head that names more than there is counts for nothing.
pub fn icons(lines: &[u8], size: usize) -> Option<Vec<Icon>> {
    let mut at = FRONT.checked_add(lines.len())?;
    let mut icons = Vec::new();
    for line in core::str::from_utf8(lines).ok()?.lines() {
        let mut words = line.split(' ');
        let (id, checksum) = (words.next()?.into(), words.next()?.into());
        let end = at.checked_add(words.next()?.parse().ok()?)?;
        icons.push(Icon {
            id,
            checksum,
            place: at..end,
        });
        at = end;
    }
    let is_sorted = icons.is_sorted_by(|a, b| a.id < b.id);
    (at == size && is_sorted).then_some(icons)
}

/// Makes the file. The pictures are to be sorted by id, and no id has a space in it.
pub fn pack<'a>(icons: impl Iterator<Item = (&'a str, String, &'a [u8])>) -> Vec<u8> {
    let (mut lines, mut pictures) = (String::new(), Vec::new());
    for (id, checksum, picture) in icons {
        lines.push_str(&format!("{id} {checksum} {}\n", picture.len()));
        pictures.push(picture);
    }
    let mut file = Vec::from((lines.len() as u64).to_le_bytes());
    file.extend_from_slice(lines.as_bytes());
    file.extend(pictures.into_iter().flatten());
    file
}

/// The picture of an app. An empty one counts as none. Some pictures have the name of the app's file for the menu.
pub fn icon<'a>(icons: &'a [Icon], id: &str) -> Option<&'a Icon> {
    let named = |id: &str| {
        let at = icons.binary_search_by(|icon| icon.id.as_str().cmp(id)).ok();
        at.and_then(|at| icons.get(at))
    };
    named(id)
        .or_else(|| named(&format!("{id}.desktop")))
        .filter(|icon| !icon.place.is_empty())
}
