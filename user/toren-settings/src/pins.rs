// SPDX-License-Identifier: MIT OR Apache-2.0
use core::fmt;

const IDS: &[&str] = include!(concat!(env!("OUT_DIR"), "/pin_ids.rs"));
const BASE: u32 = IDS.len() as u32 + 1;
pub use crate::pin_capacity::MAX_PINS;

/// One settings word on the wire. Digits are one-based so zero means
/// end-of-list. Never write these image-local codes to a settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pins(u32);

impl Pins {
    pub const DEFAULT: Self = Self(1);
    pub const EMPTY: Self = Self(0);
    pub fn code(self) -> u32 {
        self.0
    }

    pub fn decode(mut code: u32) -> Option<Self> {
        let pins = Self(code);
        let mut seen = [0; MAX_PINS];
        for i in 0..MAX_PINS {
            if code == 0 {
                break;
            }
            let n = code % BASE;
            if n == 0 || seen[..i].contains(&n) {
                return None;
            }
            seen[i] = n;
            code /= BASE;
        }
        (code == 0).then_some(pins)
    }

    pub fn ids(self) -> impl Iterator<Item = &'static str> {
        let mut code = self.0;
        core::iter::from_fn(move || {
            if code == 0 {
                return None;
            }
            let digit = code % BASE;
            code /= BASE;
            Some(IDS[digit as usize - 1])
        })
    }

    /// Keep unavailable IDs in the original document across unrelated
    /// edits. Only installed pins participate in the current session.
    pub fn parse(text: &str, stored: bool) -> Option<Self> {
        let list = text.strip_prefix('[')?.strip_suffix(']')?.trim();
        if list.is_empty() {
            return Some(Self::EMPTY);
        }
        let mut code = 0u32;
        for (i, item) in list.rsplit(',').enumerate() {
            if i >= MAX_PINS {
                return None;
            }
            let id = item.trim().strip_prefix('"')?.strip_suffix('"')?;
            let Some(index) = IDS.iter().position(|&s| s == id) else {
                if stored {
                    continue;
                }
                return None;
            };
            code = code.checked_mul(BASE)?.checked_add(index as u32 + 1)?;
        }
        Self::decode(code)
    }
}

impl fmt::Display for Pins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        for (i, id) in self.ids().enumerate() {
            if i != 0 {
                f.write_str(",")?;
            }
            write!(f, "\"{id}\"")?;
        }
        f.write_str("]")
    }
}
