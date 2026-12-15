// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::DecodeError;

pub const MAX_TITLE_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Title {
    bytes: [u8; MAX_TITLE_BYTES],
    len: u8,
}

impl Title {
    pub const EMPTY: Self = Self {
        bytes: [0; MAX_TITLE_BYTES],
        len: 0,
    };

    pub fn new(text: &str) -> Result<Self, DecodeError> {
        let len = text.len();
        if len > MAX_TITLE_BYTES {
            return Err(DecodeError::Value);
        }
        let mut title = Self::EMPTY;
        title.bytes[..len].copy_from_slice(text.as_bytes());
        title.len = len as u8;
        Ok(title)
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)])
            .expect("Title stores validated UTF-8")
    }
}
