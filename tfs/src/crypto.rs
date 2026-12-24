// SPDX-License-Identifier: MIT OR Apache-2.0
//! Block encryption: AES-256-GCM-SIV with a fresh subkey per transaction (TFS.md, "The nonce
//! rule").
//!
//! Every commit that writes encrypted blocks first draws a new 192-bit salt from the caller's
//! [`Entropy`]. The salt is never read from disk. Each block is sealed with
//! `K_t = HKDF-SHA-384(key, salt, "TFS-block-v1" ‖ pool UUID)` and a 96-bit nonce that is a
//! counter in RAM, starting at 0 for every salt. A (subkey, nonce) pair therefore never repeats,
//! also after a snapshot rollback, a clone or a restored disk image, since all of those start a
//! new commit with a new salt.
//!
//! The associated data binds a block to its pool and to the fields of its pointer (birth txg,
//! sizes, key generation, algorithms, type and level). The block's place in the tree is bound
//! by the parent: every pointer, with its tag and checksum, sits inside an authenticated parent
//! block, up to the root.
//!
//! Keys live in a [`KeyRing`]: each key has a generation number that is unique in the pool and
//! stored in the pointers (`key_gen`), so a block can be opened without knowing which volume
//! it belongs to. Writing picks the key by owner: the pool's own tree uses the pool key, a
//! subtree uses the key assigned to its owner (the object number of its key).

use aes_gcm_siv::Aes256GcmSiv;
use aes_gcm_siv::aead::{AeadInOut, KeyInit};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;
use hkdf::Hkdf;
use sha2::Sha384;
use zeroize::Zeroize;

// HKDF's HMAC stores keyed SHA-384 states.
#[cfg(test)]
const _: fn() = || {
    fn requires_wipe<T: zeroize::ZeroizeOnDrop>() {}
    requires_wipe::<Sha384>();
};

use crate::format::{BlockPtr, EncryptionAlg, Uuid};

/// Length of a key in bytes (AES-256).
pub const KEY_LEN: usize = 32;
/// Length of a transaction's salt in bytes (192 bits).
pub const SALT_LEN: usize = 24;
/// The HKDF info prefix for block subkeys (TFS.md, "The nonce rule").
const SUBKEY_INFO: &[u8; 12] = b"TFS-block-v1";
/// Magic at the start of the associated data, so it can never be confused with other inputs.
const AAD_MAGIC: &[u8; 8] = b"TFS-AAD1";
/// Subkeys kept for reading. Blocks of one transaction share a salt, so a handful covers the
/// common case; a miss costs one HKDF.
const READ_CACHE: usize = 8;

/// A 256-bit key. Wiped from memory when dropped, and never printed.
pub struct BlockKey([u8; KEY_LEN]);

impl BlockKey {
    /// A key from its bytes. The caller should wipe its own copy.
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }

    pub(crate) fn bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl Drop for BlockKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for BlockKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BlockKey(..)")
    }
}

/// The source of salts. Must be a cryptographic random number generator that gets fresh
/// hardware entropy (TFS.md, "Preconditions"). When it cannot deliver, it must fail:
/// TFS then refuses to write rather than use a weak salt.
pub trait Entropy {
    /// Fills `buf` with random bytes, or fails.
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError>;
}

/// The entropy source could not deliver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntropyError;

/// Errors from block encryption.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptError {
    /// The entropy source failed: nothing was written.
    NoEntropy,
    /// No key with this generation is in the key ring.
    MissingKey {
        /// The generation.
        key_gen: u32,
    },
    /// A subtree's owner has no key assigned.
    NoOwnerKey {
        /// The owner (object number of the subtree's key).
        owner: u64,
    },
    /// The block failed authentication: wrong key, or changed contents or pointer.
    Auth,
    /// A key ring call was invalid: generation 0, or a generation that already exists.
    InvalidKeyGen {
        /// The generation.
        key_gen: u32,
    },
    /// 2^64 blocks in one transaction. Cannot happen in practice; checked anyway.
    NonceExhausted,
}

impl fmt::Display for CryptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// The keys of an encrypted pool.
#[derive(Debug)]
pub struct KeyRing {
    pool_gen: u32,
    keys: BTreeMap<u32, BlockKey>,
    owners: BTreeMap<u64, u32>,
}

impl KeyRing {
    /// A key ring whose pool key (for the pool's own tree) has generation `pool_gen` (≥ 1).
    pub fn new(pool_gen: u32, pool_key: BlockKey) -> Result<Self, CryptError> {
        let mut r = Self {
            pool_gen,
            keys: BTreeMap::new(),
            owners: BTreeMap::new(),
        };
        r.insert(pool_gen, pool_key)?;
        Ok(r)
    }

    /// Adds a key. Generations are unique in the pool and never 0 (0 means unencrypted).
    pub fn insert(&mut self, key_gen: u32, key: BlockKey) -> Result<(), CryptError> {
        if key_gen == 0 || self.keys.contains_key(&key_gen) {
            return Err(CryptError::InvalidKeyGen { key_gen });
        }
        self.keys.insert(key_gen, key);
        Ok(())
    }

    /// New blocks of subtrees owned by `owner` are sealed with generation `key_gen`, which must
    /// be in the ring. Older blocks keep the generation they were written with. Replaces an
    /// earlier [`assign_plain`](Self::assign_plain) for new blocks.
    pub fn assign(&mut self, owner: u64, key_gen: u32) -> Result<(), CryptError> {
        if !self.keys.contains_key(&key_gen) {
            return Err(CryptError::MissingKey { key_gen });
        }
        self.owners.insert(owner, key_gen);
        Ok(())
    }

    /// Subtrees owned by `owner` are written unencrypted ("encryption off" for a volume, format
    /// v0.12): no confidentiality. Their blocks still hang off the authenticated pool tree by
    /// full 256-bit BLAKE3 checksums, so changes made offline are found as damage. Which owners
    /// may never be plain (the system volume) is the file system's rule, not the ring's.
    pub fn assign_plain(&mut self, owner: u64) {
        self.owners.insert(owner, 0);
    }

    /// The owners marked plain.
    pub(crate) fn plain_owners(&self) -> impl Iterator<Item = u64> + '_ {
        self.owners
            .iter()
            .filter(|(_, g)| **g == 0)
            .map(|(o, _)| *o)
    }

    /// The generation new blocks get: the pool key for the pool's own tree (`None`), else the
    /// owner's assigned key; 0 (unencrypted) for an owner marked plain.
    pub fn write_gen(&self, owner: Option<u64>) -> Result<u32, CryptError> {
        match owner {
            None => Ok(self.pool_gen),
            Some(o) => self
                .owners
                .get(&o)
                .copied()
                .ok_or(CryptError::NoOwnerKey { owner: o }),
        }
    }

    /// The generations in the ring, lowest first.
    pub fn key_gens(&self) -> Vec<u32> {
        self.keys.keys().copied().collect()
    }

    fn get(&self, key_gen: u32) -> Result<&BlockKey, CryptError> {
        self.keys
            .get(&key_gen)
            .ok_or(CryptError::MissingKey { key_gen })
    }
}

/// Per-transaction sealing state: the salt, the nonce counter and the subkeys derived so far.
struct TxgSeal {
    salt: [u8; SALT_LEN],
    counter: u64,
    subkeys: BTreeMap<u32, Aes256GcmSiv>,
}

impl Drop for TxgSeal {
    fn drop(&mut self) {
        self.salt.zeroize();
    }
}

/// Encryption state of an open pool.
pub(crate) struct Crypt {
    ring: KeyRing,
    entropy: Box<dyn Entropy + Send>,
    pool_uuid: Uuid,
    seal: Option<TxgSeal>,
    cache: Vec<(u32, [u8; SALT_LEN], Aes256GcmSiv)>,
}

impl fmt::Debug for Crypt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Crypt")
            .field("ring", &self.ring)
            .finish_non_exhaustive()
    }
}

/// Derives the subkey for one key and salt.
fn subkey(key: &BlockKey, salt: &[u8; SALT_LEN], pool_uuid: &Uuid) -> Aes256GcmSiv {
    let mut info = [0u8; SUBKEY_INFO.len() + 16];
    info[..SUBKEY_INFO.len()].copy_from_slice(SUBKEY_INFO);
    info[SUBKEY_INFO.len()..].copy_from_slice(pool_uuid);
    let mut okm = [0u8; KEY_LEN];
    // TODO(TFS-020, #140): Wipe the HKDF/HMAC intermediates in the dependency.
    Hkdf::<Sha384>::new(Some(salt), &key.0)
        .expand(&info, &mut okm)
        .expect("32 bytes is a valid HKDF-SHA-384 output length");
    let c = Aes256GcmSiv::new(&okm.into());
    okm.zeroize();
    c
}

/// The associated data for a block: pool and pointer fields (see the module documentation).
fn aad(pool_uuid: &Uuid, p: &BlockPtr) -> [u8; 48] {
    let mut a = [0u8; 48];
    a[..8].copy_from_slice(AAD_MAGIC);
    a[8..24].copy_from_slice(pool_uuid);
    a[24..32].copy_from_slice(&p.birth_txg.to_le_bytes());
    a[32..36].copy_from_slice(&p.lsize.to_le_bytes());
    a[36..40].copy_from_slice(&p.psize.to_le_bytes());
    a[40..44].copy_from_slice(&p.key_gen.to_le_bytes());
    a[44] = p.enc as u8;
    a[45] = p.comp as u8;
    a[46] = p.obj_type as u8;
    a[47] = p.level;
    a
}

impl Crypt {
    pub(crate) fn new(ring: KeyRing, entropy: Box<dyn Entropy + Send>, pool_uuid: Uuid) -> Self {
        Self {
            ring,
            entropy,
            pool_uuid,
            seal: None,
            cache: Vec::new(),
        }
    }

    pub(crate) fn ring(&self) -> &KeyRing {
        &self.ring
    }

    pub(crate) fn ring_mut(&mut self) -> &mut KeyRing {
        &mut self.ring
    }

    /// Replaces the key ring and forgets every cached subkey.
    pub(crate) fn replace_ring(&mut self, ring: KeyRing) {
        self.ring = ring;
        self.cache.clear();
        if let Some(s) = self.seal.as_mut() {
            s.subkeys.clear();
        }
    }

    pub(crate) fn entropy_mut(&mut self) -> &mut dyn Entropy {
        &mut *self.entropy
    }

    /// Starts a transaction: draws a new salt and resets the nonce counter. Called before the
    /// first block of a commit is written, so a failing entropy source leaves the disk as it was.
    pub(crate) fn begin_txg(&mut self) -> Result<(), CryptError> {
        self.seal = None;
        let mut salt = [0u8; SALT_LEN];
        self.entropy
            .fill(&mut salt)
            .map_err(|_| CryptError::NoEntropy)?;
        self.seal = Some(TxgSeal {
            salt,
            counter: 0,
            subkeys: BTreeMap::new(),
        });
        salt.zeroize();
        Ok(())
    }

    /// Seals `buf` (the block's stored bytes) in place with key generation `key_gen` and fills
    /// in the pointer's `enc`, `key_gen`, `salt`, `nonce` and `tag`. All other pointer fields
    /// must already be final: they are part of the associated data.
    pub(crate) fn seal(
        &mut self,
        key_gen: u32,
        p: &mut BlockPtr,
        buf: &mut [u8],
    ) -> Result<(), CryptError> {
        let key = self.ring.get(key_gen)?;
        let seal = self.seal.as_mut().expect("begin_txg before seal");
        let n = seal.counter;
        seal.counter = n.checked_add(1).ok_or(CryptError::NonceExhausted)?;
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&n.to_le_bytes());
        p.enc = EncryptionAlg::Aes256GcmSiv;
        p.key_gen = key_gen;
        p.salt = seal.salt;
        p.nonce = nonce;
        let a = aad(&self.pool_uuid, p);
        let cipher = seal
            .subkeys
            .entry(key_gen)
            .or_insert_with(|| subkey(key, &seal.salt, &self.pool_uuid));
        let tag = cipher
            .encrypt_inout_detached(&nonce.into(), &a, buf.into())
            .map_err(|_| CryptError::Auth)?;
        p.tag = tag.into();
        Ok(())
    }

    /// Opens `buf` (the block's stored bytes, checksum already verified) in place. On failure
    /// `buf` holds no plaintext.
    #[expect(clippy::arithmetic_side_effects, reason = "an entry was just added")]
    pub(crate) fn open(&mut self, p: &BlockPtr, buf: &mut [u8]) -> Result<(), CryptError> {
        let a = aad(&self.pool_uuid, p);
        let i = match self
            .cache
            .iter()
            .position(|(g, s, _)| *g == p.key_gen && *s == p.salt)
        {
            Some(i) => i,
            None => {
                let c = subkey(self.ring.get(p.key_gen)?, &p.salt, &self.pool_uuid);
                if self.cache.len() == READ_CACHE {
                    self.cache.remove(0);
                }
                self.cache.push((p.key_gen, p.salt, c));
                self.cache.len() - 1
            }
        };
        let r = self.cache[i].2.decrypt_inout_detached(
            &p.nonce.into(),
            &a,
            (&mut *buf).into(),
            &p.tag.into(),
        );
        if r.is_err() {
            buf.zeroize();
            return Err(CryptError::Auth);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{BlockAddr, ChecksumAlg, CompressionAlg, ObjectType};

    struct Counter(u8);
    impl Entropy for Counter {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            buf.fill(self.0);
            Ok(())
        }
    }

    fn crypt() -> Crypt {
        let mut r = KeyRing::new(1, BlockKey::from_bytes([1; 32])).unwrap();
        r.insert(2, BlockKey::from_bytes([2; 32])).unwrap();
        Crypt::new(r, Box::new(Counter(0)), [9; 16])
    }

    fn ptr() -> BlockPtr {
        BlockPtr {
            addr0: BlockAddr {
                device: 0,
                block: 10,
            },
            addr1: BlockAddr::default(),
            lsize: 64,
            psize: 64,
            birth_txg: 5,
            key_gen: 0,
            enc: EncryptionAlg::None,
            comp: CompressionAlg::None,
            cksum_alg: ChecksumAlg::Sha384Trunc128,
            obj_type: ObjectType::Data,
            level: 0,
            nonce: [0; 12],
            salt: [0; 24],
            cksum: [0; 16],
            tag: [0; 16],
        }
    }

    fn sealed(c: &mut Crypt, key_gen: u32) -> (BlockPtr, [u8; 64]) {
        let mut p = ptr();
        let mut b = [7u8; 64];
        c.seal(key_gen, &mut p, &mut b).unwrap();
        (p, b)
    }

    #[test]
    fn round_trip_and_fresh_nonces() {
        let mut c = crypt();
        c.begin_txg().unwrap();
        let (p1, b1) = sealed(&mut c, 1);
        let (p2, b2) = sealed(&mut c, 2);
        assert_ne!(b1, [7; 64]);
        assert_eq!((p1.key_gen, p2.key_gen), (1, 2));
        assert_eq!(p1.salt, p2.salt);
        assert_ne!(p1.nonce, p2.nonce);
        // A new transaction: a new salt, and the counter starts over.
        c.begin_txg().unwrap();
        let (p3, b3) = sealed(&mut c, 1);
        assert_ne!(p3.salt, p1.salt);
        assert_eq!(p3.nonce, p1.nonce);
        assert_ne!(b3, b1);
        for (p, mut b) in [(p1, b1), (p2, b2), (p3, b3)] {
            c.open(&p, &mut b).unwrap();
            assert_eq!(b, [7; 64]);
        }
    }

    /// Every pointer field in the associated data, the salt, the nonce, the tag, the
    /// ciphertext and the pool UUID: changing any of them fails authentication.
    #[test]
    fn every_bound_field_is_authenticated() {
        let mut c = crypt();
        c.begin_txg().unwrap();
        let (p, b) = sealed(&mut c, 1);
        let changes: [fn(&mut BlockPtr); 10] = [
            |p| p.birth_txg += 1,
            |p| p.lsize -= 1,
            |p| p.psize -= 1,
            |p| p.key_gen = 2,
            |p| p.obj_type = ObjectType::TreeNode,
            |p| p.level = 1,
            |p| p.salt[0] ^= 1,
            |p| p.nonce[11] ^= 1,
            |p| p.tag[15] ^= 1,
            |p| p.comp = CompressionAlg::None, // unchanged: must still open
        ];
        for (i, f) in changes.iter().enumerate() {
            let mut q = p;
            f(&mut q);
            let mut buf = b;
            let r = c.open(&q, &mut buf);
            if i == 9 {
                assert_eq!(r, Ok(()));
            } else {
                assert_eq!(r, Err(CryptError::Auth), "change {i}");
                assert_eq!(buf, [0; 64], "no plain text left after a failure");
            }
        }
        let mut buf = b;
        buf[63] ^= 0x80;
        assert_eq!(c.open(&p, &mut buf), Err(CryptError::Auth));
        // Another pool (UUID) with the same keys cannot open it.
        let mut other = crypt();
        other.pool_uuid = [8; 16];
        let mut buf = b;
        assert_eq!(other.open(&p, &mut buf), Err(CryptError::Auth));
        // An unknown generation is a missing key, not a damaged block.
        let mut q = p;
        q.key_gen = 3;
        let mut buf = b;
        assert_eq!(
            c.open(&q, &mut buf),
            Err(CryptError::MissingKey { key_gen: 3 })
        );
    }

    /// Isolated from everything else that differs: the key generation is bound even when two
    /// generations hold the same key bytes, and the subkey depends on the pool UUID even when
    /// the associated data is the same.
    #[test]
    fn generation_and_pool_are_bound_on_their_own() {
        let mut r = KeyRing::new(1, BlockKey::from_bytes([1; 32])).unwrap();
        r.insert(2, BlockKey::from_bytes([1; 32])).unwrap();
        let mut c = Crypt::new(r, Box::new(Counter(0)), [9; 16]);
        c.begin_txg().unwrap();
        let (p, b) = sealed(&mut c, 1);
        let mut q = p;
        q.key_gen = 2;
        let mut buf = b;
        assert_eq!(c.open(&q, &mut buf), Err(CryptError::Auth));

        let k = BlockKey::from_bytes([1; 32]);
        let salt = [3; SALT_LEN];
        let seal_with = |uuid: &Uuid| {
            let mut b = [7u8; 64];
            subkey(&k, &salt, uuid)
                .encrypt_inout_detached(&[0; 12].into(), b"same", (&mut b[..]).into())
                .unwrap();
            b
        };
        assert_ne!(seal_with(&[9; 16]), seal_with(&[8; 16]));
    }

    #[test]
    fn owners_and_generations() {
        let mut r = KeyRing::new(1, BlockKey::from_bytes([1; 32])).unwrap();
        assert_eq!(r.write_gen(None), Ok(1));
        assert_eq!(
            r.write_gen(Some(4)),
            Err(CryptError::NoOwnerKey { owner: 4 })
        );
        assert_eq!(
            KeyRing::new(0, BlockKey::from_bytes([1; 32])).err(),
            Some(CryptError::InvalidKeyGen { key_gen: 0 })
        );
        r.insert(5, BlockKey::from_bytes([5; 32])).unwrap();
        r.assign(4, 5).unwrap();
        assert_eq!(r.write_gen(Some(4)), Ok(5));
        assert_eq!(
            alloc::format!("{:?}", BlockKey::from_bytes([0xab; 32])),
            "BlockKey(..)"
        );
    }

    /// A replaced ring takes the retired keys out of memory: no cached read cipher or
    /// transaction subkey of theirs survives, so an old block no longer opens.
    #[test]
    fn a_replaced_ring_forgets_retired_keys() {
        let mut c = crypt();
        c.begin_txg().unwrap();
        let (p, b) = sealed(&mut c, 2);
        let mut buf = b;
        c.open(&p, &mut buf).unwrap();
        c.replace_ring(KeyRing::new(1, BlockKey::from_bytes([1; 32])).unwrap());
        assert!(c.seal.as_ref().unwrap().subkeys.is_empty());
        let mut buf = b;
        assert_eq!(
            c.open(&p, &mut buf),
            Err(CryptError::MissingKey { key_gen: 2 })
        );
    }
}
