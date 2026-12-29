// SPDX-License-Identifier: MIT OR Apache-2.0
//! Överblock: roten för en bekräftad transaktion.
//!
//! Varje bekräftad transaktion (txg) skrivs som ett överblock till plats `txg mod RING_SLOTS` i
//! båda ringarna. Vid montering läses alla platser och det giltiga överblocket med högst txg
//! vinner. Eftersom data och metadata redan är flushade när överblocket skrivs, pekar varje
//! överblock som hamnat på disken på ett fullständigt träd (TFS.md, skrivordning).
//!
//! Före upplåsning skyddar SHA-384 mot korruption. När krypteringen byggs tillkommer en
//! HMAC-SHA-384 (`mac_alg` 1) med en nyckel ur nyckelhierarkin; i v0 är MAC-fälten noll.

use super::blkptr::{BLKPTR_SIZE, BlockPtr};
use super::bytes::*;
use super::error::FormatError;
use super::features::Features;
use super::geometry::RING_SLOTS;
use super::{
    BLOCK_SIZE, Block, CHECKSUM_OFFSET, FORMAT_MAJOR, FORMAT_MINOR, Uuid, checksum::sha384,
};

/// Magiskt värde för ett överblock.
pub const UBERBLOCK_MAGIC: [u8; 8] = *b"TFS-UBER";

// Fältens positioner (docs/TFS_FORMAT.md, "Överblock").
const OFF_MAGIC: usize = 0;
const OFF_MAJOR: usize = 8;
const OFF_MINOR: usize = 10;
const OFF_RSVD0: usize = 12; // 4 byte
const OFF_POOL_UUID: usize = 16;
const OFF_TXG: usize = 32;
const OFF_COMPAT: usize = 40;
const OFF_RO_COMPAT: usize = 48;
const OFF_INCOMPAT: usize = 56;
const OFF_ROOT: usize = 64;
const OFF_MAC_ALG: usize = 192;
const OFF_RSVD1: usize = 193; // 3 byte
const OFF_MAC_KEY_GEN: usize = 196;
const OFF_MAC: usize = 200;
const OFF_RESERVED: usize = 248;

/// MAC-algoritm för överblocket (`mac_alg`). Bara `None` i v0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacAlg {
    /// Ingen MAC (okrypterad pool).
    None = 0,
}

/// Ett avkodat och validerat överblock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uberblock {
    /// Poolens UUID.
    pub pool_uuid: Uuid,
    /// Transaktionen överblocket bekräftar. Alltid ≥ 1.
    pub txg: u64,
    /// Funktionsflaggor.
    pub features: Features,
    /// Pekare till poolens rotträd. Tom bara för en pool utan något träd än.
    pub root: Option<BlockPtr>,
    /// MAC-algoritm.
    pub mac_alg: MacAlg,
}

/// Vad en plats i ringen innehöll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotContent {
    /// Platsen har aldrig skrivits (bara nollor).
    Empty,
    /// Ett giltigt överblock.
    Valid(Uberblock),
    /// A superblock with `incompat` features that this code does not know, so written by newer
    /// code. It must not be used, but it counts: the pool is not mounted if it is the newest, and
    /// its txg number is never used again (DFS-004). Only its pool, number and features are sure
    /// to mean what this code thinks. `root` is empty if this code cannot read it.
    Unsupported(Uberblock),
}

impl Uberblock {
    /// Reglerna för ett överblock. Kontrolleras både vid avkodning och innan ett överblock kodas,
    /// så att koden aldrig skriver ett överblock som den själv skulle avvisa.
    pub fn validate(&self) -> Result<(), FormatError> {
        if self.txg == 0 {
            return Err(FormatError::InvalidField { field: "txg" });
        }
        if let Some(root) = &self.root {
            root.validate()?;
            if root.birth_txg > self.txg {
                return Err(FormatError::InvalidField {
                    field: "root.birth_txg",
                });
            }
        }
        self.features.mount_mode()?;
        Ok(())
    }

    /// Validerar och kodar överblocket, inklusive checksumma. Platsen det ska skrivas till är
    /// `txg % RING_SLOTS` i båda ringarna.
    pub fn encode(&self) -> Result<Block, FormatError> {
        self.validate()?;
        let mut b = [0u8; BLOCK_SIZE];
        put(&mut b, OFF_MAGIC, &UBERBLOCK_MAGIC);
        put_u16(&mut b, OFF_MAJOR, FORMAT_MAJOR);
        put_u16(&mut b, OFF_MINOR, FORMAT_MINOR);
        put(&mut b, OFF_POOL_UUID, &self.pool_uuid);
        put_u64(&mut b, OFF_TXG, self.txg);
        put_u64(&mut b, OFF_COMPAT, self.features.compat);
        put_u64(&mut b, OFF_RO_COMPAT, self.features.ro_compat);
        put_u64(&mut b, OFF_INCOMPAT, self.features.incompat);
        put(&mut b, OFF_ROOT, &BlockPtr::encode(self.root.as_ref()));
        put_u8(&mut b, OFF_MAC_ALG, self.mac_alg as u8);
        let sum = sha384(&b[..CHECKSUM_OFFSET]);
        put(&mut b, CHECKSUM_OFFSET, &sum);
        Ok(b)
    }

    /// Platsen i ringen som överblocket för `txg` skrivs till.
    #[expect(clippy::arithmetic_side_effects, reason = "RING_SLOTS is not 0")]
    pub fn slot_for(txg: u64) -> u32 {
        (txg % RING_SLOTS as u64) as u32
    }

    /// Avkodar platsen `slot` i en ring. Ett block med bara nollor är en tom plats. Allt annat
    /// måste vara ett giltigt överblock som hör hemma på just den platsen.
    #[expect(clippy::arithmetic_side_effects, reason = "fixed positions in a block")]
    pub fn decode(b: &Block, slot: u32) -> Result<SlotContent, FormatError> {
        if b.iter().all(|&x| x == 0) {
            return Ok(SlotContent::Empty);
        }
        if get_array::<8>(b, OFF_MAGIC) != UBERBLOCK_MAGIC {
            return Err(FormatError::BadMagic);
        }
        if sha384(&b[..CHECKSUM_OFFSET]) != get_array::<48>(b, CHECKSUM_OFFSET) {
            return Err(FormatError::BadChecksum);
        }
        let (major, minor) = (get_u16(b, OFF_MAJOR), get_u16(b, OFF_MINOR));
        if (major, minor) != (FORMAT_MAJOR, FORMAT_MINOR) {
            return Err(FormatError::UnsupportedVersion { major, minor });
        }
        let txg = get_u64(b, OFF_TXG);
        if txg == 0 {
            return Err(FormatError::InvalidField { field: "txg" });
        }
        if Self::slot_for(txg) != slot {
            return Err(FormatError::WrongSlot { slot, txg });
        }
        let pool_uuid = get_array(b, OFF_POOL_UUID);
        let features = Features {
            compat: get_u64(b, OFF_COMPAT),
            ro_compat: get_u64(b, OFF_RO_COMPAT),
            incompat: get_u64(b, OFF_INCOMPAT),
        };
        // Before the other fields: the unknown features may have given them another meaning. Taking
        // such a superblock for a damaged one would drop its transaction (TFS-030).
        if features.mount_mode().is_err() {
            return Ok(SlotContent::Unsupported(Self {
                pool_uuid,
                txg,
                features,
                root: BlockPtr::decode(&get_array::<BLKPTR_SIZE>(b, OFF_ROOT)).unwrap_or(None),
                mac_alg: MacAlg::None,
            }));
        }

        require_zero(b, OFF_RSVD0, OFF_POOL_UUID, 0)?;
        require_zero(b, OFF_RSVD1, OFF_MAC_KEY_GEN, 0)?;
        if !features.uses_superblock_end() {
            require_zero(b, OFF_RESERVED, CHECKSUM_OFFSET, 0)?;
        }
        let mac_alg = match get_u8(b, OFF_MAC_ALG) {
            0 => MacAlg::None,
            value => {
                return Err(FormatError::UnknownAlgorithm {
                    field: "mac_alg",
                    value,
                });
            }
        };
        // Utan MAC måste nyckelgeneration och MAC vara noll.
        require_zero(b, OFF_MAC_KEY_GEN, OFF_MAC, 0)?;
        require_zero(b, OFF_MAC, OFF_RESERVED, 0)?;

        let root =
            BlockPtr::decode(&get_array::<BLKPTR_SIZE>(b, OFF_ROOT)).map_err(|e| match e {
                FormatError::ReservedNotZero { offset } => FormatError::ReservedNotZero {
                    offset: OFF_ROOT + offset,
                },
                other => other,
            })?;
        let u = Self {
            pool_uuid,
            txg,
            features,
            root,
            mac_alg,
        };
        u.validate()?;
        Ok(SlotContent::Valid(u))
    }
}
