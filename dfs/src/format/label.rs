// SPDX-License-Identifier: MIT OR Apache-2.0
//! Etiketten: enhetens statiska beskrivning (geometri och identitet).
//!
//! Skrivs när poolen skapas, i två kopior (första och sista blocket), och ändras inte vid vanliga
//! transaktioner. Allt som ändras ligger i överblocken. Etiketten skyddas bara av en checksumma:
//! den innehåller inget hemligt, och en manipulerad etikett leder till att montering misslyckas,
//! aldrig till att data läses fel (överblock och pekare kontrolleras för sig).

use super::bytes::*;
use super::error::FormatError;
use super::geometry::{Geometry, KEYSLOT_BLOCKS, RING_SLOTS};
use super::{
    BLOCK_SIZE, BLOCK_SIZE_LOG2, Block, CHECKSUM_OFFSET, FORMAT_MAJOR, FORMAT_MINOR, Uuid,
    checksum::sha384,
};

/// Magiskt värde för en etikett.
pub const LABEL_MAGIC: [u8; 8] = *b"DFS-LABL";

// Fältens positioner (docs/DFS_FORMAT.md, "Etikett").
const OFF_MAGIC: usize = 0;
const OFF_MAJOR: usize = 8;
const OFF_MINOR: usize = 10;
const OFF_BLOCK_LOG2: usize = 12;
const OFF_COPY: usize = 13;
const OFF_RSVD0: usize = 14; // 2 byte
const OFF_POOL_UUID: usize = 16;
const OFF_DEVICE_UUID: usize = 32;
const OFF_DEVICE_BLOCKS: usize = 48;
const OFF_KEYSLOTS_A: usize = 56;
const OFF_RING_A: usize = 64;
const OFF_DATA_START: usize = 72;
const OFF_DATA_BLOCKS: usize = 80;
const OFF_RING_B: usize = 88;
const OFF_KEYSLOTS_B: usize = 96;
const OFF_KEYSLOT_BLOCKS: usize = 104;
const OFF_RING_SLOTS: usize = 108;
/// Första reserverade byte efter fälten. Allt fram till checksumman måste vara noll.
const OFF_RESERVED: usize = 112;

/// Vilken av de två kopiorna en etikett är. Lagras i etiketten, så att en kopia som hamnat på
/// fel plats (t.ex. efter en felriktad skrivning) upptäcks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelCopy {
    /// Första blocket.
    A = 0,
    /// Sista blocket.
    B = 1,
}

/// En avkodad och validerad etikett.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Label {
    /// Poolens UUID. Samma i alla enheter och överblock i poolen.
    pub pool_uuid: Uuid,
    /// Enhetens UUID.
    pub device_uuid: Uuid,
    /// Geometrin. Beräknas alltid ur enhetens storlek; de lagrade fälten måste stämma med den.
    pub geometry: Geometry,
}

impl Label {
    /// Ny etikett för en enhet med `device_blocks` block.
    pub fn new(
        pool_uuid: Uuid,
        device_uuid: Uuid,
        device_blocks: u64,
    ) -> Result<Self, FormatError> {
        Ok(Self {
            pool_uuid,
            device_uuid,
            geometry: Geometry::new(device_blocks)?,
        })
    }

    /// Kodar etiketten som kopia `copy`, inklusive checksumma.
    pub fn encode(&self, copy: LabelCopy) -> Block {
        let g = &self.geometry;
        let mut b = [0u8; BLOCK_SIZE];
        put(&mut b, OFF_MAGIC, &LABEL_MAGIC);
        put_u16(&mut b, OFF_MAJOR, FORMAT_MAJOR);
        put_u16(&mut b, OFF_MINOR, FORMAT_MINOR);
        put_u8(&mut b, OFF_BLOCK_LOG2, BLOCK_SIZE_LOG2);
        put_u8(&mut b, OFF_COPY, copy as u8);
        put(&mut b, OFF_POOL_UUID, &self.pool_uuid);
        put(&mut b, OFF_DEVICE_UUID, &self.device_uuid);
        put_u64(&mut b, OFF_DEVICE_BLOCKS, g.device_blocks);
        put_u64(&mut b, OFF_KEYSLOTS_A, g.keyslots_a.start);
        put_u64(&mut b, OFF_RING_A, g.ring_a.start);
        put_u64(&mut b, OFF_DATA_START, g.data.start);
        put_u64(&mut b, OFF_DATA_BLOCKS, g.data.len);
        put_u64(&mut b, OFF_RING_B, g.ring_b.start);
        put_u64(&mut b, OFF_KEYSLOTS_B, g.keyslots_b.start);
        put_u32(&mut b, OFF_KEYSLOT_BLOCKS, KEYSLOT_BLOCKS);
        put_u32(&mut b, OFF_RING_SLOTS, RING_SLOTS);
        let sum = sha384(&b[..CHECKSUM_OFFSET]);
        put(&mut b, CHECKSUM_OFFSET, &sum);
        b
    }

    /// Avkodar och validerar en etikett som lästs från kopia `copy`. Ordning: magiskt värde,
    /// checksumma, version, reserverade fält, geometri. Inget fält litas på innan checksumman
    /// stämt.
    pub fn decode(b: &Block, copy: LabelCopy) -> Result<Self, FormatError> {
        if get_array::<8>(b, OFF_MAGIC) != LABEL_MAGIC {
            return Err(FormatError::BadMagic);
        }
        if sha384(&b[..CHECKSUM_OFFSET]) != get_array::<48>(b, CHECKSUM_OFFSET) {
            return Err(FormatError::BadChecksum);
        }
        let (major, minor) = (get_u16(b, OFF_MAJOR), get_u16(b, OFF_MINOR));
        if (major, minor) != (FORMAT_MAJOR, FORMAT_MINOR) {
            return Err(FormatError::UnsupportedVersion { major, minor });
        }
        if get_u8(b, OFF_BLOCK_LOG2) != BLOCK_SIZE_LOG2 {
            return Err(FormatError::InvalidField {
                field: "block_size_log2",
            });
        }
        if get_u8(b, OFF_COPY) != copy as u8 {
            return Err(FormatError::InvalidField { field: "copy" });
        }
        require_zero(b, OFF_RSVD0, OFF_POOL_UUID, 0)?;
        require_zero(b, OFF_RESERVED, CHECKSUM_OFFSET, 0)?;

        let geometry = Geometry::new(get_u64(b, OFF_DEVICE_BLOCKS))?;
        let checks: [(&'static str, u64, u64); 8] = [
            (
                "keyslots_a",
                get_u64(b, OFF_KEYSLOTS_A),
                geometry.keyslots_a.start,
            ),
            ("ring_a", get_u64(b, OFF_RING_A), geometry.ring_a.start),
            (
                "data_start",
                get_u64(b, OFF_DATA_START),
                geometry.data.start,
            ),
            (
                "data_blocks",
                get_u64(b, OFF_DATA_BLOCKS),
                geometry.data.len,
            ),
            ("ring_b", get_u64(b, OFF_RING_B), geometry.ring_b.start),
            (
                "keyslots_b",
                get_u64(b, OFF_KEYSLOTS_B),
                geometry.keyslots_b.start,
            ),
            (
                "keyslot_blocks",
                get_u32(b, OFF_KEYSLOT_BLOCKS) as u64,
                KEYSLOT_BLOCKS as u64,
            ),
            (
                "ring_slots",
                get_u32(b, OFF_RING_SLOTS) as u64,
                RING_SLOTS as u64,
            ),
        ];
        for (field, stored, expected) in checks {
            if stored != expected {
                return Err(FormatError::GeometryMismatch { field });
            }
        }
        Ok(Self {
            pool_uuid: get_array(b, OFF_POOL_UUID),
            device_uuid: get_array(b, OFF_DEVICE_UUID),
            geometry,
        })
    }
}
