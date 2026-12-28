// SPDX-License-Identifier: MIT OR Apache-2.0
//! Values as bytes: each one has a letter for its kind before it, and numbers begin with the highest byte.

use crate::format::{Format, Map, Spec};
use alloc::vec::Vec;

/// What a program says about itself or a stream: names and values.
pub type Properties = Vec<(Vec<u8>, Vec<u8>)>;

const MAX_PROPERTIES: usize = 256;
/// Of one list, all names and values together.
const MAX_PROPERTY_BYTES: usize = 64 << 10;

/// Reads values one after the other. `None` for what is not written as it should be.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(bytes)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.first_chunk().copied()
    }

    fn kind(&mut self, kind: u8) -> Option<()> {
        (self.array()? == [kind]).then_some(())
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.kind(b'B')?;
        self.array().map(|[byte]| byte)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.kind(b'L')?;
        self.array().map(u32::from_be_bytes)
    }

    pub fn bool(&mut self) -> Option<bool> {
        match self.array()? {
            [b'1'] => Some(true),
            [b'0'] => Some(false),
            _ => None,
        }
    }

    /// Seconds and millionths.
    pub fn time(&mut self) -> Option<[u32; 2]> {
        self.kind(b'T')?;
        let seconds = u32::from_be_bytes(self.array()?);
        Some([seconds, u32::from_be_bytes(self.array()?)])
    }

    /// `Some(None)`: there is none.
    pub fn text(&mut self) -> Option<Option<&'a [u8]>> {
        match self.array()? {
            [b'N'] => Some(None),
            [b't'] => {
                let len = self.0.iter().position(|byte| *byte == 0)?;
                let text = self.bytes(len)?;
                self.bytes(1)?;
                Some(Some(text))
            }
            _ => None,
        }
    }

    pub fn blob(&mut self) -> Option<&'a [u8]> {
        self.kind(b'x')?;
        let len = u32::from_be_bytes(self.array()?);
        self.bytes(usize::try_from(len).ok()?)
    }

    /// With what is not a format that we know, which can stand here when the program leaves the choice to us.
    pub fn spec(&mut self) -> Option<Spec> {
        self.kind(b'a')?;
        let [format, channels] = self.array()?;
        Some(Spec {
            format: Format(format),
            channels,
            rate: u32::from_be_bytes(self.array()?),
        })
    }

    pub fn map(&mut self) -> Option<Map> {
        self.kind(b'm')?;
        let [count] = self.array()?;
        Some(Map(self.bytes(count.into())?.to_vec()))
    }

    /// One for each channel.
    pub fn volume(&mut self) -> Option<Vec<u32>> {
        self.kind(b'v')?;
        let [count] = self.array()?;
        let bytes = self.bytes(usize::from(count).checked_mul(4)?)?;
        let (volumes, _) = bytes.as_chunks();
        Some(volumes.iter().copied().map(u32::from_be_bytes).collect())
    }

    pub fn properties(&mut self) -> Option<Properties> {
        self.kind(b'P')?;
        let mut all = Properties::new();
        let mut size = 0usize;
        while let Some(name) = self.text()? {
            let len = self.u32()?;
            let value = self.blob()?;
            size = size.checked_add(name.len())?.checked_add(value.len())?;
            let fits = all.len() < MAX_PROPERTIES && size <= MAX_PROPERTY_BYTES;
            if usize::try_from(len).ok()? != value.len() || !fits {
                return None;
            }
            all.push((name.to_vec(), value.to_vec()));
        }
        Some(all)
    }

    /// The encoding, 1 for ordinary samples, and what else is known of it.
    pub fn format(&mut self) -> Option<(u8, Properties)> {
        self.kind(b'f')?;
        Some((self.u8()?, self.properties()?))
    }
}

/// Writes values one after the other.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    fn put(&mut self, kind: u8, bytes: &[u8]) {
        self.0.push(kind);
        self.0.extend_from_slice(bytes);
    }

    pub fn u8(&mut self, number: u8) {
        self.put(b'B', &[number]);
    }

    pub fn u32(&mut self, number: u32) {
        self.put(b'L', &number.to_be_bytes());
    }

    pub fn u64(&mut self, number: u64) {
        self.put(b'R', &number.to_be_bytes());
    }

    pub fn i64(&mut self, number: i64) {
        self.put(b'r', &number.to_be_bytes());
    }

    pub fn microseconds(&mut self, number: u64) {
        self.put(b'U', &number.to_be_bytes());
    }

    pub fn bool(&mut self, yes: bool) {
        self.put(if yes { b'1' } else { b'0' }, &[]);
    }

    pub fn time(&mut self, [seconds, millionths]: [u32; 2]) {
        self.put(b'T', &seconds.to_be_bytes());
        self.0.extend_from_slice(&millionths.to_be_bytes());
    }

    /// `text` has no 0 in it.
    pub fn text(&mut self, text: &[u8]) {
        self.put(b't', text);
        self.0.push(0);
    }

    pub fn no_text(&mut self) {
        self.put(b'N', &[]);
    }

    pub fn spec(&mut self, spec: &Spec) {
        self.put(b'a', &[spec.format.0, spec.channels]);
        self.0.extend_from_slice(&spec.rate.to_be_bytes());
    }

    pub fn map(&mut self, map: &Map) {
        self.put(b'm', &[u8::try_from(map.0.len()).unwrap_or(u8::MAX)]);
        self.0.extend_from_slice(&map.0);
    }

    pub fn volume(&mut self, volume: &[u32]) {
        self.put(b'v', &[u8::try_from(volume.len()).unwrap_or(u8::MAX)]);
        for channel in volume {
            self.0.extend_from_slice(&channel.to_be_bytes());
        }
    }

    pub fn one_volume(&mut self, volume: u32) {
        self.put(b'V', &volume.to_be_bytes());
    }

    pub fn properties(&mut self, properties: &Properties) {
        self.0.push(b'P');
        for (name, value) in properties {
            self.text(name);
            let len = u32::try_from(value.len()).unwrap_or(u32::MAX);
            self.u32(len);
            self.put(b'x', &len.to_be_bytes());
            self.0.extend_from_slice(value);
        }
        self.no_text();
    }

    /// Ordinary samples, and which.
    pub fn format(&mut self, properties: &Properties) {
        self.0.push(b'f');
        self.u8(1);
        self.properties(properties);
    }
}
