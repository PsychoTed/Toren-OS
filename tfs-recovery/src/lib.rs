// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-recovery`: reads a TFS pool from a disk or an image on Linux, Windows or macOS, with
//! the 24-word recovery key or a password. It never writes to the disk (see [`disk`]).

#![forbid(unsafe_code)]

pub mod copy;
pub mod disk;
pub mod show;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use tfs::crypto::{Entropy, EntropyError};
use tfs::fs::{Fs, FsError, SnapshotInfo, VolId, VolumeInfo};
use tfs::keys::{Argon2Params, KeysError, Secret, UnlockLimits};
use tfs::tree::TreeError;
use tfs::words;
use zeroize::Zeroizing;

pub use disk::{Disk, Location, ReadOnlyPool};

/// An opened pool.
pub struct Pool {
    /// The file system, read through [`ReadOnlyPool`].
    pub fs: Fs<ReadOnlyPool>,
    /// Where the pool was found.
    pub location: Location,
    /// Whether it needed a key.
    pub encrypted: bool,
    /// How it was unlocked: "recovery key" or "password".
    pub unlocked_with: Option<&'static str>,
    refused: Rc<Cell<u64>>,
}

impl Pool {
    /// Writes TFS asked for and the device refused (repairs a normal mount would make).
    pub fn refused_writes(&self) -> u64 {
        self.refused.get()
    }
}

/// What opening a pool needs from the user.
pub enum Unlock<'a> {
    /// No secret: only an unencrypted pool opens.
    None,
    /// A recovery key or a password as typed: 24 valid words are tried as the recovery key
    /// first, then (if that slot does not open) as a password.
    Typed(&'a str),
}

/// Why a pool did not open.
#[derive(Debug)]
pub enum OpenError {
    /// The disk could not be read, or no pool was found.
    Disk(String),
    /// The pool is encrypted and no secret was given.
    Locked,
    /// No key slot opened with the secret. `hint` explains why 24 typed words were not a
    /// valid recovery key, when that is what it looked like.
    NotUnlocked {
        /// Why the words did not parse.
        hint: Option<String>,
    },
    /// Any other TFS error.
    Fs(FsError),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disk(e) => f.write_str(e),
            Self::Locked => f.write_str("the pool is encrypted"),
            Self::NotUnlocked { hint: None } => {
                f.write_str("no key slot opened: wrong recovery key or password")
            }
            Self::NotUnlocked { hint: Some(w) } => write!(
                f,
                "no key slot opened: as a recovery key the 24 words are invalid ({w}), \
                 and no password slot opened with them either"
            ),
            Self::Fs(e) => write!(f, "TFS: {e}"),
        }
    }
}

/// Reading never needs randomness (it is for new nonces and keys), so this source refuses.
/// If TFS ever asked for it while reading, the operation fails instead of using weak bytes.
struct NoEntropy;

impl Entropy for NoEntropy {
    fn fill(&mut self, _buf: &mut [u8]) -> Result<(), EntropyError> {
        Err(EntropyError)
    }
}

/// The host has memory to spare: any password slot the format allows is opened.
fn limits() -> UnlockLimits {
    UnlockLimits {
        max_memory_kib: Argon2Params::MAX.m_kib,
        max_passes: Argon2Params::MAX.t,
    }
}

fn words_text(e: words::WordsError) -> String {
    match e {
        words::WordsError::UnknownWord { index } => {
            format!("word {} is not in the list", index + 1)
        }
        words::WordsError::Checksum => {
            "the checksum does not match: a word is wrong or two are swapped".into()
        }
        other => format!("{other:?}"),
    }
}

fn key_rejected(e: &FsError) -> bool {
    matches!(e, FsError::Tree(TreeError::Keys(KeysError::WrongSecret)))
}

/// Opens the pool on the disk or image at `path`.
pub fn open(path: &Path, unlock: Unlock<'_>) -> Result<Pool, OpenError> {
    let fresh = || -> Result<(ReadOnlyPool, Location), OpenError> {
        let mut disk =
            Disk::open(path).map_err(|e| OpenError::Disk(format!("{}: {e}", path.display())))?;
        let at = disk::locate(&mut disk).map_err(OpenError::Disk)?;
        Ok((ReadOnlyPool::new(disk, &at), at))
    };
    let (dev, location) = fresh()?;
    let refused = dev.refused_writes();
    let typed = match unlock {
        Unlock::None => {
            return match Fs::open(dev, false) {
                Ok((fs, _)) => Ok(Pool {
                    fs,
                    location,
                    encrypted: false,
                    unlocked_with: None,
                    refused,
                }),
                Err(FsError::Tree(TreeError::Locked)) => Err(OpenError::Locked),
                Err(e) => Err(OpenError::Fs(e)),
            };
        }
        Unlock::Typed(t) => t,
    };
    let mut dev = Some(dev);
    let mut word_hint = None;
    match words::parse_recovery_words(typed) {
        Err(words::WordsError::WrongCount { .. }) => {}
        Err(e) => word_hint = Some(words_text(e)),
        Ok(key) => {
            let key = Zeroizing::new(key);
            let d = dev.take().expect("device");
            let r = Fs::open_sealed_with_limits(
                d,
                false,
                Secret::Recovery(&key),
                limits(),
                Box::new(NoEntropy),
            );
            match r {
                Ok((fs, _)) => {
                    return Ok(Pool {
                        fs,
                        location,
                        encrypted: true,
                        unlocked_with: Some("recovery key"),
                        refused,
                    });
                }
                Err(e) if key_rejected(&e) => {}
                Err(e) => return Err(OpenError::Fs(e)),
            }
        }
    }
    let (d, refused) = match dev.take() {
        Some(d) => (d, refused),
        None => {
            let (d, _) = fresh()?;
            let r = d.refused_writes();
            (d, r)
        }
    };
    match Fs::open_sealed_with_limits(
        d,
        false,
        Secret::Password(typed.as_bytes()),
        limits(),
        Box::new(NoEntropy),
    ) {
        Ok((fs, _)) => Ok(Pool {
            fs,
            location,
            encrypted: true,
            unlocked_with: Some("password"),
            refused,
        }),
        Err(e) if key_rejected(&e) => Err(OpenError::NotUnlocked { hint: word_hint }),
        Err(FsError::Tree(TreeError::NotEncrypted)) => {
            // An unencrypted pool needs no secret.
            open(path, Unlock::None)
        }
        Err(e) => Err(OpenError::Fs(e)),
    }
}

/// A path on the pool: a volume and an absolute path in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolPath {
    /// The volume's name, or `None` for the default volume.
    pub volume: Option<Vec<u8>>,
    /// Absolute path in the volume.
    pub path: Vec<u8>,
}

impl PoolPath {
    /// `VOLUME:/a/b`, `/a/b` (default volume) or `VOLUME:` (its root).
    pub fn parse(s: &str) -> PoolPath {
        let b = s.as_bytes();
        let colon = b.iter().position(|&c| c == b':');
        let slash = b.iter().position(|&c| c == b'/');
        let (volume, rest) = match colon {
            Some(c) if slash.is_none_or(|sl| c < sl) => (Some(b[..c].to_vec()), &b[c + 1..]),
            _ => (None, b),
        };
        let mut path = Vec::with_capacity(rest.len() + 1);
        if rest.first() != Some(&b'/') {
            path.push(b'/');
        }
        path.extend_from_slice(rest);
        PoolPath { volume, path }
    }
}

/// The default volume: `home` (where Toren keeps the user's files) if it exists, else the only
/// volume.
pub fn default_volume(vols: &[VolumeInfo]) -> Option<&VolumeInfo> {
    vols.iter()
        .find(|v| v.name == b"home")
        .or(if vols.len() == 1 { vols.first() } else { None })
}

/// The volume with this name, or the default one.
pub fn volume(pool: &mut Pool, name: Option<&[u8]>) -> Result<VolumeInfo, String> {
    let vols = pool
        .fs
        .volumes()
        .map_err(|e| format!("listing volumes: {e}"))?;
    match name {
        Some(name) => vols
            .into_iter()
            .find(|v| v.name == name)
            .ok_or_else(|| format!("no volume named {}", show::name(name))),
        None => default_volume(&vols)
            .cloned()
            .ok_or("several volumes and none named home: write VOLUME:/path".into()),
    }
}

/// The volume's snapshots, oldest first.
pub fn snapshots(pool: &mut Pool, vol: &VolumeInfo) -> Result<Vec<SnapshotInfo>, String> {
    pool.fs
        .snapshots(vol.id)
        .map_err(|e| format!("listing the snapshots of {}: {e}", show::name(&vol.name)))
}

/// Finds the object that `p` names, in its volume or in that volume's snapshot `snapshot`: a
/// name, or the number that [`snapshots`] gives for one whose name cannot be typed.
pub fn resolve(
    pool: &mut Pool,
    p: &PoolPath,
    snapshot: Option<&str>,
) -> Result<(VolId, u64), String> {
    let vol = volume(pool, p.volume.as_deref())?;
    let id = match snapshot {
        None => vol.id,
        Some(wanted) => {
            let all = snapshots(pool, &vol)?;
            let named = all.iter().find(|s| s.name == wanted.as_bytes());
            let found = named.or_else(|| {
                let number = wanted.parse::<u64>().ok()?;
                all.iter().find(|s| s.id == number)
            });
            let found = found.ok_or_else(|| {
                format!(
                    "{} has no snapshot {}",
                    show::name(&vol.name),
                    show::name(wanted.as_bytes())
                )
            })?;
            pool.fs
                .open_snapshot(vol.id, found.id)
                .map_err(|e| format!("snapshot {}: {e}", show::name(&found.name)))?
        }
    };
    let obj = pool
        .fs
        .resolve(id, &p.path)
        .map_err(|e| format!("{}: {e}", show::name(&p.path)))?;
    Ok((id, obj))
}
