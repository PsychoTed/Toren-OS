// SPDX-License-Identifier: MIT OR Apache-2.0
//! The request handling of `tfs-server`, free of system calls so that it runs in the host
//! tests. One TFS pool with one volume, `home`, served by path: on a disk when there is one
//! (see [`classify`] for which disks it may use), otherwise on a [`MemDevice`].

use crate::access::{self, Access};
use crate::protocol::{
    CLEAR, ENTRY_HEADER, ERR_EXISTS, ERR_INTERNAL, ERR_INVALID_NAME, ERR_INVALID_RENAME,
    ERR_IS_A_DIRECTORY, ERR_IS_A_LINK, ERR_MALFORMED, ERR_NO_SPACE, ERR_NOT_A_DIRECTORY,
    ERR_NOT_EMPTY, ERR_NOT_FOUND, ERR_NOT_KEPT, FAILURE, KIND_DIR, KIND_FILE, KIND_LINK, LIST,
    LOWEST_SECURITY, MAPPED_BYTES, MKDIR, POOL_STATE, READ, REMOVE, RENAME, STATE_OPEN,
    STATE_OPEN_ENCRYPTED, STATE_RAM, SYSTEM_OWN, SYSTEM_RAN, UPDATE_NOTES, UPDATE_NOTES_LEN, WRITE,
};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};
use tfs::crypto::Entropy;
use tfs::dev::{BlockDevice, IoError, MemDevice};
use tfs::format::{BLOCK_SIZE, LABEL_MAGIC};
use tfs::fs::{DirEntry, Fs, FsError, ObjKind, ROOT_OBJ, SALT_SIZE, VolId, VolumeOptions};
use tfs::keys::{Argon2Params, Keystore, Secret, UnlockLimits};
use tfs::tree::TreeError;

#[path = "changes.rs"]
mod changes;
#[path = "doors.rs"]
pub mod doors;
#[path = "gate.rs"]
pub mod gate;
#[path = "home.rs"]
mod home;
#[path = "kept.rs"]
pub mod kept;
#[path = "lowest.rs"]
mod lowest;
#[path = "mapped.rs"]
pub mod mapped;
#[path = "objects.rs"]
pub mod objects;
#[path = "picked.rs"]
mod picked;
#[path = "shipped.rs"]
pub mod shipped;
#[path = "starts.rs"]
mod starts;
#[path = "told.rs"]
pub mod told;
#[path = "trash.rs"]
mod trash;
#[path = "trees.rs"]
pub mod trees;
#[cfg(test)]
#[path = "trees_tests.rs"]
mod trees_tests;
#[path = "under_key.rs"]
mod under_key;

/// The RAM pool: 2048 blocks of 4 KiB (8 MiB). About 4 MiB of it holds file data; the rest is
/// TFS's fixed areas and reserve (measured 2026-12-15: 4 MiB pools hold only about 1 MiB).
pub const POOL_BLOCKS: u64 = 2048;

/// Chunk size of the files the service creates: 16 KiB. Every write rewrites its chunks whole
/// (copy-on-write) and freed blocks wait 32 commits, so with one commit per request small
/// appends fill an 8 MiB pool at 48% of it with 128 KiB chunks and at 76% with 16 KiB
/// (John's choice, 2026-12-15; reports/tfs-capacity-8mib.md in the project files).
pub const CHUNK_LOG2: u8 = 14;

/// The chunk that was read last. TFS reads and checks a chunk whole, but a request asks for at
/// most a message of it: without this, reading a file in order reads every chunk about five times.
///
/// Whatever may change a file forgets it first ([`Service::settle`], [`Service::drop_changes`]).
#[derive(Default)]
struct LastRead {
    obj: u64,
    /// Where in the file `data` begins.
    start: u64,
    /// Empty: nothing is kept. Shorter than a chunk: the file ends there.
    data: Vec<u8>,
}

/// The folder that was listed last through `LIST_BELOW`, sorted: a large folder takes many
/// messages, and each would read and sort it whole. Forgotten together with [`LastRead`].
#[derive(Default)]
struct LastList {
    dir: u64,
    /// `None`: nothing is kept.
    entries: Option<Vec<DirEntry>>,
}

/// The volume the service creates and serves.
pub const VOLUME: &[u8] = b"home";

/// Files the volume starts with.
const SEED: &[(&[u8], &[u8])] = &[(
    b"/readme.txt",
    b"Welcome to Toren OS!\n\
      \n\
      This is a kernel written from scratch in Rust.\n\
      No Linux under the hood, no DOS, just your code.\n\
      \n\
      Files live in TFS, the Toren File System: on a disk when Toren\n\
      finds one it may use, otherwise in RAM (gone after a restart).\n\
      Try 'ls', 'cat', 'write', 'mkdir' and 'rm'. 'lang sv' switches to Swedish.\n",
)];

pub struct Service<D: BlockDevice = MemDevice> {
    /// `None` only if a remount failed: every request then fails.
    fs: Option<Fs<D>>,
    vol: VolId,
    /// The pool is encrypted (key slots). Such a pool is never mounted again without a
    /// secret, so a failed superblock write leaves the service failing closed (see
    /// [`Service::finish`]).
    sealed: bool,
    /// The pool is on a disk ([`Service::set_on_disk`]).
    on_disk: bool,
    /// Per-object grants for `tfs-powerbox` ([`objects`]): in memory only, gone at restart.
    grants: objects::Grants,
    /// Clients that work in a folder by object number ([`trees`]).
    trees: trees::Trees,
    last_read: LastRead,
    last_list: LastList,
    /// What `/system/assets` shows ([`shipped`]).
    assets: Vec<shipped::Asset>,
    /// 32 random bytes for a new volume ([`changes`]), if there are any to be had.
    random: fn() -> Option<[u8; 32]>,
    /// The user's own files instead of the shipped ones ([`changes`]), in the order of `assets`.
    changed: Vec<Option<changes::Changed>>,
    /// Show those files. Off in a start without the user's changes.
    use_changes: bool,
    /// Do not show them: the desktop did not start with them ([`starts`]).
    skipped: bool,
    /// Takes a line for the system log.
    logger: fn(&str),
    /// Who may change the system ([`gate`]).
    gate: gate::Gate,
    /// The request being answered may go into the apps' private data (`objects.rs`).
    apps_open: bool,
    /// Nanoseconds of a clock that only goes forward.
    clock: fn() -> u64,
}

/// The secrets of a new encrypted pool (docs/CRYPTO.md, "Key slots"). The recovery key is
/// always there; a password slot is optional.
#[allow(dead_code)] // made by the installer, which shares this file
pub struct NewKeys<'a> {
    /// The 256-bit recovery key (shown to the user as 24 words, `tfs::words`).
    pub recovery: &'a [u8; 32],
    /// A password and its Argon2id cost.
    pub password: Option<(&'a [u8], Argon2Params)>,
}

/// Why [`Service::unlock`] failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockError {
    /// No slot of the secret's kind opened with it.
    WrongSecret,
    /// Every password slot needs more Argon2id memory or passes than this computer may spend
    /// (or the memory could not be had).
    Cost,
    /// Anything else: the pool is not encrypted, damaged, or the disk failed.
    Mount,
}

/// An `UNLOCK` payload (`protocol::UNLOCK`): the secret, borrowed from the request.
pub fn parse_unlock(payload: &[u8]) -> Result<Secret<'_>, Code> {
    use crate::protocol::{MAX_PASSWORD, SECRET_PASSWORD, SECRET_RECOVERY};
    match payload.split_first() {
        Some((&SECRET_RECOVERY, key)) => Ok(Secret::Recovery(
            <&[u8; 32]>::try_from(key).map_err(|_| ERR_MALFORMED)?,
        )),
        Some((&SECRET_PASSWORD, password)) if password.len() <= MAX_PASSWORD => {
            Ok(Secret::Password(password))
        }
        _ => Err(ERR_MALFORMED),
    }
}

/// The protocol error code for a failed unlock.
pub fn unlock_code(e: UnlockError) -> Code {
    match e {
        UnlockError::WrongSecret => crate::protocol::ERR_WRONG_SECRET,
        UnlockError::Cost => crate::protocol::ERR_UNLOCK_COST,
        UnlockError::Mount => ERR_INTERNAL,
    }
}

/// Whether the TFS pool on `dev` is encrypted (has key slots) and so needs
/// [`Service::unlock`]. Reads the labels, the superblock ring and the key area's first blocks;
/// writes nothing. A pool that cannot be read at all counts as not encrypted: [`Service::mount`]
/// then refuses it.
pub fn sealed<D: BlockDevice>(dev: &mut D) -> bool {
    tfs::pool::Pool::open(dev).is_ok_and(|(mut pool, _)| pool.has_key_area().unwrap_or(false))
}

/// Argon2id cost for a new password slot, from the memory this computer may spend on it
/// (`budget_kib`, see `tfs-server`'s `argon2-kib` argument): the default 1 GiB and 3 passes
/// when that fits, else the largest power of two that does, never below the floor
/// ([`Argon2Params::MIN`]). `None` when even the floor does not fit.
#[allow(dead_code)] // the installer's
pub fn password_params(budget_kib: u32) -> Option<Argon2Params> {
    if budget_kib < Argon2Params::MIN.m_kib {
        return None;
    }
    let fit = 1u32 << (31 - budget_kib.leading_zeros());
    Some(Argon2Params {
        m_kib: fit.min(Argon2Params::DEFAULT.m_kib),
        ..Argon2Params::DEFAULT
    })
}

/// The most a password may cost on a disk that is moved between computers (a USB disk or stick). A computer spends at
/// most half its free memory on checking one, so this opens with about 600 MiB of free memory (DOS-333).
#[allow(dead_code)] // the installer's
pub const PORTABLE_KIB: u32 = 256 * 1024;

/// The unlock budget for `budget_kib` of Argon2id memory: at most the default passes.
pub fn unlock_limits(budget_kib: u32) -> UnlockLimits {
    UnlockLimits {
        max_memory_kib: budget_kib,
        max_passes: Argon2Params::DEFAULT.t,
    }
}

/// The first bytes of block 0 of a disk that its owner has given to Toren to format (a test or
/// scratch disk). Any other disk is formatted only if it is [`DiskKind::Blank`].
pub const SCRATCH_MAGIC: &[u8] = b"TOREN-SCRATCH-DISK";

/// The blocks at each end of a disk that [`classify`] reads: 1 MiB. Partition tables (MBR,
/// GPT and its backup at the disk's end) and the signatures of common file systems (FAT,
/// NTFS, ext2/3/4, XFS, Btrfs, ISO 9660, ZFS labels, LVM, swap) all lie in the first or last
/// megabyte.
pub const PROBE_BLOCKS: u64 = 256;

/// What a disk holds, as far as the service needs to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskKind {
    /// A TFS label at either end: mount it, never format it.
    Tfs,
    /// Block 0 starts with [`SCRATCH_MAGIC`]: may be formatted.
    Scratch,
    /// The first and last [`PROBE_BLOCKS`] are all zero: may be formatted.
    Blank,
    /// Anything else (a partition table, another file system, unknown data): left alone.
    Other,
}

/// Look at both ends of `dev` and say what it holds. Reads at most 2 × [`PROBE_BLOCKS`]
/// blocks, one at a time, and writes nothing.
pub fn classify<D: BlockDevice>(dev: &mut D) -> Result<DiskKind, IoError> {
    const BLOCK: usize = tfs::format::BLOCK_SIZE;
    let blocks = dev.block_count();
    let mut buf = vec![0u8; BLOCK];
    let mut zero = true;
    let mut scratch = false;
    let head = 0..PROBE_BLOCKS.min(blocks);
    let tail = blocks.saturating_sub(PROBE_BLOCKS).max(head.end)..blocks;
    for block in head.chain(tail) {
        dev.read(block, &mut buf)?;
        if (block == 0 || block == blocks - 1) && buf.starts_with(&LABEL_MAGIC) {
            return Ok(DiskKind::Tfs);
        }
        if block == 0 && buf.starts_with(SCRATCH_MAGIC) {
            scratch = true;
        }
        zero &= buf.iter().all(|&b| b == 0);
    }
    Ok(if scratch {
        DiskKind::Scratch
    } else if zero && blocks > 0 {
        DiskKind::Blank
    } else {
        DiskKind::Other
    })
}

/// An error code for the client (`protocol::ERR_*`).
type Code = u32;

fn code(e: FsError) -> Code {
    match e {
        FsError::NotFound { .. } | FsError::NoSuchName => ERR_NOT_FOUND,
        FsError::Exists => ERR_EXISTS,
        FsError::NotADirectory { .. } | FsError::WrongType { .. } => ERR_NOT_A_DIRECTORY,
        FsError::IsADirectory { .. } => ERR_IS_A_DIRECTORY,
        FsError::NotEmpty { .. } => ERR_NOT_EMPTY,
        FsError::PoolFull
        | FsError::QuotaExceeded { .. }
        | FsError::FileTooLarge
        | FsError::NoObjectNumbers
        | FsError::BucketFull => ERR_NO_SPACE,
        FsError::InvalidName | FsError::InvalidLinkTarget => ERR_INVALID_NAME,
        FsError::InvalidRename => ERR_INVALID_RENAME,
        _ => ERR_INTERNAL,
    }
}

/// A `FAILURE` reply with `code`.
fn failure(out: &mut [u8], code: Code) -> (u32, usize) {
    if let Some(b) = out.get_mut(..4) {
        b.copy_from_slice(&code.to_le_bytes());
    }
    (FAILURE, 4)
}

/// Split an absolute path into its parent directory and last name. `/a/b` gives (`/a`, `b`);
/// the root itself has no name and is refused, as are `.` and `..` as the last name.
fn split(path: &[u8]) -> Result<(&[u8], &[u8]), Code> {
    let path = path.strip_suffix(b"/").unwrap_or(path);
    let i = path.iter().rposition(|&b| b == b'/').ok_or(ERR_MALFORMED)?;
    let (parent, name) = (&path[..i.max(1)], &path[i + 1..]);
    if name.is_empty() || name == b"." || name == b".." {
        return Err(ERR_INVALID_NAME);
    }
    Ok((parent, name))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// A path in a request: absolute.
fn path(b: &[u8]) -> Result<&[u8], Code> {
    if b.first() == Some(&b'/') {
        Ok(b)
    } else {
        Err(ERR_MALFORMED)
    }
}

/// A parsed request. Its paths are the ones checked and the ones used.
enum Request<'a> {
    List {
        start: usize,
        path: &'a [u8],
    },
    Read {
        offset: u64,
        path: &'a [u8],
    },
    Write {
        offset: u64,
        path: &'a [u8],
        data: &'a [u8],
    },
    Mkdir(&'a [u8]),
    Remove(&'a [u8]),
    Clear(&'a [u8]),
    Rename {
        from: &'a [u8],
        to: &'a [u8],
    },
}

impl<'a> Request<'a> {
    fn parse(op: u32, payload: &'a [u8]) -> Result<Self, Code> {
        // `u16 length` + that many bytes, then the rest.
        let counted = |payload: &'a [u8]| -> Result<(&'a [u8], &'a [u8]), Code> {
            let len = payload.get(..2).ok_or(ERR_MALFORMED)?;
            let end = 2 + u16::from_le_bytes([len[0], len[1]]) as usize;
            Ok((payload.get(2..end).ok_or(ERR_MALFORMED)?, &payload[end..]))
        };
        Ok(match op {
            LIST => Request::List {
                start: u32_at(payload, 0).ok_or(ERR_MALFORMED)? as usize,
                path: path(&payload[4..])?,
            },
            READ => Request::Read {
                offset: u64_at(payload, 0).ok_or(ERR_MALFORMED)?,
                path: path(&payload[8..])?,
            },
            WRITE => {
                let offset = u64_at(payload, 0).ok_or(ERR_MALFORMED)?;
                let (p, data) = counted(&payload[8..])?;
                Request::Write {
                    offset,
                    path: path(p)?,
                    data,
                }
            }
            MKDIR => Request::Mkdir(path(payload)?),
            REMOVE => Request::Remove(path(payload)?),
            CLEAR => Request::Clear(path(payload)?),
            RENAME => {
                let (from, to) = counted(payload)?;
                Request::Rename {
                    from: path(from)?,
                    to: path(to)?,
                }
            }
            _ => return Err(ERR_MALFORMED),
        })
    }

    fn paths(&self) -> (&'a [u8], Option<&'a [u8]>) {
        match *self {
            Request::List { path, .. }
            | Request::Read { path, .. }
            | Request::Write { path, .. }
            | Request::Mkdir(path)
            | Request::Remove(path)
            | Request::Clear(path) => (path, None),
            Request::Rename { from, to } => (from, Some(to)),
        }
    }
}

/// Nodes of the file tree that stay in memory, 4 KiB each, at least: a disk with Wine and what it runs on reads some of them
/// again and again while a Windows program starts, when there are only 128.
const NODES: usize = 1024;
/// So much of the computer's memory can be used for more ([`node_memory`]), one part in this many.
const NODES_SHARE: u64 = 32;
/// The most nodes that stay.
static NODE_LIMIT: AtomicUsize = AtomicUsize::new(NODES);

/// What is opened from now on can keep more nodes in a computer that has `bytes` of memory to spare. Firefox needs more than [`NODES`] in a start: each
/// time it started, the third time too, a thousand were read from the disk.
#[allow(dead_code)] // the installer, which shares this file, writes more than it reads
pub fn node_memory(bytes: u64) {
    let nodes = bytes / NODES_SHARE / BLOCK_SIZE as u64;
    let nodes = usize::try_from(nodes).unwrap_or(usize::MAX);
    NODE_LIMIT.store(nodes.max(NODES), Ordering::Relaxed);
}

/// The pool in memory has fewer nodes: memory is what it is short of.
fn cache_nodes<D: BlockDevice>(fs: &mut Fs<D>) {
    let blocks = usize::try_from(fs.tree().space().region().len / 16).unwrap_or(usize::MAX);
    let limit = NODE_LIMIT.load(Ordering::Relaxed);
    fs.tree().cache_nodes(blocks.clamp(128, limit));
}

/// The pool and device UUIDs from the first and second half of `seed`.
fn uuids(seed: &[u8; 32]) -> ([u8; 16], [u8; 16]) {
    let mut pool_uuid = [0; 16];
    let mut device_uuid = [0; 16];
    pool_uuid.copy_from_slice(&seed[..16]);
    device_uuid.copy_from_slice(&seed[16..]);
    (pool_uuid, device_uuid)
}

#[cfg(test)]
impl Service<MemDevice> {
    /// A new RAM pool of `blocks` 4 KiB blocks (see [`Service::create`]).
    pub fn new(blocks: u64, seed: [u8; 32], now_ns: u64) -> Result<Self, FsError> {
        Self::create(MemDevice::new(blocks), seed, now_ns)
    }
}

impl<D: BlockDevice> Service<D> {
    /// Format `device` as a new pool with the `home` volume and the seed files. `seed` gives
    /// the pool and volume UUIDs and the directory-hash salt. Callers check with [`classify`]
    /// that the device may be formatted.
    pub fn create(device: D, seed: [u8; 32], now_ns: u64) -> Result<Self, FsError> {
        let (pool_uuid, device_uuid) = uuids(&seed);
        let fs = Fs::create(device, pool_uuid, device_uuid, false)?;
        Self::populate(fs, &seed, now_ns, false)
    }

    /// Format `device` as a new encrypted pool (format v0.13 key slots): a random master key
    /// wrapped by the recovery key and, if given, a password; then the `home` volume and the
    /// seed files, as [`create`](Self::create). `entropy` must be a hardware-seeded source:
    /// it makes the master key and every block key.
    #[allow(dead_code)] // the installer's
    pub fn create_sealed(
        device: D,
        seed: [u8; 32],
        keys: NewKeys<'_>,
        mut entropy: Box<dyn Entropy + Send>,
        now_ns: u64,
    ) -> Result<Self, FsError> {
        let (pool_uuid, device_uuid) = uuids(&seed);
        let keys_err = |e| FsError::Tree(TreeError::Keys(e));
        let mut keystore =
            Keystore::create(pool_uuid, keys.recovery, &mut *entropy).map_err(keys_err)?;
        if let Some((password, params)) = keys.password {
            keystore
                .add_slot(Secret::Password(password), Some(params), &mut *entropy)
                .map_err(keys_err)?;
        }
        let fs = Fs::create_sealed(device, pool_uuid, device_uuid, false, keystore, entropy)?;
        Self::populate(fs, &seed, now_ns, true)
    }

    fn populate(
        mut fs: Fs<D>,
        seed: &[u8; 32],
        now_ns: u64,
        sealed: bool,
    ) -> Result<Self, FsError> {
        let mut volume_uuid = uuids(seed).0;
        volume_uuid[15] ^= 1;
        // Derived from `seed` only (no fixed bytes): see `seed()` in main.rs for where it comes from.
        let salt: [u8; SALT_SIZE] =
            core::array::from_fn(|i| seed[i % seed.len()].rotate_left(i as u32 % 8) ^ i as u8);
        fs.set_time(now_ns);
        // The volume holds the user's files and the settings: marked as the system volume in
        // a sealed pool, so it can never be switched to unencrypted. Unencrypted pools keep
        // the record they always had.
        let options = VolumeOptions {
            system: sealed,
            ..VolumeOptions::default()
        };
        let vol = fs.create_volume_with(VOLUME, volume_uuid, salt, options)?;
        fs.commit()?;
        cache_nodes(&mut fs);
        let mut service = Service {
            fs: Some(fs),
            vol,
            sealed,
            on_disk: false,
            grants: objects::Grants::default(),
            trees: trees::Trees::default(),
            last_read: LastRead::default(),
            last_list: LastList::default(),
            assets: Vec::new(),
            random: || None,
            changed: Vec::new(),
            use_changes: true,
            skipped: false,
            logger: |_| {},
            gate: gate::Gate::default(),
            apps_open: false,
            // Nothing is ever unlocked by a clock that has reached the end.
            clock: || u64::MAX,
        };
        for (path, data) in SEED {
            service.write(path, 0, data).map_err(|_| FsError::Aborted)?;
        }
        Ok(service)
    }

    /// Mount the unencrypted pool on `device` and its `home` volume. An encrypted pool gives
    /// `FsError::Tree(TreeError::Locked)` (check first with [`sealed`]): mount it with
    /// [`unlock`](Self::unlock).
    pub fn mount(device: D, now_ns: u64) -> Result<Self, FsError> {
        let (fs, _) = Fs::open(device, false)?;
        Self::serve(fs, now_ns, false)
    }

    /// Mount the encrypted pool on `device` with `secret`, spending at most `limits` on a
    /// password slot. A wrong secret (or another key area error) gives `device` back for the
    /// next attempt; later errors consume it.
    pub fn unlock(
        device: D,
        secret: Secret<'_>,
        limits: UnlockLimits,
        entropy: Box<dyn Entropy + Send>,
        now_ns: u64,
    ) -> Result<Self, (UnlockError, Option<D>)> {
        use tfs::keys::KeysError;
        match Fs::try_unlock(device, false, secret, limits, entropy) {
            Ok((fs, _)) => Self::serve(fs, now_ns, true).map_err(|_| (UnlockError::Mount, None)),
            Err((FsError::Tree(TreeError::Keys(KeysError::WrongSecret)), device)) => {
                Err((UnlockError::WrongSecret, device))
            }
            // Argon2id fails only when its memory cannot be had: also a cost problem.
            Err((
                FsError::Tree(TreeError::Keys(KeysError::UnlockCostExceeded | KeysError::Kdf)),
                device,
            )) => Err((UnlockError::Cost, device)),
            Err((_, device)) => Err((UnlockError::Mount, device)),
        }
    }

    fn serve(mut fs: Fs<D>, now_ns: u64, sealed: bool) -> Result<Self, FsError> {
        fs.set_time(now_ns);
        let vol = fs.volume_by_name(VOLUME)?.ok_or(FsError::NoSuchName)?;
        cache_nodes(&mut fs);
        let mut service = Service {
            fs: Some(fs),
            vol,
            sealed,
            on_disk: false,
            grants: objects::Grants::default(),
            trees: trees::Trees::default(),
            last_read: LastRead::default(),
            last_list: LastList::default(),
            assets: Vec::new(),
            random: || None,
            changed: Vec::new(),
            use_changes: true,
            skipped: false,
            logger: |_| {},
            gate: gate::Gate::default(),
            apps_open: false,
            // Nothing is ever unlocked by a clock that has reached the end.
            clock: || u64::MAX,
        };
        service.clean_up();
        Ok(service)
    }

    /// Whether to show the user's own files instead of the shipped ones. Call before
    /// [`Self::show_assets`].
    #[allow(dead_code)] // the installer shows none
    pub fn use_changes(&mut self, use_changes: bool) {
        self.use_changes = use_changes;
    }

    /// A clock that only goes forward, in nanoseconds. Without one nothing can be unlocked.
    #[allow(dead_code)] // the installer unlocks nothing
    pub fn set_clock(&mut self, clock: fn() -> u64) {
        self.clock = clock;
    }

    /// Where lines for the system log go, each with a line break.
    #[allow(dead_code)] // the installer logs none
    pub fn set_logger(&mut self, logger: fn(&str)) {
        self.logger = logger;
    }

    fn log(&self, text: core::fmt::Arguments<'_>) {
        (self.logger)(&alloc::format!("tfs-server: {text}\n"));
    }

    /// Where the service gets random bytes from.
    #[allow(dead_code)] // the installer makes no more volumes
    pub fn set_random(&mut self, random: fn() -> Option<[u8; 32]>) {
        self.random = random;
    }

    /// The pool is encrypted.
    #[cfg(test)]
    pub fn sealed(&self) -> bool {
        self.sealed
    }

    /// The pool is on a disk and not in RAM, so what is written stays. Until this is said, no
    /// passwords are taken.
    #[allow(dead_code)] // the installer takes none
    pub fn set_on_disk(&mut self) {
        self.on_disk = true;
    }

    /// `STATE_*`, of a pool that is open.
    pub fn state(&self) -> u8 {
        match (self.sealed, self.on_disk) {
            (true, _) => STATE_OPEN_ENCRYPTED,
            (false, true) => STATE_OPEN,
            (false, false) => STATE_RAM,
        }
    }

    /// Handle one request (`op`, `payload`) that came through an endpoint with `access` and
    /// write the reply payload into `out`. Returns the reply operation and its length; a failure
    /// is `FAILURE` with a 4-byte code. The request is parsed once, its paths are checked
    /// ([`access::check`]), and only then is it carried out on exactly those paths.
    pub fn handle(
        &mut self,
        access: Access,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
        now_ns: u64,
    ) -> (u32, usize) {
        self.with_room(out, |service, out| {
            service.handle_once(access, op, payload, out, now_ns)
        })
    }

    fn handle_once(
        &mut self,
        access: Access,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
        now_ns: u64,
    ) -> (u32, usize) {
        if !matches!(op, LIST | READ) {
            self.settle();
        }
        if let Some(fs) = &mut self.fs {
            fs.set_time(now_ns);
        }
        if op == SYSTEM_RAN && access == Access::General && payload.is_empty() {
            self.desktop_ran();
            return (op, 0);
        }
        if op == LOWEST_SECURITY && access == Access::Updates && payload.is_empty() {
            return match (self.lowest(), out.first_chunk_mut()) {
                (Ok(number), Some(answer)) => {
                    *answer = number.to_le_bytes();
                    (op, answer.len())
                }
                (result, _) => failure(out, result.err().unwrap_or(ERR_INTERNAL)),
            };
        }
        if op == UPDATE_NOTES && access == Access::Notes {
            if payload.is_empty() {
                return match (self.update_notes(), out.first_chunk_mut()) {
                    (Ok(notes), Some(answer)) => {
                        *answer = notes;
                        (op, answer.len())
                    }
                    (result, _) => failure(out, result.err().unwrap_or(ERR_INTERNAL)),
                };
            }
            let kept = <&[u8; UPDATE_NOTES_LEN]>::try_from(payload)
                .map_err(|_| ERR_MALFORMED)
                .and_then(|notes| self.keep_update_notes(notes));
            return match kept {
                Ok(()) => (op, 0),
                Err(code) => failure(out, code),
            };
        }
        if op == SYSTEM_OWN {
            return match self.own_size(access, payload, out) {
                Ok(len) => (op, len),
                Err(code) => failure(out, code),
            };
        }
        if op == POOL_STATE && access == Access::Secrets && payload.is_empty() && !out.is_empty() {
            out[0] = self.state();
            return (op, 1);
        }
        // Here and not in the client, so that no mistake there puts a password on an open disk.
        let state = self.state();
        let under_key = access == Access::Secrets && state != STATE_OPEN_ENCRYPTED;
        let result = Request::parse(op, payload)
            .and_then(|request| {
                let (first, second) = request.paths();
                match second {
                    Some(second) => access::check(access, op, &[first, second]),
                    None => access::check(access, op, &[first]),
                }?;
                if under_key && state == STATE_RAM && !matches!(op, LIST | READ) {
                    return Err(ERR_NOT_KEPT);
                }
                Ok(request)
            })
            .and_then(|request| match request {
                Request::List { start, path } => self.list(access, start, path, out),
                Request::Read { offset, path } if under_key => {
                    self.read_under_key(offset, path, out)
                }
                Request::Read { offset, path } => self.read(offset, path, out),
                Request::Write { offset, path, data } if under_key => {
                    self.write_under_key(path, offset, data)
                }
                Request::Write { offset, path, data } => self.write(path, offset, data),
                Request::Mkdir(path) => self.mutate(path, |fs, vol, dir, name| {
                    fs.mkdir(vol, dir, name).map(drop)
                }),
                Request::Remove(path) => self.remove(path),
                Request::Clear(path) => self.clear(path, out),
                Request::Rename { from, to } => self.rename(from, to),
            });
        match result {
            Ok(len) => (op, len),
            Err(code) => failure(out, code),
        }
    }

    fn list(
        &mut self,
        access: Access,
        start: usize,
        path: &[u8],
        out: &mut [u8],
    ) -> Result<usize, Code> {
        let dir = self.look(path)?;
        self.list_obj_but(access::hidden(access, path), start, dir, out)
    }

    /// `LIST` of the directory object `dir`.
    fn list_obj(&mut self, start: usize, dir: u64, out: &mut [u8]) -> Result<usize, Code> {
        self.list_obj_but(None, start, dir, out)
    }

    /// As [`Self::list_obj`], as if there were nothing named `hidden`.
    fn list_obj_but(
        &mut self,
        hidden: Option<&[u8]>,
        start: usize,
        dir: u64,
        out: &mut [u8],
    ) -> Result<usize, Code> {
        if self.info(dir)?.kind != ObjKind::Dir {
            return Err(ERR_NOT_A_DIRECTORY);
        }
        let mut entries = self.entries(dir)?;
        entries.retain(|entry| Some(&entry.name[..]) != hidden);
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let total = u32::try_from(entries.len()).map_err(|_| ERR_INTERNAL)?;
        out.get_mut(..4)
            .ok_or(ERR_INTERNAL)?
            .copy_from_slice(&total.to_le_bytes());
        let mut at = 4;
        for e in entries.iter().skip(start) {
            let end = at + ENTRY_HEADER + e.name.len();
            if end > out.len() {
                break;
            }
            let (kind, size) = match e.kind {
                ObjKind::Dir => (KIND_DIR, 0),
                ObjKind::File => (KIND_FILE, self.info(e.obj)?.size),
                ObjKind::Symlink => (KIND_LINK, self.info(e.obj)?.size),
            };
            out[at] = kind;
            out[at + 1] = u8::try_from(e.name.len()).map_err(|_| ERR_INTERNAL)?;
            out[at + 2..at + ENTRY_HEADER].copy_from_slice(&size.to_le_bytes());
            out[at + ENTRY_HEADER..end].copy_from_slice(&e.name);
            at = end;
        }
        Ok(at)
    }

    fn read(&mut self, offset: u64, path: &[u8], out: &mut [u8]) -> Result<usize, Code> {
        let obj = self.look(path)?;
        self.read_obj(offset, obj, out)
    }

    /// `READ` of the object `obj`.
    fn read_obj(&mut self, offset: u64, obj: u64, out: &mut [u8]) -> Result<usize, Code> {
        let info = self.info(obj)?;
        match info.kind {
            ObjKind::File => {}
            ObjKind::Dir => return Err(ERR_IS_A_DIRECTORY),
            ObjKind::Symlink => return Err(ERR_IS_A_LINK),
        }
        let room = out.len().checked_sub(8).ok_or(ERR_INTERNAL)?;
        let len = info.size.saturating_sub(offset).min(room as u64) as usize;
        out[..8].copy_from_slice(&info.size.to_le_bytes());
        if let Some(read) = self.read_changed(obj, offset, &mut out[8..8 + len]) {
            return Ok(8 + read?);
        }
        if let Some(data) = self.shipped_file(obj) {
            let from = offset.min(info.size) as usize;
            out[8..8 + len].copy_from_slice(&data[from..from + len]);
            return Ok(8 + len);
        }
        Ok(8 + self.read_file(obj, offset, &mut out[8..8 + len])?)
    }

    /// Read the file `obj` from `offset`. Returns how much, which is less than asked for only at
    /// the end of the file.
    fn read_file(&mut self, obj: u64, offset: u64, out: &mut [u8]) -> Result<usize, Code> {
        const CHUNK: usize = 1 << CHUNK_LOG2;
        let mut done = 0;
        while done < out.len() {
            let Some(at) = offset.checked_add(done as u64) else {
                break;
            };
            if let Some((pages, within)) = self.trees.mapped.find(obj, at) {
                let (fs, vol) = (self.fs.as_mut().ok_or(ERR_INTERNAL)?, self.vol);
                let size = fs.stat(vol, obj).map_err(code)?.size;
                let len = (out.len() - done).min(MAPPED_BYTES - within);
                let len = size.saturating_sub(at).min(len as u64) as usize;
                if len == 0 {
                    break;
                }
                pages.read(within, &mut out[done..done + len]);
                done += len;
                continue;
            }
            let start = at & !(CHUNK as u64 - 1);
            let last = &self.last_read;
            if last.data.is_empty() || (last.obj, last.start) != (obj, start) {
                let mut data = self.forget_read();
                data.resize(CHUNK, 0);
                let (fs, vol) = self.fs()?;
                let len = fs.read_into(vol, obj, start, &mut data).map_err(code)?;
                data.truncate(len);
                self.last_read = LastRead { obj, start, data };
            }
            let data = &self.last_read.data;
            let rest = data.get((at - start) as usize..).unwrap_or_default();
            let len = rest.len().min(out.len() - done);
            out[done..done + len].copy_from_slice(&rest[..len]);
            done += len;
            if data.len() < CHUNK {
                break;
            }
        }
        Ok(done)
    }

    /// Before a file or a folder may change. Returns the memory, to use again.
    fn forget_read(&mut self) -> Vec<u8> {
        self.last_list.entries = None;
        let mut data = core::mem::take(&mut self.last_read.data);
        data.clear();
        data
    }

    /// Write `data` at `offset`; offset 0 creates the file or truncates it first.
    fn write(&mut self, path: &[u8], offset: u64, data: &[u8]) -> Result<usize, Code> {
        let (parent, name) = split(path)?;
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, parent).map_err(code)?;
        let entry = fs.lookup(vol, dir, name).map_err(code)?;
        if entry.as_ref().is_some_and(|e| e.kind == ObjKind::Symlink) {
            return Err(ERR_IS_A_LINK);
        }
        if let Some(e) = &entry
            && offset == 0
            && e.kind == ObjKind::File
        {
            self.shrink(e.obj, 0)?;
        }
        let (fs, vol) = self.fs()?;
        let mut changed = None;
        let result = (|| {
            let obj = match entry {
                Some(e) if e.kind == ObjKind::Dir => {
                    return Err(FsError::IsADirectory { obj: e.obj });
                }
                Some(e) => e.obj,
                None if offset == 0 => fs.create_at(vol, dir, name, Some(CHUNK_LOG2))?,
                None => return Err(FsError::NoSuchName),
            };
            let from = fs.stat(vol, obj)?.size.min(offset);
            changed = Some((obj, from));
            if offset == 0 {
                fs.truncate(vol, obj, 0)?;
            }
            fs.write(vol, obj, offset, data)
        })();
        let done = self.finish(result)?;
        if let Some((obj, from)) = changed {
            self.reload(obj, from, u64::MAX);
        }
        Ok(done)
    }

    fn remove(&mut self, path: &[u8]) -> Result<usize, Code> {
        let (parent, name) = split(path)?;
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, parent).map_err(code)?;
        self.remove_at(dir, name)
    }

    /// Remove the file, link or empty folder `name` in `dir`.
    fn remove_at(&mut self, dir: u64, name: &[u8]) -> Result<usize, Code> {
        let (fs, vol) = self.fs()?;
        let entry = fs
            .lookup(vol, dir, name)
            .map_err(code)?
            .ok_or(ERR_NOT_FOUND)?;
        let result = match entry.kind {
            ObjKind::Dir => fs.rmdir(vol, dir, name),
            ObjKind::File | ObjKind::Symlink => self.unlink(dir, name, entry.obj).map(drop),
        };
        self.finish(result)
    }

    /// Move `from` to `to` in one transaction, replacing a file at `to` (see `protocol::RENAME`).
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<usize, Code> {
        let (from_parent, from_name) = split(from)?;
        let (to_parent, to_name) = split(to)?;
        let (fs, vol) = self.fs()?;
        let from_dir = fs.resolve(vol, from_parent).map_err(code)?;
        let to_dir = fs.resolve(vol, to_parent).map_err(code)?;
        let result = self.rename_held((from_dir, from_name), (to_dir, to_name));
        self.finish(result.map(drop))
    }

    /// Run `f` on the parent directory and last name of `path`, then commit.
    fn mutate(
        &mut self,
        path: &[u8],
        f: impl FnOnce(&mut Fs<D>, VolId, u64, &[u8]) -> Result<(), FsError>,
    ) -> Result<usize, Code> {
        let (parent, name) = split(path)?;
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, parent).map_err(code)?;
        let result = f(fs, vol, dir, name);
        self.finish(result)
    }

    /// Every changing request is one transaction: commit it, or on any error drop what it
    /// changed in memory ([`Fs::discard`]), so the service keeps working after, say, a full
    /// pool. Only a failed superblock write (which a `MemDevice` never gives, a disk can)
    /// leaves the durable state unknown; then the device is mounted again. A disk whose driver
    /// has failed refuses the remount too, and every later request fails (fail closed).
    fn finish(&mut self, result: Result<(), FsError>) -> Result<usize, Code> {
        let (fs, _) = self.fs()?;
        match result.and_then(|()| fs.commit().map(drop)) {
            Ok(()) => Ok(0),
            Err(e) => {
                // Most are refused before anything changes: whoever starts a program makes its folder each time, and
                // it is there. What was read before is then as true as it was.
                if fs.is_changed() {
                    self.drop_changes();
                }
                Err(code(e))
            }
        }
    }

    /// Drop everything since the last commit.
    fn drop_changes(&mut self) {
        self.forget_read();
        self.trees.kept.clear();
        if self.fs.as_mut().is_some_and(|fs| fs.discard().is_err()) {
            self.remount();
        }
        // Not only what was noted: also what others changed and nobody had saved.
        self.begin_again();
        // It may have been about files that were to be removed.
        self.find_removed();
    }

    #[cfg(test)]
    pub fn keep_no_nodes(&mut self) {
        if let Some(fs) = &mut self.fs {
            fs.tree().cache_nodes(0);
        }
    }

    fn remount(&mut self) {
        let Some(fs) = self.fs.take() else { return };
        // An encrypted pool needs its secret again, which the service never keeps: fail
        // closed until the next boot unlocks it.
        if self.sealed {
            return;
        }
        if let Ok((mut fs, _)) = Fs::open(fs.into_device(), false)
            && let Ok(Some(vol)) = fs.volume_by_name(VOLUME)
        {
            cache_nodes(&mut fs);
            self.fs = Some(fs);
            self.vol = vol;
            self.load_changed();
        }
    }

    fn fs(&mut self) -> Result<(&mut Fs<D>, VolId), Code> {
        Ok((self.fs.as_mut().ok_or(ERR_INTERNAL)?, self.vol))
    }
}

/// The largest reply payload a request can get.
pub const MAX_REPLY: usize = libtoren::wire::MAX_MESSAGE - libtoren::wire::HEADER_SIZE;

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> Service {
        Service::new(1024, [7; 32], 1).unwrap()
    }

    /// A deterministic source for the tests (the server uses the kernel's generator).
    struct TestRng(u64);
    impl Entropy for TestRng {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), tfs::crypto::EntropyError> {
            for b in buf {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *b = (self.0 >> 33) as u8;
            }
            Ok(())
        }
    }

    fn rng(seed: u64) -> Box<dyn Entropy + Send> {
        Box::new(TestRng(seed))
    }

    const RECOVERY: [u8; 32] = [0x5a; 32];
    const PASSWORD: &[u8] = b"correct horse battery staple";

    /// The service lists, renames and removes a symbolic link, and never goes through it.
    #[test]
    fn links_are_not_followed() {
        let mut s = service();
        assert_eq!(write(&mut s, 0, b"/target", b"text").0, WRITE);
        let root = tfs::fs::ROOT_OBJ;
        let (fs, vol) = s.fs().unwrap();
        fs.symlink(vol, root, b"link", b"/target").unwrap();
        fs.symlink(vol, root, b"up", b"/").unwrap();
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/link")),
            failure(ERR_IS_A_LINK)
        );
        assert_eq!(write(&mut s, 0, b"/link", b"x"), failure(ERR_IS_A_LINK));
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/up/target")),
            failure(ERR_NOT_A_DIRECTORY)
        );
        // `access.rs` relies on this: the path would be `/target` without the link.
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/up/../target")),
            failure(ERR_NOT_A_DIRECTORY)
        );
        let rename = rename_payload(b"/link", b"/moved");
        assert_eq!(call(&mut s, RENAME, &rename), (RENAME, Vec::new()));
        let (_, r) = call(&mut s, LIST, &[0, 0, 0, 0, b'/']);
        assert!(names(&r).contains(&(KIND_LINK, 7, b"moved".to_vec())));
        assert_eq!(call(&mut s, REMOVE, b"/moved"), (REMOVE, Vec::new()));
        assert_eq!(
            read_all(&mut s, Access::General, b"/target"),
            (READ, b"text".to_vec())
        );
    }

    fn sealed_disk() -> MemDevice {
        let mut d = MemDevice::new(2048);
        let keys = NewKeys {
            recovery: &RECOVERY,
            password: Some((PASSWORD, Argon2Params::MIN)),
        };
        let mut s = Service::create_sealed(&mut d, [9; 32], keys, rng(1), 1).unwrap();
        assert!(s.sealed());
        assert_eq!(write(&mut s, 0, b"/secret.txt", b"hidden words").0, WRITE);
        drop(s);
        d
    }

    #[test]
    fn sealed_pool_mounts_only_with_a_secret() {
        let mut d = sealed_disk();
        assert!(sealed(&mut d));
        // Without a secret: locked, not damaged, and nothing was written.
        let err = Service::mount(&mut d, 2).err().unwrap();
        assert!(matches!(err, FsError::Tree(TreeError::Locked)), "{err:?}");
        // The plaintext is nowhere on the device.
        let mut block = vec![0u8; tfs::format::BLOCK_SIZE];
        for b in 0..d.block_count() {
            d.read(b, &mut block).unwrap();
            assert!(
                !block.windows(12).any(|w| w == b"hidden words"),
                "plaintext in block {b}"
            );
            assert!(
                !block.windows(10).any(|w| w == b"secret.txt"),
                "name in block {b}"
            );
        }
        let limits = unlock_limits(Argon2Params::MIN.m_kib);
        let wrong = Service::unlock(&mut d, Secret::Password(b"wrong"), limits, rng(2), 2);
        assert_eq!(wrong.err().map(|e| e.0), Some(UnlockError::WrongSecret));
        let wrong = Service::unlock(&mut d, Secret::Recovery(&[0x5b; 32]), limits, rng(2), 2);
        assert_eq!(wrong.err().map(|e| e.0), Some(UnlockError::WrongSecret));
        for secret in [Secret::Password(PASSWORD), Secret::Recovery(&RECOVERY)] {
            let mut s = Service::unlock(&mut d, secret, limits, rng(3), 3).unwrap();
            assert!(s.sealed());
            let (op, r) = call(&mut s, READ, &with_u64(0, b"/secret.txt"));
            assert_eq!((op, &r[8..]), (READ, &b"hidden words"[..]));
            assert_eq!(call(&mut s, READ, &with_u64(0, b"/readme.txt")).0, READ);
        }
    }

    #[test]
    fn password_slot_above_the_budget_is_not_run() {
        let mut d = sealed_disk();
        // Half the slot's memory: the slot is skipped (no Argon2 run), the recovery key works.
        let small = unlock_limits(Argon2Params::MIN.m_kib / 2);
        let r = Service::unlock(&mut d, Secret::Password(PASSWORD), small, rng(4), 4);
        assert_eq!(r.err().map(|e| e.0), Some(UnlockError::Cost));
        assert!(Service::unlock(&mut d, Secret::Recovery(&RECOVERY), small, rng(4), 4).is_ok());
    }

    #[test]
    fn sealed_pool_without_password_has_only_the_recovery_slot() {
        let mut d = MemDevice::new(2048);
        let keys = NewKeys {
            recovery: &RECOVERY,
            password: None,
        };
        drop(Service::create_sealed(&mut d, [3; 32], keys, rng(5), 1).unwrap());
        let limits = unlock_limits(Argon2Params::DEFAULT.m_kib);
        let r = Service::unlock(&mut d, Secret::Password(b""), limits, rng(6), 2);
        assert_eq!(r.err().map(|e| e.0), Some(UnlockError::WrongSecret));
        assert!(Service::unlock(&mut d, Secret::Recovery(&RECOVERY), limits, rng(6), 2).is_ok());
    }

    #[test]
    fn secrets_are_kept_only_on_a_disk_and_never_as_text() {
        let path = b"/system/secrets/wifi";
        let mut request = 0u64.to_le_bytes().to_vec();
        request.extend_from_slice(&(path.len() as u16).to_le_bytes());
        request.extend_from_slice(path);
        request.extend_from_slice(b"secret");
        let ask = |s: &mut Service, access, op, payload: &[u8]| {
            let mut out = [0; 256];
            let (answer, len) = s.handle(access, op, payload, &mut out, 1);
            match answer {
                FAILURE => Err(u32::from_le_bytes(out[..4].try_into().unwrap())),
                _ => Ok(out[..len].to_vec()),
            }
        };
        let read = [&0u64.to_le_bytes()[..], path].concat();

        let mut open = Service::new(1024, [7; 32], 1).unwrap();
        open.set_random(|| Some([3; 32]));
        let state = |s: &mut Service| ask(s, Access::Secrets, POOL_STATE, b"");
        assert_eq!(state(&mut open), Ok(vec![STATE_RAM]));
        for (op, payload) in [(MKDIR, &b"/system"[..]), (WRITE, &request)] {
            assert_eq!(
                ask(&mut open, Access::Secrets, op, payload),
                Err(ERR_NOT_KEPT)
            );
        }

        // On a disk that is not encrypted.
        open.set_on_disk();
        assert_eq!(state(&mut open), Ok(vec![STATE_OPEN]));
        for path in [&b"/system"[..], b"/system/secrets"] {
            ask(&mut open, Access::Secrets, MKDIR, path).unwrap();
        }
        let missing = ask(&mut open, Access::Secrets, READ, &read);
        assert_eq!(missing, Err(ERR_NOT_FOUND));
        ask(&mut open, Access::Secrets, WRITE, &request).unwrap();
        let mut from = read.clone();
        for (offset, rest) in [(0, &b"secret"[..]), (4, b"et"), (6, b""), (u64::MAX, b"")] {
            from[..8].copy_from_slice(&offset.to_le_bytes());
            let all = ask(&mut open, Access::Secrets, READ, &from).unwrap();
            assert_eq!((&all[..8], &all[8..]), (&6u64.to_le_bytes()[..], rest));
        }
        let on_disk = |s: &mut Service, path: &[u8]| {
            let mut out = [0; 256];
            let len = s.read(0, path, &mut out).unwrap();
            out[8..len].to_vec()
        };
        let first = on_disk(&mut open, path);
        assert!(!first.windows(4).any(|part| part == b"secr"));
        assert_eq!(on_disk(&mut open, access::SECRETS_KEY), [3; 32]);
        // Every write has a nonce of its own, and the key stays.
        open.set_random(|| Some([4; 32]));
        ask(&mut open, Access::Secrets, WRITE, &request).unwrap();
        assert_ne!(on_disk(&mut open, path), first);
        assert_eq!(on_disk(&mut open, access::SECRETS_KEY), [3; 32]);
        // After a restart.
        let mut disk = open.fs.take().unwrap().into_device();
        let mut again = Service::mount(&mut disk, 2).unwrap();
        again.set_on_disk();
        let mut out = [0; 256];
        let answer = again.handle(Access::Secrets, READ, &read, &mut out, 2);
        assert_eq!((answer, &out[8..14]), ((READ, 14), &b"secret"[..]));
        drop(again);
        let mut open = Service::mount(disk, 2).unwrap();
        open.set_on_disk();
        // Without random bytes nothing is written, and what was there stays.
        let refused = ask(&mut open, Access::Secrets, WRITE, &request);
        assert_eq!(refused, Err(ERR_INTERNAL));
        assert!(ask(&mut open, Access::Secrets, READ, &read).is_ok());
        open.set_random(|| Some([5; 32]));
        // Damaged, cut off, or with another key or none: as if it were not there, until the next write.
        let whole = on_disk(&mut open, path);
        let mut damaged = whole.clone();
        *damaged.last_mut().unwrap() ^= 1;
        for (file, bad) in [
            (&path[..], &damaged[..]),
            (path, &whole[..20]),
            (path, b"secret"),
            (access::SECRETS_KEY, &[9; 32]),
            (access::SECRETS_KEY, b"short"),
        ] {
            open.settle();
            open.write(file, 0, bad).unwrap();
            let gone = ask(&mut open, Access::Secrets, READ, &read);
            assert_eq!(gone, Err(ERR_NOT_FOUND), "{file:?}");
            ask(&mut open, Access::Secrets, WRITE, &request).unwrap();
            assert!(ask(&mut open, Access::Secrets, READ, &read).is_ok());
        }

        // On an encrypted disk the file is as it was sent, and there is no key beside it.
        let mut open = Service::new(1024, [7; 32], 1).unwrap();
        open.set_on_disk();
        open.sealed = true;
        assert_eq!(state(&mut open), Ok(vec![STATE_OPEN_ENCRYPTED]));
        for path in [&b"/system"[..], b"/system/secrets"] {
            ask(&mut open, Access::Secrets, MKDIR, path).unwrap();
        }
        ask(&mut open, Access::Secrets, WRITE, &request).unwrap();
        let all = ask(&mut open, Access::Secrets, READ, &read).unwrap();
        assert_eq!(&all[8..], b"secret");
        assert_eq!(on_disk(&mut open, path), b"secret");
        assert_eq!(open.look(access::KEYS_ROOT), Err(ERR_NOT_FOUND));
        // Nobody else sees that there is something.
        let list = [&0u32.to_le_bytes()[..], b"/system/"].concat();
        for access in [Access::General, Access::Powerbox] {
            assert_eq!(ask(&mut open, access, LIST, &list), Ok(vec![0; 4]));
        }
        for access in [Access::General, Access::Settings, Access::Powerbox] {
            assert_eq!(
                ask(&mut open, access, READ, &read),
                Err(crate::protocol::ERR_DENIED)
            );
        }
    }

    #[test]
    fn unencrypted_pool_is_not_unlocked() {
        let mut d = MemDevice::new(1024);
        drop(Service::create(&mut d, [4; 32], 1).unwrap());
        let limits = unlock_limits(Argon2Params::MIN.m_kib);
        let r = Service::unlock(&mut d, Secret::Recovery(&RECOVERY), limits, rng(7), 2);
        assert_eq!(r.err().map(|e| e.0), Some(UnlockError::Mount));
        assert!(!Service::mount(&mut d, 2).unwrap().sealed());
        assert!(!sealed(&mut d));
        assert!(!sealed(&mut MemDevice::new(1024)));
    }

    #[test]
    fn unlock_payloads_are_checked() {
        use crate::protocol::{MAX_PASSWORD, SECRET_PASSWORD, SECRET_RECOVERY};
        let mut recovery = vec![SECRET_RECOVERY];
        recovery.extend_from_slice(&RECOVERY);
        assert!(matches!(parse_unlock(&recovery), Ok(Secret::Recovery(k)) if *k == RECOVERY));
        recovery.push(0);
        assert_eq!(parse_unlock(&recovery).err(), Some(ERR_MALFORMED));
        assert_eq!(parse_unlock(&recovery[..32]).err(), Some(ERR_MALFORMED));
        let mut password = vec![SECRET_PASSWORD];
        password.extend_from_slice(PASSWORD);
        assert!(matches!(parse_unlock(&password), Ok(Secret::Password(p)) if p == PASSWORD));
        assert!(matches!(
            parse_unlock(&[SECRET_PASSWORD]),
            Ok(Secret::Password(b""))
        ));
        let mut long = vec![b'x'; MAX_PASSWORD + 2];
        long[0] = SECRET_PASSWORD;
        assert_eq!(parse_unlock(&long).err(), Some(ERR_MALFORMED));
        assert!(parse_unlock(&long[..MAX_PASSWORD + 1]).is_ok());
        assert_eq!(parse_unlock(&[]).err(), Some(ERR_MALFORMED));
        assert_eq!(parse_unlock(&[3, 1, 2]).err(), Some(ERR_MALFORMED));
    }

    #[test]
    fn password_params_fit_the_budget() {
        let mib = 1024;
        assert_eq!(password_params(63 * mib), None);
        assert_eq!(password_params(64 * mib), Some(Argon2Params::MIN));
        let p = password_params(200 * mib).unwrap();
        assert_eq!((p.m_kib, p.t, p.p), (128 * mib, 3, 4));
        assert_eq!(password_params(1024 * mib), Some(Argon2Params::DEFAULT));
        assert_eq!(password_params(u32::MAX), Some(Argon2Params::DEFAULT));
        assert_eq!(unlock_limits(300 * mib).max_memory_kib, 300 * mib);
    }

    fn call<D: BlockDevice>(s: &mut Service<D>, op: u32, payload: &[u8]) -> (u32, Vec<u8>) {
        let mut out = [0; MAX_REPLY];
        let (op, len) = s.handle(Access::General, op, payload, &mut out, 2);
        (op, out[..len].to_vec())
    }

    fn with_u64(n: u64, path: &[u8]) -> Vec<u8> {
        let mut p = n.to_le_bytes().to_vec();
        p.extend_from_slice(path);
        p
    }

    fn write<D: BlockDevice>(
        s: &mut Service<D>,
        offset: u64,
        path: &[u8],
        data: &[u8],
    ) -> (u32, Vec<u8>) {
        let mut p = offset.to_le_bytes().to_vec();
        p.extend_from_slice(&(path.len() as u16).to_le_bytes());
        p.extend_from_slice(path);
        p.extend_from_slice(data);
        call(s, WRITE, &p)
    }

    fn names(reply: &[u8]) -> Vec<(u8, u64, Vec<u8>)> {
        let mut v = Vec::new();
        let mut at = 4;
        while at < reply.len() {
            let len = reply[at + 1] as usize;
            let size = u64::from_le_bytes(reply[at + 2..at + 10].try_into().unwrap());
            v.push((reply[at], size, reply[at + 10..at + 10 + len].to_vec()));
            at += 10 + len;
        }
        v
    }

    fn failure(code: u32) -> (u32, Vec<u8>) {
        (FAILURE, code.to_le_bytes().to_vec())
    }

    #[test]
    fn seed_file_is_listed_and_readable() {
        let mut s = service();
        let (op, r) = call(&mut s, LIST, &[0, 0, 0, 0, b'/']);
        assert_eq!(op, LIST);
        let seed = SEED[0].1;
        assert_eq!(
            names(&r),
            [(KIND_FILE, seed.len() as u64, b"readme.txt".to_vec())]
        );
        let (op, r) = call(&mut s, READ, &with_u64(0, b"/readme.txt"));
        assert_eq!(op, READ);
        assert_eq!(&r[8..], seed);
    }

    fn call_as(s: &mut Service, access: Access, op: u32, payload: &[u8]) -> (u32, Vec<u8>) {
        let mut out = [0; MAX_REPLY];
        let (op, len) = s.handle(access, op, payload, &mut out, 2);
        (op, out[..len].to_vec())
    }

    fn rename_payload(from: &[u8], to: &[u8]) -> Vec<u8> {
        let mut p = (from.len() as u16).to_le_bytes().to_vec();
        p.extend_from_slice(from);
        p.extend_from_slice(to);
        p
    }

    fn read_all(s: &mut Service, access: Access, path: &[u8]) -> (u32, Vec<u8>) {
        let (op, r) = call_as(s, access, READ, &with_u64(0, path));
        if op == READ {
            (op, r[8..].to_vec())
        } else {
            (op, r)
        }
    }

    #[test]
    fn rename_replaces_a_file_atomically() {
        let mut s = service();
        assert_eq!(write(&mut s, 0, b"/a.conf", b"old"), (WRITE, Vec::new()));
        assert_eq!(write(&mut s, 0, b"/a.tmp", b"new"), (WRITE, Vec::new()));
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/a.tmp", b"/a.conf")),
            (RENAME, Vec::new())
        );
        assert_eq!(
            read_all(&mut s, Access::General, b"/a.conf"),
            (READ, b"new".to_vec())
        );
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/a.tmp")),
            failure(ERR_NOT_FOUND)
        );
        // Into another directory, and a directory with what it holds.
        assert_eq!(call(&mut s, MKDIR, b"/d"), (MKDIR, Vec::new()));
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/a.conf", b"/d/b.conf")),
            (RENAME, Vec::new())
        );
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/d", b"/e")),
            (RENAME, Vec::new())
        );
        assert_eq!(
            read_all(&mut s, Access::General, b"/e/b.conf"),
            (READ, b"new".to_vec())
        );
        // Errors leave everything as it was and the service working.
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/e", b"/e/inner")),
            failure(ERR_INVALID_RENAME)
        );
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/missing", b"/x")),
            failure(ERR_NOT_FOUND)
        );
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/readme.txt", b"/e")),
            failure(ERR_IS_A_DIRECTORY)
        );
        assert_eq!(call(&mut s, RENAME, &[5, 0, b'/']), failure(ERR_MALFORMED));
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/e/b.conf", b"e")),
            failure(ERR_MALFORMED)
        );
        assert_eq!(
            read_all(&mut s, Access::General, b"/e/b.conf"),
            (READ, b"new".to_vec())
        );
    }

    /// The two endpoints of ADR-0028: ordinary clients never reach the settings directories,
    /// the settings service reaches nothing else. Denied requests change nothing.
    #[test]
    fn settings_directories_are_private_to_the_settings_endpoint() {
        let mut s = service();
        let denied = failure(crate::protocol::ERR_DENIED);
        let general = Access::General;
        let settings = Access::Settings;
        // Ordinary clients may create the directories above, not the settings directory.
        assert_eq!(
            call_as(&mut s, general, MKDIR, b"/system"),
            (MKDIR, Vec::new())
        );
        assert_eq!(call_as(&mut s, general, MKDIR, b"/system/settings"), denied);
        assert_eq!(
            call_as(&mut s, general, MKDIR, b"/system/x/../settings"),
            denied
        );
        assert_eq!(
            call_as(&mut s, settings, MKDIR, b"/system/settings"),
            (MKDIR, Vec::new())
        );
        assert_eq!(
            call_as(&mut s, settings, MKDIR, b"/user"),
            (MKDIR, Vec::new())
        );
        assert_eq!(
            call_as(&mut s, settings, MKDIR, b"/user/settings"),
            (MKDIR, Vec::new())
        );
        // The service's atomic save: temporary file, then rename over the old one.
        let save = |s: &mut Service, text: &[u8]| {
            let mut p = 0u64.to_le_bytes().to_vec();
            let tmp = b"/system/settings/desktop.conf.tmp";
            p.extend_from_slice(&(tmp.len() as u16).to_le_bytes());
            p.extend_from_slice(tmp);
            p.extend_from_slice(text);
            assert_eq!(call_as(s, settings, WRITE, &p), (WRITE, Vec::new()));
            let rename = rename_payload(tmp, b"/system/settings/desktop.conf");
            assert_eq!(call_as(s, settings, RENAME, &rename), (RENAME, Vec::new()));
        };
        save(&mut s, b"a = 1\n");
        save(&mut s, b"a = 2\n");
        let conf = b"/system/settings/desktop.conf";
        assert_eq!(
            read_all(&mut s, settings, conf),
            (READ, b"a = 2\n".to_vec())
        );
        // Nothing of it through the ordinary endpoint, however the path is spelled.
        for path in [
            &conf[..],
            b"//system/./settings/desktop.conf",
            b"/user/../system/settings/desktop.conf",
        ] {
            assert_eq!(read_all(&mut s, general, path), denied);
            assert_eq!(call_as(&mut s, general, REMOVE, path), denied);
            assert_eq!(
                call_as(&mut s, general, RENAME, &rename_payload(path, b"/stolen")),
                denied
            );
        }
        assert_eq!(
            call_as(
                &mut s,
                general,
                LIST,
                &[
                    0, 0, 0, 0, b'/', b'u', b's', b'e', b'r', b'/', b's', b'e', b't', b't', b'i',
                    b'n', b'g', b's'
                ]
            ),
            denied
        );
        assert_eq!(
            write(&mut s, 0, b"/system/settings/desktop.conf", b"evil"),
            denied
        );
        assert_eq!(write(&mut s, 0, b"/a.conf", b"evil"), (WRITE, Vec::new()));
        assert_eq!(
            call_as(&mut s, general, RENAME, &rename_payload(b"/a.conf", conf)),
            denied
        );
        assert_eq!(
            call_as(
                &mut s,
                general,
                RENAME,
                &rename_payload(b"/system", b"/old")
            ),
            denied
        );
        // Not empty, so not removable; a file in its place is refused.
        assert_eq!(
            call_as(&mut s, general, REMOVE, b"/user"),
            failure(ERR_NOT_EMPTY)
        );
        assert_eq!(write(&mut s, 0, b"/user", b"x"), denied);
        // The directory above stays listable and usable for other files.
        let (op, r) = call_as(
            &mut s,
            general,
            LIST,
            &[0, 0, 0, 0, b'/', b's', b'y', b's', b't', b'e', b'm'],
        );
        assert_eq!(
            (op, names(&r)),
            (LIST, vec![(KIND_DIR, 0, b"settings".to_vec())])
        );
        // The settings service reaches nothing outside its directories.
        assert_eq!(read_all(&mut s, settings, b"/readme.txt"), denied);
        assert_eq!(
            read_all(&mut s, settings, b"/system/settings/../../readme.txt"),
            denied
        );
        assert_eq!(
            call_as(
                &mut s,
                settings,
                RENAME,
                &rename_payload(conf, b"/out.conf")
            ),
            denied
        );
        assert_eq!(call_as(&mut s, settings, REMOVE, b"/a.conf"), denied);
        // And the file is unchanged after all of it.
        assert_eq!(
            read_all(&mut s, settings, conf),
            (READ, b"a = 2\n".to_vec())
        );
        assert_eq!(
            read_all(&mut s, general, b"/a.conf"),
            (READ, b"evil".to_vec())
        );
    }

    #[test]
    fn mkdir_write_read_remove() {
        let mut s = service();
        assert_eq!(call(&mut s, MKDIR, b"/docs"), (MKDIR, Vec::new()));
        assert_eq!(call(&mut s, MKDIR, b"/docs"), failure(ERR_EXISTS));
        assert_eq!(
            write(&mut s, 0, b"/docs/a.txt", b"hello"),
            (WRITE, Vec::new())
        );
        assert_eq!(
            write(&mut s, 5, b"/docs/a.txt", b" world"),
            (WRITE, Vec::new())
        );
        let (_, r) = call(&mut s, READ, &with_u64(0, b"/docs/a.txt"));
        assert_eq!(&r[8..], b"hello world");
        // Offset 0 truncates.
        write(&mut s, 0, b"/docs/a.txt", b"x");
        let (_, r) = call(&mut s, READ, &with_u64(0, b"/docs/a.txt"));
        assert_eq!((&r[..8], &r[8..]), (&1u64.to_le_bytes()[..], &b"x"[..]));
        assert_eq!(call(&mut s, REMOVE, b"/docs"), failure(ERR_NOT_EMPTY));
        assert_eq!(call(&mut s, REMOVE, b"/docs/a.txt"), (REMOVE, Vec::new()));
        assert_eq!(call(&mut s, REMOVE, b"/docs/"), (REMOVE, Vec::new()));
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/docs/a.txt")),
            failure(ERR_NOT_FOUND)
        );
    }

    #[test]
    fn writes_past_the_largest_file_are_refused() {
        let mut s = service();
        write(&mut s, 0, b"/f", b"text");
        for offset in [1 << 62, u64::MAX - 4080, u64::MAX - 1, u64::MAX] {
            assert_eq!(write(&mut s, offset, b"/f", b"x"), failure(ERR_NO_SPACE));
        }
        let (_, r) = call(&mut s, READ, &with_u64(0, b"/f"));
        assert_eq!(&r[8..], b"text");
    }

    #[test]
    fn large_file_reads_in_parts() {
        let mut s = service();
        let data: Vec<u8> = (0..20_000u32).map(|i| i as u8).collect();
        for (i, part) in data.chunks(3000).enumerate() {
            assert_eq!(write(&mut s, (i * 3000) as u64, b"/big", part).0, WRITE);
        }
        let mut got = Vec::new();
        loop {
            let (op, r) = call(&mut s, READ, &with_u64(got.len() as u64, b"/big"));
            assert_eq!(op, READ);
            assert_eq!(
                u64::from_le_bytes(r[..8].try_into().unwrap()),
                data.len() as u64
            );
            if r.len() == 8 {
                break;
            }
            got.extend_from_slice(&r[8..]);
        }
        assert_eq!(got, data);
    }

    #[test]
    fn list_pages_by_start() {
        let mut s = service();
        for i in 0..200u32 {
            let name = alloc::format!("/file-with-a-longish-name-{i:03}");
            assert_eq!(write(&mut s, 0, name.as_bytes(), b"").0, WRITE);
        }
        let mut all = Vec::new();
        loop {
            let mut p = (all.len() as u32).to_le_bytes().to_vec();
            p.push(b'/');
            let (op, r) = call(&mut s, LIST, &p);
            assert_eq!(op, LIST);
            assert_eq!(u32::from_le_bytes(r[..4].try_into().unwrap()), 201);
            let page = names(&r);
            if page.is_empty() {
                break;
            }
            all.extend(page);
        }
        assert_eq!(all.len(), 201);
        assert!(all.windows(2).all(|w| w[0].2 < w[1].2));
    }

    #[test]
    fn bad_requests_fail_cleanly() {
        let mut s = service();
        assert_eq!(call(&mut s, LIST, b"/"), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, MKDIR, b"docs"), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, MKDIR, b"/"), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, MKDIR, b"/.."), failure(ERR_INVALID_NAME));
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/")),
            failure(ERR_IS_A_DIRECTORY)
        );
        assert_eq!(write(&mut s, 0, b"/", b"x"), failure(ERR_MALFORMED));
        assert_eq!(write(&mut s, 3, b"/new", b"x"), failure(ERR_NOT_FOUND));
        assert_eq!(
            write(&mut s, 0, b"/readme.txt/x", b"x"),
            failure(ERR_NOT_A_DIRECTORY)
        );
        let mut short = 0u64.to_le_bytes().to_vec();
        short.extend_from_slice(&100u16.to_le_bytes());
        short.push(b'/');
        assert_eq!(call(&mut s, WRITE, &short), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, 99, b"/"), failure(ERR_MALFORMED));
    }

    /// With 16 KiB chunks, small appends (one commit each) fill most of the real 8 MiB pool:
    /// 128 KiB chunks stopped at about 3.7 MiB.
    #[test]
    fn small_appends_use_most_of_the_pool() {
        let mut s = Service::new(POOL_BLOCKS, [7; 32], 1).unwrap();
        let chunk = [0xaa; 3000];
        let mut n = 0u64;
        while write(&mut s, n * 3000, b"/fill", &chunk).0 == WRITE {
            n += 1;
        }
        assert!(n * 3000 > 5 << 20, "{n}");
    }

    #[test]
    fn full_pool_reports_no_space_and_keeps_working() {
        let mut s = service();
        let chunk = [0xaa; 3000];
        let mut code = 0;
        for i in 0..10_000u64 {
            let (op, r) = write(&mut s, i * 3000, b"/fill", &chunk);
            if op == FAILURE {
                code = u32::from_le_bytes(r[..4].try_into().unwrap());
                break;
            }
        }
        assert_eq!(code, ERR_NO_SPACE);
        // The failed request was dropped in memory: earlier files are intact.
        let (op, r) = call(&mut s, READ, &with_u64(0, b"/fill"));
        assert_eq!(op, READ);
        assert_eq!(&r[8..3008], &chunk[..]);
        assert_eq!(call(&mut s, REMOVE, b"/fill"), (REMOVE, Vec::new()));
        assert_eq!(write(&mut s, 0, b"/after", b"ok").0, WRITE);
    }

    fn disk(blocks: u64, at: &[(u64, usize, &[u8])]) -> MemDevice {
        let mut d = MemDevice::new(blocks);
        for &(block, offset, bytes) in at {
            let mut buf = vec![0u8; tfs::format::BLOCK_SIZE];
            buf[offset..offset + bytes.len()].copy_from_slice(bytes);
            d.write(block, &buf).unwrap();
        }
        d
    }

    #[test]
    fn classify_formats_only_blank_or_marked_disks() {
        assert_eq!(classify(&mut disk(1024, &[])), Ok(DiskKind::Blank));
        // Data between the probed ends is not looked at.
        assert_eq!(
            classify(&mut disk(1024, &[(512, 0, b"x")])),
            Ok(DiskKind::Blank)
        );
        assert_eq!(
            classify(&mut disk(1024, &[(0, 0, SCRATCH_MAGIC), (9, 0, b"old")])),
            Ok(DiskKind::Scratch)
        );
        // The marker counts only at the start of block 0.
        assert_eq!(
            classify(&mut disk(1024, &[(0, 1, SCRATCH_MAGIC)])),
            Ok(DiskKind::Other)
        );
        assert_eq!(
            classify(&mut disk(1024, &[(1, 0, SCRATCH_MAGIC)])),
            Ok(DiskKind::Other)
        );
        // MBR boot signature, GPT header (LBA 1 = block 0 byte 512), backup GPT at the end, an
        // ext4 superblock magic (byte 1080), an ISO 9660 descriptor at 32 KiB.
        for at in [
            (0, 510, &[0x55, 0xaa][..]),
            (0, 512, b"EFI PART"),
            (1023, 3584, b"EFI PART"),
            (0, 1080, &[0x53, 0xef]),
            (8, 1, b"CD001"),
            (255, 4095, b"z"),
            (768, 0, b"z"),
        ] {
            assert_eq!(
                classify(&mut disk(1024, &[at])),
                Ok(DiskKind::Other),
                "{at:?}"
            );
        }
        // Smaller than both probe ranges together.
        assert_eq!(classify(&mut disk(100, &[])), Ok(DiskKind::Blank));
        assert_eq!(
            classify(&mut disk(100, &[(99, 7, b"q")])),
            Ok(DiskKind::Other)
        );
    }

    #[test]
    fn pool_on_a_disk_persists_and_is_never_reformatted() {
        let mut d = disk(1024, &[]);
        {
            let mut s = Service::create(&mut d, [3; 32], 1).unwrap();
            assert_eq!(write(&mut s, 0, b"/a.txt", b"persist").0, WRITE);
        }
        assert_eq!(classify(&mut d), Ok(DiskKind::Tfs));
        let mut s = Service::mount(&mut d, 2).unwrap();
        let (op, r) = call(&mut s, READ, &with_u64(0, b"/a.txt"));
        assert_eq!((op, &r[8..]), (READ, &b"persist"[..]));
        drop(s);
        // A pool whose first label is gone is still recognised by the second.
        let mut wiped = disk(1024, &[]);
        let mut block = vec![0u8; tfs::format::BLOCK_SIZE];
        for b in 0..1024 {
            d.read(b, &mut block).unwrap();
            wiped.write(b, &block).unwrap();
        }
        wiped.write(0, &vec![0u8; tfs::format::BLOCK_SIZE]).unwrap();
        assert_eq!(classify(&mut wiped), Ok(DiskKind::Tfs));
        // Damaged beyond mounting: refused, not replaced.
        let mut broken = disk(1024, &[(0, 0, &LABEL_MAGIC)]);
        assert_eq!(classify(&mut broken), Ok(DiskKind::Tfs));
        assert!(Service::mount(&mut broken, 3).is_err());
    }

    #[test]
    fn block_requests_stay_on_the_disk_and_in_the_window() {
        use crate::blockproto::{ERR_MALFORMED, ERR_RANGE, WINDOW_BYTES, check};
        let window = (WINDOW_BYTES / 4096) as u32;
        assert_eq!(check(100, 0, 1, WINDOW_BYTES, 0), Ok(()));
        assert_eq!(check(100, 99, 1, WINDOW_BYTES, 0), Ok(()));
        assert_eq!(
            check(100, 100 - u64::from(window), window, WINDOW_BYTES, 0),
            Ok(())
        );
        assert_eq!(
            check(100, 0, 1, WINDOW_BYTES, (WINDOW_BYTES - 4096) as u32),
            Ok(())
        );
        assert_eq!(check(100, 100, 1, WINDOW_BYTES, 0), Err(ERR_RANGE));
        assert_eq!(check(100, 99, 2, WINDOW_BYTES, 0), Err(ERR_RANGE));
        assert_eq!(check(100, u64::MAX, 2, WINDOW_BYTES, 0), Err(ERR_RANGE));
        assert_eq!(check(100, 0, window + 1, WINDOW_BYTES, 0), Err(ERR_RANGE));
        assert_eq!(
            check(100, 0, 1, WINDOW_BYTES, WINDOW_BYTES as u32),
            Err(ERR_RANGE)
        );
        assert_eq!(
            check(100, 0, 2, WINDOW_BYTES, (WINDOW_BYTES - 4096) as u32),
            Err(ERR_RANGE)
        );
        assert_eq!(
            check(u64::MAX, 0, u32::MAX, WINDOW_BYTES, 0),
            Err(ERR_RANGE)
        );
        assert_eq!(
            check(100, 0, 1, WINDOW_BYTES, u32::MAX - 4095),
            Err(ERR_RANGE)
        );
        assert_eq!(check(100, 0, 0, WINDOW_BYTES, 0), Err(ERR_MALFORMED));
        assert_eq!(check(100, 0, 1, WINDOW_BYTES, 512), Err(ERR_MALFORMED));
    }
}

/// The encrypted pool of the QEMU cases `tfs-unlock` and `tfs-unlock-recovery` (tests/run.sh
/// runs this with `TFS_UNLOCK_TEST_POOL=<file>`, then `tests/gpt_disk.py sealed` puts it in a
/// disk's Toren partition): 64 MiB, password `test` at the Argon2id floor, recovery key 0x42
/// (its words are in kernel/src/test/cases.rs). With `TFS_UNLOCK_TEST_POOL_PLAIN` set it is not
/// encrypted, for `driver-vm-wifi-plain`. Fixed, public secrets: a test disk only.
#[cfg(test)]
mod unlock_test_pool {
    use super::*;

    struct Fixed(u64);
    impl Entropy for Fixed {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), tfs::crypto::EntropyError> {
            for b in buf {
                self.0 = self
                    .0
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *b = (self.0 >> 33) as u8;
            }
            Ok(())
        }
    }

    #[test]
    #[ignore = "writes the QEMU test pool; run by tests/run.sh"]
    fn write_unlock_test_pool() {
        let path = std::env::var("TFS_UNLOCK_TEST_POOL").expect("TFS_UNLOCK_TEST_POOL");
        let mut d = MemDevice::new(16384);
        if std::env::var("TFS_UNLOCK_TEST_POOL_PLAIN").is_ok() {
            drop(Service::create(&mut d, [0x17; 32], 1).unwrap());
            return std::fs::write(path, d.into_image()).unwrap();
        }
        let keys = NewKeys {
            recovery: &[0x42; 32],
            password: Some((b"test", Argon2Params::MIN)),
        };
        drop(Service::create_sealed(&mut d, [0x17; 32], keys, Box::new(Fixed(2026)), 1).unwrap());
        std::fs::write(path, d.into_image()).unwrap();
    }

    #[test]
    fn the_test_recovery_words_match_the_kernel_case() {
        let words = tfs::words::recovery_words(&[0x42; 32]);
        let short: alloc::vec::Vec<&str> = words.iter().map(|w| &w[..4]).collect();
        let kernel = include_str!("../../../kernel/src/test/cases.rs");
        let joined = short.join(" ");
        let (first, rest) = joined.split_at(59);
        assert!(kernel.contains(first.trim_end()), "{joined}");
        assert!(kernel.contains(rest.trim_start()), "{joined}");
    }
}
