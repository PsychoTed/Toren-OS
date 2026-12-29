// SPDX-License-Identifier: MIT OR Apache-2.0
//! Diskformat v0: konstanter, fel och kodning av de fasta strukturerna.
//!
//! Allt på disken är little-endian. Varje struktur har ett magiskt värde, formatversion och en
//! checksumma (eller ligger bakom en pekare med checksumma), och reserverade fält måste vara noll.
//! Avkodning litar aldrig på innehållet: varje fält kontrolleras innan ett värde lämnas ut, och
//! ingen indata kan få avkodningen att få panik (testas med slumpade byte).
//!
//! Specifikationen är `docs/TFS_FORMAT.md`. Den här modulen och dokumentet ändras i samma commit.

mod blkptr;
mod bytes;
mod checksum;
mod error;
mod features;
mod geometry;
mod label;
mod uberblock;

pub use blkptr::{
    BLKPTR_SIZE, BlockAddr, BlockPtr, ChecksumAlg, CompressionAlg, EncryptionAlg, MAX_LSIZE,
    ObjectType,
};
pub use checksum::{blake3_256, blake3_trunc128, sha384, sha384_trunc128};
pub use error::FormatError;
pub use features::{
    COMPAT_SPACE_MAP, Features, INCOMPAT_ENCRYPTION, INCOMPAT_FILE_ATTRS, KNOWN_COMPAT,
    KNOWN_INCOMPAT, KNOWN_RO_COMPAT, MountMode,
};
pub use geometry::{Geometry, KEYSLOT_BLOCKS, MIN_DATA_BLOCKS, RING_SLOTS, Region};
pub use label::{LABEL_MAGIC, Label, LabelCopy};
pub use uberblock::{MacAlg, SlotContent, UBERBLOCK_MAGIC, Uberblock};

/// Blockstorlek i format v0: 4 KiB. Lagras i etiketten som log2 så att den kan ändras senare.
pub const BLOCK_SIZE: usize = 4096;
/// log2 av [`BLOCK_SIZE`].
pub const BLOCK_SIZE_LOG2: u8 = 12;

/// Formatets huvudversion. 0 = under utveckling, ingen kompatibilitet utlovas.
pub const FORMAT_MAJOR: u16 = 0;
/// Formatets underversion. Ökas vid varje ändring av formatet medan huvudversionen är 0.
pub const FORMAT_MINOR: u16 = 14;

/// Storlek på en SHA-384-summa i byte.
pub const SHA384_LEN: usize = 48;

/// Var checksumman ligger i etikett och överblock: sist i blocket. Den täcker `[0, CHECKSUM_OFFSET)`.
pub const CHECKSUM_OFFSET: usize = BLOCK_SIZE - SHA384_LEN;

/// Ett block i minnet, exakt så som det ligger på disken.
pub type Block = [u8; BLOCK_SIZE];

/// Pool- eller enhets-UUID (16 slumpade byte). Biblioteket genererar dem inte själv: den som skapar
/// poolen tillhandahåller dem från en kryptografisk slumpkälla.
pub type Uuid = [u8; 16];
