// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    Handle,
    wire::{u32_at, u64_at},
};

pub const MAGIC: u32 = 0x31425354;
const HEADER: usize = 32;
const ENTRY: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidStartup;

pub struct Startup<'a> {
    version: u64,
    args: &'a str,
    entries: &'a [u8],
}

impl<'a> Startup<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, InvalidStartup> {
        let field = |at| u32_at(bytes, at).ok_or(InvalidStartup);
        if field(0)? != MAGIC || field(4)? as usize != bytes.len() || field(28)? != 0 {
            return Err(InvalidStartup);
        }
        let count = field(16)? as usize;
        if count > 16 {
            return Err(InvalidStartup);
        }
        let table_end = HEADER + count * ENTRY;
        let entries = bytes.get(HEADER..table_end).ok_or(InvalidStartup)?;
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
