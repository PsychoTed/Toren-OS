// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::DecodeError;

const LETTERS: usize = 16;

/// The page of an app that the user chose in the Apps menu, such as `appearance`: at most 16
/// lower-case letters and `-`. Empty when the user only opened the app.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Page([u8; LETTERS]);

impl Page {
    pub fn new(name: &str) -> Option<Self> {
        let mut page = Self::default();
        page.0
            .get_mut(..name.len())?
            .copy_from_slice(name.as_bytes());
        let plain = |b: &u8| b.is_ascii_lowercase() || *b == b'-';
        name.as_bytes().iter().all(plain).then_some(page)
    }

    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|b| *b == 0).unwrap_or(LETTERS);
        core::str::from_utf8(&self.0[..end]).unwrap_or("")
    }

    pub(crate) fn words(self) -> [u64; 2] {
        let word = |at: usize| core::array::from_fn(|i| self.0[at + i]);
        [u64::from_le_bytes(word(0)), u64::from_le_bytes(word(8))]
    }

    pub(crate) fn from_words([low, high]: [u64; 2]) -> Result<Self, DecodeError> {
        let mut bytes = [0; LETTERS];
        bytes[..8].copy_from_slice(&low.to_le_bytes());
        bytes[8..].copy_from_slice(&high.to_le_bytes());
        // The same name has one encoding: nothing after the first zero.
        let page = Self::new(Self(bytes).as_str()).ok_or(DecodeError::Value)?;
        (page.0 == bytes).then_some(page).ok_or(DecodeError::Value)
    }
}
