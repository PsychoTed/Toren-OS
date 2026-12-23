// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    Handle,
    wire::{u32_at, u64_at},
};

pub const MAGIC: u32 = 0x31425354;
pub const HEADER_SIZE: usize = 32;
pub const MAX_STARTUP_SIZE: usize = 4096;
const ENTRY: usize = 32;
const MAX_CAPABILITIES: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidStartup;

pub struct Startup<'a> {
    version: u64,
    args: &'a str,
    entries: &'a [u8],
}

pub(crate) fn declared_size(header: &[u8]) -> Result<usize, InvalidStartup> {
    let size = u32_at(header, 4).ok_or(InvalidStartup)? as usize;
    if u32_at(header, 0) != Some(MAGIC) || !(HEADER_SIZE..=MAX_STARTUP_SIZE).contains(&size) {
        return Err(InvalidStartup);
    }
    Ok(size)
}

impl<'a> Startup<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, InvalidStartup> {
        let field = |at| u32_at(bytes, at).ok_or(InvalidStartup);
        if declared_size(bytes)? != bytes.len() || field(28)? != 0 {
            return Err(InvalidStartup);
        }
        let count = field(16)? as usize;
        if count > MAX_CAPABILITIES {
            return Err(InvalidStartup);
        }
        let table_end = HEADER_SIZE + count * ENTRY;
        let entries = bytes.get(HEADER_SIZE..table_end).ok_or(InvalidStartup)?;
        let offset = field(24)? as usize;
        let length = field(20)? as usize;
        if offset < table_end {
            return Err(InvalidStartup);
        }
        let args = bytes
            .get(offset..)
            .and_then(|tail| tail.get(..length))
            .and_then(|args| core::str::from_utf8(args).ok())
            .ok_or(InvalidStartup)?;
        for (index, entry) in entries.as_chunks::<ENTRY>().0.iter().enumerate() {
            let (name, _) = decode_entry(entry)?;
            for previous in &entries.as_chunks::<ENTRY>().0[..index] {
                let (prior_name, _) = decode_entry(previous)?;
                if prior_name == name {
                    return Err(InvalidStartup);
                }
            }
        }
        Ok(Self {
            version: u64_at(bytes, 8).ok_or(InvalidStartup)?,
            args,
            entries,
        })
    }

    pub fn abi_version(&self) -> u64 {
        self.version
    }
    pub fn args(&self) -> &str {
        self.args
    }

    /// Number of grants in the validated startup block.
    pub fn capability_count(&self) -> usize {
        self.entries.len() / ENTRY
    }

    pub fn capability(&self, name: &str) -> Option<Handle> {
        self.entries
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .filter_map(|entry| decode_entry(entry).ok())
            .find_map(|(key, value)| (key == name).then_some(value))
    }
}

fn decode_entry(entry: &[u8; ENTRY]) -> Result<(&str, Handle), InvalidStartup> {
    let name = &entry[..24];
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    if end == 0 || name[end..].iter().any(|&b| b != 0) || u32_at(entry, 28) != Some(0) {
        return Err(InvalidStartup);
    }
    Ok((
        core::str::from_utf8(&name[..end]).map_err(|_| InvalidStartup)?,
        Handle::from_raw(u32_at(entry, 24).ok_or(InvalidStartup)?).map_err(|_| InvalidStartup)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_size_is_bounded_before_it_can_extend_the_slice() {
        let mut header = [0u8; HEADER_SIZE];
        header[..4].copy_from_slice(&MAGIC.to_le_bytes());
        for (size, valid) in [
            (31u32, false),
            (32, true),
            (4096, true),
            (4097, false),
            (u32::MAX, false),
        ] {
            header[4..8].copy_from_slice(&size.to_le_bytes());
            assert_eq!(declared_size(&header).is_ok(), valid);
        }
    }
}
