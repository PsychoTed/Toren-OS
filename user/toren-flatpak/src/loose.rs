// SPDX-License-Identifier: MIT OR Apache-2.0
//! A file that is fetched by itself (`objects/xx/yyyy.filez`), because it is too large for a delta. It can be hundreds of
//! megabytes, so it is unpacked piece by piece.

use crate::object::Header;
use crate::variant::Value;
use crate::{Checksum, Error, FileInfo, Result};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
use sha2::{Digest, Sha256};

/// The length of the header, and four zeros.
const BEFORE: usize = 8;
/// A link's text is the only thing in it that varies.
const HEADER_MAX: usize = 64 * 1024;
const PIECE: usize = 64 * 1024;
const BAD: Error = Error::Malformed("packed file");

pub struct LooseFile {
    checksum: Checksum,
    /// Until all of the header is there.
    header: Vec<u8>,
    body: Option<Body>,
}

struct Body {
    hasher: Sha256,
    inflater: Box<InflateState>,
    piece: Vec<u8>,
    /// How many bytes of the file are still to come.
    left: u64,
    ended: bool,
}

impl LooseFile {
    pub fn new(checksum: Checksum) -> Self {
        LooseFile {
            checksum,
            header: Vec::new(),
            body: None,
        }
    }

    /// Takes the next bytes as they come from the server, and hands the file's own to `write`. They are not to be used
    /// before [`Self::finish`] has said that they are right.
    pub fn push(
        &mut self,
        mut data: &[u8],
        mut write: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if self.body.is_none() {
            let had = self.header.len();
            self.header.extend_from_slice(data);
            let Some(first) = self.header.first_chunk::<BEFORE>() else {
                return Ok(());
            };
            let [a, b, c, d, 0, 0, 0, 0] = *first else {
                return Err(BAD);
            };
            let len = u32::from_be_bytes([a, b, c, d]) as usize;
            if len > HEADER_MAX {
                return Err(Error::TooLarge);
            }
            let end = len.saturating_add(BEFORE);
            if self.header.len() < end {
                return Ok(());
            }
            // The end is after what was there before, or this would have come earlier.
            data = data.get(end.saturating_sub(had)..).ok_or(BAD)?;
            self.header.truncate(end);
            let (size, header) = self.read_header()?;
            header.info()?;
            self.body = Some(Body {
                hasher: header.hasher()?,
                inflater: InflateState::new_boxed(DataFormat::Raw),
                piece: vec![0; PIECE],
                left: size,
                ended: size == 0 && !header.link.is_empty(),
            });
        }
        let body = self.body.as_mut().ok_or(BAD)?;
        body.push(data, &mut write)
    }

    fn read_header(&self) -> Result<(u64, Header<'_>)> {
        let header = self.header.get(BEFORE..).ok_or(BAD)?;
        let header = Value::new("(tuuuusa(ayay))", header);
        let [size, user, group, mode, device, link, attributes] = header.fields()?;
        if device.u32_be()? != 0 {
            return Err(BAD);
        }
        if attributes.items()?.count_left() != 0 {
            return Err(Error::Unsupported("extended attributes"));
        }
        let header = Header {
            user: user.u32_be()?,
            group: group.u32_be()?,
            mode: mode.u32_be()?,
            link: link.text()?,
        };
        Ok((size.u64_be()?, header))
    }

    /// After the last bytes: what kind of file it is, if all of it was right.
    pub fn finish(&self) -> Result<FileInfo<'_>> {
        let body = self.body.as_ref().ok_or(BAD)?;
        if !body.ended || body.left != 0 {
            return Err(BAD);
        }
        if Checksum(body.hasher.clone().finalize().into()) != self.checksum {
            return Err(Error::Checksum);
        }
        self.read_header()?.1.info()
    }
}

impl Body {
    fn push(&mut self, mut data: &[u8], write: &mut impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        while !self.ended {
            let result = inflate(&mut self.inflater, data, &mut self.piece, MZFlush::None);
            let out = self.piece.get(..result.bytes_written).ok_or(BAD)?;
            let left = self.left.checked_sub(out.len() as u64);
            self.left = left.ok_or(Error::TooLarge)?;
            self.hasher.update(out);
            if !out.is_empty() {
                write(out)?;
            }
            data = data.get(result.bytes_consumed..).ok_or(BAD)?;
            match result.status {
                Ok(MZStatus::StreamEnd) => self.ended = true,
                // It wants more, and there may still be something in it.
                Ok(_) | Err(MZError::Buf) if result.bytes_written != 0 => {}
                Ok(_) | Err(MZError::Buf) if data.is_empty() => return Ok(()),
                _ => return Err(BAD),
            }
        }
        if data.is_empty() { Ok(()) } else { Err(BAD) }
    }
}
