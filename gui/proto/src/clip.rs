// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user has copied or cut in one window of the file manager, for the others (ADR-0084): a path, and not what is there. It is
//! the name of a [`PickKind::Clip`](crate::PickKind::Clip), and the bytes of the memory object of
//! [`ObjectKind::Clip`](crate::ObjectKind::Clip):
//!
//! | Bytes | |
//! | --- | --- |
//! | 0..8 | [`MAGIC`] |
//! | 8 | 1 if it was cut, else 0 |
//! | 9 | nothing |
//! | 10..12 | `u16` length of the path, 0 if there is nothing any more |
//! | 12.. | the path |
//!
//! The path is below the home, or with a `/` in front from the root. With a `/` at the end it is that of a folder.

use crate::pick::MAX_PICK_PATH_BYTES;

pub const MAGIC: [u8; 8] = *b"TORENCL1";
const HEAD: usize = 12;
/// The longest one.
pub const MOST: usize = HEAD + MAX_PICK_PATH_BYTES;

pub fn valid_path(path: &str) -> bool {
    let inside = path.strip_prefix('/').unwrap_or(path);
    let inside = inside.strip_suffix('/').unwrap_or(inside);
    path.len() <= MAX_PICK_PATH_BYTES && crate::pick::valid_path(inside)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Clip<'a> {
    pub path: &'a str,
    /// It is to be moved and not copied.
    pub cut: bool,
}

/// `None` outside: these bytes are no clip. `None` inside: there is nothing any more.
pub fn decode(bytes: &[u8]) -> Option<Option<Clip<'_>>> {
    let (head, rest) = bytes.split_first_chunk::<HEAD>()?;
    let cut = match head[8..10] {
        [0, 0] => false,
        [1, 0] => true,
        _ => return None,
    };
    if head[..8] != MAGIC {
        return None;
    }
    let path = rest.get(..usize::from(u16::from_le_bytes([head[10], head[11]])))?;
    let path = core::str::from_utf8(path).ok()?;
    match path {
        "" if !cut => Some(None),
        _ => valid_path(path).then_some(Some(Clip { path, cut })),
    }
}

/// Write it to `out`, and return its length.
pub fn encode(clip: Option<Clip<'_>>, out: &mut [u8]) -> Option<usize> {
    let Clip { path, cut } = clip.unwrap_or(Clip {
        path: "",
        cut: false,
    });
    if clip.is_some() && !valid_path(path) {
        return None;
    }
    let len = HEAD + path.len();
    let (head, rest) = out.get_mut(..len)?.split_at_mut(HEAD);
    head[..8].copy_from_slice(&MAGIC);
    head[8..10].copy_from_slice(&[cut.into(), 0]);
    head[10..].copy_from_slice(&(path.len() as u16).to_le_bytes());
    rest.copy_from_slice(path.as_bytes());
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let mut out = [0xff; MOST];
        for path in ["a.txt", "Desktop/b c/", "/system/assets/logo.png"] {
            for cut in [false, true] {
                let clip = Some(Clip { path, cut });
                let len = encode(clip, &mut out).unwrap();
                assert_eq!(decode(&out), Some(clip));
                for short in 0..len {
                    assert_eq!(decode(&out[..short]), None);
                }
            }
        }
        encode(None, &mut out).unwrap();
        assert_eq!(decode(&out), Some(None));
        // Nothing that is to be moved.
        out[8] = 1;
        assert_eq!(decode(&out), None);
    }

    #[test]
    fn paths_that_climb_or_say_nothing_are_none() {
        let mut out = [0; MOST];
        for path in ["", "/", "//", "a//b", "../a", "a/../b", "a//", "a/."] {
            assert!(!valid_path(path), "{path:?}");
            assert_eq!(encode(Some(Clip { path, cut: false }), &mut out), None);
        }
    }
}
