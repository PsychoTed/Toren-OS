// SPDX-License-Identifier: MIT OR Apache-2.0
//! Blockpekare: 128 byte som säger var ett block ligger och hur det kontrolleras.
//!
//! Föräldrapekarnas checksummor (och senare AEAD-taggar) bildar ett Merkle-träd: ett block som
//! ändrats, skrivits på fel plats eller bytts mot ett annat upptäcks när det läses via sin pekare.

use super::bytes::*;
use super::error::FormatError;

/// Storlek på en kodad blockpekare i byte.
pub const BLKPTR_SIZE: usize = 128;

/// Största logiska storlek på ett block (1 MiB).
pub const MAX_LSIZE: u32 = 1 << 20;

// Fältens positioner (docs/TFS_FORMAT.md, "Blockpekare").
const OFF_ADDR0: usize = 0;
const OFF_ADDR1: usize = 16;
const OFF_LSIZE: usize = 32;
const OFF_PSIZE: usize = 36;
const OFF_BIRTH: usize = 40;
const OFF_KEY_GEN: usize = 48;
const OFF_ENC: usize = 52;
const OFF_COMP: usize = 53;
const OFF_CKSUM_ALG: usize = 54;
const OFF_TYPE: usize = 55;
const OFF_LEVEL: usize = 56;
const OFF_FLAGS: usize = 57;
const OFF_RSVD: usize = 58; // 2 byte
const OFF_NONCE: usize = 60;
const OFF_SALT: usize = 72;
const OFF_CKSUM: usize = 96;
const OFF_TAG: usize = 112;

// Inom en adress (16 byte).
const ADDR_OFF_DEVICE: usize = 0;
const ADDR_OFF_RSVD: usize = 4;
const ADDR_OFF_BLOCK: usize = 8;

/// Fysisk plats för en kopia av ett block: enhet i poolen och blocknummer på enheten.
///
/// Adressen tolkas via poolens indirektionstabell (TFS.md: krympning och flytt). I format v0 är
/// tabellen tom, så adressen är den fysiska platsen. Block 0 är alltid etiketten, så blocknummer 0
/// betyder "ingen adress".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlockAddr {
    /// Enhetens index i poolen.
    pub device: u32,
    /// Blocknummer på enheten. 0 = ingen adress.
    pub block: u64,
}

impl BlockAddr {
    /// Om adressen är tom.
    pub fn is_none(&self) -> bool {
        self.block == 0
    }

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "fixed positions in a pointer"
    )]
    fn encode(&self, b: &mut [u8], off: usize) {
        put_u32(b, off + ADDR_OFF_DEVICE, self.device);
        put_u64(b, off + ADDR_OFF_BLOCK, self.block);
    }

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "fixed positions in a pointer"
    )]
    fn decode(b: &[u8], off: usize, field: &'static str) -> Result<Self, FormatError> {
        require_zero(b, off + ADDR_OFF_RSVD, off + ADDR_OFF_BLOCK, 0)?;
        let a = Self {
            device: get_u32(b, off + ADDR_OFF_DEVICE),
            block: get_u64(b, off + ADDR_OFF_BLOCK),
        };
        if a.is_none() && a.device != 0 {
            return Err(FormatError::InvalidField { field });
        }
        Ok(a)
    }
}

/// Checksumalgoritm för ett block (`cksum_alg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksumAlg {
    /// SHA-384, de första 128 bitarna, över blockets lagrade byte. Read only since format
    /// v0.11; new blocks get [`Blake3`](Self::Blake3).
    Sha384Trunc128 = 1,
    /// BLAKE3 over the block's stored bytes (format v0.11, John 2026-12-11): a cryptographic
    /// hash 3-12 times faster than SHA-384 per core. All 256 bits when the block is unencrypted
    /// (`cksum` holds the first 128, `tag` the last 128), so a plain block's identity keeps full
    /// collision resistance (Merkle integrity, future deduplication); the first 128 bits when it
    /// is encrypted, where `tag` holds the AEAD tag that authenticates it.
    Blake3 = 2,
}

impl ChecksumAlg {
    /// The algorithm new blocks are written with.
    pub const WRITE: Self = Self::Blake3;

    /// The first 128 bits of the checksum of `data` with this algorithm (the `cksum` field).
    pub fn digest(self, data: &[u8]) -> [u8; 16] {
        match self {
            Self::Sha384Trunc128 => super::checksum::sha384_trunc128(data),
            Self::Blake3 => super::checksum::blake3_trunc128(data),
        }
    }
}

/// Encryption of a block (`enc_alg`). Values 2 and 3 are reserved (see the specification) and
/// rejected until they are built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptionAlg {
    /// Okrypterat.
    None = 0,
    /// AES-256-GCM-SIV (RFC 8452) with a per-transaction subkey (format v0.10, `crate::crypto`).
    Aes256GcmSiv = 1,
}

/// Komprimering för ett block (`comp_alg`). Bara `None` i v0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressionAlg {
    /// Okomprimerat.
    None = 0,
}

/// Vad ett block innehåller (`type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectType {
    /// Nod i ett metadataträd. Kritisk metadata: måste alltid ha två kopior.
    TreeNode = 1,
    /// Fildata.
    Data = 2,
    /// Node in a subtree: a B-tree whose root pointer is a value in the pool's tree (format
    /// v0.6). Critical metadata like `TreeNode`: always two copies.
    SubtreeNode = 3,
}

impl ObjectType {
    /// Om blocktypen är metadata som enligt TFS.md alltid ska finnas i minst två kopior.
    pub fn requires_redundancy(self) -> bool {
        matches!(self, Self::TreeNode | Self::SubtreeNode)
    }
}

/// En avkodad och validerad blockpekare som inte är tom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockPtr {
    /// Första kopian. Aldrig tom.
    pub addr0: BlockAddr,
    /// Andra kopian (ditto-block), eller tom. Krävs för metadata.
    pub addr1: BlockAddr,
    /// Logisk storlek i byte (före komprimering).
    pub lsize: u32,
    /// Fysisk storlek i byte (som lagrad). Upptar `ceil(psize / BLOCK_SIZE)` block per kopia.
    pub psize: u32,
    /// Transaktionen där blocket skrevs.
    pub birth_txg: u64,
    /// Volymnyckelns generation. 0 när blocket inte är krypterat.
    pub key_gen: u32,
    /// Kryptering.
    pub enc: EncryptionAlg,
    /// Komprimering.
    pub comp: CompressionAlg,
    /// Checksumma.
    pub cksum_alg: ChecksumAlg,
    /// Blocktyp.
    pub obj_type: ObjectType,
    /// Nivå i trädet: 0 = löv.
    pub level: u8,
    /// Nonce (räknare inom transaktionen). Noll när blocket inte är krypterat.
    pub nonce: [u8; 12],
    /// Transaktionens salt. Noll när blocket inte är krypterat.
    pub salt: [u8; 24],
    /// Checksumma över blockets lagrade byte (`psize` byte).
    pub cksum: [u8; 16],
    /// AEAD-tagg. Noll när blocket inte är krypterat.
    pub tag: [u8; 16],
}

impl BlockPtr {
    /// Kodar en pekare. `None` blir 128 nollor (tom pekare).
    pub fn encode(ptr: Option<&BlockPtr>) -> [u8; BLKPTR_SIZE] {
        let mut b = [0u8; BLKPTR_SIZE];
        let Some(p) = ptr else { return b };
        p.addr0.encode(&mut b, OFF_ADDR0);
        p.addr1.encode(&mut b, OFF_ADDR1);
        put_u32(&mut b, OFF_LSIZE, p.lsize);
        put_u32(&mut b, OFF_PSIZE, p.psize);
        put_u64(&mut b, OFF_BIRTH, p.birth_txg);
        put_u32(&mut b, OFF_KEY_GEN, p.key_gen);
        put_u8(&mut b, OFF_ENC, p.enc as u8);
        put_u8(&mut b, OFF_COMP, p.comp as u8);
        put_u8(&mut b, OFF_CKSUM_ALG, p.cksum_alg as u8);
        put_u8(&mut b, OFF_TYPE, p.obj_type as u8);
        put_u8(&mut b, OFF_LEVEL, p.level);
        put(&mut b, OFF_NONCE, &p.nonce);
        put(&mut b, OFF_SALT, &p.salt);
        put(&mut b, OFF_CKSUM, &p.cksum);
        put(&mut b, OFF_TAG, &p.tag);
        b
    }

    /// Avkodar och validerar en pekare. 128 nollor ger `Ok(None)` (tom pekare). Alla andra
    /// kombinationer måste uppfylla reglerna i specifikationen.
    pub fn decode(b: &[u8; BLKPTR_SIZE]) -> Result<Option<Self>, FormatError> {
        if b.iter().all(|&x| x == 0) {
            return Ok(None);
        }
        let addr0 = BlockAddr::decode(b, OFF_ADDR0, "addr0")?;
        let addr1 = BlockAddr::decode(b, OFF_ADDR1, "addr1")?;
        // Inga flaggor är definierade i v0, och de reserverade byten måste vara noll.
        require_zero(b, OFF_FLAGS, OFF_RSVD, 0)?;
        require_zero(b, OFF_RSVD, OFF_NONCE, 0)?;

        let enc = match get_u8(b, OFF_ENC) {
            0 => EncryptionAlg::None,
            1 => EncryptionAlg::Aes256GcmSiv,
            value => {
                return Err(FormatError::UnknownAlgorithm {
                    field: "enc_alg",
                    value,
                });
            }
        };
        let comp = match get_u8(b, OFF_COMP) {
            0 => CompressionAlg::None,
            value => {
                return Err(FormatError::UnknownAlgorithm {
                    field: "comp_alg",
                    value,
                });
            }
        };
        let cksum_alg = match get_u8(b, OFF_CKSUM_ALG) {
            1 => ChecksumAlg::Sha384Trunc128,
            2 => ChecksumAlg::Blake3,
            value => {
                return Err(FormatError::UnknownAlgorithm {
                    field: "cksum_alg",
                    value,
                });
            }
        };
        let obj_type = match get_u8(b, OFF_TYPE) {
            1 => ObjectType::TreeNode,
            2 => ObjectType::Data,
            3 => ObjectType::SubtreeNode,
            _ => return Err(FormatError::InvalidField { field: "type" }),
        };

        let p = Self {
            addr0,
            addr1,
            lsize: get_u32(b, OFF_LSIZE),
            psize: get_u32(b, OFF_PSIZE),
            birth_txg: get_u64(b, OFF_BIRTH),
            key_gen: get_u32(b, OFF_KEY_GEN),
            enc,
            comp,
            cksum_alg,
            obj_type,
            level: get_u8(b, OFF_LEVEL),
            nonce: get_array(b, OFF_NONCE),
            salt: get_array(b, OFF_SALT),
            cksum: get_array(b, OFF_CKSUM),
            tag: get_array(b, OFF_TAG),
        };
        p.validate()?;
        Ok(Some(p))
    }

    /// Reglerna som en pekare måste uppfylla, oberoende av var den lästs. Används också innan en
    /// pekare skrivs, så att koden aldrig skriver något den själv skulle avvisa.
    pub fn validate(&self) -> Result<(), FormatError> {
        let invalid = |field| Err(FormatError::InvalidField { field });
        if self.addr0.is_none() {
            return invalid("addr0");
        }
        if self.obj_type.requires_redundancy() && self.addr1.is_none() {
            return invalid("addr1");
        }
        if self.lsize == 0 || self.lsize > MAX_LSIZE {
            return invalid("lsize");
        }
        if self.psize == 0 || self.psize > self.lsize {
            return invalid("psize");
        }
        if self.comp == CompressionAlg::None && self.psize != self.lsize {
            return invalid("psize");
        }
        // DFS-001: varje kopias blockintervall måste få plats i u64, och två kopior på samma
        // enhet får inte överlappa (olika startblock räcker inte).
        let n = self.blocks();
        let end0 = self
            .addr0
            .block
            .checked_add(n)
            .ok_or(FormatError::InvalidField { field: "addr0" })?;
        if !self.addr1.is_none() {
            let end1 = self
                .addr1
                .block
                .checked_add(n)
                .ok_or(FormatError::InvalidField { field: "addr1" })?;
            let overlap = self.addr0.block < end1 && self.addr1.block < end0;
            if self.addr1.device == self.addr0.device && overlap {
                return invalid("addr1");
            }
        }
        if self.birth_txg == 0 {
            return invalid("birth_txg");
        }
        if self.obj_type == ObjectType::Data && self.level != 0 {
            return invalid("level");
        }
        if self.enc == EncryptionAlg::None {
            if self.key_gen != 0 {
                return invalid("key_gen");
            }
            if self.nonce != [0; 12] {
                return invalid("nonce");
            }
            if self.salt != [0; 24] {
                return invalid("salt");
            }
            // An unencrypted BLAKE3 block keeps the second half of its 256-bit checksum here.
            if self.tag != [0; 16] && self.cksum_alg != ChecksumAlg::Blake3 {
                return invalid("tag");
            }
        } else if self.key_gen == 0 {
            // Generation 0 means "unencrypted"; an encrypted block always names its key.
            return invalid("key_gen");
        }
        Ok(())
    }

    /// Sets the checksum over the block's stored bytes (`psize` bytes; sealed bytes when
    /// encrypted). For an unencrypted BLAKE3 block it fills `cksum` and `tag` with all 256 bits;
    /// otherwise only `cksum`. Call after sealing, since sealing sets `tag`.
    pub fn set_checksum(&mut self, data: &[u8]) {
        match (self.cksum_alg, self.enc) {
            (ChecksumAlg::Blake3, EncryptionAlg::None) => {
                let h = super::checksum::blake3_256(data);
                self.cksum.copy_from_slice(&h[..16]);
                self.tag.copy_from_slice(&h[16..]);
            }
            (alg, _) => self.cksum = alg.digest(data),
        }
    }

    /// Whether `data` (the block's stored bytes) matches the checksum, all of it: 256 bits for
    /// an unencrypted BLAKE3 block (see [`set_checksum`](Self::set_checksum)).
    pub fn checksum_matches(&self, data: &[u8]) -> bool {
        match (self.cksum_alg, self.enc) {
            (ChecksumAlg::Blake3, EncryptionAlg::None) => {
                let h = super::checksum::blake3_256(data);
                h[..16] == self.cksum && h[16..] == self.tag
            }
            (alg, _) => alg.digest(data) == self.cksum,
        }
    }

    /// Antal block som en kopia upptar.
    pub fn blocks(&self) -> u64 {
        (self.psize as u64).div_ceil(super::BLOCK_SIZE as u64)
    }
}
