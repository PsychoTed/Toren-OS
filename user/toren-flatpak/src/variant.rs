// SPDX-License-Identifier: MIT OR Apache-2.0
//! GVariant, the binary format of all the metadata: a value is its bytes and a type written as text. Only reading, in place.
//! What is not in its normal form is refused where that is noticed.

use crate::{Error, Result};

/// Deeper types than this are not in any file that we read.
const DEPTH: u32 = 8;
const BAD: Error = Error::Malformed("variant");

#[derive(Clone, Copy, Debug)]
pub struct Value<'a> {
    kind: &'a [u8],
    data: &'a [u8],
}

/// The first whole type of `kinds`, and the rest.
fn split(kinds: &[u8]) -> Result<(&[u8], &[u8])> {
    let mut open = 0u32;
    for (i, c) in kinds.iter().enumerate() {
        match c {
            b'(' | b'{' => open = open.checked_add(1).ok_or(BAD)?,
            b')' | b'}' => open = open.checked_sub(1).ok_or(BAD)?,
            b'a' => continue,
            b'y' | b'b' | b'u' | b't' | b's' | b'v' => {}
            // Others exist, and nothing that we read has them.
            _ => return Err(BAD),
        }
        if open > DEPTH {
            return Err(BAD);
        }
        if open == 0 {
            return kinds.split_at_checked(i.saturating_add(1)).ok_or(BAD);
        }
    }
    Err(BAD)
}

/// What the start of a value is a multiple of: the most that anything in it wants.
fn alignment(kind: &[u8]) -> usize {
    let of = |c: &u8| match c {
        b't' | b'v' => 8,
        b'u' => 4,
        _ => 1,
    };
    kind.iter().map(of).max().unwrap_or(1)
}

/// The types in a tuple or a dictionary entry.
fn members(kind: &[u8]) -> Option<&[u8]> {
    match kind {
        [b'(', inner @ .., b')'] | [b'{', inner @ .., b'}'] => Some(inner),
        _ => None,
    }
}

/// The length of all values of this type, if they have the same.
fn fixed(kind: &[u8]) -> Result<Option<usize>> {
    match kind {
        b"y" | b"b" => return Ok(Some(1)),
        b"u" => return Ok(Some(4)),
        b"t" => return Ok(Some(8)),
        _ => {}
    }
    let Some(mut rest) = members(kind) else {
        return Ok(None);
    };
    let mut at = 0usize;
    while !rest.is_empty() {
        let (first, others) = split(rest)?;
        // As deep as `split` allows.
        let Some(len) = fixed(first)? else {
            return Ok(None);
        };
        at = align(at, first)?.checked_add(len).ok_or(BAD)?;
        rest = others;
    }
    align(at, kind).map(Some)
}

fn align(at: usize, kind: &[u8]) -> Result<usize> {
    at.checked_next_multiple_of(alignment(kind)).ok_or(BAD)
}

/// How many bytes each offset at the end of a container of `len` bytes has.
fn offset_size(len: usize) -> usize {
    match len {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xffff_ffff => 4,
        _ => 8,
    }
}

impl<'a> Value<'a> {
    /// The bytes as a value of the type `kind`, which is one of ours.
    pub fn new(kind: &'static str, data: &'a [u8]) -> Self {
        Value {
            kind: kind.as_bytes(),
            data,
        }
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    fn is(&self, kind: &str) -> Result<()> {
        if self.kind == kind.as_bytes() {
            Ok(())
        } else {
            Err(BAD)
        }
    }

    /// The offset that begins at `at`.
    fn offset(&self, at: usize) -> Result<usize> {
        let end = at.checked_add(offset_size(self.data.len())).ok_or(BAD)?;
        let mut number = [0; 8];
        let bytes = self.data.get(at..end).ok_or(BAD)?;
        number
            .get_mut(..bytes.len())
            .ok_or(BAD)?
            .copy_from_slice(bytes);
        usize::try_from(u64::from_le_bytes(number)).map_err(|_| BAD)
    }

    fn part(&self, kind: &'a [u8], start: usize, end: usize) -> Result<Value<'a>> {
        let data = self.data.get(start..end).ok_or(BAD)?;
        if fixed(kind)?.is_some_and(|len| len != data.len()) {
            return Err(BAD);
        }
        Ok(Value { kind, data })
    }

    /// The members of a tuple or a dictionary entry.
    pub fn fields<const N: usize>(&self) -> Result<[Value<'a>; N]> {
        let mut rest = members(self.kind).ok_or(BAD)?;
        let mut fields = [*self; N];
        let mut at = 0;
        let mut offsets = self.data.len();
        for field in &mut fields {
            let (kind, others) = split(rest)?;
            let start = align(at, kind)?;
            let end = if let Some(len) = fixed(kind)? {
                start.checked_add(len).ok_or(BAD)?
            } else if others.is_empty() {
                offsets
            } else {
                offsets = offsets
                    .checked_sub(offset_size(self.data.len()))
                    .ok_or(BAD)?;
                self.offset(offsets)?
            };
            if end > offsets {
                return Err(BAD);
            }
            *field = self.part(kind, start, end)?;
            (at, rest) = (end, others);
        }
        if rest.is_empty() {
            Ok(fields)
        } else {
            Err(BAD)
        }
    }

    /// The elements of an array.
    pub fn items(&self) -> Result<Items<'a>> {
        let [b'a', kind @ ..] = self.kind else {
            return Err(BAD);
        };
        let len = self.data.len();
        let fixed = fixed(kind)?;
        let (count, offsets) = match fixed {
            _ if len == 0 => (0, 0),
            Some(size) => {
                let count = len.checked_div(size).ok_or(BAD)?;
                if count.checked_mul(size) != Some(len) {
                    return Err(BAD);
                }
                (count, len)
            }
            None => {
                let size = offset_size(len);
                let offsets = self.offset(len.checked_sub(size).ok_or(BAD)?)?;
                let table = len.checked_sub(offsets).ok_or(BAD)?;
                if !table.is_multiple_of(size) {
                    return Err(BAD);
                }
                (table.checked_div(size).ok_or(BAD)?, offsets)
            }
        };
        Ok(Items {
            array: *self,
            kind,
            fixed,
            offsets,
            at: 0,
            left: count,
        })
    }

    /// What is in a value of any type (`v`).
    fn inner(&self) -> Result<Value<'a>> {
        self.is("v")?;
        let zero = self.data.iter().rposition(|b| *b == 0).ok_or(BAD)?;
        let (data, kind) = self.data.split_at_checked(zero).ok_or(BAD)?;
        let kind = kind.get(1..).ok_or(BAD)?;
        if !split(kind)?.1.is_empty() {
            return Err(BAD);
        }
        let value = Value { kind, data };
        value.part(kind, 0, data.len())
    }

    /// The value of a key in a dictionary (`a{sv}`), if it is there with this type.
    pub fn get(&self, key: &str, kind: &str) -> Result<Option<Value<'a>>> {
        self.is("a{sv}")?;
        for entry in self.items()? {
            let [name, value] = entry?.fields()?;
            if name.text()? == key {
                let value = value.inner()?;
                return value.is(kind).map(|()| Some(value));
            }
        }
        Ok(None)
    }

    pub fn text(&self) -> Result<&'a str> {
        self.is("s")?;
        match self.data {
            [text @ .., 0] if !text.contains(&0) => core::str::from_utf8(text).map_err(|_| BAD),
            _ => Err(BAD),
        }
    }

    pub fn bytes(&self) -> Result<&'a [u8]> {
        self.is("ay").map(|()| self.data)
    }

    pub fn byte(&self) -> Result<u8> {
        self.is("y")?;
        self.data.first().copied().ok_or(BAD)
    }

    /// Numbers that others read too have the high byte first.
    pub fn u32_be(&self) -> Result<u32> {
        self.is("u")?;
        let bytes = self.data.try_into().map_err(|_| BAD)?;
        Ok(u32::from_be_bytes(bytes))
    }

    pub fn u64_be(&self) -> Result<u64> {
        self.is("t")?;
        let bytes = self.data.try_into().map_err(|_| BAD)?;
        Ok(u64::from_be_bytes(bytes))
    }

    /// Numbers in the order of the machine that wrote them.
    pub fn u64_le(&self) -> Result<u64> {
        self.u64_be().map(u64::swap_bytes)
    }
}

#[derive(Clone)]
pub struct Items<'a> {
    array: Value<'a>,
    kind: &'a [u8],
    fixed: Option<usize>,
    /// Where the table of the elements' ends begins.
    offsets: usize,
    /// The end of the last element.
    at: usize,
    left: usize,
}

impl<'a> Items<'a> {
    pub fn count_left(&self) -> usize {
        self.left
    }

    fn read(&mut self) -> Result<Value<'a>> {
        let array = self.array;
        let start = align(self.at, self.kind)?;
        let end = match self.fixed {
            Some(len) => start.checked_add(len).ok_or(BAD)?,
            None => {
                let table = self.left.checked_mul(offset_size(array.data.len()));
                let place = table.and_then(|t| array.data.len().checked_sub(t));
                array.offset(place.ok_or(BAD)?)?
            }
        };
        if end > self.offsets {
            return Err(BAD);
        }
        self.at = end;
        array.part(self.kind, start, end)
    }
}

impl<'a> Iterator for Items<'a> {
    type Item = Result<Value<'a>>;

    /// Nothing comes after an error.
    fn next(&mut self) -> Option<Self::Item> {
        let left = self.left.checked_sub(1)?;
        let item = self.read();
        self.left = if item.is_ok() { left } else { 0 };
        Some(item)
    }
}
