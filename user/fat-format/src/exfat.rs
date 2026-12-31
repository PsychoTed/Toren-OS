// SPDX-License-Identifier: MIT OR Apache-2.0
//! exFAT, from Microsoft's "exFAT file system specification".

use crate::{BLOCK, Device, Error, Out, Partition, put, table};

/// The specification's table of small and capital letters (7.2.5), with its checksum.
const UPCASE: &[u8; 5836] = include_bytes!("upcase.bin");
const UPCASE_SUM: u32 = 0xe619_d30d;
const SIZE_MIN: u64 = 8 << 20;
const CLUSTERS_MAX: u64 = 0xffff_fff5;
/// Sectors in the boot region, which is there twice.
const REGION: u64 = 12;

#[derive(Debug, PartialEq, Eq)]
pub struct Shape {
    /// In bytes, all but the count.
    pub cluster: u64,
    pub fat: u64,
    pub fat_len: u64,
    pub heap: u64,
    pub clusters: u64,
}

impl Shape {
    pub fn new(sectors: u64, size: u32) -> Result<Shape, Error<()>> {
        let size = u64::from(size);
        let bytes = sectors.checked_mul(size).ok_or(Error::TooLarge)?;
        if bytes < SIZE_MIN {
            return Err(Error::TooSmall);
        }
        let cluster: u64 = match bytes >> 20 {
            0..256 => 4 << 10,
            256..32_768 => 32 << 10,
            _ => 128 << 10,
        };
        // Flash is erased in large pieces: the table and the files begin at one.
        let align: u64 = if bytes >= 1 << 30 { 1 << 20 } else { 32 << 10 };
        let fat = (2 * REGION * size).next_multiple_of(align);
        let upper = bytes / cluster;
        let fat_len = ((upper + 2) * 4).next_multiple_of(BLOCK as u64);
        let heap = (fat + fat_len).next_multiple_of(align);
        let clusters = bytes.saturating_sub(heap) / cluster;
        if upper > CLUSTERS_MAX || heap / size > u64::from(u32::MAX) {
            return Err(Error::TooLarge);
        }
        Ok(Shape {
            cluster,
            fat,
            fat_len,
            heap,
            clusters,
        })
    }
}

fn sum(sum: u32, byte: u8) -> u32 {
    sum.rotate_right(1).wrapping_add(u32::from(byte))
}

pub fn write<D: Device>(
    out: &mut Out<'_, D>,
    partition: &Partition<'_>,
) -> Result<(), Error<D::Error>> {
    let shape =
        Shape::new(partition.sectors, partition.sector_size).map_err(|_| Error::Unsupported)?;
    let size = u64::from(partition.sector_size);
    let bitmap = shape.clusters.div_ceil(8);
    // One after the other from cluster 2 on: which clusters are used, the letters, the root directory.
    let letters = 2 + bitmap.div_ceil(shape.cluster);
    let root = letters + (UPCASE.len() as u64).div_ceil(shape.cluster);
    let free = root + 1;
    let place = |cluster: u64| shape.heap + (cluster - 2) * shape.cluster;

    out.fill(shape.fat..shape.fat + shape.fat_len, |at, piece| {
        table(piece, at - shape.fat, |n| match u64::from(n) {
            0 => Some(0xffff_fff8),
            1 => Some(u32::MAX),
            n if n + 1 == letters || n + 1 == root || n == root => Some(u32::MAX),
            n if n < root => Some(n as u32 + 1),
            _ => None,
        });
    })?;

    let used = free - 2;
    out.fill(place(2)..place(letters), |at, piece| {
        let from = (at - shape.heap) * 8;
        for (n, byte) in piece.iter_mut().enumerate() {
            let left = used.saturating_sub(from + n as u64 * 8).min(8);
            if left == 0 {
                return;
            }
            *byte = (0xff_u16 >> (8 - left)) as u8;
        }
    })?;
    out.fill(place(letters)..place(root), |at, piece| {
        let from = (at - place(letters)) as usize;
        let rest = UPCASE.get(from..).unwrap_or(&[]);
        let len = rest.len().min(BLOCK);
        piece[..len].copy_from_slice(&rest[..len]);
    })?;
    out.fill(place(root)..place(free), |at, piece| {
        let start = place(root);
        // The name's place is there also without one.
        let count = partition.name.encode_utf16().count() as u8;
        put(
            piece,
            at,
            start,
            &[if count == 0 { 0x03 } else { 0x83 }, count],
        );
        for (n, unit) in partition.name.encode_utf16().enumerate() {
            put(piece, at, start + 2 + 2 * n as u64, &unit.to_le_bytes());
        }
        put(piece, at, start + 32, &[0x81]);
        put(piece, at, start + 32 + 20, &2u32.to_le_bytes());
        put(piece, at, start + 32 + 24, &bitmap.to_le_bytes());
        put(piece, at, start + 64, &[0x82]);
        put(piece, at, start + 64 + 4, &UPCASE_SUM.to_le_bytes());
        put(piece, at, start + 64 + 20, &(letters as u32).to_le_bytes());
        put(
            piece,
            at,
            start + 64 + 24,
            &(UPCASE.len() as u64).to_le_bytes(),
        );
    })?;
    out.flush()?;

    let mut first = [0; 512];
    let mut set = |offset: u64, value: &[u8]| put(&mut first, 0, offset, value);
    set(0, &[0xeb, 0x76, 0x90]);
    set(3, b"EXFAT   ");
    set(64, &partition.first.to_le_bytes());
    set(72, &partition.sectors.to_le_bytes());
    set(80, &((shape.fat / size) as u32).to_le_bytes());
    set(84, &((shape.fat_len / size) as u32).to_le_bytes());
    set(88, &((shape.heap / size) as u32).to_le_bytes());
    set(92, &(shape.clusters as u32).to_le_bytes());
    set(96, &(root as u32).to_le_bytes());
    set(100, &partition.serial.to_le_bytes());
    set(104, &[0, 1]); // version 1.0
    set(
        108,
        &[
            size.ilog2() as u8,
            (shape.cluster / size).ilog2() as u8,
            1,
            0x80,
        ],
    );
    // How much is used, in percent: 0. A computer that starts from it stays where the code begins (`jmp $`).
    set(120, &[0xeb, 0xfe]);
    set(510, &[0x55, 0xaa]);
    // The other sectors before the checksum are empty, but for a mark at the end of the eight after the first.
    let byte = |at: u64| match (at / size, at % size) {
        (0, offset) => first.get(offset as usize).copied().unwrap_or(0),
        (1..=8, offset) if offset == size - 2 => 0x55,
        (1..=8, offset) if offset == size - 1 => 0xaa,
        _ => 0,
    };
    let checksum = (0..(REGION - 1) * size)
        .filter(|at| !matches!(at, 106 | 107 | 112))
        .fold(0, |all, at| sum(all, byte(at)))
        .to_le_bytes();
    out.boot(
        (2 * REGION * size).next_multiple_of(BLOCK as u64),
        |at, piece| {
            for (n, to) in piece.iter_mut().enumerate() {
                let at = (at + n as u64) % (REGION * size);
                *to = if at / size == REGION - 1 {
                    checksum[(at % 4) as usize]
                } else {
                    byte(at)
                };
            }
        },
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_letters_are_the_specification_s() {
        assert_eq!(
            super::UPCASE
                .iter()
                .fold(0, |all, &byte| super::sum(all, byte)),
            super::UPCASE_SUM
        );
    }
}
