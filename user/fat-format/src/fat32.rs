// SPDX-License-Identifier: MIT OR Apache-2.0
//! FAT32, from Microsoft's "FAT32 File System Specification" (fatgen103).

use crate::{BLOCK, Device, Error, Out, Partition, put, table};

/// Fewer clusters would make it FAT16, whatever it says. Some systems are off by a few, so
/// the specification says to stay 16 away.
const CLUSTERS_MIN: u64 = 65_525 + 16;
const RESERVED_MIN: u64 = 32;
const FATS: u64 = 2;
/// Where the copy of the first sectors is.
const BACKUP: u64 = 6;

#[derive(Debug, PartialEq, Eq)]
pub struct Shape {
    /// In sectors.
    pub cluster: u64,
    pub reserved: u64,
    pub fat: u64,
    pub clusters: u64,
}

impl Shape {
    pub fn new(sectors: u64, size: u32) -> Result<Shape, Error<()>> {
        let size = u64::from(size);
        if sectors > u64::from(u32::MAX) {
            return Err(Error::TooLarge);
        }
        let wanted: u64 = match (sectors * size) >> 30 {
            0..8 => 4 << 10,
            8..16 => 8 << 10,
            16..32 => 16 << 10,
            _ => 32 << 10,
        };
        let mut cluster = wanted.max(size) / size;
        loop {
            // No more clusters than this, so the table is never too short, and a block too long at most.
            let upper = sectors.saturating_sub(RESERVED_MIN) / cluster;
            let block = BLOCK as u64 / size;
            let fat = ((upper + 2) * 4).div_ceil(BLOCK as u64) * block;
            // Clusters begin at multiples of their size (and of a block) in the partition.
            let align = cluster.max(block);
            let data = (RESERVED_MIN + FATS * fat).next_multiple_of(align);
            let shape = Shape {
                cluster,
                reserved: data - FATS * fat,
                fat,
                clusters: sectors.saturating_sub(data) / cluster,
            };
            if shape.clusters >= CLUSTERS_MIN {
                return Ok(shape);
            }
            if cluster == 1 {
                return Err(Error::TooSmall);
            }
            cluster /= 2;
        }
    }
}

pub fn write<D: Device>(
    out: &mut Out<'_, D>,
    partition: &Partition<'_>,
) -> Result<(), Error<D::Error>> {
    let shape =
        Shape::new(partition.sectors, partition.sector_size).map_err(|_| Error::Unsupported)?;
    let size = u64::from(partition.sector_size);
    let mut name = *b"           ";
    for (to, from) in name.iter_mut().zip(partition.name.bytes()) {
        *to = from.to_ascii_uppercase();
    }
    let named = !partition.name.is_empty();

    let fat = shape.fat * size;
    for start in (0..FATS).map(|n| shape.reserved * size + n * fat) {
        out.fill(start..start + fat, |at, piece| {
            // The directory is one cluster.
            let entries = [0x0fff_fff8, 0x0fff_ffff, 0x0fff_ffff];
            table(piece, at - start, |n| entries.get(n as usize).copied());
        })?;
    }

    let data = (shape.reserved + FATS * shape.fat) * size;
    // A cluster of less than a block is followed by free ones.
    let cluster = (shape.cluster * size).max(BLOCK as u64);
    out.fill(data..data + cluster, |at, piece| {
        if named {
            put(piece, at, data, &name);
            put(piece, at, data + 11, &[0x08]); // it is the volume's name
            put(piece, at, data + 24, &0x0021_u16.to_le_bytes()); // 1 January 1980
        }
    })?;
    out.flush()?;

    let reserved = shape.reserved as u16;
    out.boot(shape.reserved * size, |at, piece| {
        for start in [0, BACKUP * size] {
            let mut put = |offset: u64, value: &[u8]| put(piece, at, start + offset, value);
            put(0, &[0xeb, 0x58, 0x90]);
            put(3, b"MSWIN4.1"); // what the specification advises: some systems look at it
            put(11, &(size as u16).to_le_bytes());
            put(13, &[shape.cluster as u8]);
            put(14, &reserved.to_le_bytes());
            put(16, &[FATS as u8]);
            put(21, &[0xf8]); // a disk
            put(24, &63u16.to_le_bytes());
            put(26, &255u16.to_le_bytes());
            put(
                28,
                &u32::try_from(partition.first).unwrap_or(0).to_le_bytes(),
            );
            put(32, &(partition.sectors as u32).to_le_bytes());
            put(36, &(shape.fat as u32).to_le_bytes());
            put(44, &2u32.to_le_bytes()); // the root directory
            put(48, &1u16.to_le_bytes());
            put(50, &(BACKUP as u16).to_le_bytes());
            put(64, &[0x80, 0, 0x29]);
            put(67, &partition.serial.to_le_bytes());
            put(71, if named { &name } else { b"NO NAME    " });
            put(82, b"FAT32   ");
            // A computer that starts from it gets no further than here (`jmp $`).
            put(90, &[0xeb, 0xfe]);
            put(510, &[0x55, 0xaa]);
            // How much is free.
            put(size, b"RRaA");
            put(size + 484, b"rrAa");
            put(size + 488, &(shape.clusters as u32 - 1).to_le_bytes());
            put(size + 492, &3u32.to_le_bytes());
            put(size + 510, &[0x55, 0xaa]);
            // The third sector of the boot code.
            put(2 * size + 510, &[0x55, 0xaa]);
        }
    })
}
