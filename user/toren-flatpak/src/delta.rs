// SPDX-License-Identifier: MIT OR Apache-2.0
//! Static deltas: all objects of a commit in a few files instead of thousands. Only those that start from nothing. The ones
//! between two versions need the older one's files, and come with updates.
//!
//! Nothing here is signed, and nothing has to be: each object is compared with its checksum before it is given out.

use crate::object::{Header, METADATA_MAX};
use crate::variant::Value;
use crate::{Checksum, Error, FileInfo, Kind, Result};
use alloc::borrow::Cow;
use alloc::vec;
use alloc::vec::Vec;
use lzma_rust2::{Read, XzReader};
use sha2::Digest;

const BAD: Error = Error::Malformed("delta");
/// The largest part, packed and unpacked. The tools aim at 32 MiB.
const PART_MAX: u64 = 128 * 1024 * 1024;
/// What unpacking a part may take, in KiB. The tools' highest setting needs 64 MiB.
const UNPACK_KIB: u32 = 80 * 1024;
const FIRST_PIECE: usize = 1024 * 1024;

/// The first file of a delta (`superblock`): what is in the others.
pub struct Delta<'a> {
    /// The commit object itself, checked.
    pub commit: &'a [u8],
    pub parts: Vec<Part<'a>>,
    /// Files that are not in the parts, and are fetched one by one ([`crate::LooseFile`]).
    pub loose: Vec<Loose>,
    metadata: Value<'a>,
}

#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    checksum: Checksum,
    /// How many bytes to fetch.
    pub size: u64,
    /// How long the file is unpacked, says the delta.
    pub unpacked: u64,
    /// The kind and the checksum of each object in it, 33 bytes.
    objects: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loose {
    pub checksum: Checksum,
    /// How many bytes to fetch.
    pub size: u64,
    pub unpacked: u64,
}

/// What a part gives out, checked.
#[derive(Debug, PartialEq, Eq)]
pub enum Object<'a> {
    File(FileInfo<'a>, &'a [u8]),
    /// A folder or a folder's information.
    Metadata(Kind, &'a [u8]),
}

impl<'a> Delta<'a> {
    pub fn parse(commit: &Checksum, data: &'a [u8]) -> Result<Self> {
        let kind = "(a{sv}tayay(a{sv}aya(say)sstayay)aya(uayttay)a(yaytt))";
        let delta = Value::new(kind, data);
        let [metadata, _, from, to, object, _, parts, loose] = delta.fields()?;
        if !from.bytes()?.is_empty() {
            return Err(Error::Unsupported("a delta from another version"));
        }
        if Checksum::from_value(&to)? != *commit {
            return Err(Error::Checksum);
        }
        // Every machine that builds packages today writes this.
        let order = metadata.get("ostree.endianness", "y")?;
        if order
            .map(|o| o.byte())
            .transpose()?
            .is_some_and(|o| o != b'l')
        {
            return Err(Error::Unsupported("byte order"));
        }
        let part = |item: Result<Value<'a>>| {
            let [_, checksum, size, unpacked, objects] = item?.fields()?;
            Ok(Part {
                checksum: Checksum::from_value(&checksum)?,
                size: size.u64_le()?,
                unpacked: unpacked.u64_le()?,
                objects: objects.bytes()?,
            })
        };
        let file = |item: Result<Value<'a>>| {
            let [kind, checksum, size, unpacked] = item?.fields()?;
            if Kind::from_number(kind.byte()?)? != Kind::File {
                return Err(BAD);
            }
            Ok(Loose {
                checksum: Checksum::from_value(&checksum)?,
                size: size.u64_le()?,
                unpacked: unpacked.u64_le()?,
            })
        };
        Ok(Delta {
            commit: commit.check(object.data())?,
            parts: parts.items()?.map(part).collect::<Result<_>>()?,
            loose: loose.items()?.map(file).collect::<Result<_>>()?,
            metadata,
        })
    }

    /// A small part can be in the first file, under its own path.
    pub fn enclosed(&self, path: &str) -> Result<Option<Cow<'a, [u8]>>> {
        let Some(part) = self.metadata.get(path, "(yay)")? else {
            return Ok(None);
        };
        let [method, data] = part.fields()?;
        let mut whole = vec![method.byte()?];
        whole.extend_from_slice(data.bytes()?);
        Ok(Some(Cow::Owned(whole)))
    }
}

#[cfg(test)]
impl<'a> Part<'a> {
    pub fn for_test(data: &[u8], objects: &'a [u8]) -> Self {
        Part {
            checksum: Checksum::of(data),
            size: data.len() as u64,
            unpacked: 0,
            objects,
        }
    }
}

impl Part<'_> {
    /// Hands out all objects of the part, whose file is `data`.
    pub fn open(
        &self,
        data: &[u8],
        mut give: impl FnMut(Checksum, Object<'_>) -> Result<()>,
    ) -> Result<()> {
        if self.size > PART_MAX {
            return Err(Error::TooLarge);
        }
        self.checksum.check(data)?;
        let unpacked = match data.split_first() {
            Some((0, plain)) => Cow::Borrowed(plain),
            Some((b'x', packed)) => Cow::Owned(unpack(packed, self.unpacked)?),
            _ => return Err(BAD),
        };
        let part = Value::new("(a(uuu)aa(ayay)ayay)", &unpacked);
        let [modes, attributes, content, steps] = part.fields()?;
        let modes = modes.items()?.map(|mode| {
            let [user, group, mode] = mode?.fields()?;
            Ok((user.u32_be()?, group.u32_be()?, mode.u32_be()?))
        });
        Steps {
            modes: modes.collect::<Result<_>>()?,
            attributes,
            content: content.bytes()?,
            steps: steps.bytes()?,
        }
        .run(self.objects, &mut give)
    }
}

/// `expected`: how long it will be, if that is right.
fn unpack(packed: &[u8], expected: u64) -> Result<Vec<u8>> {
    let mut reader = XzReader::new_mem_limit(packed, false, UNPACK_KIB);
    let mut all = Vec::new();
    // One more byte, to see the end without asking for more memory.
    let first = expected.min(PART_MAX).saturating_add(1) as usize;
    let first = first.max(FIRST_PIECE);
    let mut len = 0;
    loop {
        if len == all.len() {
            if len as u64 >= PART_MAX {
                return Err(Error::TooLarge);
            }
            let longer = len.saturating_mul(2).max(first);
            all.try_reserve_exact(longer.saturating_sub(len))
                .map_err(|_| Error::Memory)?;
            all.resize(longer, 0);
        }
        let room = all.get_mut(len..).ok_or(BAD)?;
        match reader.read(room) {
            Ok(0) => break,
            Ok(count) => len = len.saturating_add(count),
            Err(lzma_rust2::Error::OutOfMemory(_)) => return Err(Error::Memory),
            Err(_) => return Err(BAD),
        }
    }
    all.truncate(len);
    Ok(all)
}

/// A part is a small program that puts the objects together.
struct Steps<'a> {
    modes: Vec<(u32, u32, u32)>,
    attributes: Value<'a>,
    content: &'a [u8],
    /// What is left of it.
    steps: &'a [u8],
}

/// An object that is put together from several pieces.
struct Open<'a> {
    header: Option<Header<'a>>,
    size: usize,
    data: Vec<u8>,
}

impl<'a> Steps<'a> {
    /// The next number of the program, seven bits to a byte with the lowest first.
    fn number(&mut self) -> Result<usize> {
        let mut number = 0u64;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = self.steps.split_first().ok_or(BAD)?;
            self.steps = rest;
            let bits = u64::from(byte & 0x7f);
            let placed = bits << shift;
            if placed >> shift != bits {
                return Err(BAD);
            }
            number |= placed;
            if byte & 0x80 == 0 {
                return usize::try_from(number).map_err(|_| BAD);
            }
        }
        Err(BAD)
    }

    fn piece(&mut self) -> Result<&'a [u8]> {
        let (len, start) = (self.number()?, self.number()?);
        let end = start.checked_add(len).ok_or(BAD)?;
        self.content.get(start..end).ok_or(BAD)
    }

    fn header(&mut self) -> Result<Header<'a>> {
        let (mode, attributes) = (self.number()?, self.number()?);
        let (user, group, mode) = *self.modes.get(mode).ok_or(BAD)?;
        let attributes = self.attributes.items()?.nth(attributes).ok_or(BAD)??;
        if attributes.items()?.count_left() != 0 {
            return Err(Error::Unsupported("extended attributes"));
        }
        Ok(Header {
            user,
            group,
            mode,
            link: "",
        })
    }

    fn run(
        mut self,
        objects: &[u8],
        give: &mut impl FnMut(Checksum, Object<'_>) -> Result<()>,
    ) -> Result<()> {
        let (objects, []) = objects.as_chunks::<33>() else {
            return Err(BAD);
        };
        let mut open: Option<Open<'_>> = None;
        let mut objects = objects.iter();
        while let Some(([kind, checksum @ ..], after)) = objects.as_slice().split_first() {
            let (kind, checksum) = (Kind::from_number(*kind)?, Checksum(*checksum));
            let (step, rest) = self.steps.split_first().ok_or(BAD)?;
            self.steps = rest;
            match (step, &mut open) {
                (b'S', None) => {
                    let header = match kind {
                        Kind::File => Some(self.header()?),
                        _ => None,
                    };
                    deliver(kind, checksum, header, self.piece()?, give)?;
                    objects = after.iter();
                }
                (b'o', None) => {
                    // Metadata has them too, without a meaning.
                    let (steps, header) = (self.steps, self.header());
                    let header = match kind {
                        Kind::File => Some(header?),
                        _ => {
                            self.steps = steps;
                            self.number()?;
                            self.number()?;
                            None
                        }
                    };
                    open = Some(Open {
                        header,
                        size: self.number()?,
                        data: Vec::new(),
                    });
                }
                (b'w', Some(open)) => {
                    let piece = self.piece()?;
                    if open.data.len().saturating_add(piece.len()) > open.size {
                        return Err(BAD);
                    }
                    if open.size as u64 > PART_MAX {
                        return Err(Error::TooLarge);
                    }
                    let rest = open.size.saturating_sub(open.data.len());
                    open.data
                        .try_reserve_exact(rest)
                        .map_err(|_| Error::Memory)?;
                    open.data.extend_from_slice(piece);
                }
                (b'c', Some(done)) => {
                    if done.data.len() != done.size {
                        return Err(BAD);
                    }
                    deliver(kind, checksum, done.header, &done.data, give)?;
                    open = None;
                    objects = after.iter();
                }
                (b'r' | b'R' | b'B', _) => {
                    return Err(Error::Unsupported("a step that needs another version"));
                }
                _ => return Err(BAD),
            }
        }
        if self.steps.is_empty() {
            Ok(())
        } else {
            Err(BAD)
        }
    }
}

fn deliver(
    kind: Kind,
    checksum: Checksum,
    header: Option<Header<'_>>,
    data: &[u8],
    give: &mut impl FnMut(Checksum, Object<'_>) -> Result<()>,
) -> Result<()> {
    let Some(mut header) = header else {
        if data.len() > METADATA_MAX {
            return Err(Error::TooLarge);
        }
        return give(checksum, Object::Metadata(kind, checksum.check(data)?));
    };
    let mut content = data;
    if header.is_link() {
        // Where it leads is sent as its content.
        header.link = core::str::from_utf8(data).map_err(|_| BAD)?;
        content = &[];
    }
    if header.link.contains('\0') {
        return Err(BAD);
    }
    let hash = header.hasher()?.chain_update(content).finalize();
    if Checksum(hash.into()) != checksum {
        return Err(Error::Checksum);
    }
    give(checksum, Object::File(header.info()?, content))
}
