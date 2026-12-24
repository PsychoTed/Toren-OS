// SPDX-License-Identifier: MIT OR Apache-2.0
//! Var de fasta områdena ligger på en enhet.
//!
//! ```text
//! block 0                                                               block N-1
//! ┌───────┬────────────┬───────────┬─────────────── ─ ─ ┬───────────┬────────────┬───────┐
//! │ etikett│ nyckel-    │ överblocks-│ dataområde          │ överblocks-│ nyckel-    │etikett│
//! │   A    │ platser A  │ ring A     │                     │ ring B     │ platser B  │   B   │
//! └───────┴────────────┴───────────┴─────────────── ─ ─ ┴───────────┴────────────┴───────┘
//!   1 blk    16 blk       32 blk                             32 blk      16 blk      1 blk
//! ```
//!
//! Två kopior av allt kritiskt, i var sin ände av enheten, så att ett trasigt område i början
//! eller slutet (t.ex. en överskriven partitionstabell) inte förstör båda.

use super::error::FormatError;

/// Antal block för en etikettkopia.
pub const LABEL_BLOCKS: u64 = 1;
/// Antal block för en kopia av nyckelplatsområdet (64 KiB, TFS.md).
pub const KEYSLOT_BLOCKS: u32 = 16;
/// Antal platser (block) i en överblocksring.
pub const RING_SLOTS: u32 = 32;
/// Minsta dataområde i block. Mindre enheter är inte meningsfulla och avvisas.
pub const MIN_DATA_BLOCKS: u64 = 64;

/// Block i ena änden: etikett + nyckelplatser + ring.
const END_BLOCKS: u64 = LABEL_BLOCKS + KEYSLOT_BLOCKS as u64 + RING_SLOTS as u64;

/// Ett sammanhängande område av block: `[start, start + len)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Första blocket.
    pub start: u64,
    /// Antal block.
    pub len: u64,
}

impl Region {
    /// Blocket efter området.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "regions lie inside a device, whose size is a u64"
    )]
    pub fn end(&self) -> u64 {
        self.start + self.len
    }

    /// Om blocket ligger i området.
    pub fn contains(&self, block: u64) -> bool {
        block >= self.start && block < self.end()
    }
}

/// Alla fasta områden på en enhet med `device_blocks` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    /// Enhetens storlek i block.
    pub device_blocks: u64,
    /// Etikett A (första blocket).
    pub label_a: Region,
    /// Nyckelplatser, kopia A.
    pub keyslots_a: Region,
    /// Överblocksring A.
    pub ring_a: Region,
    /// Dataområdet: allt som kan allokeras för data och metadata.
    pub data: Region,
    /// Överblocksring B.
    pub ring_b: Region,
    /// Nyckelplatser, kopia B.
    pub keyslots_b: Region,
    /// Etikett B (sista blocket).
    pub label_b: Region,
}

impl Geometry {
    /// Minsta enhet som format v0 godtar, i block.
    pub const MIN_DEVICE_BLOCKS: u64 = 2 * END_BLOCKS + MIN_DATA_BLOCKS;

    /// Beräknar geometrin för en enhet med `device_blocks` block. Deterministisk: samma storlek
    /// ger alltid samma områden, och etiketten kontrolleras mot den.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "the smallest device holds every fixed region, checked first"
    )]
    pub fn new(device_blocks: u64) -> Result<Self, FormatError> {
        if device_blocks < Self::MIN_DEVICE_BLOCKS {
            return Err(FormatError::DeviceTooSmall {
                blocks: device_blocks,
                min: Self::MIN_DEVICE_BLOCKS,
            });
        }
        let ks = KEYSLOT_BLOCKS as u64;
        let ring = RING_SLOTS as u64;
        let label_a = Region {
            start: 0,
            len: LABEL_BLOCKS,
        };
        let keyslots_a = Region {
            start: label_a.end(),
            len: ks,
        };
        let ring_a = Region {
            start: keyslots_a.end(),
            len: ring,
        };
        let label_b = Region {
            start: device_blocks - LABEL_BLOCKS,
            len: LABEL_BLOCKS,
        };
        let keyslots_b = Region {
            start: label_b.start - ks,
            len: ks,
        };
        let ring_b = Region {
            start: keyslots_b.start - ring,
            len: ring,
        };
        let data = Region {
            start: ring_a.end(),
            len: ring_b.start - ring_a.end(),
        };
        Ok(Self {
            device_blocks,
            label_a,
            keyslots_a,
            ring_a,
            data,
            ring_b,
            keyslots_b,
            label_b,
        })
    }

    /// Områdena i ordning från början av enheten.
    pub fn regions(&self) -> [Region; 7] {
        [
            self.label_a,
            self.keyslots_a,
            self.ring_a,
            self.data,
            self.ring_b,
            self.keyslots_b,
            self.label_b,
        ]
    }
}
