// SPDX-License-Identifier: MIT OR Apache-2.0
//! The objects of a repository. Each is named by the SHA-256 of its content.

use crate::variant::Value;
use crate::{Error, Result};
use alloc::vec::Vec;
use core::fmt;
use sha2::{Digest, Sha256};

/// Commits and folders are small. OSTree itself has this limit for them.
pub(crate) const METADATA_MAX: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Checksum(pub [u8; 32]);

impl Checksum {
    pub fn of(data: &[u8]) -> Self {
        Checksum(Sha256::digest(data).into())
    }

    pub(crate) fn from_value(value: &Value<'_>) -> Result<Self> {
        let bytes = value.bytes()?.try_into();
        bytes
            .map(Checksum)
            .map_err(|_| Error::Malformed("checksum"))
    }

    /// The way [`fmt::Display`] writes it.
    pub fn from_text(text: &str) -> Option<Self> {
        let mut bytes = [0; 32];
        let (pairs, rest) = text.as_bytes().as_chunks::<2>();
        if pairs.len() != bytes.len() || !rest.is_empty() {
            return None;
        }
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            let digit = |letter: &u8| match letter {
                b'0'..=b'9' | b'a'..=b'f' => char::from(*letter).to_digit(16),
                _ => None,
            };
            let number = digit(high)?.checked_mul(16)?.checked_add(digit(low)?)?;
            *byte = u8::try_from(number).ok()?;
        }
        Some(Checksum(bytes))
    }

    /// `data`, if this is its checksum.
    pub fn check<'a>(&self, data: &'a [u8]) -> Result<&'a [u8]> {
        if Checksum::of(data) == *self {
            Ok(data)
        } else {
            Err(Error::Checksum)
        }
    }
}

impl fmt::Display for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A file or a symbolic link.
    File,
    /// The names in a folder.
    Folder,
    /// A folder's owner and permissions, which Toren does not use.
    FolderInfo,
    Commit,
}

impl Kind {
    pub(crate) fn from_number(number: u8) -> Result<Self> {
        match number {
            1 => Ok(Kind::File),
            2 => Ok(Kind::Folder),
            3 => Ok(Kind::FolderInfo),
            4 => Ok(Kind::Commit),
            _ => Err(Error::Malformed("kind of object")),
        }
    }
}

/// One version of an app or a runtime.
#[derive(Clone, Copy, Debug)]
pub struct Commit<'a> {
    metadata: Value<'a>,
    /// The top folder.
    pub root: Checksum,
    /// Seconds since 1970.
    pub time: u64,
}

impl<'a> Commit<'a> {
    pub fn parse(checksum: &Checksum, data: &'a [u8]) -> Result<Self> {
        let commit = Value::new("(a{sv}aya(say)sstayay)", checksum.check(data)?);
        let [metadata, _, _, _, _, time, root, _] = commit.fields()?;
        Ok(Commit {
            metadata,
            root: Checksum::from_value(&root)?,
            time: time.u64_be()?,
        })
    }

    /// Whether this is a version of `name`. A list that is signed could still name the wrong commit.
    pub fn is_for(&self, name: &str) -> Result<bool> {
        let Some(names) = self.metadata.get("ostree.ref-binding", "as")? else {
            return Ok(false);
        };
        for item in names.items()? {
            if item?.text()? == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What the app says about itself ([`crate::Manifest`]).
    pub fn manifest(&self) -> Result<&'a str> {
        let text = self.metadata.get("xa.metadata", "s")?;
        text.ok_or(Error::Malformed("no manifest"))?.text()
    }
}

const FORMAT: u32 = 0o170_000;
const REGULAR: u32 = 0o100_000;
const LINK: u32 = 0o120_000;

/// What is known of a file besides its content. Owners are not given out: on Toren there is one user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileInfo<'a> {
    /// Without the bits that would give a program another user's rights.
    pub is_executable: bool,
    /// Where a symbolic link leads. `None` for a file.
    pub link: Option<&'a str>,
}

/// The numbers that are part of a file's checksum.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header<'a> {
    pub user: u32,
    pub group: u32,
    pub mode: u32,
    /// Empty for a file.
    pub link: &'a str,
}

impl<'a> Header<'a> {
    pub fn is_link(&self) -> bool {
        self.mode & FORMAT == LINK
    }

    pub fn info(&self) -> Result<FileInfo<'a>> {
        let link = match (self.mode & FORMAT, self.link) {
            (REGULAR, "") => None,
            (LINK, link) if !link.is_empty() => Some(link),
            _ => return Err(Error::Malformed("kind of file")),
        };
        Ok(FileInfo {
            is_executable: self.mode & 0o111 != 0,
            link,
        })
    }

    /// The start of the checksum: the header `(uuuusa(ayay))` with its length before it. The last two are the device
    /// number and the extended attributes, and files that we accept have neither.
    pub fn hasher(&self) -> Result<Sha256> {
        const NUMBERS: usize = 16;
        let mut header = Vec::new();
        for number in [self.user, self.group, self.mode, 0] {
            header.extend_from_slice(&number.to_be_bytes());
        }
        header.extend_from_slice(self.link.as_bytes());
        header.push(0);
        let end = self.link.len().saturating_add(NUMBERS).saturating_add(1);
        // The end of the link's text, in one byte if all then fits in 255.
        if end < 255 {
            header.push(u8::try_from(end).unwrap_or(0));
        } else {
            let end = u16::try_from(end).ok().filter(|end| *end < u16::MAX - 1);
            header.extend_from_slice(&end.ok_or(Error::TooLarge)?.to_le_bytes());
        }
        let len = u32::try_from(header.len()).map_err(|_| Error::TooLarge)?;
        Ok(Sha256::new()
            .chain_update(len.to_be_bytes())
            .chain_update([0; 4])
            .chain_update(header))
    }
}
