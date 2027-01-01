// SPDX-License-Identifier: MIT OR Apache-2.0
//! A shortcut to a program (ADR-0082): which one, and the picture to show. It is a file on the disk, and the same bytes in
//! the memory object of [`ObjectKind::Shortcut`](crate::ObjectKind::Shortcut). It says nothing of what the program is to do:
//! whoever writes one can have a program started that the user has, and nothing else.
//!
//! | Bytes | |
//! | --- | --- |
//! | 0..8 | [`MAGIC`] |
//! | 8..10 | `u16` length of the id |
//! | 10..12 | `u16` pixels on each side of the picture: [`EDGE`], or 0 for none |
//! | 12..16 | nothing |
//! | 16.. | the id, and then red, green, blue and opacity for each pixel |

use crate::installed::EDGE;

pub const MAGIC: [u8; 8] = *b"TORENSC1";
/// The end of the file's name.
pub const ENDING: &str = ".shortcut";
const HEAD: usize = 16;
/// The longest id.
pub const ID: usize = crate::installed::ID;
pub const PIXELS: usize = EDGE * EDGE;
/// The longest shortcut.
pub const MOST: usize = HEAD + ID + PIXELS * 4;

/// A program's id as a shortcut may have it. Whether there is such a program only the desktop knows.
pub fn valid_id(id: &str) -> bool {
    (1..=ID).contains(&id.len()) && !id.chars().any(char::is_control)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shortcut<'a> {
    /// The id of an installed program, or of one of Toren's own.
    pub id: &'a str,
    /// Red, green, blue and opacity for each of [`PIXELS`], or empty.
    pub picture: &'a [u8],
}

impl<'a> Shortcut<'a> {
    /// The shortcut that `bytes` begin with, and its length.
    pub fn decode(bytes: &'a [u8]) -> Option<(Self, usize)> {
        let (head, rest) = bytes.split_first_chunk::<HEAD>()?;
        let word = |at: usize| usize::from(u16::from_le_bytes([head[at], head[at + 1]]));
        let pixels = match word(10) {
            0 => 0,
            EDGE => PIXELS * 4,
            _ => return None,
        };
        if head[..8] != MAGIC || head[12..] != [0; 4] {
            return None;
        }
        let (id, rest) = rest.split_at_checked(word(8))?;
        let id = core::str::from_utf8(id).ok().filter(|id| valid_id(id))?;
        let picture = rest.get(..pixels)?;
        Some((Self { id, picture }, HEAD + id.len() + pixels))
    }
}

/// Write a shortcut to `out` and return its length. `picture`: the pixels, by their number.
pub fn encode(
    id: &str,
    picture: Option<impl Fn(usize) -> [u8; 4]>,
    out: &mut [u8],
) -> Option<usize> {
    if !valid_id(id) {
        return None;
    }
    let pixels = picture.as_ref().map_or(0, |_| PIXELS);
    let len = HEAD + id.len() + pixels * 4;
    let (head, rest) = out.get_mut(..len)?.split_at_mut(HEAD);
    let edge = if pixels == 0 { 0 } else { EDGE as u16 };
    head.fill(0);
    head[..8].copy_from_slice(&MAGIC);
    head[8..10].copy_from_slice(&(id.len() as u16).to_le_bytes());
    head[10..12].copy_from_slice(&edge.to_le_bytes());
    let (name, to) = rest.split_at_mut(id.len());
    name.copy_from_slice(id.as_bytes());
    if let Some(picture) = picture {
        for (at, pixel) in to.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *pixel = picture(at);
        }
    }
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Option<fn(usize) -> [u8; 4]> = None;

    #[test]
    fn it_comes_back_as_it_was() {
        let mut bytes = [0xaa; MOST + 7];
        for id in [
            "files",
            "org.example.Mines",
            "windows.a/Start/Ö b",
            &"x".repeat(ID),
        ] {
            let len = encode(id, NONE, &mut bytes).unwrap();
            let (own, read) = Shortcut::decode(&bytes).unwrap();
            assert_eq!((own.id, own.picture, read), (id, &[][..], len));
            let pixel = |at: usize| [at as u8, (at >> 8) as u8, 3, 255];
            let len = encode(id, Some(pixel), &mut bytes).unwrap();
            let (own, read) = Shortcut::decode(&bytes).unwrap();
            assert_eq!((own.id, own.picture.len(), read), (id, PIXELS * 4, len));
            assert_eq!(own.picture[4 * 300..][..4], pixel(300));
            assert!(Shortcut::decode(&bytes[..len - 1]).is_none());
        }
        assert_eq!(
            encode(&"x".repeat(ID), Some(|_| [0; 4]), &mut bytes),
            Some(MOST)
        );
    }

    #[test]
    fn what_is_wrong_is_no_shortcut() {
        let mut bytes = [0; 64];
        for id in ["", "a\nb", "a\0", &"x".repeat(ID + 1)] {
            assert_eq!(encode(id, NONE, &mut [0; MOST + 9]), None, "{id:?}");
        }
        assert_eq!(encode("files", NONE, &mut bytes[..20]), None);
        let len = encode("files", NONE, &mut bytes).unwrap();
        for at in (0..len).filter(|at| !(16..21).contains(at)) {
            let mut wrong = bytes;
            wrong[at] ^= 0x80;
            assert!(Shortcut::decode(&wrong[..len]).is_none(), "{at}");
        }
        bytes[17] = 0xff;
        assert!(Shortcut::decode(&bytes).is_none());
        assert!(Shortcut::decode(&[]).is_none());
    }
}
