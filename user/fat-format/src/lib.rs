// SPDX-License-Identifier: MIT OR Apache-2.0
//! Makes an empty FAT32 or exFAT file system in a partition (docs/FOREIGN_FS.md, "Making a file system").
//!
//! `hadris-fat`, which reads and writes FAT for Toren, can make them too, but keeps the whole
//! allocation table in memory (up to 256 MiB), and aligns nothing to what flash writes well.
//!
//! * **Everything is written in whole 4 KiB blocks**, one after the other, through a buffer that the caller
//!   lends. No heap.
//! * **What is cut off is no file system.** First both ends of the partition are cleared, where every
//!   file system has what it is recognized by. The first block is written last. So after a power cut at any
//!   write there is either no FAT or exFAT in the partition, or a complete one.
#![no_std]
#![forbid(unsafe_code)]

mod exfat;
mod fat32;

pub const BLOCK: usize = 4096;
/// What is cleared at each end: also the backups that other systems keep at the end, and their
/// superblocks that do not lie first.
const ENDS: u64 = 1 << 20;
/// A name has this many characters at most, in both.
pub const NAME_MAX: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// From about 33 MiB (260 MiB on a disk with sectors of 4096 bytes) to 2 TiB (16 TiB). Files up to 4 GiB.
    Fat32,
    /// 8 MiB and up.
    ExFat,
}

/// The partition.
#[derive(Clone, Copy, Debug)]
pub struct Partition<'a> {
    /// Its first sector on the disk, and how many it has.
    pub first: u64,
    pub sectors: u64,
    /// 512 or 4096.
    pub sector_size: u32,
    /// Random. Systems tell volumes apart by it.
    pub serial: u32,
    /// The volume's name, or "". [`name_fits`].
    pub name: &'a str,
}

pub trait Device {
    type Error;
    /// `offset` in the partition and the length are multiples of [`BLOCK`].
    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), Self::Error>;
    /// Everything written is durable.
    fn flush(&mut self) -> Result<(), Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Device(E),
    TooSmall,
    TooLarge,
    /// See [`name_fits`].
    Name,
    /// The sector size, or a buffer of less than a block.
    Unsupported,
}

/// Whether a volume can have this name. FAT32's are in capitals, whatever is typed, and only ASCII here.
pub fn name_fits(kind: Kind, name: &str) -> bool {
    let forbidden = |c: char| c.is_control() || "\"*/:<>?\\|".contains(c);
    name.trim() == name
        && !name.chars().any(forbidden)
        && match kind {
            Kind::Fat32 => {
                name.is_ascii()
                    && name.len() <= NAME_MAX
                    && !name.contains(['+', ',', '.', ';', '=', '[', ']'])
            }
            Kind::ExFat => name.encode_utf16().count() <= NAME_MAX,
        }
}

/// Whether a partition of this size can have the file system.
pub fn size_fits(kind: Kind, sectors: u64, sector_size: u32) -> Result<(), Error<()>> {
    if !matches!(sector_size, 512 | 4096) {
        return Err(Error::Unsupported);
    }
    match kind {
        Kind::Fat32 => fat32::Shape::new(sectors, sector_size).map(drop),
        Kind::ExFat => exfat::Shape::new(sectors, sector_size).map(drop),
    }
}

/// Make the file system. All that was in the partition is lost.
pub fn format<D: Device>(
    device: &mut D,
    kind: Kind,
    partition: &Partition<'_>,
    buf: &mut [u8],
) -> Result<(), Error<D::Error>> {
    let usable = buf.len() / BLOCK * BLOCK;
    if usable == 0 {
        return Err(Error::Unsupported);
    }
    if !name_fits(kind, partition.name) {
        return Err(Error::Name);
    }
    size_fits(kind, partition.sectors, partition.sector_size).map_err(|e| match e {
        Error::TooSmall => Error::TooSmall,
        Error::TooLarge => Error::TooLarge,
        _ => Error::Unsupported,
    })?;
    let mut out = Out {
        device,
        buf: &mut buf[..usable],
    };
    let bytes = partition.sectors * u64::from(partition.sector_size) / BLOCK as u64 * BLOCK as u64;
    let end = bytes.saturating_sub(ENDS).max(ENDS);
    out.fill(0..ENDS, |_, _| {})?;
    out.fill(end..bytes, |_, _| {})?;
    out.flush()?;
    match kind {
        Kind::Fat32 => fat32::write(&mut out, partition),
        Kind::ExFat => exfat::write(&mut out, partition),
    }
}

/// The device, with the buffer that everything goes through.
struct Out<'a, D: Device> {
    device: &'a mut D,
    buf: &'a mut [u8],
}

impl<D: Device> Out<'_, D> {
    /// Write a range of whole blocks. `block` gets each one, cleared, with its place in the partition.
    fn fill(
        &mut self,
        range: core::ops::Range<u64>,
        mut block: impl FnMut(u64, &mut [u8; BLOCK]),
    ) -> Result<(), Error<D::Error>> {
        let mut at = range.start;
        while at < range.end {
            let len = (self.buf.len() as u64).min(range.end - at) as usize;
            let part = &mut self.buf[..len];
            part.fill(0);
            for (n, piece) in part.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
                block(at + (n * BLOCK) as u64, piece);
            }
            self.device.write(at, part).map_err(Error::Device)?;
            at += len as u64;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Error<D::Error>> {
        self.device.flush().map_err(Error::Device)
    }

    /// The boot region `0..end`, after everything else: its first block last.
    fn boot(
        &mut self,
        end: u64,
        mut block: impl FnMut(u64, &mut [u8; BLOCK]),
    ) -> Result<(), Error<D::Error>> {
        self.fill(BLOCK as u64..end, &mut block)?;
        self.flush()?;
        self.fill(0..BLOCK as u64, block)?;
        self.flush()
    }
}

/// Put `value` at `at` of what `piece` shows from `from` on, if it is there.
fn put(piece: &mut [u8], from: u64, at: u64, value: &[u8]) {
    for (n, &byte) in value.iter().enumerate() {
        let place = (at + n as u64)
            .checked_sub(from)
            .and_then(|at| piece.get_mut(at as usize));
        if let Some(place) = place {
            *place = byte;
        }
    }
}

/// Put the first entries of a table with 32 bits each: `entry(n)`, `None` from the first one that is 0.
fn table(piece: &mut [u8; BLOCK], from: u64, entry: impl Fn(u32) -> Option<u32>) {
    let first = u32::try_from(from / 4).unwrap_or(u32::MAX);
    for (slot, n) in piece.as_chunks_mut::<4>().0.iter_mut().zip(first..) {
        let Some(value) = entry(n) else {
            return;
        };
        *slot = value.to_le_bytes();
    }
}
