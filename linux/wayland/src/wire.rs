// SPDX-License-Identifier: MIT OR Apache-2.0

//! Messages: an object's number, the length and the request or event, then the arguments, in words of 32 bits.

use alloc::vec::Vec;

/// The longest message, as in libwayland.
const LONGEST: usize = 4096;
const HEADER: usize = 8;

/// Something that no request looks like.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Malformed;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request<'a> {
    pub object: u32,
    pub opcode: u16,
    pub arguments: Arguments<'a>,
}

/// Take the first request from `data`. `None` if not all of it is there yet.
pub fn request<'a>(data: &mut &'a [u8]) -> Result<Option<Request<'a>>, Malformed> {
    let mut rest = Arguments(data);
    let (Ok(object), Ok(second)) = (rest.uint(), rest.uint()) else {
        return Ok(None);
    };
    let len = (second >> 16) as usize;
    if !(HEADER..=LONGEST).contains(&len) || !len.is_multiple_of(4) {
        return Err(Malformed);
    }
    let Some((message, others)) = data.split_at_checked(len) else {
        return Ok(None);
    };
    *data = others;
    Ok(Some(Request {
        object,
        opcode: second as u16,
        arguments: Arguments(message.get(HEADER..).unwrap_or_default()),
    }))
}

/// Read from the front.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Arguments<'a>(&'a [u8]);

impl<'a> Arguments<'a> {
    pub fn uint(&mut self) -> Result<u32, Malformed> {
        let (word, rest) = self.0.split_first_chunk().ok_or(Malformed)?;
        self.0 = rest;
        Ok(u32::from_le_bytes(*word))
    }

    pub fn int(&mut self) -> Result<i32, Malformed> {
        self.uint().map(|word| word as i32)
    }

    pub fn ints<const N: usize>(&mut self) -> Result<[i32; N], Malformed> {
        let mut ints = [0; N];
        for int in &mut ints {
            *int = self.int()?;
        }
        Ok(ints)
    }

    /// Its length counts the zero at the end, and it fills whole words.
    pub fn string(&mut self) -> Result<&'a str, Malformed> {
        let len = self.uint()? as usize;
        let whole = len.checked_next_multiple_of(4).ok_or(Malformed)?;
        let (text, rest) = self.0.split_at_checked(whole).ok_or(Malformed)?;
        self.0 = rest;
        let text = text.get(..len).ok_or(Malformed)?;
        let text = text.strip_suffix(b"\0").ok_or(Malformed)?;
        core::str::from_utf8(text)
            .ok()
            .filter(|text| !text.contains('\0'))
            .ok_or(Malformed)
    }

    pub fn end(&self) -> Result<(), Malformed> {
        self.0.is_empty().then_some(()).ok_or(Malformed)
    }
}

/// Add an event to `out`.
pub fn event(out: &mut Vec<u8>, object: u32, opcode: u16, put: impl FnOnce(&mut Event<'_>)) {
    let start = out.len();
    out.extend_from_slice(&object.to_le_bytes());
    out.extend_from_slice(&u32::from(opcode).to_le_bytes());
    put(&mut Event(out));
    let len = out.len().saturating_sub(start);
    debug_assert!(len <= LONGEST);
    let second = (len as u32) << 16 | u32::from(opcode);
    if let Some(place) = out.get_mut(start.saturating_add(4)..start.saturating_add(8)) {
        place.copy_from_slice(&second.to_le_bytes());
    }
}

pub struct Event<'a>(&'a mut Vec<u8>);

impl Event<'_> {
    pub fn uint(&mut self, word: u32) {
        self.0.extend_from_slice(&word.to_le_bytes());
    }

    pub fn int(&mut self, word: i32) {
        self.uint(word as u32);
    }

    pub fn string(&mut self, text: &str) {
        let len = text.len().saturating_add(1);
        self.uint(len as u32);
        self.0.extend_from_slice(text.as_bytes());
        let padding = len.next_multiple_of(4).saturating_sub(text.len());
        self.0.extend(core::iter::repeat_n(0, padding));
    }

    /// An array of words.
    pub fn words(&mut self, words: impl IntoIterator<Item = u32>) {
        let place = self.0.len();
        self.uint(0);
        words.into_iter().for_each(|word| self.uint(word));
        let len = self.0.len().saturating_sub(place).saturating_sub(4) as u32;
        if let Some(place) = self.0.get_mut(place..place.saturating_add(4)) {
            place.copy_from_slice(&len.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let mut out = Vec::new();
        event(&mut out, 7, 3, |e| {
            e.string("four");
            e.string("");
            e.words([1, 2]);
            e.int(-5);
        });
        event(&mut out, 8, 0, |_| ());
        assert_eq!(out.len(), 8 + 12 + 8 + 12 + 4 + 8);
        for len in 0..44 {
            assert_eq!(request(&mut &out[..len]), Ok(None));
        }
        let mut data = &out[..];
        let first = request(&mut data).unwrap().unwrap();
        assert_eq!((first.object, first.opcode), (7, 3));
        let mut arguments = first.arguments;
        assert_eq!(arguments.string(), Ok("four"));
        assert_eq!(arguments.string(), Ok(""));
        assert_eq!(arguments.ints(), Ok([8, 1, 2, -5]));
        assert_eq!(arguments.end(), Ok(()));
        assert_eq!(arguments.uint(), Err(Malformed));
        let second = request(&mut data).unwrap().unwrap();
        assert_eq!((second.object, data.len()), (8, 0));
    }

    #[test]
    fn lengths_and_texts_that_are_none() {
        for second in [0u32, 4 << 16, 9 << 16, 4100 << 16, u32::MAX] {
            let mut data = vec![1; 4];
            data.extend_from_slice(&second.to_le_bytes());
            assert_eq!(request(&mut &data[..]), Err(Malformed), "{second:#x}");
        }
        for words in [
            &[0u32][..],
            &[3, 0x61],
            &[9, 0x61],
            &[u32::MAX, 0],
            &[4, 0x6161_6161],
            &[4, 0x0061_0061],
            &[2, 0x00ff],
        ] {
            let data: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let text = Arguments(&data).string();
            assert_eq!(text, Err(Malformed), "{words:x?}");
        }
    }
}
