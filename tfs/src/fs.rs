// SPDX-License-Identifier: MIT OR Apache-2.0
//! Filer och kataloger ovanpå B-trädet (steg 7b och 7c).
//!
//! Varje fil är ett **objekt** med ett nummer. Allt som hör till objektet ligger intill varandra i
//! trädet ([`Key`]: objekt, sort, position):
//!
//! | Nyckel | Värde |
//! |---|---|
//! | `(0, 0, 0)` | Filsystemets huvudpost: version och nästa lediga objektnummer |
//! | `(obj, 1, 0)` | Inod: typ, storlek, länkar, tider, styckstorlek |
//! | `(obj, 2, pos)` | Filens innehåll från byte `pos`, ett **stycke** (chunk); a symbolic link's target |
//! | `(dir, 3, hash)` | Katalogposter vars namn har hashen `hash` |
//! | `(dir, 4, 0)` | Katalogens förälder (roten är sin egen) |
//!
//! Filens innehåll delas i stycken om `2^chunk_log2` byte (4 KiB till 128 KiB, standard
//! 128 KiB). Ett stycke lagras utan avslutande nollor; ett stycke som bara är nollor lagras inte
//! alls (glesa filer). Små stycken (högst [`MAX_VALUE`] byte) ligger direkt i lövet, större i egna
//! datablock. Styckstorleken är en avvägning, som `recordsize` i ZFS: stora stycken ger lite
//! metadata och bra sekventiell skrivning, men en liten skrivning mitt i ett stort stycke skriver
//! om hela stycket. Filer med många små slumpade skrivningar (databaser) bör få små stycken.
//!
//! **Kataloger:** en post per namn, i en hink med nyckeln `(dir, 3, hash(namn))`. The hash is
//! the first 8 bytes of SHA-384 over the volume's secret salt followed by the name, so nobody
//! without the salt can search for colliding names; buckets with more than one entry hardly ever
//! occur, but the format handles them (as many as fit in a leaf value). Names are compared byte
//! for byte (name policy 0, like Linux), and the policy is a property of the volume.
//!
//! **Volumes (step 8b):** the pool's tree holds the volume table (`(0, 0, 0)` pool super entry,
//! `(vol, 1, 0)` record, `(vol, 2, 0)` subtree), and each volume's file system lies in its
//! subtree with the keys above. Every operation names its volume ([`VolId`]).
//!
//! **Snapshots (step 8c):** a snapshot is a read-only clone of a volume's subtree as committed
//! (`(vol, 3, sid)` record, `(vol, 4, sid)` subtree; `sid` is the txg that made it). It shares
//! every block with the volume until the volume changes; a change frees a replaced block only
//! if it is newer than the volume's latest snapshot. Removing a snapshot frees what only it
//! held; a rollback returns the volume to its latest snapshot.
//!
//! Inga tider hämtas från någon klocka: anroparen sätter tiden med [`Fs::set_time`], så att
//! biblioteket fungerar likadant i kärnan, på Linux och i tester.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::crypto::Entropy;
use crate::dev::BlockDevice;
use crate::format::{BLOCK_SIZE, INCOMPAT_FILE_ATTRS, Uuid, sha384};
use crate::keys::{Keystore, Secret, UnlockLimits};
use crate::space::AllocError;
use crate::tree::{
    Key, MAX_DATA, MAX_VALUE, PendingWrites, Subtree, Tree, TreeError, TreeOpenReport,
};
use alloc::boxed::Box;

/// Objektnummer för filsystemets egen metadata.
pub const META_OBJ: u64 = 0;
/// Rotkatalogens objektnummer (skapas med filsystemet).
pub const ROOT_OBJ: u64 = 1;
/// Första objektnummer för nya objekt.
pub const FIRST_OBJ: u64 = 2;

/// Sort: filsystemets huvudpost (bara i objekt 0).
pub const KIND_META: u8 = 0;
/// Sort: inod.
pub const KIND_INODE: u8 = 1;
/// Sort: filinnehåll (stycken).
pub const KIND_DATA: u8 = 2;
/// Sort: katalogposter (en hink per namnhash).
pub const KIND_DIRENT: u8 = 3;
/// Sort: katalogens förälder.
pub const KIND_PARENT: u8 = 4;
/// Längsta namn i byte.
pub const MAX_NAME: usize = 255;
/// Namnpolicy 0: namn jämförs byte för byte (som Linux).
pub const NAME_POLICY_BYTES: u8 = 0;

/// Minsta styckstorlek (log2): ett block.
pub const MIN_CHUNK_LOG2: u8 = 12;
/// Största styckstorlek (log2): [`MAX_DATA`].
pub const MAX_CHUNK_LOG2: u8 = 17;
/// Standard för nya filer: 128 KiB.
pub const DEFAULT_CHUNK_LOG2: u8 = 17;
/// Största filstorlek: 2^62 byte. Gränsen gör att `pos + len` aldrig slår runt.
pub const MAX_FILE_SIZE: u64 = 1 << 62;
/// Longest target of a symbolic link in bytes, as on Linux (`PATH_MAX` without the final NUL).
pub const MAX_LINK_TARGET: usize = 4095;
/// The permission bits an inode can hold: `rwx` for three groups, set-user-ID, set-group-ID and
/// sticky, as on Linux.
pub const PERMISSION_BITS: u16 = 0o7777;

const META_MAGIC: [u8; 8] = *b"TFS-FSYS";
const META_VERSION: u16 = 1;
const META_SIZE: usize = 32;
const INODE_VERSION: u8 = 1;
/// Inode flag: the inode has permission bits.
const INODE_FLAG_PERMISSIONS: u8 = 1;
/// Storlek på en kodad inod.
pub const INODE_SIZE: usize = 64;

const _: () = assert!(1 << MAX_CHUNK_LOG2 == MAX_DATA);

/// Fel från filsystemet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    /// Fel från trädet (och därunder poolen, allokatorn och enheten).
    Tree(TreeError),
    /// Objektet finns inte.
    NotFound {
        /// Objektnummer.
        obj: u64,
    },
    /// Objektet har fel typ för operationen (t.ex. skrivning till en katalog).
    WrongType {
        /// Objektnummer.
        obj: u64,
    },
    /// Inoden bryter mot formatet.
    InvalidInode {
        /// Objektnummer.
        obj: u64,
    },
    /// Ett stycke bryter mot formatet (längre än styckstorleken).
    InvalidChunk {
        /// Objektnummer.
        obj: u64,
        /// Styckets position.
        pos: u64,
    },
    /// Huvudposten saknas eller bryter mot formatet.
    InvalidMeta,
    /// Styckstorleken ligger utanför 4 KiB–128 KiB.
    InvalidChunkSize,
    /// Position och längd går över [`MAX_FILE_SIZE`].
    FileTooLarge,
    /// Objektnumren är slut (efter 2^64 skapade objekt).
    NoObjectNumbers,
    /// Namnet finns redan i katalogen.
    Exists,
    /// Objektet är inte en katalog.
    NotADirectory {
        /// Objektnummer.
        obj: u64,
    },
    /// Objektet är en katalog (och operationen gäller filer).
    IsADirectory {
        /// Objektnummer.
        obj: u64,
    },
    /// Katalogen är inte tom.
    NotEmpty {
        /// Objektnummer.
        obj: u64,
    },
    /// Ogiltigt namn: tomt, längre än [`MAX_NAME`], `.`, `..`, eller med `/` eller NUL.
    InvalidName,
    /// En katalog kan inte flyttas in i sig själv eller sitt eget delträd.
    InvalidRename,
    /// Namnet finns inte.
    NoSuchName,
    /// Hinken för namnets hash är full (flera namn med samma 64-bitars hash).
    BucketFull,
    /// The target of a symbolic link is empty, longer than [`MAX_LINK_TARGET`] or has a NUL.
    InvalidLinkTarget,
    /// Permissions outside [`PERMISSION_BITS`].
    InvalidPermissions,
    /// Filen har redan 2^32 − 1 namn.
    TooManyLinks,
    /// Objektet har fortfarande namn och kan inte tas bort direkt.
    StillLinked {
        /// Objektnummer.
        obj: u64,
    },
    /// En katalogpost bryter mot formatet (t.ex. fel hash, fel typ eller ogiltigt namn).
    InvalidDirent {
        /// Katalogens objektnummer.
        dir: u64,
    },
    /// No volume with that number.
    NoSuchVolume,
    /// A volume with that name already exists.
    VolumeExists,
    /// No such snapshot (or snapshot handle), or the volume has none.
    NoSuchSnapshot,
    /// The volume already has a snapshot with that name.
    SnapshotExists,
    /// A change through a snapshot handle: snapshots are read only.
    ReadOnly,
    /// The volume (with its snapshots) would hold more than its quota. Removing files or
    /// snapshots is still allowed.
    QuotaExceeded {
        /// The volume.
        vol: VolId,
    },
    /// The pool has no room for the change: what is left is the pool's reserve (kept so that
    /// files and snapshots can always be removed) or other volumes' reservations.
    PoolFull,
    /// A reservation larger than the quota.
    InvalidLimits,
    /// A change or a commit failed after it had changed part of the pending transaction (for
    /// example on a read error or a full pool), so the transaction is aborted: commits and
    /// changes fail until [`Fs::discard`] (or a mount) drops it (TFS-014).
    Aborted,
    /// [`VolumeOptions::system`] with [`VolumeOptions::encryption_off`]: the system volume is
    /// always encrypted (John, 2026-12-11).
    SystemVolumeUnencrypted,
    /// [`VolumeOptions::encryption_off`] in a pool that is not encrypted.
    PoolNotEncrypted,
    /// A volume's record or super entry violates the format, or its subtree is missing.
    InvalidVolume {
        /// The volume.
        vol: VolId,
    },
}

impl From<TreeError> for FsError {
    fn from(e: TreeError) -> Self {
        Self::Tree(e)
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[cfg(feature = "std")]
impl std::error::Error for FsError {}

/// Objekttyp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjKind {
    /// Vanlig fil.
    File = 1,
    /// Katalog (steg 7c).
    Dir = 2,
    /// A symbolic link: its content is its target, any bytes but NUL. TFS stores the target and
    /// never follows it.
    Symlink = 3,
}

impl ObjKind {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::File),
            2 => Some(Self::Dir),
            3 => Some(Self::Symlink),
            _ => None,
        }
    }
}

/// En inod (TFS_FORMAT.md "Filer").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inode {
    /// Typ.
    pub kind: ObjKind,
    /// Styckstorlek, log2.
    pub chunk_log2: u8,
    /// Antal kataloglänkar (steg 7c). 0 för en fil som ännu inte har något namn.
    pub nlink: u32,
    /// Storlek i byte.
    pub size: u64,
    /// Senaste ändring av innehållet (ns, anroparens klocka).
    pub mtime_ns: u64,
    /// Senaste ändring av inoden (ns).
    pub ctime_ns: u64,
    /// När objektet skapades (ns).
    pub btime_ns: u64,
    /// Linux permission bits ([`PERMISSION_BITS`]), `None` until somebody sets them. TFS only
    /// stores them: what a program may reach is decided by its capabilities. Never on a
    /// symbolic link.
    pub permissions: Option<u16>,
}

impl Inode {
    /// Kodar inoden.
    pub fn encode(&self) -> [u8; INODE_SIZE] {
        let mut b = [0u8; INODE_SIZE];
        b[0] = INODE_VERSION;
        b[1] = self.kind as u8;
        b[2] = self.chunk_log2;
        b[4..8].copy_from_slice(&self.nlink.to_le_bytes());
        b[8..16].copy_from_slice(&self.size.to_le_bytes());
        b[16..24].copy_from_slice(&self.mtime_ns.to_le_bytes());
        b[24..32].copy_from_slice(&self.ctime_ns.to_le_bytes());
        b[32..40].copy_from_slice(&self.btime_ns.to_le_bytes());
        if let Some(p) = self.permissions {
            b[3] = INODE_FLAG_PERMISSIONS;
            b[40..42].copy_from_slice(&p.to_le_bytes());
        }
        b
    }

    /// Avkodar och validerar en inod. `None` om den bryter mot formatet.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "constant positions inside a buffer whose length was checked"
    )]
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != INODE_SIZE || b[0] != INODE_VERSION {
            return None;
        }
        if b[42..].iter().any(|&x| x != 0) {
            return None;
        }
        let kind = ObjKind::from_byte(b[1])?;
        let bits = u16::from_le_bytes([b[40], b[41]]);
        let permissions = match b[3] {
            0 if bits == 0 => None,
            INODE_FLAG_PERMISSIONS if bits & !PERMISSION_BITS == 0 && kind != ObjKind::Symlink => {
                Some(bits)
            }
            _ => return None,
        };
        let chunk_log2 = b[2];
        if !(MIN_CHUNK_LOG2..=MAX_CHUNK_LOG2).contains(&chunk_log2) {
            return None;
        }
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 byte"));
        let size = u64_at(8);
        if size > MAX_FILE_SIZE
            || (kind == ObjKind::Symlink && !(1..=MAX_LINK_TARGET as u64).contains(&size))
        {
            return None;
        }
        Some(Self {
            kind,
            chunk_log2,
            nlink: u32::from_le_bytes(b[4..8].try_into().expect("4 byte")),
            size,
            mtime_ns: u64_at(16),
            ctime_ns: u64_at(24),
            btime_ns: u64_at(32),
            permissions,
        })
    }

    fn chunk(&self) -> u64 {
        1 << self.chunk_log2
    }
}

fn inode_key(obj: u64) -> Key {
    Key::new(obj, KIND_INODE, 0)
}

fn chunk_key(obj: u64, pos: u64) -> Key {
    Key::new(obj, KIND_DATA, pos)
}

fn dirent_key(dir: u64, hash: u64) -> Key {
    Key::new(dir, KIND_DIRENT, hash)
}

fn parent_key(dir: u64) -> Key {
    Key::new(dir, KIND_PARENT, 0)
}

/// Size of a volume's secret name-hash salt.
pub const SALT_SIZE: usize = 32;

/// A name's hash in a volume: the first 8 bytes (LE) of SHA-384 over the volume's secret salt
/// followed by the name. Without the salt, nobody can search for names that collide in a
/// shared directory (which would block a name with `BucketFull`).
#[expect(
    clippy::arithmetic_side_effects,
    reason = "a name has at most 255 bytes"
)]
pub fn name_hash(salt: &[u8; SALT_SIZE], name: &[u8]) -> u64 {
    let mut buf = Vec::with_capacity(SALT_SIZE + name.len());
    buf.extend_from_slice(salt);
    buf.extend_from_slice(name);
    let h = sha384(&buf);
    u64::from_le_bytes(h[0..8].try_into().expect("8 byte"))
}

/// Namnregler (namnpolicy 0): 1–255 byte, inte `.` eller `..`, varken `/` eller NUL.
pub fn check_name(name: &[u8]) -> Result<(), FsError> {
    if name.is_empty()
        || name.len() > MAX_NAME
        || name == b"."
        || name == b".."
        || name.iter().any(|&c| c == b'/' || c == 0)
    {
        return Err(FsError::InvalidName);
    }
    Ok(())
}

/// En katalogpost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Namnet.
    pub name: Vec<u8>,
    /// Objektet namnet pekar på.
    pub obj: u64,
    /// Objektets typ.
    pub kind: ObjKind,
}

/// Kodar en hink: posterna sorterade efter namn, var och en `name_len` (1), namn, `obj` (8, LE),
/// `type` (1).
fn encode_bucket(entries: &[DirEntry]) -> Vec<u8> {
    let mut b = Vec::new();
    for e in entries {
        b.push(e.name.len() as u8);
        b.extend_from_slice(&e.name);
        b.extend_from_slice(&e.obj.to_le_bytes());
        b.push(e.kind as u8);
    }
    b
}

/// Avkodar och validerar en hink med nyckeln `hash`. `None` om den bryter mot formatet.
fn decode_bucket(b: &[u8], hash: u64, salt: &[u8; SALT_SIZE]) -> Option<Vec<DirEntry>> {
    decode_bucket_with(b, hash, &|n| name_hash(salt, n))
}

/// Som [`decode_bucket`] med en valfri hashfunktion (enhetstesterna använder en konstant hash
/// för att pröva hinkar med flera poster, som riktiga namn i praktiken aldrig ger).
#[expect(
    clippy::arithmetic_side_effects,
    reason = "i is inside the bucket, and a name has at most 255 bytes"
)]
fn decode_bucket_with(b: &[u8], hash: u64, hasher: &dyn Fn(&[u8]) -> u64) -> Option<Vec<DirEntry>> {
    let mut out: Vec<DirEntry> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let n = b[i] as usize;
        let name = b.get(i + 1..i + 1 + n)?;
        let rest = b.get(i + 1 + n..i + 1 + n + 9)?;
        check_name(name).ok()?;
        if hasher(name) != hash || out.last().is_some_and(|p| p.name.as_slice() >= name) {
            return None;
        }
        let obj = u64::from_le_bytes(rest[0..8].try_into().ok()?);
        let kind = ObjKind::from_byte(rest[8])?;
        if obj < FIRST_OBJ {
            return None;
        }
        out.push(DirEntry {
            name: name.to_vec(),
            obj,
            kind,
        });
        i += 1 + n + 9;
    }
    (!out.is_empty()).then_some(out)
}

const META_KEY: Key = Key::new(META_OBJ, KIND_META, 0);

fn encode_meta(next_obj: u64) -> [u8; META_SIZE] {
    let mut b = [0u8; META_SIZE];
    b[0..8].copy_from_slice(&META_MAGIC);
    b[8..10].copy_from_slice(&META_VERSION.to_le_bytes());
    b[16..24].copy_from_slice(&next_obj.to_le_bytes());
    b
}

fn decode_meta(b: &[u8]) -> Option<u64> {
    if b.len() != META_SIZE
        || b[0..8] != META_MAGIC
        || b[8..10] != META_VERSION.to_le_bytes()
        || b[10..16].iter().any(|&x| x != 0)
        || b[24..].iter().any(|&x| x != 0)
    {
        return None;
    }
    let next = u64::from_le_bytes(b[16..24].try_into().ok()?);
    (next >= FIRST_OBJ).then_some(next)
}

/// A volume's number in the pool, from 1. Numbers are never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VolId(pub u64);

/// A volume as listed by [`Fs::volumes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    /// The volume's number.
    pub id: VolId,
    /// The volume's name (same rules as file names).
    pub name: Vec<u8>,
    /// The volume's UUID.
    pub uuid: Uuid,
    /// Name policy (only [`NAME_POLICY_BYTES`] exists).
    pub name_policy: u8,
    /// The system volume (never unencrypted).
    pub system: bool,
    /// Written unencrypted in an encrypted pool (format v0.12-v0.14).
    pub encryption_off: bool,
}

/// Choices made when a volume is created; they cannot change later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VolumeOptions {
    /// The system volume: it can never have encryption off.
    pub system: bool,
    /// Write the volume unencrypted in an encrypted pool (cache, scratch). No confidentiality
    /// for its names and contents; integrity stays (TFS.md "Encryption off per volume").
    pub encryption_off: bool,
}

/// Volume record flag: the system volume.
const VOL_FLAG_SYSTEM: u8 = 1;
/// Volume record flag: encryption off.
const VOL_FLAG_PLAIN: u8 = 2;

const POOL_META_KEY: Key = Key::new(0, 0, 0);
const POOL_META_MAGIC: [u8; 8] = *b"TFS-VOLS";
const POOL_META_VERSION: u16 = 1;
const POOL_META_SIZE: usize = 32;
/// Kind in the pool's tree: a volume's space entry `(vol, 0, 0)`.
pub const KIND_VOL_SPACE: u8 = 0;
const VOL_SPACE_VERSION: u8 = 1;
const VOL_SPACE_SIZE: usize = 32;
/// Kind in the pool's tree: a volume's record `(vol, 1, 0)`.
pub const KIND_VOL_RECORD: u8 = 1;
/// Kind in the pool's tree: a volume's subtree `(vol, 2, 0)`.
pub const KIND_VOL_ROOT: u8 = 2;
const VOL_RECORD_VERSION: u8 = 1;
const VOL_RECORD_HDR: usize = 64;
/// Kind in the pool's tree: a snapshot's record `(vol, 3, sid)`.
pub const KIND_SNAP_RECORD: u8 = 3;
/// Kind in the pool's tree: a snapshot's subtree `(vol, 4, sid)`.
pub const KIND_SNAP_ROOT: u8 = 4;
const SNAP_RECORD_VERSION: u8 = 1;
const SNAP_RECORD_HDR: usize = 32;
/// Smallest pool reserve in blocks (see [`Fs::pool_reserve`]).
pub const POOL_RESERVE_MIN: u64 = 64;
/// Handles from [`Fs::open_snapshot`] are numbered from here; volume numbers stay below.
pub const SNAPSHOT_HANDLE_BASE: u64 = 1 << 63;

fn encode_pool_meta(next_vol: u64) -> [u8; POOL_META_SIZE] {
    let mut b = [0u8; POOL_META_SIZE];
    b[0..8].copy_from_slice(&POOL_META_MAGIC);
    b[8..10].copy_from_slice(&POOL_META_VERSION.to_le_bytes());
    b[16..24].copy_from_slice(&next_vol.to_le_bytes());
    b
}

fn decode_pool_meta(b: &[u8]) -> Option<u64> {
    if b.len() != POOL_META_SIZE
        || b[0..8] != POOL_META_MAGIC
        || b[8..10] != POOL_META_VERSION.to_le_bytes()
        || b[10..16].iter().any(|&x| x != 0)
        || b[24..].iter().any(|&x| x != 0)
    {
        return None;
    }
    let next = u64::from_le_bytes(b[16..24].try_into().ok()?);
    (next >= 1).then_some(next)
}

fn vol_record_key(v: VolId) -> Key {
    Key::new(v.0, KIND_VOL_RECORD, 0)
}

/// Leaves a change that adds a name may touch (see `Fs::admit`): the directory entry, the
/// object's inode and the directory's inode.
const NAME_LEAVES: u64 = 3;

fn vol_root_key(v: VolId) -> Key {
    Key::new(v.0, KIND_VOL_ROOT, 0)
}

fn vol_space_key(v: VolId) -> Key {
    Key::new(v.0, KIND_VOL_SPACE, 0)
}

/// A volume's space: blocks on disk held by it and its snapshots, its quota and its
/// reservation (both in blocks, 0 = none).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VolumeSpace {
    /// Blocks on disk (node copies included) that the volume and its snapshots hold, as of
    /// the next commit.
    pub used: u64,
    /// Most blocks the volume and its snapshots may hold (0 = no limit).
    pub quota: u64,
    /// Blocks set aside for the volume that no other volume may take (0 = none).
    pub reservation: u64,
}

fn encode_vol_space(sp: &VolumeSpace) -> [u8; VOL_SPACE_SIZE] {
    let mut b = [0u8; VOL_SPACE_SIZE];
    b[0] = VOL_SPACE_VERSION;
    b[8..16].copy_from_slice(&sp.used.to_le_bytes());
    b[16..24].copy_from_slice(&sp.quota.to_le_bytes());
    b[24..32].copy_from_slice(&sp.reservation.to_le_bytes());
    b
}

#[expect(
    clippy::arithmetic_side_effects,
    reason = "constant positions inside a buffer whose length was checked"
)]
fn decode_vol_space(b: &[u8]) -> Option<VolumeSpace> {
    if b.len() != VOL_SPACE_SIZE || b[0] != VOL_SPACE_VERSION || b[1..8].iter().any(|&x| x != 0) {
        return None;
    }
    let f = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
    Some(VolumeSpace {
        used: f(8),
        quota: f(16),
        reservation: f(24),
    })
}

fn snap_record_key(v: VolId, sid: u64) -> Key {
    Key::new(v.0, KIND_SNAP_RECORD, sid)
}

fn snap_root_key(v: VolId, sid: u64) -> Key {
    Key::new(v.0, KIND_SNAP_ROOT, sid)
}

/// A snapshot's record: version, name length, creation time, name.
fn encode_snap_record(name: &[u8], created_ns: u64) -> Vec<u8> {
    let mut b = vec![0u8; SNAP_RECORD_HDR];
    b[0] = SNAP_RECORD_VERSION;
    b[1] = name.len() as u8;
    b[8..16].copy_from_slice(&created_ns.to_le_bytes());
    b.extend_from_slice(name);
    b
}

/// Decodes and validates a snapshot record: (name, creation time).
fn decode_snap_record(b: &[u8]) -> Option<(Vec<u8>, u64)> {
    if b.len() < SNAP_RECORD_HDR
        || b[0] != SNAP_RECORD_VERSION
        || b[2..8].iter().any(|&x| x != 0)
        || b[16..32].iter().any(|&x| x != 0)
        || b.len() != SNAP_RECORD_HDR + b[1] as usize
    {
        return None;
    }
    let name = &b[SNAP_RECORD_HDR..];
    check_name(name).ok()?;
    Some((name.to_vec(), u64::from_le_bytes(b[8..16].try_into().ok()?)))
}

/// A snapshot as listed by [`Fs::snapshots`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo {
    /// The snapshot's number: the txg that made it.
    pub id: u64,
    /// The snapshot's name (same rules as file names, unique within the volume).
    pub name: Vec<u8>,
    /// Time ([`Fs::set_time`]) when it was made.
    pub created_ns: u64,
}

/// A volume's record: version, name policy, name length, UUID, salt, name.
fn encode_vol_record(
    name: &[u8],
    uuid: &Uuid,
    salt: &[u8; SALT_SIZE],
    policy: u8,
    flags: u8,
) -> Vec<u8> {
    let mut b = vec![0u8; VOL_RECORD_HDR];
    b[0] = VOL_RECORD_VERSION;
    b[1] = policy;
    b[2] = name.len() as u8;
    b[3] = flags;
    b[8..24].copy_from_slice(uuid);
    b[24..56].copy_from_slice(salt);
    b.extend_from_slice(name);
    b
}

/// A decoded volume record.
struct VolRecord {
    name: Vec<u8>,
    uuid: Uuid,
    salt: [u8; SALT_SIZE],
    policy: u8,
    flags: u8,
}

/// Decodes and validates a volume record. The system volume never has encryption off.
fn decode_vol_record(b: &[u8]) -> Option<VolRecord> {
    if b.len() < VOL_RECORD_HDR
        || b[0] != VOL_RECORD_VERSION
        || b[1] != NAME_POLICY_BYTES
        || b[3] & !(VOL_FLAG_SYSTEM | VOL_FLAG_PLAIN) != 0
        || b[3] == VOL_FLAG_SYSTEM | VOL_FLAG_PLAIN
        || b[4..8].iter().any(|&x| x != 0)
        || b[56..64].iter().any(|&x| x != 0)
        || b.len() != VOL_RECORD_HDR + b[2] as usize
    {
        return None;
    }
    let name = &b[VOL_RECORD_HDR..];
    check_name(name).ok()?;
    Some(VolRecord {
        name: name.to_vec(),
        uuid: b[8..24].try_into().ok()?,
        salt: b[24..56].try_into().ok()?,
        policy: b[1],
        flags: b[3],
    })
}

/// What an open volume needs in memory.
#[derive(Debug)]
struct VolState {
    /// Key of the volume's subtree in the pool's tree.
    root: Key,
    next_obj: u64,
    meta_dirty: bool,
    salt: [u8; SALT_SIZE],
    /// The volume, and for a snapshot handle the snapshot (read only).
    vol: VolId,
    snap: Option<u64>,
}

/// A pool with volumes, each a file system in its own subtree. Owns the tree.
///
/// Every file and directory operation names its volume; a volume's objects, names and
/// object numbers are separate from every other volume's.
#[derive(Debug)]
pub struct Fs<D> {
    tree: Tree<D>,
    next_vol: u64,
    vols: BTreeMap<VolId, VolState>,
    now_ns: u64,
    next_handle: u64,
    /// See [`FsError::Aborted`].
    aborted: bool,
    /// See [`Self::note_changes`].
    noted: Option<(VolId, Vec<u64>)>,
}

impl<D: BlockDevice> Fs<D> {
    /// From now on the objects of `vol` whose inode changes are noted: files and folders that are written, renamed, given
    /// other attributes, made or removed, and folders where a name comes or goes. Also those of a change that fails or is
    /// discarded, but not what [`Self::rollback`] does. Whoever asks for this has to take them with [`Self::take_noted`].
    pub fn note_changes(&mut self, vol: VolId) {
        if self.noted.as_ref().is_none_or(|(noted, _)| *noted != vol) {
            self.noted = Some((vol, Vec::new()));
        }
    }

    /// What was noted since the last time, in order, some more than once.
    pub fn take_noted(&mut self) -> Vec<u64> {
        let noted = self.noted.as_mut();
        noted
            .map(|(_, noted)| core::mem::take(noted))
            .unwrap_or_default()
    }

    /// Creates a pool with no volumes and commits it.
    pub fn create(dev: D, pool_uuid: Uuid, device_uuid: Uuid, trim: bool) -> Result<Self, FsError> {
        Self::init(Tree::create(dev, pool_uuid, device_uuid, trim)?)
    }

    /// Creates an encrypted pool with key slots (see [`Tree::create_sealed`]) and no volumes,
    /// and commits it. Each volume gets its own key generation when it is created.
    pub fn create_sealed(
        dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        trim: bool,
        keystore: Keystore,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<Self, FsError> {
        let tree = Tree::create_sealed(dev, pool_uuid, device_uuid, trim, keystore, entropy)?;
        Self::init(tree)
    }

    fn init(mut tree: Tree<D>) -> Result<Self, FsError> {
        tree.insert(POOL_META_KEY, &encode_pool_meta(1))?;
        tree.commit()?;
        Ok(Self {
            tree,
            next_vol: 1,
            vols: BTreeMap::new(),
            now_ns: 0,
            next_handle: SNAPSHOT_HANDLE_BASE,
            aborted: false,
            noted: None,
        })
    }

    /// Mounts a pool (see [`Tree::open`]). Volumes are read when first used.
    pub fn open(dev: D, trim: bool) -> Result<(Self, TreeOpenReport), FsError> {
        let (tree, report) = Tree::open(dev, trim)?;
        Self::mount(tree, report)
    }

    /// Mounts an encrypted pool with `secret` (see [`Tree::open_sealed`]).
    pub fn open_sealed(
        dev: D,
        trim: bool,
        secret: Secret<'_>,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), FsError> {
        Self::open_sealed_with_limits(dev, trim, secret, UnlockLimits::default(), entropy)
    }

    /// Like [`open_sealed`](Self::open_sealed), with a caller-supplied password unlock budget.
    pub fn open_sealed_with_limits(
        dev: D,
        trim: bool,
        secret: Secret<'_>,
        limits: UnlockLimits,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), FsError> {
        let (tree, report) = Tree::open_sealed_with_limits(dev, trim, secret, limits, entropy)?;
        Self::mount(tree, report)
    }

    /// Like [`open_sealed_with_limits`](Self::open_sealed_with_limits), but a key area error
    /// such as a wrong secret gives the device back for another attempt (see
    /// [`Tree::try_unlock`]).
    #[allow(clippy::type_complexity)]
    pub fn try_unlock(
        dev: D,
        trim: bool,
        secret: Secret<'_>,
        limits: UnlockLimits,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), (FsError, Option<D>)> {
        let (tree, report) = Tree::try_unlock(dev, trim, secret, limits, entropy)
            .map_err(|(e, dev)| (FsError::Tree(e), dev))?;
        Self::mount(tree, report).map_err(|e| (e, None))
    }

    fn mount(mut tree: Tree<D>, report: TreeOpenReport) -> Result<(Self, TreeOpenReport), FsError> {
        let raw = tree.get(POOL_META_KEY)?.ok_or(FsError::InvalidMeta)?;
        let next_vol = decode_pool_meta(&raw).ok_or(FsError::InvalidMeta)?;
        if next_vol > SNAPSHOT_HANDLE_BASE {
            return Err(FsError::InvalidMeta);
        }
        let mut fs = Self {
            tree,
            next_vol,
            vols: BTreeMap::new(),
            now_ns: 0,
            next_handle: SNAPSHOT_HANDLE_BASE,
            aborted: false,
            noted: None,
        };
        fs.load_volumes()?;
        Ok((fs, report))
    }

    /// Per volume, what a mount derives from the committed tree: keep marks and plain owners.
    fn load_volumes(&mut self) -> Result<(), FsError> {
        let fs = self;
        // Which blocks each volume shares with its snapshots is not stored: it follows from
        // the snapshots that exist.
        let keys = fs
            .tree
            .range_keys(Key::new(1, 0, 0), Key::MAX, usize::MAX)?;
        let mut vols = Vec::new();
        for k in keys {
            if k.kind == KIND_VOL_ROOT {
                vols.push(VolId(k.obj));
            }
        }
        for v in vols {
            fs.update_keep(v)?;
            // A volume with encryption off keeps writing unencrypted; the others write with
            // their newest key generation, which the key table already assigned.
            if fs.tree.is_encrypted() {
                let raw = fs
                    .tree
                    .get(vol_record_key(v))?
                    .ok_or(FsError::InvalidVolume { vol: v })?;
                let r = decode_vol_record(&raw).ok_or(FsError::InvalidVolume { vol: v })?;
                if r.flags & VOL_FLAG_PLAIN != 0 {
                    fs.tree
                        .keys_mut()
                        .ok_or(FsError::InvalidMeta)?
                        .assign_plain(v.0);
                }
            }
        }
        Ok(())
    }

    /// Drops every change since the last commit and continues from it without a mount (see
    /// [`Tree::discard`]): after [`FsError::Aborted`], after a failed [`commit`](Self::commit)
    /// (for example `PoolFull` or a node write error), or to undo pending changes. Open
    /// snapshot handles stay valid. Error `Pool(Failed)` if a superblock write failed: mount
    /// again then.
    pub fn discard(&mut self) -> Result<(), FsError> {
        self.aborted = true;
        self.tree.discard()?;
        let raw = self.tree.get(POOL_META_KEY)?.ok_or(FsError::InvalidMeta)?;
        let next_vol = decode_pool_meta(&raw).ok_or(FsError::InvalidMeta)?;
        if next_vol > SNAPSHOT_HANDLE_BASE {
            return Err(FsError::InvalidMeta);
        }
        self.next_vol = next_vol;
        // Volumes are read again when first used; snapshot handles name committed snapshots,
        // which a discard never removes.
        self.vols.retain(|_, st| st.snap.is_some());
        self.load_volumes()?;
        self.aborted = false;
        Ok(())
    }

    /// Creates a volume with an empty file system (a root directory). `salt` is the volume's
    /// secret name-hash salt and must come from a cryptographically secure random source; it
    /// is stored in the volume's record. Durable with the next [`commit`](Self::commit).
    pub fn create_volume(
        &mut self,
        name: &[u8],
        uuid: Uuid,
        salt: [u8; SALT_SIZE],
    ) -> Result<VolId, FsError> {
        self.create_volume_with(name, uuid, salt, VolumeOptions::default())
    }

    /// Like [`create_volume`](Self::create_volume), with `opts`. In a pool with key slots an
    /// encrypted volume gets a new key generation of its own, staged until commit.
    /// Key-area edits require committing staged volumes first. A volume with encryption
    /// off writes unencrypted. The system volume is always encrypted.
    pub fn create_volume_with(
        &mut self,
        name: &[u8],
        uuid: Uuid,
        salt: [u8; SALT_SIZE],
        opts: VolumeOptions,
    ) -> Result<VolId, FsError> {
        if self.aborted {
            return Err(FsError::Aborted);
        }
        self.create_volume_inner(name, uuid, salt, opts)
    }

    fn create_volume_inner(
        &mut self,
        name: &[u8],
        uuid: Uuid,
        salt: [u8; SALT_SIZE],
        opts: VolumeOptions,
    ) -> Result<VolId, FsError> {
        check_name(name)?;
        if opts.system && opts.encryption_off {
            return Err(FsError::SystemVolumeUnencrypted);
        }
        if self.volume_by_name(name)?.is_some() {
            return Err(FsError::VolumeExists);
        }
        let id = VolId(self.next_vol);
        let next = self
            .next_vol
            .checked_add(1)
            .filter(|&n| n <= SNAPSHOT_HANDLE_BASE)
            .ok_or(FsError::NoObjectNumbers)?;
        let root = vol_root_key(id);
        let ino = Inode {
            kind: ObjKind::Dir,
            chunk_log2: DEFAULT_CHUNK_LOG2,
            nlink: 1,
            size: 0,
            mtime_ns: self.now_ns,
            ctime_ns: self.now_ns,
            btime_ns: self.now_ns,
            permissions: None,
        };
        let stage_key = !opts.encryption_off && self.tree.keystore().is_some();
        if opts.encryption_off && self.tree.keys_mut().is_none() {
            return Err(FsError::PoolNotEncrypted);
        }
        let record = vol_record_key(id);
        let space = vol_space_key(id);
        if self.tree.get(record)?.is_some() || self.tree.get(space)?.is_some() {
            return Err(FsError::InvalidVolume { vol: id });
        }
        // Keys of removed volumes, and of one that an interruption stopped (TFS-024), make room
        // for a new one. Whatever stops that, the table is then still full, and says so.
        if stage_key && self.tree.keystore().is_some_and(|ks| ks.is_full()) {
            let _ = self.tree.retire_key_gens();
        }
        // Load the paths before editing. Rollback then uses in-memory nodes
        // even if the operation failed because the device stopped responding.
        for key in [root, record, space, POOL_META_KEY] {
            self.tree.touch(key)?;
        }
        if stage_key || opts.encryption_off {
            self.tree.create_subtree_pending_key(root)?;
        } else {
            self.tree.create_subtree(root)?;
        }

        let mut flags = 0;
        if opts.system {
            flags |= VOL_FLAG_SYSTEM;
        }
        if opts.encryption_off {
            flags |= VOL_FLAG_PLAIN;
        }
        let mut inserted_record = false;
        let mut inserted_space = false;
        let mut changed_pool_meta = false;
        let result = (|| {
            #[cfg(test)]
            fault::check(0)?;
            let mut t = self.tree.sub(root);
            t.insert(META_KEY, &encode_meta(FIRST_OBJ))?;
            t.insert(inode_key(ROOT_OBJ), &ino.encode())?;
            t.insert(parent_key(ROOT_OBJ), &ROOT_OBJ.to_le_bytes())?;
            #[cfg(test)]
            fault::check(1)?;
            self.tree.insert(
                record,
                &encode_vol_record(name, &uuid, &salt, NAME_POLICY_BYTES, flags),
            )?;
            inserted_record = true;
            #[cfg(test)]
            fault::check(2)?;
            self.tree
                .insert(space, &encode_vol_space(&VolumeSpace::default()))?;
            inserted_space = true;
            #[cfg(test)]
            fault::check(3)?;
            self.tree.insert(POOL_META_KEY, &encode_pool_meta(next))?;
            changed_pool_meta = true;
            #[cfg(test)]
            fault::check(4)?;
            if stage_key {
                self.tree.stage_volume_key(id.0)?;
            }
            Ok::<(), TreeError>(())
        })();
        if let Err(err) = result {
            let rollback = (|| {
                if changed_pool_meta {
                    self.tree
                        .insert(POOL_META_KEY, &encode_pool_meta(self.next_vol))?;
                }
                if inserted_space {
                    self.tree.remove(space)?;
                }
                if inserted_record {
                    self.tree.remove(record)?;
                }
                self.tree.remove_subtree(root)
            })();
            if rollback.is_err() {
                self.aborted = true;
                self.tree.pool().mark_failed();
            }
            return Err(err.into());
        }
        if opts.encryption_off {
            self.tree
                .keys_mut()
                .expect("checked above")
                .assign_plain(id.0);
        }
        self.next_vol = next;
        self.vols.insert(
            id,
            VolState {
                root,
                next_obj: FIRST_OBJ,
                meta_dirty: false,
                salt,
                vol: id,
                snap: None,
            },
        );
        Ok(id)
    }

    /// Removes a volume, its snapshots and everything in them. Their blocks are freed at the
    /// next commit (see [`Tree::remove_subtrees`]). The number is never reused, and every
    /// snapshot handle of the volume is closed.
    pub fn remove_volume(&mut self, vol: VolId) -> Result<(), FsError> {
        self.atomic(|fs| fs.remove_volume_inner(vol))
    }

    fn remove_volume_inner(&mut self, vol: VolId) -> Result<(), FsError> {
        self.check_volume(vol)?;
        let sids = self.snapshot_ids(vol)?;
        let mut roots = vec![vol_root_key(vol)];
        roots.extend(sids.iter().map(|&s| snap_root_key(vol, s)));
        self.tree.remove_subtrees(&roots)?;
        for &s in &sids {
            self.tree.remove(snap_record_key(vol, s))?;
        }
        self.tree.remove(vol_record_key(vol))?;
        self.tree.remove(vol_space_key(vol))?;
        self.vols.retain(|_, st| st.vol != vol);
        Ok(())
    }

    /// Error `NoSuchVolume` unless `vol` is a volume (not a snapshot handle).
    fn check_volume(&mut self, vol: VolId) -> Result<(), FsError> {
        if vol.0 >= SNAPSHOT_HANDLE_BASE || self.tree.get(vol_record_key(vol))?.is_none() {
            return Err(FsError::NoSuchVolume);
        }
        Ok(())
    }

    /// The numbers of `vol`'s snapshots (their subtrees), oldest first.
    fn snapshot_ids(&mut self, vol: VolId) -> Result<Vec<u64>, FsError> {
        let keys = self.tree.range_keys(
            snap_root_key(vol, 0),
            snap_root_key(vol, u64::MAX),
            usize::MAX,
        )?;
        Ok(keys.into_iter().map(|k| k.off).collect())
    }

    /// Sets what `vol` shares with its snapshots (see [`Tree::set_keep`]): everything born up
    /// to its latest snapshot. A snapshot keeps all its blocks. A root newer than the
    /// snapshot's number (only in a forged pool) raises the keep txg rather than let a change
    /// free a block the snapshot uses.
    fn update_keep(&mut self, vol: VolId) -> Result<(), FsError> {
        let mut latest = 0;
        for sid in self.snapshot_ids(vol)? {
            let k = snap_root_key(vol, sid);
            let keep = self.tree.subtree_birth(k)?.unwrap_or(0).max(sid);
            self.tree.set_keep(k, keep);
            latest = latest.max(keep);
        }
        self.tree.set_keep(vol_root_key(vol), latest);
        Ok(())
    }

    /// Makes a snapshot of `vol` named `name` and **commits**: the snapshot holds the volume
    /// as of this commit, pending changes included. Returns its number (the commit's txg).
    pub fn snapshot(&mut self, vol: VolId, name: &[u8]) -> Result<u64, FsError> {
        self.atomic(|fs| fs.snapshot_inner(vol, name))
    }

    fn snapshot_inner(&mut self, vol: VolId, name: &[u8]) -> Result<u64, FsError> {
        check_name(name)?;
        self.check_volume(vol)?;
        if self.snapshots(vol)?.iter().any(|s| s.name == name) {
            return Err(FsError::SnapshotExists);
        }
        let sid = self.tree.next_txg();
        self.tree.insert(
            snap_record_key(vol, sid),
            &encode_snap_record(name, self.now_ns),
        )?;
        self.tree
            .clone_subtree(vol_root_key(vol), snap_root_key(vol, sid))?;
        let txg = self.commit()?;
        debug_assert_eq!(txg, sid);
        Ok(sid)
    }

    /// `vol`'s snapshots, oldest first.
    pub fn snapshots(&mut self, vol: VolId) -> Result<Vec<SnapshotInfo>, FsError> {
        self.check_volume(vol)?;
        let mut out = Vec::new();
        for sid in self.snapshot_ids(vol)? {
            let raw = self
                .tree
                .get(snap_record_key(vol, sid))?
                .ok_or(FsError::InvalidVolume { vol })?;
            let (name, created_ns) =
                decode_snap_record(&raw).ok_or(FsError::InvalidVolume { vol })?;
            out.push(SnapshotInfo {
                id: sid,
                name,
                created_ns,
            });
        }
        Ok(out)
    }

    /// Removes snapshot `sid` of `vol`. The blocks only it held are freed at the next commit;
    /// finding them reads the nodes of the snapshot and of the next newer one (or the volume)
    /// that are newer than the previous snapshot. Its handles are closed.
    pub fn remove_snapshot(&mut self, vol: VolId, sid: u64) -> Result<(), FsError> {
        self.atomic(|fs| fs.remove_snapshot_inner(vol, sid))
    }

    #[expect(clippy::arithmetic_side_effects, reason = "i is an index of sids")]
    fn remove_snapshot_inner(&mut self, vol: VolId, sid: u64) -> Result<(), FsError> {
        self.check_volume(vol)?;
        let sids = self.snapshot_ids(vol)?;
        let i = sids
            .iter()
            .position(|&s| s == sid)
            .ok_or(FsError::NoSuchSnapshot)?;
        let prev = if i > 0 {
            self.tree.keep(snap_root_key(vol, sids[i - 1]))
        } else {
            0
        };
        let next = match sids.get(i + 1) {
            Some(&n) => snap_root_key(vol, n),
            None => vol_root_key(vol),
        };
        self.tree
            .remove_clone(snap_root_key(vol, sid), prev, next)?;
        self.tree.remove(snap_record_key(vol, sid))?;
        self.vols
            .retain(|_, st| st.snap != Some(sid) || st.vol != vol);
        self.update_keep(vol)
    }

    /// Returns `vol` to its latest snapshot: every change since then, committed or not, is
    /// dropped, and the blocks only those changes used are freed at the next commit. The
    /// snapshot stays. Error `NoSuchSnapshot` if the volume has none.
    pub fn rollback(&mut self, vol: VolId) -> Result<(), FsError> {
        self.atomic(|fs| fs.rollback_inner(vol))
    }

    fn rollback_inner(&mut self, vol: VolId) -> Result<(), FsError> {
        self.check_volume(vol)?;
        let sid = *self
            .snapshot_ids(vol)?
            .last()
            .ok_or(FsError::NoSuchSnapshot)?;
        self.tree
            .rollback_subtree(vol_root_key(vol), snap_root_key(vol, sid))?;
        // The volume's super entry is the snapshot's now; read it again when next used.
        self.vols.remove(&vol);
        Ok(())
    }

    /// Opens snapshot `sid` of `vol` for reading. The handle works with every read operation
    /// (`stat`, `read`, `lookup`, `read_dir`, `parent`, `resolve`); changes fail with
    /// `ReadOnly`. It stays valid until [`close_snapshot`](Self::close_snapshot) or until the
    /// snapshot or volume is removed.
    pub fn open_snapshot(&mut self, vol: VolId, sid: u64) -> Result<VolId, FsError> {
        self.check_volume(vol)?;
        if !self.tree.has_subtree(snap_root_key(vol, sid))? {
            return Err(FsError::NoSuchSnapshot);
        }
        let h = VolId(self.next_handle);
        self.next_handle = self
            .next_handle
            .checked_add(1)
            .ok_or(FsError::NoObjectNumbers)?;
        let st = self.load_state(vol, snap_root_key(vol, sid), Some(sid))?;
        self.vols.insert(h, st);
        Ok(h)
    }

    /// Closes a handle from [`open_snapshot`](Self::open_snapshot).
    pub fn close_snapshot(&mut self, h: VolId) -> Result<(), FsError> {
        match self.vols.get(&h) {
            Some(st) if st.snap.is_some() => {
                self.vols.remove(&h);
                Ok(())
            }
            _ => Err(FsError::NoSuchSnapshot),
        }
    }

    /// Reads a volume's salt and the super entry of the subtree at `root`.
    fn load_state(
        &mut self,
        vol: VolId,
        root: Key,
        snap: Option<u64>,
    ) -> Result<VolState, FsError> {
        let raw = self
            .tree
            .get(vol_record_key(vol))?
            .ok_or(FsError::NoSuchVolume)?;
        let salt = decode_vol_record(&raw)
            .ok_or(FsError::InvalidVolume { vol })?
            .salt;
        let meta = match self.tree.sub(root).get(META_KEY) {
            Ok(m) => m,
            // A record without its subtree is a damaged volume, not a missing one.
            Err(TreeError::NoSubtree) => None,
            Err(e) => return Err(e.into()),
        };
        let next_obj = meta
            .as_deref()
            .and_then(decode_meta)
            .ok_or(FsError::InvalidVolume { vol })?;
        Ok(VolState {
            root,
            next_obj,
            meta_dirty: false,
            salt,
            vol,
            snap,
        })
    }

    /// Every volume, in number order. Reads every volume record (volumes are few).
    pub fn volumes(&mut self) -> Result<Vec<VolumeInfo>, FsError> {
        let mut out = Vec::new();
        let keys = self
            .tree
            .range_keys(Key::new(1, 0, 0), Key::MAX, usize::MAX)?;
        for k in keys {
            if k.kind != KIND_VOL_RECORD {
                continue;
            }
            let id = VolId(k.obj);
            let raw = self
                .tree
                .get(k)?
                .ok_or(FsError::InvalidVolume { vol: id })?;
            let r = decode_vol_record(&raw).ok_or(FsError::InvalidVolume { vol: id })?;
            out.push(VolumeInfo {
                id,
                name: r.name,
                uuid: r.uuid,
                name_policy: r.policy,
                system: r.flags & VOL_FLAG_SYSTEM != 0,
                encryption_off: r.flags & VOL_FLAG_PLAIN != 0,
            });
        }
        Ok(out)
    }

    /// The volume named `name`, if any.
    pub fn volume_by_name(&mut self, name: &[u8]) -> Result<Option<VolId>, FsError> {
        Ok(self
            .volumes()?
            .into_iter()
            .find(|v| v.name == name)
            .map(|v| v.id))
    }

    /// The file system of `vol` for one operation. Reads the volume's record and super entry
    /// the first time.
    fn view(&mut self, vol: VolId) -> Result<View<'_, D>, FsError> {
        if !self.vols.contains_key(&vol) {
            if vol.0 >= SNAPSHOT_HANDLE_BASE {
                return Err(FsError::NoSuchVolume);
            }
            let st = self.load_state(vol, vol_root_key(vol), None)?;
            self.vols.insert(vol, st);
        }
        Ok(View {
            tree: &mut self.tree,
            st: self.vols.get_mut(&vol).expect("inserted above"),
            now_ns: self.now_ns,
            noted: self
                .noted
                .as_mut()
                .filter(|(noted, _)| *noted == vol)
                .map(|(_, noted)| noted),
        })
    }

    /// Whether a change failed half-way: nothing can change or be committed before
    /// [`discard`](Self::discard), which also drops the changes before it.
    pub fn is_aborted(&self) -> bool {
        self.aborted
    }

    /// Runs a pool-level change (volumes, snapshots, limits) under the same rule as
    /// [`guarded`](Self::guarded).
    fn atomic<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, FsError>) -> Result<T, FsError> {
        if self.aborted {
            return Err(FsError::Aborted);
        }
        let before = self.tree.changes();
        let r = f(self);
        if r.is_err() && self.tree.changes() != before {
            self.aborted = true;
        }
        r
    }

    /// Runs a change on `vol`'s file system. TFS-014: if it fails after it has changed part of
    /// the pending transaction, the transaction is aborted: [`commit`](Self::commit) and every
    /// further change fail with [`FsError::Aborted`], so no part of a failed call can become
    /// durable. [`discard`](Self::discard) (or a mount) drops the pending transaction to continue. Changes that read
    /// everything first (such as [`write`](Self::write)) leave nothing behind and never abort.
    fn guarded<T>(
        &mut self,
        vol: VolId,
        f: impl FnOnce(&mut View<'_, D>) -> Result<T, FsError>,
    ) -> Result<T, FsError> {
        let before = self.tree.changes();
        let mut v = self.view_mut(vol)?;
        let saved = (v.st.next_obj, v.st.meta_dirty);
        let r = f(&mut v);
        if r.is_err() {
            // An object number taken by the failed call is not kept either.
            (v.st.next_obj, v.st.meta_dirty) = saved;
            if self.tree.changes() != before {
                self.aborted = true;
            }
        }
        r
    }

    /// [`view`](Self::view) for a change: error `ReadOnly` for a snapshot handle, `Aborted`
    /// after a change failed half-way.
    fn view_mut(&mut self, vol: VolId) -> Result<View<'_, D>, FsError> {
        if self.aborted {
            return Err(FsError::Aborted);
        }
        let v = self.view(vol)?;
        if v.st.snap.is_some() {
            return Err(FsError::ReadOnly);
        }
        Ok(v)
    }

    /// Sätter tiden (ns) som skrivs i inoder vid följande ändringar.
    pub fn set_time(&mut self, now_ns: u64) {
        self.now_ns = now_ns;
    }

    /// Skapar en tom fil med styckstorlek `2^chunk_log2` (standard 128 KiB). Returnerar
    /// objektnumret. Filen har inget namn (`nlink` 0): ge den ett med [`link`](Self::link),
    /// eller skapa den med [`create_at`](Self::create_at).
    pub fn create_file(&mut self, vol: VolId, chunk_log2: Option<u8>) -> Result<u64, FsError> {
        self.view_mut(vol)?;
        self.admit(vol, PendingWrites::default(), 1)?;
        self.guarded(vol, |v| v.create_file(chunk_log2))
    }
    /// Inoden för `obj`.
    pub fn stat(&mut self, vol: VolId, obj: u64) -> Result<Inode, FsError> {
        self.view(vol)?.stat(obj)
    }
    /// Läser högst `len` byte från `pos`. Kortare vid filens slut; tomt efter den. Hål läses som
    /// nollor.
    pub fn read(&mut self, vol: VolId, obj: u64, pos: u64, len: usize) -> Result<Vec<u8>, FsError> {
        self.view(vol)?.read(obj, pos, len)
    }
    /// Reads from `pos` into `buf` and returns how many bytes were read: fewer than `buf.len()`
    /// at the end of the file, 0 after it. Holes read as zeros. Bytes of `buf` past the returned
    /// count are left untouched. Unlike [`read`](Self::read) it allocates nothing the size of the
    /// request, only one stored chunk at a time, so a server can bound memory per request.
    pub fn read_into(
        &mut self,
        vol: VolId,
        obj: u64,
        pos: u64,
        buf: &mut [u8],
    ) -> Result<usize, FsError> {
        self.view(vol)?.read_into(obj, pos, buf)
    }
    /// Skriver `data` från `pos`. Filen växer vid behov; ett glapp före `pos` blir ett hål.
    pub fn write(&mut self, vol: VolId, obj: u64, pos: u64, data: &[u8]) -> Result<(), FsError> {
        self.view_mut(vol)?;
        let (need, chunks) = self.view(vol)?.write_cost(obj, pos, data.len())?;
        // The inode's leaf and those of the chunks (many to a leaf when they are blocks).
        let leaves = chunks.div_ceil(16).saturating_add(1);
        self.admit(vol, need, leaves)?;
        self.guarded(vol, |v| v.write(obj, pos, data))
    }
    /// Ändrar filens storlek. Krymper den tas allt efter den nya storleken bort (och kommer inte
    /// tillbaka om filen växer igen); växer den blir det nya ett hål.
    pub fn truncate(&mut self, vol: VolId, obj: u64, size: u64) -> Result<(), FsError> {
        self.guarded(vol, |v| v.truncate(obj, size))
    }
    /// One step of making the file smaller: like [`truncate`](Self::truncate) to `size`, but takes
    /// away at most `max` bytes of stored content (at least one chunk). True when the file has
    /// `size`; else it ends somewhere between, and what is left is as it was.
    ///
    /// The open transaction remembers every block that it frees. With a commit after each step
    /// that memory does not grow with the file (TFS-029).
    pub fn truncate_step(
        &mut self,
        vol: VolId,
        obj: u64,
        size: u64,
        max: u64,
    ) -> Result<bool, FsError> {
        self.guarded(vol, |v| v.truncate_step(obj, size, max))
    }
    /// One step of removing a file that nobody reads any more: takes away about `max` bytes of
    /// its stored content (at least one chunk), from the start. Returns how much; less than `max`
    /// means that nothing is left, and [`unlink`](Self::unlink) has only the inode to remove.
    /// The size stays, with holes where the content was.
    pub fn remove_content(&mut self, vol: VolId, obj: u64, max: u64) -> Result<u64, FsError> {
        self.guarded(vol, |v| v.remove_content(obj, max))
    }
    /// Tar bort ett objekt utan namn (`nlink` 0, t.ex. en fil från [`create_file`]) helt: inod
    /// och innehåll. Datablocken frigörs vid bekräftelsen. Objekt med namn tas bort via
    /// [`unlink`](Self::unlink) och [`rmdir`](Self::rmdir).
    ///
    /// [`create_file`]: Self::create_file
    pub fn remove_object(&mut self, vol: VolId, obj: u64) -> Result<(), FsError> {
        self.guarded(vol, |v| v.remove_object(obj))
    }
    /// Posten för `name` i `dir`, eller `None`. Posten kontrolleras mot objektets inod.
    pub fn lookup(
        &mut self,
        vol: VolId,
        dir: u64,
        name: &[u8],
    ) -> Result<Option<DirEntry>, FsError> {
        self.view(vol)?.lookup(dir, name)
    }
    /// Skapar en tom fil med namnet `name` i `dir`. Returnerar objektnumret.
    pub fn create_at(
        &mut self,
        vol: VolId,
        dir: u64,
        name: &[u8],
        chunk_log2: Option<u8>,
    ) -> Result<u64, FsError> {
        self.view_mut(vol)?;
        self.admit(vol, PendingWrites::default(), NAME_LEAVES)?;
        self.guarded(vol, |v| v.create_at(dir, name, chunk_log2))
    }
    /// Skapar en tom katalog med namnet `name` i `dir`. Returnerar objektnumret.
    pub fn mkdir(&mut self, vol: VolId, dir: u64, name: &[u8]) -> Result<u64, FsError> {
        self.view_mut(vol)?;
        self.admit(vol, PendingWrites::default(), NAME_LEAVES)?;
        self.guarded(vol, |v| v.mkdir(dir, name))
    }
    /// Creates a symbolic link to `target` (1 to [`MAX_LINK_TARGET`] bytes, no NUL) with the name
    /// `name` in `dir`. Returns its object number. Nothing checks that the target exists, and
    /// no operation here follows it: [`resolve`](Self::resolve) gives the link itself, or
    /// `NotADirectory` for a path through it.
    pub fn symlink(
        &mut self,
        vol: VolId,
        dir: u64,
        name: &[u8],
        target: &[u8],
    ) -> Result<u64, FsError> {
        if target.is_empty() || target.len() > MAX_LINK_TARGET || target.contains(&0) {
            return Err(FsError::InvalidLinkTarget);
        }
        self.view_mut(vol)?;
        let mut need = PendingWrites::default();
        if target.len() > MAX_VALUE {
            need.add_value(1);
        }
        // One leaf more than a file: the target.
        self.admit(vol, need, NAME_LEAVES + 1)?;
        let obj = self.guarded(vol, |v| v.symlink(dir, name, target))?;
        self.tree.require_features(INCOMPAT_FILE_ATTRS);
        Ok(obj)
    }
    /// The target of the symbolic link `obj`.
    pub fn read_link(&mut self, vol: VolId, obj: u64) -> Result<Vec<u8>, FsError> {
        self.view(vol)?.read_link(obj)
    }
    /// Sets the permission bits ([`PERMISSION_BITS`]) of a file or a directory.
    pub fn set_permissions(
        &mut self,
        vol: VolId,
        obj: u64,
        permissions: u16,
    ) -> Result<(), FsError> {
        if permissions & !PERMISSION_BITS != 0 {
            return Err(FsError::InvalidPermissions);
        }
        self.view_mut(vol)?;
        self.admit(vol, PendingWrites::default(), 1)?;
        self.guarded(vol, |v| v.set_permissions(obj, permissions))?;
        self.tree.require_features(INCOMPAT_FILE_ATTRS);
        Ok(())
    }
    /// Sets the time `obj`'s content was last changed (ns), of any kind of object.
    pub fn set_mtime(&mut self, vol: VolId, obj: u64, mtime_ns: u64) -> Result<(), FsError> {
        self.view_mut(vol)?;
        self.admit(vol, PendingWrites::default(), 1)?;
        self.guarded(vol, |v| v.set_mtime(obj, mtime_ns))
    }
    /// Gives a file or a symbolic link one more name (a hard link). Not for directories.
    pub fn link(&mut self, vol: VolId, dir: u64, name: &[u8], file: u64) -> Result<(), FsError> {
        self.view_mut(vol)?;
        self.admit(vol, PendingWrites::default(), NAME_LEAVES)?;
        self.guarded(vol, |v| v.link(dir, name, file))
    }
    /// Tar bort namnet `name` (en fil) ur `dir`. Filen tas bort när dess sista namn försvinner.
    pub fn unlink(&mut self, vol: VolId, dir: u64, name: &[u8]) -> Result<(), FsError> {
        self.guarded(vol, |v| v.unlink(dir, name))
    }
    /// Tar bort den tomma katalogen `name` ur `dir`.
    pub fn rmdir(&mut self, vol: VolId, dir: u64, name: &[u8]) -> Result<(), FsError> {
        self.guarded(vol, |v| v.rmdir(dir, name))
    }
    /// Katalogens förälder (roten är sin egen).
    pub fn parent(&mut self, vol: VolId, dir: u64) -> Result<u64, FsError> {
        self.view(vol)?.parent(dir)
    }
    /// Byter namn på (och flyttar) `from` i `from_dir` till `to` i `to_dir`, som `rename(2)`:
    /// finns `to` ersätts det (en fil av en fil, en tom katalog av en katalog). Allt kontrolleras
    /// innan något ändras, så ett fel lämnar allt orört.
    pub fn rename(
        &mut self,
        vol: VolId,
        from_dir: u64,
        from: &[u8],
        to_dir: u64,
        to: &[u8],
    ) -> Result<(), FsError> {
        self.guarded(vol, |v| v.rename(from_dir, from, to_dir, to))
    }
    /// Alla poster i `dir`, i hashordning (stabil mellan anrop så länge katalogen inte ändras).
    pub fn read_dir(&mut self, vol: VolId, dir: u64) -> Result<Vec<DirEntry>, FsError> {
        self.view(vol)?.read_dir(dir)
    }
    /// The object for an absolute path (`/a/b`). Empty parts and `.` are skipped but need a
    /// directory before them, as in Unix (`/file/` and `/file/.` give `NotADirectory`,
    /// TFS-016); `..` goes to the parent.
    pub fn resolve(&mut self, vol: VolId, path: &[u8]) -> Result<u64, FsError> {
        self.view(vol)?.resolve(path)
    }

    /// Bekräftar transaktionen (se [`Tree::commit`]).
    pub fn commit(&mut self) -> Result<u64, FsError> {
        if self.aborted {
            return Err(FsError::Aborted);
        }
        let r = self.commit_inner().map_err(|e| match e {
            // Admission estimates; when the free space still runs out (see `admit`) the
            // caller gets the same error as an admission would give.
            FsError::Tree(TreeError::Space(AllocError::NoSpace { .. })) => FsError::PoolFull,
            e => e,
        });
        // The entries written above may now be in the pending transaction; committing it
        // again would count its space twice. Drop it with [`discard`](Self::discard).
        if r.is_err() {
            self.aborted = true;
        }
        r
    }

    fn commit_inner(&mut self) -> Result<u64, FsError> {
        for st in self.vols.values_mut() {
            if st.meta_dirty {
                self.tree
                    .sub(st.root)
                    .insert(META_KEY, &encode_meta(st.next_obj))?;
                st.meta_dirty = false;
            }
        }
        // Space entries last: they lie in the pool's own tree, so writing them changes no
        // volume's space.
        for (owner, (written, freed)) in self.tree.pending_space() {
            let vol = VolId(owner);
            if owner == 0 || owner >= SNAPSHOT_HANDLE_BASE {
                continue;
            }
            // A removed volume's blocks are freed with it; it has no entry to update.
            let Some(raw) = self.tree.get(vol_space_key(vol))? else {
                continue;
            };
            let mut sp = decode_vol_space(&raw).ok_or(FsError::InvalidVolume { vol })?;
            sp.used = sp
                .used
                .checked_add(written)
                .and_then(|u| u.checked_sub(freed))
                .ok_or(FsError::InvalidVolume { vol })?;
            self.tree
                .insert(vol_space_key(vol), &encode_vol_space(&sp))?;
        }
        Ok(self.tree.commit()?)
    }

    /// Re-encrypts the pool after a new master key ([`Tree::rotate_master`]): rewrites every
    /// encrypted volume and then the pool's own tree with the current key generations,
    /// committing after about `budget` bytes of nodes and data each step, and then removes the
    /// generations no block uses any more ([`Tree::retire_key_gens`]). Returns how many were removed. Before retiring it
    /// commits once per superblock ring slot, so no transaction that can still be mounted uses
    /// an old generation (an older state can no longer be rewound to afterwards). Volumes with
    /// encryption off are skipped. Snapshots are not rewritten: their old generations stay until
    /// they are removed (snapshot retention prunes them), and a later call retires them. Each
    /// step needs free space for what it rewrites, plus blocks a snapshot still shares.
    pub fn reencrypt(&mut self, budget: u64) -> Result<usize, FsError> {
        self.commit()?;
        let mut trees: Vec<Option<Key>> = self
            .volumes()?
            .into_iter()
            .filter(|v| !v.encryption_off)
            .map(|v| Some(vol_root_key(v.id)))
            .collect();
        trees.push(None);
        for sub in trees {
            let mut from = Some(Key::new(0, 0, 0));
            while let Some(k) = from {
                from = self.tree.reseal(sub, k, budget)?;
                self.commit()?;
            }
        }
        // Mounting reads every transaction in the superblock ring, so the old generations stay
        // needed until the ring holds only transactions written since the last step: the
        // commit after it was the first with every tree resealed, and one commit per remaining
        // ring slot (one superblock each) overwrites the rest. The older transactions can then
        // no longer be rewound to; that is the point of retiring keys.
        for _ in 1..crate::format::RING_SLOTS {
            self.commit()?;
        }
        Ok(self.tree.retire_key_gens()?)
    }

    /// `vol`'s space (see [`VolumeSpace`]): the committed count plus what the next commit
    /// writes and frees for it.
    pub fn volume_space(&mut self, vol: VolId) -> Result<VolumeSpace, FsError> {
        self.check_volume(vol)?;
        let raw = self
            .tree
            .get(vol_space_key(vol))?
            .ok_or(FsError::InvalidVolume { vol })?;
        let mut sp = decode_vol_space(&raw).ok_or(FsError::InvalidVolume { vol })?;
        let (written, freed) = self
            .tree
            .pending_space()
            .get(&vol.0)
            .copied()
            .unwrap_or_default();
        sp.used = sp
            .used
            .checked_add(written)
            .and_then(|u| u.checked_sub(freed))
            .ok_or(FsError::InvalidVolume { vol })?;
        Ok(sp)
    }

    /// Blocks every pool keeps free for changes that remove data: 1/32 of the data region
    /// (about 3 %), at least 64 blocks and at most half the region. A removal writes new nodes
    /// before the old ones are freed, and freed blocks become usable only after
    /// [`DEFER_TXGS`](crate::space::DEFER_TXGS) more commits, so a pool with no free blocks
    /// could otherwise not even delete. Writes that add data stop at the reserve
    /// ([`FsError::PoolFull`]); removals may use it.
    pub fn pool_reserve(&self) -> u64 {
        let total = self.tree.space().region().len;
        (total / 32).max(POOL_RESERVE_MIN).min(total / 2)
    }

    /// Sets `vol`'s quota and reservation (blocks, 0 = none; see [`VolumeSpace`]). A quota
    /// below what the volume holds is allowed: changes that add data then fail until enough is
    /// removed. A reservation must not exceed the quota and must fit in the free space outside
    /// the pool reserve and other reservations. Durable with the next commit.
    pub fn set_volume_limits(
        &mut self,
        vol: VolId,
        quota: u64,
        reservation: u64,
    ) -> Result<(), FsError> {
        self.atomic(|fs| fs.set_volume_limits_inner(vol, quota, reservation))
    }

    fn set_volume_limits_inner(
        &mut self,
        vol: VolId,
        quota: u64,
        reservation: u64,
    ) -> Result<(), FsError> {
        if quota > 0 && reservation > quota {
            return Err(FsError::InvalidLimits);
        }
        let mut sp = self.volume_space(vol)?;
        // The unused part of a reservation is held from the free space.
        if reservation > sp.reservation
            && self.pool_room(vol, self.tree.pending_writes().blocks)?
                < reservation.saturating_sub(sp.used)
        {
            return Err(FsError::PoolFull);
        }
        // Store the committed count: the next commit adds what is pending.
        let raw = self
            .tree
            .get(vol_space_key(vol))?
            .ok_or(FsError::InvalidVolume { vol })?;
        sp.used = decode_vol_space(&raw)
            .ok_or(FsError::InvalidVolume { vol })?
            .used;
        sp.quota = quota;
        sp.reservation = reservation;
        self.tree
            .insert(vol_space_key(vol), &encode_vol_space(&sp))?;
        Ok(())
    }

    /// Free blocks `vol` may still take: the allocator's free blocks less what the next commit
    /// writes (`pending`, the pool's own tree included), the pool reserve, and the unused part
    /// of every other volume's reservation.
    fn pool_room(&mut self, vol: VolId, pending: u64) -> Result<u64, FsError> {
        let by_owner = self.tree.pending_space();
        let mut held = pending.saturating_add(self.pool_reserve());
        let keys = self
            .tree
            .range_keys(Key::new(1, 0, 0), Key::MAX, usize::MAX)?;
        for k in keys {
            if k.kind != KIND_VOL_SPACE || k.off != 0 || k.obj == vol.0 {
                continue;
            }
            let w = VolId(k.obj);
            let raw = self.tree.get(k)?.ok_or(FsError::InvalidVolume { vol: w })?;
            let sp = decode_vol_space(&raw).ok_or(FsError::InvalidVolume { vol: w })?;
            if sp.reservation > 0 {
                let (a, f) = by_owner.get(&k.obj).copied().unwrap_or_default();
                let used = sp
                    .used
                    .checked_add(a)
                    .ok_or(FsError::InvalidVolume { vol: w })?
                    .saturating_sub(f);
                held = held.saturating_add(sp.reservation.saturating_sub(used));
            }
        }
        Ok(self.tree.space().free_blocks().saturating_sub(held))
    }

    /// Admits a change to `vol` before it is made: error `QuotaExceeded` if the volume would go
    /// over its quota, `PoolFull` if the pool has no room for it outside its reserve and other
    /// volumes' reservations, or if the free space is too fragmented for the data values the
    /// next commit writes (each needs contiguous blocks). `data` is what the change stores as
    /// data values: one allocation per value, a changed chunk whole (copy-on-write writes it
    /// anew, not only the changed bytes). `leaves` is how many leaves of the volume's tree it
    /// may change.
    ///
    /// What the pending transaction already holds is counted exactly
    /// ([`Tree::pending_writes`], the pool's own tree included). The change's nodes are an
    /// estimate: per leaf its path in the volume's tree, one path in the pool's tree per volume
    /// the commit updates (its super and space entries), and one split per level in each
    /// tree, two copies each. Blocks a commit frees come back only after
    /// [`DEFER_TXGS`](crate::space::DEFER_TXGS) commits and do not count as free. The check is
    /// not a guarantee: placement of the many one-block node copies is not modelled, so on a
    /// nearly full, fragmented pool a commit can still fail with `PoolFull`; drop it with
    /// [`discard`](Self::discard). Removals are never refused: the pool reserve keeps room for
    /// them.
    fn admit(&mut self, vol: VolId, data: PendingWrites, leaves: u64) -> Result<(), FsError> {
        if vol.0 >= SNAPSHOT_HANDLE_BASE {
            // Snapshot handles refuse every change (`view_mut`).
            return Ok(());
        }
        let root = self.view(vol)?.st.root;
        let h_vol = u64::from(self.tree.height(Some(root))?);
        let h_pool = u64::from(self.tree.height(None)?);
        let pending = self.tree.pending_writes();
        let by_owner = self.tree.pending_space();
        let vols =
            (by_owner.len() as u64).saturating_add(u64::from(!by_owner.contains_key(&vol.0)));
        let vol_nodes = leaves
            .saturating_mul(h_vol)
            .saturating_add(h_vol)
            .saturating_add(1);
        let pool_nodes = vols
            .saturating_mul(h_pool)
            .saturating_add(h_pool)
            .saturating_add(1);
        let to_vol = data.blocks.saturating_add(vol_nodes.saturating_mul(2));
        let change = data
            .blocks
            .saturating_add(vol_nodes.saturating_add(pool_nodes).saturating_mul(2));
        let sp = self.volume_space(vol)?;
        if sp.quota > 0 && sp.used.saturating_add(to_vol) > sp.quota {
            return Err(FsError::QuotaExceeded { vol });
        }
        // Inside its own reservation a volume needs no room from the pool.
        if sp.used.saturating_add(to_vol) > sp.reservation
            && self.pool_room(vol, pending.blocks)? < change
        {
            return Err(FsError::PoolFull);
        }
        let all = pending.plus(data);
        if !self.tree.space().has_places(all.values, all.largest) {
            return Err(FsError::PoolFull);
        }
        Ok(())
    }

    /// Blocks on disk that `vol` and its snapshots hold, counted by reading every node (each
    /// shared block once). Equals [`volume_space`](Self::volume_space)`.used` after a commit;
    /// for checks and recovery.
    pub fn count_volume_space(&mut self, vol: VolId) -> Result<u64, FsError> {
        self.check_volume(vol)?;
        let mut keys = vec![vol_root_key(vol)];
        keys.extend(
            self.snapshot_ids(vol)?
                .into_iter()
                .map(|s| snap_root_key(vol, s)),
        );
        Ok(self.tree.subtrees_space(&keys)?)
    }

    /// A volume's subtree (for diagnostics, tests and recovery). Changes through it bypass every
    /// file system rule.
    pub fn volume_tree(&mut self, vol: VolId) -> Subtree<'_, D> {
        self.tree.sub(vol_root_key(vol))
    }

    /// Trädet (för diagnostik och tester).
    pub fn tree(&mut self) -> &mut Tree<D> {
        &mut self.tree
    }

    /// Avmonterar och lämnar tillbaka enheten. Ändringar efter senaste `commit` försvinner.
    pub fn into_device(self) -> D {
        self.tree.into_device()
    }
}

/// One volume's file system, borrowed from [`Fs`] for one operation.
struct View<'a, D> {
    tree: &'a mut Tree<D>,
    st: &'a mut VolState,
    now_ns: u64,
    noted: Option<&'a mut Vec<u64>>,
}

impl<D: BlockDevice> View<'_, D> {
    /// The volume's subtree.
    fn t(&mut self) -> Subtree<'_, D> {
        self.tree.sub(self.st.root)
    }

    /// For [`Fs::note_changes`]. A file that is written piece by piece is noted once.
    fn note(&mut self, obj: u64) {
        if let Some(noted) = &mut self.noted
            && noted.last() != Some(&obj)
        {
            noted.push(obj);
        }
    }

    /// Skapar en tom fil med styckstorlek `2^chunk_log2` (standard 128 KiB). Returnerar
    /// objektnumret. Filen har inget namn (`nlink` 0): ge den ett med [`link`](Self::link),
    /// eller skapa den med [`create_at`](Self::create_at).
    fn create_file(&mut self, chunk_log2: Option<u8>) -> Result<u64, FsError> {
        let chunk_log2 = chunk_log2.unwrap_or(DEFAULT_CHUNK_LOG2);
        if !(MIN_CHUNK_LOG2..=MAX_CHUNK_LOG2).contains(&chunk_log2) {
            return Err(FsError::InvalidChunkSize);
        }
        let obj = self.st.next_obj;
        let next = obj.checked_add(1).ok_or(FsError::NoObjectNumbers)?;
        let ino = Inode {
            kind: ObjKind::File,
            chunk_log2,
            nlink: 0,
            size: 0,
            mtime_ns: self.now_ns,
            ctime_ns: self.now_ns,
            btime_ns: self.now_ns,
            permissions: None,
        };
        self.put_inode(obj, &ino)?;
        self.st.next_obj = next;
        self.st.meta_dirty = true;
        Ok(obj)
    }

    /// Inoden för `obj`.
    fn stat(&mut self, obj: u64) -> Result<Inode, FsError> {
        let raw = self
            .t()
            .get(inode_key(obj))?
            .ok_or(FsError::NotFound { obj })?;
        Inode::decode(&raw).ok_or(FsError::InvalidInode { obj })
    }

    fn file(&mut self, obj: u64) -> Result<Inode, FsError> {
        let ino = self.stat(obj)?;
        if ino.kind != ObjKind::File {
            return Err(FsError::WrongType { obj });
        }
        Ok(ino)
    }

    fn put_inode(&mut self, obj: u64, ino: &Inode) -> Result<(), FsError> {
        self.note(obj);
        self.t().insert(inode_key(obj), &ino.encode())?;
        Ok(())
    }

    /// Styckets lagrade byte (utan avslutande nollor), tomt om stycket saknas.
    fn read_chunk(&mut self, obj: u64, ino: &Inode, pos: u64) -> Result<Vec<u8>, FsError> {
        let v = self.t().get(chunk_key(obj, pos))?.unwrap_or_default();
        if v.len() as u64 > ino.chunk() {
            return Err(FsError::InvalidChunk { obj, pos });
        }
        Ok(v)
    }

    /// Lagrar ett stycke: utan avslutande nollor, inte alls om det bara är nollor, i lövet om
    /// det är litet och annars i datablock.
    #[expect(clippy::arithmetic_side_effects, reason = "i is an index of v")]
    fn store_chunk(&mut self, obj: u64, pos: u64, mut v: Vec<u8>) -> Result<(), FsError> {
        let end = v.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
        v.truncate(end);
        let k = chunk_key(obj, pos);
        if v.is_empty() {
            self.t().remove(k)?;
        } else if v.len() <= MAX_VALUE {
            self.t().insert(k, &v)?;
        } else {
            self.t().insert_data(k, &v)?;
        }
        Ok(())
    }

    /// Reads at most `len` bytes from `pos`. Shorter at the end of the file; empty after it.
    /// Holes read as zeros.
    fn read(&mut self, obj: u64, pos: u64, len: usize) -> Result<Vec<u8>, FsError> {
        let ino = self.file(obj)?;
        let n = ino.size.saturating_sub(pos).min(len as u64) as usize;
        let mut out = vec![0u8; n];
        let got = self.read_file_into(obj, &ino, pos, &mut out)?;
        debug_assert_eq!(got, n);
        Ok(out)
    }

    /// See [`Fs::read_into`].
    fn read_into(&mut self, obj: u64, pos: u64, buf: &mut [u8]) -> Result<usize, FsError> {
        let ino = self.file(obj)?;
        self.read_file_into(obj, &ino, pos, buf)
    }

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "a file ends at MAX_FILE_SIZE (2^62), checked when its inode was read; at lies in the range asked for"
    )]
    fn read_file_into(
        &mut self,
        obj: u64,
        ino: &Inode,
        pos: u64,
        buf: &mut [u8],
    ) -> Result<usize, FsError> {
        if pos >= ino.size || buf.is_empty() {
            return Ok(0);
        }
        let end = pos.saturating_add(buf.len() as u64).min(ino.size);
        let out = &mut buf[..(end - pos) as usize];
        // Holes and the trailing zeros a chunk does not store read as zeros.
        out.fill(0);
        let cs = ino.chunk();
        let last = (end - 1) & !(cs - 1);
        let mut c = pos & !(cs - 1);
        // One lookup per stored chunk: a range query finds the next one, so holes cost nothing.
        while c <= last {
            let Some((key, stored)) = self
                .t()
                .range(chunk_key(obj, c), chunk_key(obj, end - 1), 1)?
                .pop()
            else {
                break;
            };
            let at = key.off;
            if at & (cs - 1) != 0 || stored.len() as u64 > cs {
                return Err(FsError::InvalidChunk { obj, pos: at });
            }
            // The part of the chunk that overlaps [pos, end), relative to the chunk.
            let from = pos.max(at) - at;
            let to = (end.min(at + cs) - at).min(stored.len() as u64);
            if from < to {
                let dst = (at + from - pos) as usize;
                out[dst..dst + (to - from) as usize]
                    .copy_from_slice(&stored[from as usize..to as usize]);
            }
            c = at + cs;
        }
        Ok(out.len())
    }

    /// What [`write`](Self::write) of `len` bytes at `pos` stores as data values, from the
    /// inode alone (no chunk is read): every chunk it touches is written whole, as long as the
    /// chunk is after the write (copy-on-write), unless it fits inline in its leaf. An upper
    /// estimate: trailing zeros are not stored. Also returns how many chunks it touches.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "a file ends at MAX_FILE_SIZE (2^62) and a chunk is at most 2^MAX_CHUNK_LOG2, both checked before"
    )]
    fn write_cost(
        &mut self,
        obj: u64,
        pos: u64,
        len: usize,
    ) -> Result<(PendingWrites, u64), FsError> {
        let ino = self.file(obj)?;
        let mut out = PendingWrites::default();
        let mut chunks = 0;
        // `write` refuses a longer file, so nothing below can overflow.
        let end = pos
            .checked_add(len as u64)
            .filter(|&end| end <= MAX_FILE_SIZE)
            .ok_or(FsError::FileTooLarge)?;
        if len == 0 {
            return Ok((out, chunks));
        }
        let cs = ino.chunk();
        let mut c = pos & !(cs - 1);
        while c < end {
            let to = end.min(c + cs) - c;
            let had = ino.size.saturating_sub(c).min(cs);
            let n = to.max(had);
            chunks += 1;
            if n > MAX_VALUE as u64 {
                out.add_value(n.div_ceil(BLOCK_SIZE as u64));
            }
            c += cs;
        }
        Ok((out, chunks))
    }

    #[expect(
        clippy::arithmetic_side_effects,
        reason = "a file ends at MAX_FILE_SIZE (2^62) and a chunk is at most 2^MAX_CHUNK_LOG2, both checked before"
    )]
    fn write(&mut self, obj: u64, pos: u64, data: &[u8]) -> Result<(), FsError> {
        let mut ino = self.file(obj)?;
        let end = pos
            .checked_add(data.len() as u64)
            .filter(|&e| e <= MAX_FILE_SIZE)
            .ok_or(FsError::FileTooLarge)?;
        // TFS-015: an empty write changes nothing (not the size, not the times).
        if data.is_empty() {
            return Ok(());
        }
        // TFS-014: all or nothing. Everything that reads is done first: the partial first and
        // last chunks are read, and the path to every key the write changes is made writable
        // (`touch`). The changes after that need no read and cannot fail on one, so an error
        // leaves the file as it was.
        let cs = ino.chunk();
        let first = pos & !(cs - 1);
        let last = (end - 1) & !(cs - 1);
        let mut partial = Vec::new();
        for c in [first, last] {
            let from = (pos.max(c) - c) as usize;
            let to = (end.min(c + cs) - c) as usize;
            if (from != 0 || to as u64 != cs) && partial.iter().all(|(p, _)| *p != c) {
                let mut v = self.read_chunk(obj, &ino, c)?;
                if v.len() < to {
                    v.resize(to, 0);
                }
                partial.push((c, v));
            }
        }
        let mut c = first;
        while c < end {
            self.t().touch(chunk_key(obj, c))?;
            c += cs;
        }
        self.t().touch(inode_key(obj))?;
        let mut c = first;
        while c < end {
            let from = (pos.max(c) - c) as usize;
            let to = (end.min(c + cs) - c) as usize;
            let src = &data[(c + from as u64 - pos) as usize..(c + to as u64 - pos) as usize];
            let chunk = match partial.iter().position(|(p, _)| *p == c) {
                Some(i) => {
                    let mut v = partial.swap_remove(i).1;
                    v[from..to].copy_from_slice(src);
                    v
                }
                None => src.to_vec(),
            };
            self.store_chunk(obj, c, chunk)?;
            c += cs;
        }
        ino.size = ino.size.max(end);
        ino.mtime_ns = self.now_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(obj, &ino)
    }

    /// Ändrar filens storlek. Krymper den tas allt efter den nya storleken bort (och kommer inte
    /// tillbaka om filen växer igen); växer den blir det nya ett hål.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "a file ends at MAX_FILE_SIZE (2^62) and a chunk is at most 2^MAX_CHUNK_LOG2, both checked before"
    )]
    fn truncate(&mut self, obj: u64, size: u64) -> Result<(), FsError> {
        let mut ino = self.file(obj)?;
        if size > MAX_FILE_SIZE {
            return Err(FsError::FileTooLarge);
        }
        if size < ino.size {
            let cs = ino.chunk();
            let c = size & !(cs - 1);
            // Stycken helt efter den nya storleken.
            let first_gone = if size == c { c } else { c + cs };
            self.remove_keys(chunk_key(obj, first_gone), chunk_key(obj, u64::MAX))?;
            // Stycket som den nya storleken hamnar mitt i.
            if size > c {
                let mut v = self.read_chunk(obj, &ino, c)?;
                v.truncate((size - c) as usize);
                self.store_chunk(obj, c, v)?;
            }
        }
        ino.size = size;
        ino.mtime_ns = self.now_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(obj, &ino)
    }

    /// See [`Fs::truncate_step`].
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "a key of a file's content is at most MAX_FILE_SIZE (2^62), and a chunk at most 2^MAX_CHUNK_LOG2"
    )]
    fn truncate_step(&mut self, obj: u64, size: u64, max: u64) -> Result<bool, FsError> {
        let ino = self.file(obj)?;
        // Counted from the last chunk and not from the size: a file may have holes of any length.
        let end = self.last_chunk(obj, &ino)?.map_or(0, |at| at + ino.chunk());
        let step = size.max(end.saturating_sub(max.max(ino.chunk())));
        // A file without content past `size` has its size set at once.
        let step = if end <= size { size } else { step };
        self.truncate(obj, step)?;
        Ok(step == size)
    }

    /// Where the last chunk starts that is stored.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "hi is above lo in the loop, and the middle between them"
    )]
    fn last_chunk(&mut self, obj: u64, ino: &Inode) -> Result<Option<u64>, FsError> {
        let mut first_from = |at| -> Result<Option<u64>, FsError> {
            let (lo, hi) = (chunk_key(obj, at), chunk_key(obj, u64::MAX));
            let found = self.t().range_keys(lo, hi, 1)?;
            Ok(found.first().map(|key| key.off))
        };
        let Some(mut lo) = first_from(0)? else {
            return Ok(None);
        };
        // There is a chunk at `lo`, and none from `hi`.
        let mut hi = ino.size.max(lo);
        while hi - lo > ino.chunk() {
            let middle = lo + (hi - lo) / 2;
            match first_from(middle)? {
                Some(at) if at < hi => lo = at,
                _ => hi = middle,
            }
        }
        Ok(Some(lo))
    }

    /// See [`Fs::remove_content`].
    fn remove_content(&mut self, obj: u64, max: u64) -> Result<u64, FsError> {
        let chunk = self.file(obj)?.chunk();
        let mut left = max.div_ceil(chunk).max(1);
        let mut removed = 0u64;
        while left > 0 {
            let (lo, hi) = (chunk_key(obj, 0), chunk_key(obj, u64::MAX));
            let keys = self.t().range_keys(lo, hi, left.min(256) as usize)?;
            if keys.is_empty() {
                break;
            }
            for k in keys {
                self.t().remove(k)?;
                left = left.saturating_sub(1);
                removed = removed.saturating_add(chunk);
            }
        }
        Ok(removed)
    }

    /// Tar bort ett objekt utan namn (`nlink` 0, t.ex. en fil från [`create_file`]) helt: inod
    /// och innehåll. Datablocken frigörs vid bekräftelsen. Objekt med namn tas bort via
    /// [`unlink`](Self::unlink) och [`rmdir`](Self::rmdir).
    ///
    /// [`create_file`]: Self::create_file
    fn remove_object(&mut self, obj: u64) -> Result<(), FsError> {
        let ino = self.stat(obj)?;
        if ino.nlink != 0 {
            return Err(FsError::StillLinked { obj });
        }
        self.destroy(obj)
    }

    fn destroy(&mut self, obj: u64) -> Result<(), FsError> {
        self.note(obj);
        self.remove_keys(Key::new(obj, 0, 0), Key::new(obj, u8::MAX, u64::MAX))
    }

    /// Tar bort alla nycklar i `[lo, hi]` utan att läsa datablocken.
    fn remove_keys(&mut self, lo: Key, hi: Key) -> Result<(), FsError> {
        loop {
            let keys = self.t().range_keys(lo, hi, 256)?;
            if keys.is_empty() {
                return Ok(());
            }
            for k in keys {
                self.t().remove(k)?;
            }
        }
    }

    // ------------------------------------------------------------ kataloger (steg 7c)

    fn dir(&mut self, obj: u64) -> Result<Inode, FsError> {
        let ino = self.stat(obj)?;
        if ino.kind != ObjKind::Dir {
            return Err(FsError::NotADirectory { obj });
        }
        Ok(ino)
    }

    fn bucket(&mut self, dir: u64, hash: u64) -> Result<Vec<DirEntry>, FsError> {
        match self.t().get(dirent_key(dir, hash))? {
            None => Ok(Vec::new()),
            Some(raw) => {
                decode_bucket(&raw, hash, &self.st.salt).ok_or(FsError::InvalidDirent { dir })
            }
        }
    }

    fn put_bucket(
        &mut self,
        dir: u64,
        hash: u64,
        mut entries: Vec<DirEntry>,
    ) -> Result<(), FsError> {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if entries.is_empty() {
            self.t().remove(dirent_key(dir, hash))?;
        } else {
            check_bucket(&entries)?;
            self.t()
                .insert(dirent_key(dir, hash), &encode_bucket(&entries))?;
        }
        Ok(())
    }

    /// Uppdaterar katalogens tider efter en ändring av dess poster.
    fn touch_dir(&mut self, dir: u64) -> Result<(), FsError> {
        let mut ino = self.dir(dir)?;
        ino.mtime_ns = self.now_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(dir, &ino)
    }

    /// Posten för `name` i `dir`, eller `None`. Posten kontrolleras mot objektets inod.
    fn lookup(&mut self, dir: u64, name: &[u8]) -> Result<Option<DirEntry>, FsError> {
        check_name(name)?;
        self.dir(dir)?;
        let e = self
            .bucket(dir, name_hash(&self.st.salt, name))?
            .into_iter()
            .find(|e| e.name == name);
        if let Some(e) = &e {
            let ino = match self.stat(e.obj) {
                Ok(i) => i,
                Err(FsError::NotFound { .. }) => return Err(FsError::InvalidDirent { dir }),
                Err(err) => return Err(err),
            };
            if ino.kind != e.kind || ino.nlink == 0 {
                return Err(FsError::InvalidDirent { dir });
            }
        }
        Ok(e)
    }

    /// Lägger till en post. Kräver att namnet inte finns.
    fn add_entry(&mut self, dir: u64, e: DirEntry) -> Result<(), FsError> {
        let hash = name_hash(&self.st.salt, &e.name);
        let mut b = self.bucket(dir, hash)?;
        if b.iter().any(|x| x.name == e.name) {
            return Err(FsError::Exists);
        }
        b.push(e);
        self.put_bucket(dir, hash, b)
    }

    fn new_obj(&mut self) -> Result<u64, FsError> {
        let obj = self.st.next_obj;
        self.st.next_obj = obj.checked_add(1).ok_or(FsError::NoObjectNumbers)?;
        self.st.meta_dirty = true;
        Ok(obj)
    }

    /// Kontrollerar att `name` kan läggas till i `dir` (giltigt, ledigt, plats i hinken).
    fn check_new_name(&mut self, dir: u64, name: &[u8]) -> Result<(), FsError> {
        if self.lookup(dir, name)?.is_some() {
            return Err(FsError::Exists);
        }
        let mut b = self.bucket(dir, name_hash(&self.st.salt, name))?;
        b.push(DirEntry {
            name: name.to_vec(),
            obj: FIRST_OBJ,
            kind: ObjKind::File,
        });
        check_bucket(&b)
    }

    /// Skapar en tom fil med namnet `name` i `dir`. Returnerar objektnumret.
    fn create_at(&mut self, dir: u64, name: &[u8], chunk_log2: Option<u8>) -> Result<u64, FsError> {
        self.check_new_name(dir, name)?;
        let obj = self.create_file(chunk_log2)?;
        let mut ino = self.stat(obj)?;
        ino.nlink = 1;
        self.put_inode(obj, &ino)?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj,
                kind: ObjKind::File,
            },
        )?;
        self.touch_dir(dir)?;
        Ok(obj)
    }

    /// Skapar en tom katalog med namnet `name` i `dir`. Returnerar objektnumret.
    fn mkdir(&mut self, dir: u64, name: &[u8]) -> Result<u64, FsError> {
        self.check_new_name(dir, name)?;
        let obj = self.new_obj()?;
        let ino = Inode {
            kind: ObjKind::Dir,
            chunk_log2: DEFAULT_CHUNK_LOG2,
            nlink: 1,
            size: 0,
            mtime_ns: self.now_ns,
            ctime_ns: self.now_ns,
            btime_ns: self.now_ns,
            permissions: None,
        };
        self.put_inode(obj, &ino)?;
        self.t().insert(parent_key(obj), &dir.to_le_bytes())?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj,
                kind: ObjKind::Dir,
            },
        )?;
        self.touch_dir(dir)?;
        Ok(obj)
    }

    /// See [`Fs::symlink`], which checks the target.
    fn symlink(&mut self, dir: u64, name: &[u8], target: &[u8]) -> Result<u64, FsError> {
        self.check_new_name(dir, name)?;
        let obj = self.new_obj()?;
        let ino = Inode {
            kind: ObjKind::Symlink,
            chunk_log2: MIN_CHUNK_LOG2,
            nlink: 1,
            size: target.len() as u64,
            mtime_ns: self.now_ns,
            ctime_ns: self.now_ns,
            btime_ns: self.now_ns,
            permissions: None,
        };
        self.put_inode(obj, &ino)?;
        self.store_chunk(obj, 0, target.to_vec())?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj,
                kind: ObjKind::Symlink,
            },
        )?;
        self.touch_dir(dir)?;
        Ok(obj)
    }

    /// See [`Fs::read_link`].
    fn read_link(&mut self, obj: u64) -> Result<Vec<u8>, FsError> {
        let ino = self.stat(obj)?;
        if ino.kind != ObjKind::Symlink {
            return Err(FsError::WrongType { obj });
        }
        let target = self.read_chunk(obj, &ino, 0)?;
        if target.len() as u64 != ino.size || target.contains(&0) {
            return Err(FsError::InvalidChunk { obj, pos: 0 });
        }
        Ok(target)
    }

    /// See [`Fs::set_permissions`], which checks the bits.
    fn set_permissions(&mut self, obj: u64, permissions: u16) -> Result<(), FsError> {
        let mut ino = self.stat(obj)?;
        if ino.kind == ObjKind::Symlink {
            return Err(FsError::WrongType { obj });
        }
        ino.permissions = Some(permissions);
        ino.ctime_ns = self.now_ns;
        self.put_inode(obj, &ino)
    }

    /// See [`Fs::set_mtime`].
    fn set_mtime(&mut self, obj: u64, mtime_ns: u64) -> Result<(), FsError> {
        let mut ino = self.stat(obj)?;
        ino.mtime_ns = mtime_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(obj, &ino)
    }

    /// Gives a file or a symbolic link one more name (a hard link). Not for directories.
    fn link(&mut self, dir: u64, name: &[u8], file: u64) -> Result<(), FsError> {
        let mut ino = self.stat(file)?;
        if ino.kind == ObjKind::Dir {
            return Err(FsError::IsADirectory { obj: file });
        }
        self.check_new_name(dir, name)?;
        ino.nlink = ino.nlink.checked_add(1).ok_or(FsError::TooManyLinks)?;
        ino.ctime_ns = self.now_ns;
        self.put_inode(file, &ino)?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj: file,
                kind: ino.kind,
            },
        )?;
        self.touch_dir(dir)
    }

    /// Tar bort posten (utan kontroller) och returnerar den.
    fn take_entry(&mut self, dir: u64, name: &[u8]) -> Result<DirEntry, FsError> {
        let hash = name_hash(&self.st.salt, name);
        let mut b = self.bucket(dir, hash)?;
        let i = b
            .iter()
            .position(|e| e.name == name)
            .ok_or(FsError::NoSuchName)?;
        let e = b.remove(i);
        self.put_bucket(dir, hash, b)?;
        Ok(e)
    }

    /// Minskar en fils `nlink`; vid 0 tas filen bort.
    fn drop_link(&mut self, file: u64) -> Result<(), FsError> {
        let mut ino = self.stat(file)?;
        ino.nlink = ino.nlink.saturating_sub(1);
        if ino.nlink == 0 {
            self.destroy(file)
        } else {
            ino.ctime_ns = self.now_ns;
            self.put_inode(file, &ino)
        }
    }

    fn is_empty_dir(&mut self, dir: u64) -> Result<bool, FsError> {
        Ok(self
            .t()
            .range_keys(dirent_key(dir, 0), dirent_key(dir, u64::MAX), 1)?
            .is_empty())
    }

    /// Tar bort namnet `name` (en fil) ur `dir`. Filen tas bort när dess sista namn försvinner.
    fn unlink(&mut self, dir: u64, name: &[u8]) -> Result<(), FsError> {
        let e = self.lookup(dir, name)?.ok_or(FsError::NoSuchName)?;
        if e.kind == ObjKind::Dir {
            return Err(FsError::IsADirectory { obj: e.obj });
        }
        self.take_entry(dir, name)?;
        self.drop_link(e.obj)?;
        self.touch_dir(dir)
    }

    /// Tar bort den tomma katalogen `name` ur `dir`.
    fn rmdir(&mut self, dir: u64, name: &[u8]) -> Result<(), FsError> {
        let e = self.lookup(dir, name)?.ok_or(FsError::NoSuchName)?;
        if e.kind != ObjKind::Dir {
            return Err(FsError::NotADirectory { obj: e.obj });
        }
        if !self.is_empty_dir(e.obj)? {
            return Err(FsError::NotEmpty { obj: e.obj });
        }
        self.take_entry(dir, name)?;
        self.destroy(e.obj)?;
        self.touch_dir(dir)
    }

    /// Katalogens förälder (roten är sin egen).
    fn parent(&mut self, dir: u64) -> Result<u64, FsError> {
        self.dir(dir)?;
        let raw = self
            .t()
            .get(parent_key(dir))?
            .ok_or(FsError::InvalidInode { obj: dir })?;
        let p: [u8; 8] = raw
            .as_slice()
            .try_into()
            .map_err(|_| FsError::InvalidInode { obj: dir })?;
        Ok(u64::from_le_bytes(p))
    }

    /// Om `dir` är `anc` eller ligger under den. Följer föräldrarna upp till roten; en kedja
    /// som inte når roten inom 2^16 steg (en manipulerad disk med en cykel) ger fel.
    fn is_under(&mut self, mut dir: u64, anc: u64) -> Result<bool, FsError> {
        for _ in 0..(1u32 << 16) {
            if dir == anc {
                return Ok(true);
            }
            if dir == ROOT_OBJ {
                return Ok(false);
            }
            dir = self.parent(dir)?;
        }
        Err(FsError::InvalidInode { obj: dir })
    }

    /// Byter namn på (och flyttar) `from` i `from_dir` till `to` i `to_dir`, som `rename(2)`:
    /// finns `to` ersätts det (en fil av en fil, en tom katalog av en katalog). Allt kontrolleras
    /// innan något ändras, så ett fel lämnar allt orört.
    fn rename(
        &mut self,
        from_dir: u64,
        from: &[u8],
        to_dir: u64,
        to: &[u8],
    ) -> Result<(), FsError> {
        let src = self.lookup(from_dir, from)?.ok_or(FsError::NoSuchName)?;
        check_name(to)?;
        self.dir(to_dir)?;
        if from_dir == to_dir && from == to {
            return Ok(());
        }
        if src.kind == ObjKind::Dir && self.is_under(to_dir, src.obj)? {
            return Err(FsError::InvalidRename);
        }
        let victim = self.lookup(to_dir, to)?;
        if let Some(v) = &victim {
            if v.obj == src.obj {
                // Två namn på samma fil: som rename(2), ingenting händer.
                return Ok(());
            }
            match (src.kind, v.kind) {
                (ObjKind::Dir, ObjKind::File | ObjKind::Symlink) => {
                    return Err(FsError::NotADirectory { obj: v.obj });
                }
                (ObjKind::File | ObjKind::Symlink, ObjKind::Dir) => {
                    return Err(FsError::IsADirectory { obj: v.obj });
                }
                (ObjKind::Dir, ObjKind::Dir) if !self.is_empty_dir(v.obj)? => {
                    return Err(FsError::NotEmpty { obj: v.obj });
                }
                _ => {}
            }
        }
        // Ryms den nya posten i sin hink (efter att det som försvinner ur den tagits bort)?
        let (hf, ht) = (name_hash(&self.st.salt, from), name_hash(&self.st.salt, to));
        let mut b = self.bucket(to_dir, ht)?;
        b.retain(|e| e.name != to && !(from_dir == to_dir && hf == ht && e.name == from));
        b.push(DirEntry {
            name: to.to_vec(),
            obj: src.obj,
            kind: src.kind,
        });
        check_bucket(&b)?;

        // Ändringarna.
        if let Some(v) = victim {
            self.take_entry(to_dir, to)?;
            match v.kind {
                ObjKind::File | ObjKind::Symlink => self.drop_link(v.obj)?,
                ObjKind::Dir => self.destroy(v.obj)?,
            }
        }
        self.take_entry(from_dir, from)?;
        self.add_entry(
            to_dir,
            DirEntry {
                name: to.to_vec(),
                obj: src.obj,
                kind: src.kind,
            },
        )?;
        if src.kind == ObjKind::Dir && from_dir != to_dir {
            self.t()
                .insert(parent_key(src.obj), &to_dir.to_le_bytes())?;
        }
        let mut ino = self.stat(src.obj)?;
        ino.ctime_ns = self.now_ns;
        self.put_inode(src.obj, &ino)?;
        self.touch_dir(from_dir)?;
        if to_dir != from_dir {
            self.touch_dir(to_dir)?;
        }
        Ok(())
    }

    /// Alla poster i `dir`, i hashordning (stabil mellan anrop så länge katalogen inte ändras).
    fn read_dir(&mut self, dir: u64) -> Result<Vec<DirEntry>, FsError> {
        self.dir(dir)?;
        let mut out = Vec::new();
        for (k, raw) in self
            .t()
            .range(dirent_key(dir, 0), dirent_key(dir, u64::MAX), usize::MAX)?
        {
            out.extend(
                decode_bucket(&raw, k.off, &self.st.salt).ok_or(FsError::InvalidDirent { dir })?,
            );
        }
        Ok(out)
    }

    /// Objektet för en absolut sökväg (`/a/b`). Tomma delar och `.` hoppas över, `..` går till
    /// föräldern.
    fn resolve(&mut self, path: &[u8]) -> Result<u64, FsError> {
        if path.first() != Some(&b'/') {
            return Err(FsError::InvalidName);
        }
        let mut cur = ROOT_OBJ;
        for part in path.split(|&c| c == b'/') {
            match part {
                // TFS-016: as in Unix, `/file/` and `/file/.` need a directory.
                b"" | b"." => {
                    self.dir(cur)?;
                }
                b".." => cur = self.parent(cur)?,
                name => {
                    cur = self.lookup(cur, name)?.ok_or(FsError::NoSuchName)?.obj;
                }
            }
        }
        Ok(cur)
    }
}

/// Kontrollerar att en hink ryms i ett lövvärde. Anropas innan något ändras.
#[expect(
    clippy::arithmetic_side_effects,
    reason = "names of at most 255 bytes that are in memory"
)]
fn check_bucket(entries: &[DirEntry]) -> Result<(), FsError> {
    let len: usize = entries.iter().map(|e| e.name.len() + 10).sum();
    if len > MAX_VALUE {
        return Err(FsError::BucketFull);
    }
    Ok(())
}

/// Test-only fault injection for paths no device failure can reach: `create_volume` touches
/// every key it changes before the first insert, so its inserts never read from the device and
/// its rollback after an early insert cannot be provoked from outside (TFS-023).
#[cfg(test)]
mod fault {
    use crate::dev::IoError;
    use crate::tree::TreeError;
    use core::cell::Cell;

    std::thread_local! {
        static FAIL_AT: Cell<Option<u32>> = const { Cell::new(None) };
    }

    /// Makes the next [`check`] of `step` fail once (`None` turns it off).
    pub fn fail_at(step: Option<u32>) {
        FAIL_AT.set(step);
    }

    /// Fails like a dead device if [`fail_at`] chose this step.
    pub fn check(step: u32) -> Result<(), TreeError> {
        if FAIL_AT.get() == Some(step) {
            FAIL_AT.set(None);
            return Err(TreeError::Io(IoError::Medium { block: 0 }));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{IoError, MemDevice};

    /// Everything that changes an object or the names in it is noted, and nothing else is.
    #[test]
    fn changes_are_noted() {
        let mut fs = Fs::create(MemDevice::new(1024), [0x77; 16], [0x88; 16], false).unwrap();
        let vol = fs
            .create_volume(b"work", [2; 16], [0x5a; SALT_SIZE])
            .unwrap();
        let other = fs
            .create_volume(b"other", [3; 16], [0x5b; SALT_SIZE])
            .unwrap();
        fs.mkdir(vol, ROOT_OBJ, b"before").unwrap();
        assert!(fs.take_noted().is_empty());
        fs.note_changes(vol);
        let mut noted = |change: &dyn Fn(&mut Fs<_>) -> u64| {
            let node = change(&mut fs);
            let mut noted = fs.take_noted();
            noted.sort_unstable();
            noted.dedup();
            (node, noted)
        };
        let (folder, found) = noted(&|fs| fs.mkdir(vol, ROOT_OBJ, b"folder").unwrap());
        assert_eq!(found, [ROOT_OBJ, folder]);
        let (file, found) = noted(&|fs| fs.create_at(vol, folder, b"file", None).unwrap());
        assert_eq!(found, [folder, file]);
        let change = |f: &dyn Fn(&mut Fs<_>) -> Result<(), FsError>, fs: &mut Fs<_>| {
            f(fs).unwrap();
            0
        };
        let mut check = |f: &dyn Fn(&mut Fs<_>) -> Result<(), FsError>, expected: &[u64]| {
            assert_eq!(noted(&|fs| change(f, fs)).1, expected);
        };
        check(&|fs| fs.write(vol, file, 0, b"text"), &[file]);
        check(&|fs| fs.truncate(vol, file, 1), &[file]);
        check(
            &|fs| fs.link(vol, ROOT_OBJ, b"second", file),
            &[ROOT_OBJ, file],
        );
        check(
            &|fs| fs.rename(vol, folder, b"file", ROOT_OBJ, b"third"),
            &[ROOT_OBJ, folder, file],
        );
        check(&|fs| fs.unlink(vol, ROOT_OBJ, b"second"), &[ROOT_OBJ, file]);
        check(
            &|fs| fs.rmdir(vol, ROOT_OBJ, b"folder"),
            &[ROOT_OBJ, folder],
        );
        check(&|fs| fs.stat(vol, file).map(drop), &[]);
        check(&|fs| fs.commit().map(drop), &[]);
        check(&|fs| fs.mkdir(other, ROOT_OBJ, b"x").map(drop), &[]);
    }

    /// TFS-023: `create_volume` failing before or after each of its inserts (subtree contents,
    /// volume record, space record, pool metadata) rolls every one back: a later commit and a
    /// remount succeed, the pool's tree is as before and the volume can still be created.
    #[test]
    fn create_volume_rolls_back_after_each_insert() {
        const SALT: [u8; SALT_SIZE] = [0x5a; SALT_SIZE];
        for step in 0..=4 {
            let mut fs = Fs::create(MemDevice::new(1024), [0x77; 16], [0x88; 16], false).unwrap();
            fs.commit().unwrap();
            // The whole pool tree; `scan` stops at subtrees, so this runs before any volume.
            let before = fs.tree().scan().unwrap();

            fault::fail_at(Some(step));
            assert_eq!(
                fs.create_volume(b"work", [2; 16], SALT),
                Err(FsError::Tree(TreeError::Io(IoError::Medium { block: 0 }))),
                "step {step}"
            );
            fault::fail_at(None);
            assert!(!fs.aborted, "step {step}: rollback itself failed");
            assert_eq!(fs.tree().scan().unwrap(), before, "step {step}: in memory");
            assert!(fs.volumes().unwrap().is_empty(), "step {step}");
            fs.commit().unwrap();

            let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
            assert_eq!(
                fs.tree().scan().unwrap(),
                before,
                "step {step}: after remount"
            );
            assert!(
                fs.volumes().unwrap().is_empty(),
                "step {step}: partial volume"
            );
            let work = fs.create_volume(b"work", [2; 16], SALT).unwrap();
            assert_eq!(work, VolId(1), "step {step}: volume number not reused");
            fs.commit().unwrap();
            let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
            assert_eq!(fs.volumes().unwrap().len(), 1, "step {step}");
            assert_eq!(fs.resolve(work, b"/").unwrap(), ROOT_OBJ, "step {step}");
        }
    }

    fn same_hash(_: &[u8]) -> u64 {
        7
    }

    /// Volume record flags (format v0.14): system and encryption off each decode, together
    /// they are refused (the system volume is always encrypted), and unknown bits are refused.
    #[test]
    fn volume_record_flags() {
        let rec = |flags| encode_vol_record(b"v", &[1; 16], &[2; SALT_SIZE], 0, flags);
        for f in [0, VOL_FLAG_SYSTEM, VOL_FLAG_PLAIN] {
            assert_eq!(decode_vol_record(&rec(f)).map(|r| r.flags), Some(f));
        }
        for f in [VOL_FLAG_SYSTEM | VOL_FLAG_PLAIN, 4, 0x80] {
            assert!(decode_vol_record(&rec(f)).is_none(), "flags {f}");
        }
        let mut b = rec(0);
        b[4] = 1;
        assert!(decode_vol_record(&b).is_none(), "reserved");
    }

    fn e(name: &[u8], obj: u64, kind: ObjKind) -> DirEntry {
        DirEntry {
            name: name.to_vec(),
            obj,
            kind,
        }
    }

    /// Hinkar med flera poster (samma hash): kodning, sortering, kanonisk form och storlek.
    #[test]
    fn bucket_with_collisions() {
        let v = vec![
            e(b"a", 2, ObjKind::File),
            e(b"bb", 3, ObjKind::Dir),
            e(&[b'z'; 255], u64::MAX, ObjKind::File),
        ];
        let b = encode_bucket(&v);
        assert_eq!(b.len(), (1 + 1 + 9) + (1 + 2 + 9) + (1 + 255 + 9));
        assert_eq!(decode_bucket_with(&b, 7, &same_hash), Some(v.clone()));
        assert_eq!(decode_bucket_with(&b, 8, &same_hash), None, "fel hash");
        // Fel ordning, dubbletter, tom hink och avhuggen post avvisas.
        let rev: Vec<_> = v.iter().rev().cloned().collect();
        assert_eq!(
            decode_bucket_with(&encode_bucket(&rev), 7, &same_hash),
            None
        );
        let dup = vec![v[0].clone(), v[0].clone()];
        assert_eq!(
            decode_bucket_with(&encode_bucket(&dup), 7, &same_hash),
            None
        );
        assert_eq!(decode_bucket_with(&[], 7, &same_hash), None);
        assert_eq!(decode_bucket_with(&b[..b.len() - 1], 7, &same_hash), None);
        // Ogiltig typ, objekt 0/1 och ogiltigt namn.
        for (i, x) in [(10, 9u8), (2, 0)] {
            let mut c = b.clone();
            c[i] = x;
            if i == 2 {
                c[3..10].fill(0);
            }
            assert_eq!(decode_bucket_with(&c, 7, &same_hash), None, "byte {i}");
        }
        let slash = encode_bucket(&[e(b"a/b", 2, ObjKind::File)]);
        assert_eq!(decode_bucket_with(&slash, 7, &same_hash), None);
        // Fyra namn om 255 byte ryms inte i ett lövvärde (1 024 byte); tre gör det.
        let big: Vec<_> = (0..4u8)
            .map(|i| e(&[b'a' + i; 255], 2, ObjKind::File))
            .collect();
        assert_eq!(check_bucket(&big[..3]), Ok(()));
        assert_eq!(check_bucket(&big), Err(FsError::BucketFull));
    }
}
