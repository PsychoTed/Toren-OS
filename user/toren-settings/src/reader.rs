// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fixed response from the isolated reader. No strings, key IDs or pointers.
use super::{Appearance, Key, ThemeId, Values, defaults};

/// File rejections only. Zero means success, one means setup failed, and
/// other process statuses (including panic) must stay distinct from bad data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Rejection {
    Syntax = 2,
    Contrast = 3,
    ReservedColour = 4,
    FileTooLarge = 5,
    StringTooLong = 6,
    IntegerOverflow = 7,
}

impl Rejection {
    pub fn from_exit(code: u32) -> Option<Self> {
        use Rejection::*;
        [
            Syntax,
            Contrast,
            ReservedColour,
            FileTooLarge,
            StringTooLong,
            IntegerOverflow,
        ]
        .into_iter()
        .find(|r| *r as u32 == code)
    }
}

/// Eight bytes of header, then one word for each theme key.
pub const SIZE: usize = 8 + 4 * super::MAX_BATCH;
const MAGIC: &[u8; 4] = b"THM2";

#[derive(Debug, PartialEq, Eq)]
pub struct Candidate {
    values: Values,
    pub panel_height: Option<u8>,
}

impl Candidate {
    pub(crate) fn record(&self) -> [u8; SIZE] {
        encode(&self.values, self.panel_height)
    }

    /// Never expose defaults for unrelated preferences to a future writer.
    pub fn settings(&self) -> impl Iterator<Item = super::Value> + '_ {
        keys().map(|k| self.values[k as usize])
    }
}

fn keys() -> impl Iterator<Item = Key> {
    Key::ALL.into_iter().filter(|k| k.is_theme())
}

pub fn encode(values: &Values, height: Option<u8>) -> [u8; SIZE] {
    let mut bytes = [0; SIZE];
    bytes[..4].copy_from_slice(MAGIC);
    bytes[4] = height.unwrap_or(0);
    for (slot, k) in bytes[8..].as_chunks_mut::<4>().0.iter_mut().zip(keys()) {
        slot.copy_from_slice(&values[k as usize].raw().to_le_bytes());
    }
    bytes
}

/// Decode only a private copy taken after a successful exit. Never trust a
/// child's validity flag or let it choose a setting outside this schema.
pub fn validate(bytes: &[u8]) -> Option<Candidate> {
    if bytes.len() != SIZE || &bytes[..4] != MAGIC || bytes[5..8] != [0; 3] {
        return None;
    }
    let panel_height = match bytes[4] {
        0 => None,
        h @ 24..=64 => Some(h),
        _ => return None,
    };
    let mut values = defaults();
    let mut words = bytes[8..].as_chunks::<4>().0.iter();
    for key in keys() {
        let n = u32::from_le_bytes(*words.next()?);
        values[key as usize] = key.value(n)?;
    }
    if words.next().is_some() {
        return None;
    }
    Appearance::resolve(&values).ok()?;
    Some(Candidate {
        values,
        panel_height,
    })
}

/// What the reader puts in its result page: the record, then the theme's own
/// ID with zeros after it.
pub const RESULT_SIZE: usize = SIZE + 32;

pub fn encode_result(id: ThemeId, values: &Values, height: Option<u8>) -> [u8; RESULT_SIZE] {
    let mut bytes = [0; RESULT_SIZE];
    bytes[..SIZE].copy_from_slice(&encode(values, height));
    let name = id.name().as_bytes();
    bytes[SIZE..SIZE + name.len()].copy_from_slice(name);
    bytes
}

/// As [`validate`], for the whole result: the ID must be one a theme can have.
pub fn validate_result(bytes: &[u8]) -> Option<(ThemeId, Candidate)> {
    let (record, id) = bytes.split_first_chunk::<SIZE>()?;
    if id.len() != RESULT_SIZE - SIZE {
        return None;
    }
    let end = id.iter().rposition(|&b| b != 0)? + 1;
    let id = ThemeId::new(core::str::from_utf8(&id[..end]).ok()?)?;
    Some((id, validate(record)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_needs_a_valid_id_and_record() {
        for name in ["a", "my-theme", &"x".repeat(32)] {
            let id = ThemeId::new(name).unwrap();
            let good = encode_result(id, &defaults(), None);
            assert_eq!(validate_result(&good).unwrap().0, id);
            assert!(validate_result(&good[..RESULT_SIZE - 1]).is_none());
            for (at, byte) in [(4, 65), (SIZE, b'/'), (SIZE, 0), (SIZE, 0xff)] {
                let mut bad = good;
                bad[at] = byte;
                // One changed byte can leave a shorter valid ID only at its end.
                assert!(validate_result(&bad).is_none(), "{name} {at} {byte}");
            }
        }
        let mut hidden = encode_result(ThemeId::new("a").unwrap(), &defaults(), None);
        hidden[SIZE + 5] = b'b';
        assert!(validate_result(&hidden).is_none());
        hidden[SIZE..].fill(0);
        assert!(validate_result(&hidden).is_none());
    }
    #[test]
    fn only_known_rejections_are_decoded() {
        for code in [0, 1, 8, libtoren::PANIC_EXIT_CODE, u32::MAX] {
            assert_eq!(Rejection::from_exit(code), None);
        }
        for code in 2..=7 {
            assert_eq!(Rejection::from_exit(code).unwrap() as u32, code);
        }
    }

    #[test]
    fn rejects_forged_records() {
        let good = encode(&defaults(), Some(24));
        assert_eq!(validate(&good).unwrap().values, defaults());
        for len in 0..SIZE {
            assert!(validate(&good[..len]).is_none());
        }
        for (i, n) in [(0, 0), (4, 23), (4, 65), (5, 1)] {
            let mut bad = good;
            bad[i] = n;
            assert!(validate(&bad).is_none());
        }
        for (i, _) in keys().enumerate() {
            let mut bad = good;
            bad[8 + 4 * i..12 + 4 * i].fill(255);
            assert!(validate(&bad).is_none());
        }
        for (k, text) in [
            (Key::OverrideAccent, "#56C8E8"),
            (Key::OverrideText, "#10141C"),
            (Key::GlassTint, "#56C8E8"),
        ] {
            let mut values = defaults();
            values[k as usize] = k.parse(text).unwrap();
            assert!(validate(&encode(&values, Some(64))).is_none());
        }
    }
}
