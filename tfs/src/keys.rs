// SPDX-License-Identifier: MIT OR Apache-2.0
//! Key slots, the master key and the key table (format v0.13, CRYPTO.md "Key hierarchy").
//!
//! An encrypted pool keeps its keys in the key area: 16 blocks at each end of the device
//! (geometry, "Key slots A/B"), outside the tree, so the keys are available before the first
//! tree block is read. The area holds:
//!
//! * **Key slots.** Each slot holds one wrapped copy of the **master key** (256 bits, random,
//!   never derived from a secret). A slot is opened with its own secret: the 256-bit recovery key,
//!   a key file, or a password through Argon2id. Any one slot suffices. The slot's kind,
//!   parameters and salt are associated data, so changing them on disk gives a failed unlock,
//!   never a weaker one.
//! * **The key table**, sealed with a key derived from the master key: every key generation the
//!   pool uses (`key_gen` in block pointers), with its owner. Blocks are sealed with these keys
//!   ([`crate::crypto`]); the master key itself never seals a block.
//!
//! Changing a password re-wraps the master key in one slot; nothing else is rewritten. The area
//! is written as a whole, copy A first and copy B second, each followed by a flush, so an
//! interruption leaves at least one complete copy. Reading takes the valid copy with the highest
//! sequence number.
//!
//! What this does not protect against (TFS.md, "Encryption"): an attacker with the disk can
//! guess offline against the weakest slot, so a weak password is the weak point of the whole
//! pool; and an old copy of the area (an earlier disk image, or flash cells the drive has not yet
//! erased) still opens with a password that has since been removed.

use aes_gcm_siv::Aes256GcmSiv;
use aes_gcm_siv::aead::{AeadInOut, KeyInit};
use alloc::collections::BTreeSet;
use alloc::vec;
use alloc::vec::Vec;
use argon2::{Algorithm, Argon2, Params, Version};
use core::fmt;
use hkdf::Hkdf;
use sha2::Sha384;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{BlockKey, CryptError, Entropy, KEY_LEN, KeyRing};
use crate::dev::{BlockDevice, IoError};
use crate::format::sha384;
use crate::format::{BLOCK_SIZE, Geometry, KEYSLOT_BLOCKS, Uuid};

/// Magic at the start of a key area copy.
pub const KEYS_MAGIC: [u8; 8] = *b"TFS-KEYS";
/// Version of the key area layout.
pub const KEYS_VERSION: u16 = 1;
/// Number of key slots.
pub const SLOTS: usize = 8;
/// Bytes in one copy of the key area.
pub const AREA_LEN: usize = KEYSLOT_BLOCKS as usize * BLOCK_SIZE;
/// Most key generations the table holds.
pub const MAX_ENTRIES: usize = (CKSUM_OFF - TABLE_OFF - TAG_LEN) / ENTRY_LEN;

// Layout of one copy (docs/TFS_FORMAT.md, "Key area").
const OFF_VERSION: usize = 8;
const OFF_COPY: usize = 10;
const OFF_RSVD0: usize = 11; // 5 bytes
const OFF_UUID: usize = 16;
const OFF_SEQ: usize = 32;
const OFF_ENTRIES: usize = 40;
const OFF_NEXT_GEN: usize = 44;
const OFF_TABLE_NONCE: usize = 48;
const OFF_RSVD1: usize = 60; // to the first slot
const SLOT_OFF: usize = BLOCK_SIZE;
const SLOT_LEN: usize = 2048;
const TABLE_OFF: usize = SLOT_OFF + SLOTS * SLOT_LEN;
const ENTRY_LEN: usize = 48;
const TAG_LEN: usize = 16;
const CKSUM_OFF: usize = AREA_LEN - 48;

// Layout of one slot.
const S_KIND: usize = 0;
const S_M: usize = 4;
const S_T: usize = 8;
const S_P: usize = 12;
const S_SALT: usize = 16;
const S_NONCE: usize = 48;
const S_WRAPPED: usize = 64;
const S_END: usize = S_WRAPPED + KEY_LEN + TAG_LEN;

// Layout of one table entry.
const E_FLAGS_POOL: u32 = 1;

const SLOT_AAD_MAGIC: &[u8; 8] = b"TFS-SLT1";
const TABLE_AAD_MAGIC: &[u8; 8] = b"TFS-TBL1";
const SLOT_INFO: &[u8; 11] = b"TFS-slot-v1";
const TABLE_INFO: &[u8; 12] = b"TFS-table-v1";

/// What opens a key slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SlotKind {
    /// The 256-bit recovery key (24 words). Every pool has at least one.
    Recovery = 1,
    /// A password or passphrase, stretched with Argon2id.
    Password = 2,
    /// A 256-bit key kept outside the disk (a key file on a USB stick).
    KeyFile = 3,
}

impl SlotKind {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Recovery),
            2 => Some(Self::Password),
            3 => Some(Self::KeyFile),
            _ => None,
        }
    }
}

/// The secret for one slot. The library never stores it.
#[derive(Clone, Copy)]
pub enum Secret<'a> {
    /// The recovery key.
    Recovery(&'a [u8; KEY_LEN]),
    /// A password, as bytes (UTF-8 in practice; the library does not normalize it).
    Password(&'a [u8]),
    /// A key file's 256-bit key.
    KeyFile(&'a [u8; KEY_LEN]),
}

impl Secret<'_> {
    fn kind(&self) -> SlotKind {
        match self {
            Self::Recovery(_) => SlotKind::Recovery,
            Self::Password(_) => SlotKind::Password,
            Self::KeyFile(_) => SlotKind::KeyFile,
        }
    }
}

impl fmt::Debug for Secret<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret::{:?}(..)", self.kind())
    }
}

/// Argon2id cost for a password slot. Stored in the slot and bound to it as associated data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argon2Params {
    /// Memory in KiB.
    pub m_kib: u32,
    /// Passes over the memory.
    pub t: u32,
    /// Lanes.
    pub p: u32,
}

impl Argon2Params {
    /// The default: 1 GiB, 3 passes, 4 lanes (the memory cryptsetup uses for LUKS2). About 3.3 s
    /// on one 2.1 GHz core; lanes can run in parallel where threads exist.
    pub const DEFAULT: Self = Self {
        m_kib: 1 << 20,
        t: 3,
        p: 4,
    };
    /// The floor: RFC 9106's second recommendation (64 MiB, 3 passes, 4 lanes), for devices
    /// with little memory. Less memory or fewer passes is neither written nor accepted; the
    /// lane count (1 to 16) is free, since it sets parallelism, not cost.
    pub const MIN: Self = Self {
        m_kib: 1 << 16,
        t: 3,
        p: 4,
    };
    /// The on-disk ceiling (4 GiB, 64 passes, 16 lanes). Unlocking also
    /// applies the caller's runtime budget.
    pub const MAX: Self = Self {
        m_kib: 1 << 22,
        t: 64,
        p: 16,
    };

    fn valid(&self) -> bool {
        (Self::MIN.m_kib..=Self::MAX.m_kib).contains(&self.m_kib)
            && (Self::MIN.t..=Self::MAX.t).contains(&self.t)
            && (1..=Self::MAX.p).contains(&self.p)
    }
}

/// Maximum Argon2id cost per password slot during unlock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnlockLimits {
    /// Maximum working memory in KiB.
    pub max_memory_kib: u32,
    /// Maximum number of passes over the working memory.
    pub max_passes: u32,
}

impl Default for UnlockLimits {
    fn default() -> Self {
        Self {
            max_memory_kib: Argon2Params::DEFAULT.m_kib,
            max_passes: Argon2Params::DEFAULT.t,
        }
    }
}

/// Errors from the key area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeysError {
    /// Neither copy of the key area exists: the pool has no key slots.
    NoKeyArea,
    /// No copy of the key area is valid. `field` names the first check that failed in copy A.
    Corrupt {
        /// The field.
        field: &'static str,
    },
    /// No slot of the secret's kind opened with it.
    WrongSecret,
    /// The table did not authenticate under the master key a slot gave (a forged area).
    TableAuth,
    /// Argon2 parameters outside [`Argon2Params::MIN`]..=[`Argon2Params::MAX`].
    BadParams,
    /// A password slot exceeded the unlock budget and no eligible slot opened.
    UnlockCostExceeded,
    /// Argon2 failed (out of memory in practice).
    Kdf,
    /// All [`SLOTS`] slots are in use.
    SlotsFull,
    /// The slot is empty or does not exist.
    NoSuchSlot,
    /// Removing the slot would leave no recovery slot (CRYPTO.md: the recovery key always
    /// exists).
    LastRecovery,
    /// The table is full, or the generation numbers are used up.
    TableFull,
    /// The entropy source failed.
    NoEntropy,
    /// Reading or writing the device failed.
    Io(IoError),
    /// Building the key ring failed.
    Crypt(CryptError),
}

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl From<IoError> for KeysError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}

/// One slot as stored. `kind == None` is an empty slot (all zero on disk).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Slot {
    kind: Option<SlotKind>,
    params: Option<Argon2Params>,
    salt: [u8; 32],
    nonce: [u8; 12],
    wrapped: [u8; KEY_LEN + TAG_LEN],
}

impl Slot {
    const EMPTY: Self = Self {
        kind: None,
        params: None,
        salt: [0; 32],
        nonce: [0; 12],
        wrapped: [0; KEY_LEN + TAG_LEN],
    };

    /// The slot's first 48 bytes: kind, parameters and salt. They are the associated data.
    fn head(&self) -> [u8; S_NONCE] {
        let mut h = [0u8; S_NONCE];
        h[S_KIND] = self.kind.map_or(0, |k| k as u8);
        if let Some(p) = self.params {
            h[S_M..S_M + 4].copy_from_slice(&p.m_kib.to_le_bytes());
            h[S_T..S_T + 4].copy_from_slice(&p.t.to_le_bytes());
            h[S_P..S_P + 4].copy_from_slice(&p.p.to_le_bytes());
        }
        h[S_SALT..S_SALT + 32].copy_from_slice(&self.salt);
        h
    }

    fn encode(&self, out: &mut [u8]) {
        out[..S_NONCE].copy_from_slice(&self.head());
        out[S_NONCE..S_NONCE + 12].copy_from_slice(&self.nonce);
        out[S_WRAPPED..S_END].copy_from_slice(&self.wrapped);
    }

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "constant positions inside a buffer whose length was checked"
    )]
    fn decode(b: &[u8]) -> Result<Self, KeysError> {
        let bad = |field| Err(KeysError::Corrupt { field });
        if b[1..S_M].iter().any(|&x| x != 0)
            || b[S_NONCE + 12..S_WRAPPED].iter().any(|&x| x != 0)
            || b[S_END..].iter().any(|&x| x != 0)
        {
            return bad("slot_reserved");
        }
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        if b[S_KIND] == 0 {
            if b.iter().any(|&x| x != 0) {
                return bad("empty_slot");
            }
            return Ok(Self::EMPTY);
        }
        let Some(kind) = SlotKind::from_u8(b[S_KIND]) else {
            return bad("slot_kind");
        };
        let params = Argon2Params {
            m_kib: u32_at(S_M),
            t: u32_at(S_T),
            p: u32_at(S_P),
        };
        let params = match kind {
            SlotKind::Password if params.valid() => Some(params),
            SlotKind::Password => return bad("argon2_params"),
            _ if params
                != (Argon2Params {
                    m_kib: 0,
                    t: 0,
                    p: 0,
                }) =>
            {
                return bad("slot_params");
            }
            _ => None,
        };
        Ok(Self {
            kind: Some(kind),
            params,
            salt: b[S_SALT..S_SALT + 32].try_into().unwrap(),
            nonce: b[S_NONCE..S_NONCE + 12].try_into().unwrap(),
            wrapped: b[S_WRAPPED..S_END].try_into().unwrap(),
        })
    }

    /// The associated data: pool, slot index and the slot's head.
    fn aad(&self, pool_uuid: &Uuid, index: usize) -> [u8; 8 + 16 + 1 + S_NONCE] {
        let mut a = [0u8; 8 + 16 + 1 + S_NONCE];
        a[..8].copy_from_slice(SLOT_AAD_MAGIC);
        a[8..24].copy_from_slice(pool_uuid);
        a[24] = index as u8;
        a[25..].copy_from_slice(&self.head());
        a
    }
}

// The cipher owns an AES-256 key schedule, which must be wiped on drop.
#[cfg(test)]
const _: fn() = || {
    fn requires_wipe<T: zeroize::ZeroizeOnDrop>() {}
    requires_wipe::<aes::Aes256>();
};

/// The key that wraps the master key in a slot.
fn slot_kek(secret: Secret<'_>, slot: &Slot, pool_uuid: &Uuid) -> Result<Aes256GcmSiv, KeysError> {
    let mut kek = Zeroizing::new([0u8; KEY_LEN]);
    match secret {
        Secret::Password(pw) => {
            let p = slot.params.ok_or(KeysError::BadParams)?;
            let params =
                Params::new(p.m_kib, p.t, p.p, Some(KEY_LEN)).map_err(|_| KeysError::BadParams)?;
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
                .hash_password_into(pw, &slot.salt, &mut kek[..])
                .map_err(|_| KeysError::Kdf)?;
        }
        Secret::Recovery(k) | Secret::KeyFile(k) => {
            let mut info = [0u8; SLOT_INFO.len() + 16];
            info[..SLOT_INFO.len()].copy_from_slice(SLOT_INFO);
            info[SLOT_INFO.len()..].copy_from_slice(pool_uuid);
            // TODO(TFS-020, #140): Wipe the HKDF/HMAC intermediates in the dependency.
            Hkdf::<Sha384>::new(Some(&slot.salt), k)
                .expand(&info, &mut kek[..])
                .expect("32 bytes is a valid HKDF-SHA-384 output length");
        }
    }
    Ok(Aes256GcmSiv::new_from_slice(&kek[..]).expect("slot KEK has the AES-256 key length"))
}

/// The key that seals the table, derived from the master key.
fn table_key(master: &BlockKey, pool_uuid: &Uuid) -> Aes256GcmSiv {
    let mut info = [0u8; TABLE_INFO.len() + 16];
    info[..TABLE_INFO.len()].copy_from_slice(TABLE_INFO);
    info[TABLE_INFO.len()..].copy_from_slice(pool_uuid);
    let mut k = [0u8; KEY_LEN];
    // TODO(TFS-020, #140): Wipe the HKDF/HMAC intermediates in the dependency.
    Hkdf::<Sha384>::new(None, master.bytes())
        .expand(&info, &mut k)
        .expect("32 bytes is a valid HKDF-SHA-384 output length");
    let c = Aes256GcmSiv::new(&k.into());
    k.zeroize();
    c
}

fn random<const N: usize>(e: &mut dyn Entropy) -> Result<[u8; N], KeysError> {
    let mut b = [0u8; N];
    e.fill(&mut b).map_err(|_| KeysError::NoEntropy)?;
    Ok(b)
}

/// One key generation in the table.
struct Entry {
    key_gen: u32,
    /// `None`: the pool's own tree. `Some(o)`: subtrees owned by `o`.
    owner: Option<u64>,
    key: BlockKey,
}

/// The header fields the table's associated data binds.
#[derive(Clone, Copy)]
struct Header {
    seq: u64,
    entries: u32,
    next_gen: u32,
    table_nonce: [u8; 12],
}

impl Header {
    fn table_aad(&self, pool_uuid: &Uuid) -> [u8; 8 + 2 + 16 + 8 + 4 + 4] {
        let mut a = [0u8; 42];
        a[..8].copy_from_slice(TABLE_AAD_MAGIC);
        a[8..10].copy_from_slice(&KEYS_VERSION.to_le_bytes());
        a[10..26].copy_from_slice(pool_uuid);
        a[26..34].copy_from_slice(&self.seq.to_le_bytes());
        a[34..38].copy_from_slice(&self.entries.to_le_bytes());
        a[38..42].copy_from_slice(&self.next_gen.to_le_bytes());
        a
    }
}

/// A key area copy that passed every check possible without a secret.
pub struct KeyArea {
    pool_uuid: Uuid,
    header: Header,
    slots: [Slot; SLOTS],
    table: Vec<u8>,
}

impl fmt::Debug for KeyArea {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyArea")
            .field("seq", &self.header.seq)
            .field("entries", &self.header.entries)
            .finish_non_exhaustive()
    }
}

impl KeyArea {
    /// Decodes copy `copy` (0 = A, 1 = B) of a pool with UUID `pool_uuid`. Order: magic,
    /// checksum, version, copy, pool, reserved bytes, counts, slots. Nothing is trusted before
    /// the checksum matched; the checksum guards against damage, the AEAD tags against forgery.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "constant positions, and n is at most MAX_ENTRIES"
    )]
    pub fn decode(b: &[u8], copy: u8, pool_uuid: &Uuid) -> Result<Self, KeysError> {
        let bad = |field| Err(KeysError::Corrupt { field });
        if b.len() != AREA_LEN {
            return bad("length");
        }
        if b[..8] != KEYS_MAGIC {
            return bad("magic");
        }
        if sha384(&b[..CKSUM_OFF]) != b[CKSUM_OFF..] {
            return bad("checksum");
        }
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        if u16::from_le_bytes([b[OFF_VERSION], b[OFF_VERSION + 1]]) != KEYS_VERSION {
            return bad("version");
        }
        if b[OFF_COPY] != copy {
            return bad("copy");
        }
        if b[OFF_UUID..OFF_UUID + 16] != pool_uuid[..] {
            return bad("pool_uuid");
        }
        if b[OFF_RSVD0..OFF_UUID].iter().any(|&x| x != 0)
            || b[OFF_RSVD1..SLOT_OFF].iter().any(|&x| x != 0)
        {
            return bad("reserved");
        }
        let header = Header {
            seq: u64::from_le_bytes(b[OFF_SEQ..OFF_SEQ + 8].try_into().unwrap()),
            entries: u32_at(OFF_ENTRIES),
            next_gen: u32_at(OFF_NEXT_GEN),
            table_nonce: b[OFF_TABLE_NONCE..OFF_TABLE_NONCE + 12].try_into().unwrap(),
        };
        let n = header.entries as usize;
        if header.seq == 0 || n == 0 || n > MAX_ENTRIES {
            return bad("entries");
        }
        // Generations 1..next_gen exist; every entry has one, so there are at least as many.
        if header.next_gen == 0 || (header.next_gen as u64) <= n as u64 {
            return bad("next_gen");
        }
        let end = TABLE_OFF + n * ENTRY_LEN + TAG_LEN;
        if b[end..CKSUM_OFF].iter().any(|&x| x != 0) {
            return bad("table_reserved");
        }
        let mut slots = [Slot::EMPTY; SLOTS];
        for (i, s) in slots.iter_mut().enumerate() {
            *s = Slot::decode(&b[SLOT_OFF + i * SLOT_LEN..SLOT_OFF + (i + 1) * SLOT_LEN])?;
        }
        if !slots.iter().any(|s| s.kind == Some(SlotKind::Recovery)) {
            return bad("no_recovery_slot");
        }
        Ok(Self {
            pool_uuid: *pool_uuid,
            header,
            slots,
            table: b[TABLE_OFF..end].to_vec(),
        })
    }

    /// The sequence number: higher is newer.
    pub fn seq(&self) -> u64 {
        self.header.seq
    }

    /// Opens the area with the default unlock budget.
    pub fn unlock(&self, secret: Secret<'_>) -> Result<Keystore, KeysError> {
        self.unlock_with_limits(secret, UnlockLimits::default())
    }

    /// Opens the area, skipping password slots that exceed the caller's budget.
    /// Each eligible password slot can cost up to one Argon2id run.
    pub fn unlock_with_limits(
        &self,
        secret: Secret<'_>,
        limits: UnlockLimits,
    ) -> Result<Keystore, KeysError> {
        self.open_table(open_master(&self.slots, &self.pool_uuid, secret, limits)?)
    }

    fn open_table(&self, master: BlockKey) -> Result<Keystore, KeysError> {
        let n = self.header.entries as usize;
        let mut t = self.table.clone();
        let (body, tag) = t.split_at_mut(n * ENTRY_LEN);
        let tag: [u8; TAG_LEN] = (&*tag).try_into().unwrap();
        let ok = table_key(&master, &self.pool_uuid).decrypt_inout_detached(
            &self.header.table_nonce.into(),
            &self.header.table_aad(&self.pool_uuid),
            (&mut *body).into(),
            &tag.into(),
        );
        if ok.is_err() {
            t.as_mut_slice().zeroize();
            return Err(KeysError::TableAuth);
        }
        let r = parse_table(body, self.header.next_gen);
        t.as_mut_slice().zeroize();
        Ok(Keystore {
            pool_uuid: self.pool_uuid,
            master,
            seq: self.header.seq,
            next_gen: self.header.next_gen,
            slots: self.slots,
            entries: r?,
        })
    }
}

/// The master key from the first slot that `secret` opens, skipping password slots that exceed
/// `limits`.
fn open_master(
    slots: &[Slot; SLOTS],
    pool_uuid: &Uuid,
    secret: Secret<'_>,
    limits: UnlockLimits,
) -> Result<BlockKey, KeysError> {
    let mut last = KeysError::WrongSecret;
    let mut skipped = false;
    for (i, s) in slots.iter().enumerate() {
        if s.kind != Some(secret.kind()) {
            continue;
        }
        if s.params
            .is_some_and(|p| p.m_kib > limits.max_memory_kib || p.t > limits.max_passes)
        {
            skipped = true;
            continue;
        }
        let kek = match slot_kek(secret, s, pool_uuid) {
            Ok(k) => k,
            Err(e) => {
                last = e;
                continue;
            }
        };
        let mut master = [0u8; KEY_LEN];
        master.copy_from_slice(&s.wrapped[..KEY_LEN]);
        let tag: [u8; TAG_LEN] = s.wrapped[KEY_LEN..].try_into().unwrap();
        let r = kek.decrypt_inout_detached(
            &s.nonce.into(),
            &s.aad(pool_uuid, i),
            (&mut master[..]).into(),
            &tag.into(),
        );
        if r.is_err() {
            master.zeroize();
            continue;
        }
        return Ok(BlockKey::from_bytes(master));
    }
    if skipped && last == KeysError::WrongSecret {
        return Err(KeysError::UnlockCostExceeded);
    }
    Err(last)
}

/// Tells whether a secret opens a pool that is already open, without the pool and without its keys:
/// a password takes seconds, and the pool can be used meanwhile. See [`Keystore::secret_check`].
pub struct SecretCheck {
    pool_uuid: Uuid,
    slots: [Slot; SLOTS],
}

impl SecretCheck {
    /// `Ok` if `secret` opens a slot. Errors and cost as [`KeyArea::unlock_with_limits`].
    pub fn check(&self, secret: Secret<'_>, limits: UnlockLimits) -> Result<(), KeysError> {
        open_master(&self.slots, &self.pool_uuid, secret, limits).map(drop)
    }
}

/// Parses the decrypted table. Authenticated, so only a bug can make it invalid; checked anyway.
fn parse_table(body: &[u8], next_gen: u32) -> Result<Vec<Entry>, KeysError> {
    let mut out: Vec<Entry> = Vec::new();
    for e in body.as_chunks::<ENTRY_LEN>().0 {
        let key_gen = u32::from_le_bytes(e[0..4].try_into().unwrap());
        let flags = u32::from_le_bytes(e[4..8].try_into().unwrap());
        let owner = u64::from_le_bytes(e[8..16].try_into().unwrap());
        let bad = key_gen == 0
            || key_gen >= next_gen
            || flags & !E_FLAGS_POOL != 0
            || (flags == E_FLAGS_POOL && owner != 0)
            || out.iter().any(|x| x.key_gen == key_gen);
        if bad {
            return Err(KeysError::Corrupt { field: "table" });
        }
        let mut k = [0u8; KEY_LEN];
        k.copy_from_slice(&e[16..48]);
        out.push(Entry {
            key_gen,
            owner: (flags == 0).then_some(owner),
            key: BlockKey::from_bytes(k),
        });
    }
    if !out.iter().any(|e| e.owner.is_none()) {
        return Err(KeysError::Corrupt { field: "table" });
    }
    Ok(out)
}

/// An unlocked key area: the master key, the slots and the key table. Changes stay in memory
/// until [`write_area`] writes them.
pub struct Keystore {
    pool_uuid: Uuid,
    master: BlockKey,
    seq: u64,
    next_gen: u32,
    slots: [Slot; SLOTS],
    entries: Vec<Entry>,
}

impl fmt::Debug for Keystore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keystore")
            .field("seq", &self.seq)
            .field("slots", &self.slots().collect::<Vec<_>>())
            .field("generations", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl Keystore {
    /// A new key store for pool `pool_uuid`: a random master key, a random pool key (generation
    /// 1) and the recovery key in slot 0. Every pool starts with its recovery slot (CRYPTO.md).
    pub fn create(
        pool_uuid: Uuid,
        recovery: &[u8; KEY_LEN],
        entropy: &mut dyn Entropy,
    ) -> Result<Self, KeysError> {
        let mut ks = Self {
            pool_uuid,
            master: BlockKey::from_bytes(random(entropy)?),
            seq: 0,
            next_gen: 1,
            slots: [Slot::EMPTY; SLOTS],
            entries: Vec::new(),
        };
        ks.add_slot(Secret::Recovery(recovery), None, entropy)?;
        ks.new_key(None, entropy)?;
        Ok(ks)
    }

    /// To check later whether a secret opens this pool, with the slots it has now.
    pub fn secret_check(&self) -> SecretCheck {
        SecretCheck {
            pool_uuid: self.pool_uuid,
            slots: self.slots,
        }
    }

    /// Adds a slot for `secret` and returns its index. A password slot needs `params` (at least
    /// [`Argon2Params::MIN`]); other kinds take `None`.
    pub fn add_slot(
        &mut self,
        secret: Secret<'_>,
        params: Option<Argon2Params>,
        entropy: &mut dyn Entropy,
    ) -> Result<usize, KeysError> {
        let i = self
            .slots
            .iter()
            .position(|s| s.kind.is_none())
            .ok_or(KeysError::SlotsFull)?;
        self.add_slot_at(i, secret, params, entropy)?;
        Ok(i)
    }

    /// Wraps the master key for `secret` into slot `i`, replacing what is there. On error the
    /// slot is unchanged.
    fn add_slot_at(
        &mut self,
        i: usize,
        secret: Secret<'_>,
        params: Option<Argon2Params>,
        entropy: &mut dyn Entropy,
    ) -> Result<(), KeysError> {
        let params = match (secret, params) {
            (Secret::Password(_), Some(p)) if p.valid() => Some(p),
            (Secret::Recovery(_) | Secret::KeyFile(_), None) => None,
            _ => return Err(KeysError::BadParams),
        };
        let mut slot = Slot {
            kind: Some(secret.kind()),
            params,
            salt: random(entropy)?,
            nonce: random(entropy)?,
            wrapped: [0; KEY_LEN + TAG_LEN],
        };
        let kek = slot_kek(secret, &slot, &self.pool_uuid)?;
        let mut m = Zeroizing::new([0u8; KEY_LEN]);
        m.copy_from_slice(self.master.bytes());
        // Require the actual wrapping buffer to have a drop guard.
        #[cfg(test)]
        let _: &Zeroizing<[u8; KEY_LEN]> = &m;
        let tag = kek
            .encrypt_inout_detached(
                &slot.nonce.into(),
                &slot.aad(&self.pool_uuid, i),
                (&mut m[..]).into(),
            )
            .map_err(|_| KeysError::Kdf)?;
        slot.wrapped[..KEY_LEN].copy_from_slice(&m[..]);
        slot.wrapped[KEY_LEN..].copy_from_slice(&tag);
        self.slots[i] = slot;
        Ok(())
    }

    /// Puts a new secret in slot `index` in place of the old one, which stops opening it (a
    /// password change). The last recovery slot can only be replaced by another recovery key.
    pub fn replace_slot(
        &mut self,
        index: usize,
        secret: Secret<'_>,
        params: Option<Argon2Params>,
        entropy: &mut dyn Entropy,
    ) -> Result<(), KeysError> {
        let kind = self
            .slots
            .get(index)
            .and_then(|s| s.kind)
            .ok_or(KeysError::NoSuchSlot)?;
        if kind == SlotKind::Recovery
            && secret.kind() != SlotKind::Recovery
            && self.recoveries() == 1
        {
            return Err(KeysError::LastRecovery);
        }
        self.add_slot_at(index, secret, params, entropy)
    }

    /// A new master key (CRYPTO.md, "Key hierarchy"): every slot is emptied and `recovery`
    /// becomes slot 0, and the pool and every owner get a new key generation, so all blocks
    /// written from now on use keys the old master key never wrapped. Older generations stay
    /// in the table: blocks written before still need them until they are rewritten. Add the
    /// other slots (a password) again afterwards.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "the table has at most MAX_ENTRIES entries, and next_gen is compared with its limit first"
    )]
    pub fn rotate_master(
        &mut self,
        recovery: &[u8; KEY_LEN],
        entropy: &mut dyn Entropy,
    ) -> Result<(), KeysError> {
        let mut owners: Vec<Option<u64>> = self.entries.iter().map(|e| e.owner).collect();
        owners.sort();
        owners.dedup();
        if self.entries.len() + owners.len() > MAX_ENTRIES
            || (self.next_gen as u64) + owners.len() as u64 > u32::MAX as u64
        {
            return Err(KeysError::TableFull);
        }
        // Draw everything first, so a failing entropy source changes nothing.
        let master = BlockKey::from_bytes(random(entropy)?);
        let mut fresh = Vec::new();
        for _ in &owners {
            fresh.push(BlockKey::from_bytes(random(entropy)?));
        }
        let (old_master, old_slots) = (core::mem::replace(&mut self.master, master), self.slots);
        self.slots = [Slot::EMPTY; SLOTS];
        if let Err(e) = self.add_slot(Secret::Recovery(recovery), None, entropy) {
            self.master = old_master;
            self.slots = old_slots;
            return Err(e);
        }
        for (owner, key) in owners.into_iter().zip(fresh) {
            let key_gen = self.next_gen;
            self.next_gen += 1;
            self.entries.push(Entry {
                key_gen,
                owner,
                key,
            });
        }
        Ok(())
    }

    /// Removes every generation not in `used`, except the newest one of the pool and of each
    /// owner in `live` (new blocks are written with those). Returns how many were removed.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "retain visits every entry once"
    )]
    pub fn retire(&mut self, used: &BTreeSet<u32>, live: &BTreeSet<u64>) -> usize {
        let live = |e: &Entry| e.owner.is_none_or(|owner| live.contains(&owner));
        let newest = |e: &Entry, all: &[Entry]| {
            !all.iter()
                .any(|x| x.owner == e.owner && x.key_gen > e.key_gen)
        };
        let keep: Vec<bool> = self
            .entries
            .iter()
            .map(|e| used.contains(&e.key_gen) || (live(e) && newest(e, &self.entries)))
            .collect();
        let before = self.entries.len();
        let mut i = 0;
        self.entries.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        before - self.entries.len()
    }

    fn recoveries(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| s.kind == Some(SlotKind::Recovery))
            .count()
    }

    /// Empties slot `index`. The last recovery slot cannot be removed.
    pub fn remove_slot(&mut self, index: usize) -> Result<(), KeysError> {
        let kind = self
            .slots
            .get(index)
            .and_then(|s| s.kind)
            .ok_or(KeysError::NoSuchSlot)?;
        if kind == SlotKind::Recovery && self.recoveries() == 1 {
            return Err(KeysError::LastRecovery);
        }
        self.slots[index] = Slot::EMPTY;
        Ok(())
    }

    /// The slots in use: index, kind and Argon2 parameters.
    pub fn slots(&self) -> impl Iterator<Item = (usize, SlotKind, Option<Argon2Params>)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.kind.map(|k| (i, k, s.params)))
    }

    /// Adds a random key with a new generation for `owner` (`None`: the pool's own tree) and
    /// returns the generation. Generations are never reused. Write the area before any block is
    /// sealed with it.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "next_gen is compared with u32::MAX first"
    )]
    pub fn new_key(
        &mut self,
        owner: Option<u64>,
        entropy: &mut dyn Entropy,
    ) -> Result<u32, KeysError> {
        if self.entries.len() == MAX_ENTRIES || self.next_gen == u32::MAX {
            return Err(KeysError::TableFull);
        }
        let key = BlockKey::from_bytes(random(entropy)?);
        let key_gen = self.next_gen;
        self.next_gen += 1;
        self.entries.push(Entry {
            key_gen,
            owner,
            key,
        });
        Ok(key_gen)
    }

    /// Discard the newest key when installing it into the ring failed.
    /// Keep the generation counter monotonic.
    pub(crate) fn discard_unpublished_key(&mut self, key_gen: u32) {
        assert_eq!(
            self.entries.last().map(|entry| entry.key_gen),
            Some(key_gen)
        );
        self.entries.pop();
    }

    /// A key ring with every generation. The pool and each owner write with their newest
    /// generation.
    pub fn key_ring(&self) -> Result<KeyRing, KeysError> {
        let pool = self
            .entries
            .iter()
            .filter(|e| e.owner.is_none())
            .max_by_key(|e| e.key_gen)
            .ok_or(KeysError::Corrupt { field: "table" })?;
        let copy = |k: &BlockKey| BlockKey::from_bytes(*k.bytes());
        let mut ring = KeyRing::new(pool.key_gen, copy(&pool.key)).map_err(KeysError::Crypt)?;
        for e in &self.entries {
            if e.key_gen != pool.key_gen {
                ring.insert(e.key_gen, copy(&e.key))
                    .map_err(KeysError::Crypt)?;
            }
        }
        // Entries are in generation order, so the last assignment per owner is the newest.
        for e in &self.entries {
            if let Some(o) = e.owner {
                ring.assign(o, e.key_gen).map_err(KeysError::Crypt)?;
            }
        }
        Ok(ring)
    }

    /// No room for another generation.
    pub fn is_full(&self) -> bool {
        self.entries.len() >= MAX_ENTRIES
    }

    /// The generations in the table, oldest first.
    pub fn key_gens(&self) -> Vec<u32> {
        self.entries.iter().map(|e| e.key_gen).collect()
    }

    /// A copy of the key with generation `key_gen`.
    pub(crate) fn key(&self, key_gen: u32) -> Option<BlockKey> {
        self.entries
            .iter()
            .find(|e| e.key_gen == key_gen)
            .map(|e| BlockKey::from_bytes(*e.key.bytes()))
    }

    /// The sequence number of the area this came from, or of its last write.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Encodes the area as copy `copy` with sequence number `seq`.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "constant positions, and the table has at most MAX_ENTRIES entries"
    )]
    fn encode(&self, seq: u64, copy: u8, table_nonce: &[u8; 12]) -> Vec<u8> {
        let mut b = vec![0u8; AREA_LEN];
        b[..8].copy_from_slice(&KEYS_MAGIC);
        b[OFF_VERSION..OFF_VERSION + 2].copy_from_slice(&KEYS_VERSION.to_le_bytes());
        b[OFF_COPY] = copy;
        b[OFF_UUID..OFF_UUID + 16].copy_from_slice(&self.pool_uuid);
        let header = Header {
            seq,
            entries: self.entries.len() as u32,
            next_gen: self.next_gen,
            table_nonce: *table_nonce,
        };
        b[OFF_SEQ..OFF_SEQ + 8].copy_from_slice(&seq.to_le_bytes());
        b[OFF_ENTRIES..OFF_ENTRIES + 4].copy_from_slice(&header.entries.to_le_bytes());
        b[OFF_NEXT_GEN..OFF_NEXT_GEN + 4].copy_from_slice(&self.next_gen.to_le_bytes());
        b[OFF_TABLE_NONCE..OFF_TABLE_NONCE + 12].copy_from_slice(table_nonce);
        for (i, s) in self.slots.iter().enumerate() {
            s.encode(&mut b[SLOT_OFF + i * SLOT_LEN..SLOT_OFF + (i + 1) * SLOT_LEN]);
        }
        let n = self.entries.len();
        {
            let body = &mut b[TABLE_OFF..TABLE_OFF + n * ENTRY_LEN];
            for (e, out) in self.entries.iter().zip(body.as_chunks_mut::<ENTRY_LEN>().0) {
                out[0..4].copy_from_slice(&e.key_gen.to_le_bytes());
                let flags = if e.owner.is_none() { E_FLAGS_POOL } else { 0 };
                out[4..8].copy_from_slice(&flags.to_le_bytes());
                out[8..16].copy_from_slice(&e.owner.unwrap_or(0).to_le_bytes());
                out[16..48].copy_from_slice(e.key.bytes());
            }
            let tag = table_key(&self.master, &self.pool_uuid)
                .encrypt_inout_detached(
                    &(*table_nonce).into(),
                    &header.table_aad(&self.pool_uuid),
                    body.into(),
                )
                .expect("the table is far below the AEAD length limit");
            b[TABLE_OFF + n * ENTRY_LEN..][..TAG_LEN].copy_from_slice(&tag);
        }
        let sum = sha384(&b[..CKSUM_OFF]);
        b[CKSUM_OFF..].copy_from_slice(&sum);
        b
    }
}

/// Whether either copy of the key area starts with [`KEYS_MAGIC`], i.e. the pool has key slots.
pub fn area_present<D: BlockDevice>(dev: &mut D, g: &Geometry) -> Result<bool, KeysError> {
    let mut b = [0u8; BLOCK_SIZE];
    for r in [g.keyslots_a, g.keyslots_b] {
        dev.read(r.start, &mut b)?;
        if b[..8] == KEYS_MAGIC {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reads both copies and returns the valid one with the highest sequence number (copy A on a
/// tie). [`KeysError::NoKeyArea`] if neither copy starts with the magic; otherwise, if neither
/// is valid, the error copy A gave (or copy B's if A has no magic).
pub fn read_area<D: BlockDevice>(
    dev: &mut D,
    g: &Geometry,
    pool_uuid: &Uuid,
) -> Result<KeyArea, KeysError> {
    let mut best: Option<KeyArea> = None;
    let mut first_err = None;
    let mut any_magic = false;
    for (copy, r) in [(0u8, g.keyslots_a), (1u8, g.keyslots_b)] {
        let mut b = vec![0u8; AREA_LEN];
        if let Err(e) = dev.read(r.start, &mut b) {
            first_err.get_or_insert(KeysError::Io(e));
            continue;
        }
        any_magic |= b[..8] == KEYS_MAGIC;
        match KeyArea::decode(&b, copy, pool_uuid) {
            Ok(a) if best.as_ref().is_none_or(|x| a.seq() > x.seq()) => best = Some(a),
            Ok(_) => {}
            Err(e) if b[..8] == KEYS_MAGIC => {
                first_err.get_or_insert(e);
            }
            Err(_) => {}
        }
    }
    match (best, any_magic) {
        (Some(a), _) => Ok(a),
        (None, false) => Err(first_err
            .filter(|e| matches!(e, KeysError::Io(_)))
            .unwrap_or(KeysError::NoKeyArea)),
        (None, true) => Err(first_err.unwrap_or(KeysError::Corrupt { field: "magic" })),
    }
}

/// Writes `ks` to both copies with the next sequence number: copy A, flush, copy B, flush. An
/// interruption leaves one complete copy (the old or the new). On success `ks.seq()` is the new
/// sequence number.
pub fn write_area<D: BlockDevice>(
    dev: &mut D,
    g: &Geometry,
    ks: &mut Keystore,
    entropy: &mut dyn Entropy,
) -> Result<(), KeysError> {
    let seq = ks.seq.checked_add(1).ok_or(KeysError::TableFull)?;
    let nonce: [u8; 12] = random(entropy)?;
    for (copy, r) in [(0u8, g.keyslots_a), (1u8, g.keyslots_b)] {
        let mut b = ks.encode(seq, copy, &nonce);
        let w = dev.write(r.start, &b).and_then(|_| dev.flush());
        b.as_mut_slice().zeroize();
        w?;
    }
    ks.seq = seq;
    Ok(())
}
