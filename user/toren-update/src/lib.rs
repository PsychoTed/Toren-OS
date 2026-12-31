// SPDX-License-Identifier: MIT OR Apache-2.0
//! Signed update files (ADR-0058 section 5; docs/INSTALLER.md, "Update files"): what `updater`
//! checks before it writes a system slot, and with the feature `sign` how the signing tool
//! (`tools/sign-update`) makes one.
//!
//! A file is the *head*, [`HEAD`] bytes, and then the system image (`user/installer/src/image.rs`):
//!
//! | Bytes | |
//! |---|---|
//! | 0 to 511 | the manifest ([`Manifest`]) |
//! | 512 to 30303 | its SLH-DSA-SHA2-256s signature (FIPS 205) |
//! | 30304 to 34930 | its ML-DSA-87 signature (FIPS 204) |
//! | 34931 to 36863 | zeros |
//!
//! Both signatures must be right, by the two keys of one [`PublicKey`]. The manifest names the
//! image's length and SHA-384, so the signatures cover the image too. [`open`] gives out nothing
//! of the manifest before that, and the zeros leave no byte of the file that nobody signed.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod notice;
#[cfg(feature = "sign")]
mod sign;
#[cfg(feature = "sign")]
pub use sign::{NoticeSecret, SecretKey};

use ml_dsa::MlDsa87;
use sha2::{Digest, Sha384};
use slh_dsa::Sha2_256s;

pub const MANIFEST: usize = 512;
const SLH_SIGNATURE: usize = 29_792;
const ML_SIGNATURE: usize = 4_627;
const ML_AT: usize = MANIFEST + SLH_SIGNATURE;
const SIGNED_END: usize = ML_AT + ML_SIGNATURE;
/// The bytes before the image: 9 blocks of 4 KiB.
pub const HEAD: usize = 9 * 4096;
/// Both signatures of an update are made for this purpose only (the context of FIPS 204 and 205).
const CONTEXT: &[u8] = b"toren-update-1";

const MAGIC: &[u8; 16] = b"TOREN-UPDATE-1\0\0";
const PRODUCT: &[u8; 16] = b"Toren OS\0\0\0\0\0\0\0\0";
/// The processor that this program is for.
pub const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "aarch64"
} else {
    "x86_64"
};

/// Raised only by a release that closes a hole so serious that no older system may be installed
/// over it (docs/BOOT.md, "Versions").
pub const SECURITY_VERSION: u32 = 1;

/// A release, `major.minor.patch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub [u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.');
        let mut number = || parts.next()?.parse().ok();
        let version = Version([number()?, number()?, number()?]);
        parts.next().is_none().then_some(version)
    }
}

impl core::fmt::Display for Version {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// What a system can use of the file system on the disk (`tfs::format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Files {
    pub major: u16,
    pub minor: u16,
    /// The feature bits it knows.
    pub ro_compat: u64,
    pub incompat: u64,
}

impl Files {
    /// Can a system with `self` use every disk that one with `other` can?
    fn covers(self, other: Files) -> bool {
        (self.major, self.minor) == (other.major, other.minor)
            && self.ro_compat & other.ro_compat == other.ro_compat
            && self.incompat & other.incompat == other.incompat
    }
}

/// What a system is: the new one in a manifest, or the running one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct System {
    pub version: Version,
    pub security: u32,
    /// When its source code was committed, in seconds since 1970 (0: not known). It orders the
    /// systems between two releases, which have the same version.
    pub made: u64,
    /// The commit, for people: hexadecimal digits, then zeros.
    pub commit: [u8; 16],
    pub files: Files,
}

/// `text` as a [`System::commit`], if it can be one.
pub const fn commit(text: &str) -> Option<[u8; 16]> {
    let (text, mut bytes, mut i) = (text.as_bytes(), [0; 16], 0);
    while i < text.len() {
        if i == bytes.len() || !text[i].is_ascii_alphanumeric() {
            return None;
        }
        bytes[i] = text[i];
        i += 1;
    }
    Some(bytes)
}

/// `Toren OS 0.4.0 (2026-12-24, commit 6672c77d3a01)`, with the date of the commit in UTC.
impl core::fmt::Display for System {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Toren OS {} (", self.version)?;
        if self.made != 0 {
            let made = i64::try_from(self.made).unwrap_or(i64::MAX);
            let date = toren_time::DateTime::from_seconds(made);
            write!(f, "{:04}-{:02}-{:02}, ", date.year, date.month, date.day)?;
        }
        let end = self.commit.iter().position(|&b| b == 0).unwrap_or(16);
        // Signed, but shown on a console all the same.
        let name = core::str::from_utf8(&self.commit[..end])
            .ok()
            .filter(|name| commit(name).is_some())
            .unwrap_or("?");
        write!(f, "commit {name})")
    }
}

/// What the signatures are made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub system: System,
    pub image_bytes: u64,
    pub image_sha384: [u8; 48],
    /// The smallest slot it has room in, in blocks of 4 KiB.
    pub slot_blocks: u64,
}

/// Why a file is not installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NotAnUpdate,
    NoKeys,
    Signature,
    Malformed,
    Architecture,
    Damaged,
    Older,
    Security,
    Files,
}

impl Refused {
    pub fn text(self) -> &'static str {
        match self {
            Refused::NotAnUpdate => "this is not an update file for Toren OS",
            Refused::NoKeys => {
                "this version of Toren OS was built without a key for update files, so it trusts none"
            }
            Refused::Signature => {
                "the file is not signed with a key that this version of Toren OS trusts, or it \
                 was changed after that"
            }
            Refused::Malformed => {
                "the file is signed, but made in a way that this version of Toren OS does not know"
            }
            Refused::Architecture => "the file is for another kind of processor",
            Refused::Damaged => "the file is damaged or cut off",
            Refused::Older => "the file has an older version than the one that is running",
            Refused::Security => {
                "the file has a version with a security hole that the running one has closed"
            }
            Refused::Files => {
                "the version in the file cannot use everything that may be on this disk"
            }
        }
    }
}

struct Writer<'a>(&'a mut [u8], usize);

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) {
        self.0[self.1..self.1 + bytes.len()].copy_from_slice(bytes);
        self.1 += bytes.len();
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (now, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*now)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
}

impl Manifest {
    /// In this order, little-endian: magic, product and processor (16 bytes each), the version
    /// (three `u32`), security version `u32`, made `u64`, commit (16 bytes), image bytes `u64`,
    /// image SHA-384, slot blocks `u64`, then of TFS major and minor (`u16`), a `u32` of 0 and the
    /// known `ro_compat` and `incompat` bits (`u64`). The rest is zero.
    pub fn to_bytes(&self) -> [u8; MANIFEST] {
        let mut bytes = [0; MANIFEST];
        let mut w = Writer(&mut bytes, 0);
        w.put(MAGIC);
        w.put(PRODUCT);
        w.put(&arch());
        for part in self.system.version.0 {
            w.put(&part.to_le_bytes());
        }
        w.put(&self.system.security.to_le_bytes());
        w.put(&self.system.made.to_le_bytes());
        w.put(&self.system.commit);
        w.put(&self.image_bytes.to_le_bytes());
        w.put(&self.image_sha384);
        w.put(&self.slot_blocks.to_le_bytes());
        let files = self.system.files;
        w.put(&files.major.to_le_bytes());
        w.put(&files.minor.to_le_bytes());
        w.put(&[0; 4]);
        w.put(&files.ro_compat.to_le_bytes());
        w.put(&files.incompat.to_le_bytes());
        bytes
    }

    /// Read the manifest at the start of `head` without looking at its signatures: only for the
    /// signing tool, which shows what it is about to sign.
    pub fn unproven(head: &[u8]) -> Result<Manifest, Refused> {
        if !head.starts_with(MAGIC) {
            return Err(Refused::NotAnUpdate);
        }
        let bytes = head.get(..MANIFEST).ok_or(Refused::Damaged)?;
        let mut r = Reader(&bytes[MAGIC.len()..]);
        if r.take() != Some(*PRODUCT) {
            return Err(Refused::NotAnUpdate);
        }
        if r.take() != Some(arch()) {
            return Err(Refused::Architecture);
        }
        let manifest = (|| {
            let version = Version([r.u32()?, r.u32()?, r.u32()?]);
            let (security, made) = (r.u32()?, r.u64()?);
            let commit = r.take()?;
            let (image_bytes, image_sha384, slot_blocks) = (r.u64()?, r.take()?, r.u64()?);
            let (major, minor) = (u16::from_le_bytes(r.take()?), u16::from_le_bytes(r.take()?));
            r.u32()?;
            let (ro_compat, incompat) = (r.u64()?, r.u64()?);
            Some(Manifest {
                system: System {
                    version,
                    security,
                    made,
                    commit,
                    files: Files {
                        major,
                        minor,
                        ro_compat,
                        incompat,
                    },
                },
                image_bytes,
                image_sha384,
                slot_blocks,
            })
        })()
        .ok_or(Refused::Malformed)?;
        // Every byte has one meaning, and what a later version adds is not passed over in silence.
        if manifest.to_bytes() != *bytes {
            return Err(Refused::Malformed);
        }
        Ok(manifest)
    }

    /// Is this the image that the manifest is about?
    pub fn check_image(&self, image: &[u8]) -> Result<(), Refused> {
        let same = image.len() as u64 == self.image_bytes
            && Sha384::digest(image)[..] == self.image_sha384[..];
        same.then_some(()).ok_or(Refused::Damaged)
    }

    /// May the system with this manifest take over after the `running` one? The disk's own
    /// feature bits are not needed for that: the running system can use the disk.
    pub fn may_follow(&self, running: &System) -> Result<(), Refused> {
        let new = &self.system;
        if new.security < running.security {
            return Err(Refused::Security);
        }
        if (new.version, new.made) < (running.version, running.made) {
            return Err(Refused::Older);
        }
        if !new.files.covers(running.files) {
            return Err(Refused::Files);
        }
        Ok(())
    }
}

fn arch() -> [u8; 16] {
    let mut name = [0; 16];
    name[..ARCH.len()].copy_from_slice(ARCH.as_bytes());
    name
}

const SLH_KEY: usize = 64;
const ML_KEY: usize = 2_592;
const KEY_MAGIC: &[u8; 16] = b"TOREN-UPDATE-PUB";

/// The two public keys that go together.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey<'a> {
    slh: &'a [u8; SLH_KEY],
    ml: &'a [u8; ML_KEY],
}

impl<'a> PublicKey<'a> {
    /// A key file's size.
    pub const BYTES: usize = KEY_MAGIC.len() + SLH_KEY + ML_KEY;

    /// Read a key file: 16 bytes that say what it is, then the SLH-DSA and the ML-DSA key.
    pub fn parse(file: &'a [u8]) -> Option<PublicKey<'a>> {
        PublicKey::with_magic(file, KEY_MAGIC)
    }

    fn with_magic(file: &'a [u8], magic: &[u8; 16]) -> Option<PublicKey<'a>> {
        let keys = file.strip_prefix(magic)?;
        let (slh, ml) = keys.split_first_chunk::<SLH_KEY>()?;
        let ml = ml.try_into().ok()?;
        Some(PublicKey { slh, ml })
    }

    /// The first bytes of the keys' SHA-384, for people to compare.
    pub fn fingerprint(&self) -> [u8; 8] {
        let hash = Sha384::new()
            .chain_update(self.slh)
            .chain_update(self.ml)
            .finalize();
        let mut first = [0; 8];
        first.copy_from_slice(&hash[..8]);
        first
    }

    fn signed(&self, head: &[u8; HEAD], context: &[u8]) -> bool {
        self.slh_signed(head, context) && self.ml_signed(head, context)
    }

    fn slh_signed(&self, head: &[u8; HEAD], context: &[u8]) -> bool {
        let (Ok(key), Ok(signature)) = (
            slh_dsa::VerifyingKey::<Sha2_256s>::try_from(&self.slh[..]),
            slh_dsa::Signature::<Sha2_256s>::try_from(&head[MANIFEST..ML_AT]),
        ) else {
            return false;
        };
        key.try_verify_with_context(&head[..MANIFEST], context, &signature)
            .is_ok()
    }

    fn ml_signed(&self, head: &[u8; HEAD], context: &[u8]) -> bool {
        let (Ok(key), Ok(signature)) = (
            ml_dsa::EncodedVerifyingKey::<MlDsa87>::try_from(&self.ml[..]),
            ml_dsa::EncodedSignature::<MlDsa87>::try_from(&head[ML_AT..SIGNED_END]),
        ) else {
            return false;
        };
        let key = ml_dsa::VerifyingKey::<MlDsa87>::decode(&key);
        ml_dsa::Signature::<MlDsa87>::decode(&signature)
            .is_some_and(|s| key.verify_with_context(&head[..MANIFEST], context, &s))
    }
}

/// The manifest of an update file, from its first [`HEAD`] bytes, if one of `keys` signed it.
/// The image is still to be checked ([`Manifest::check_image`]).
pub fn open(head: &[u8], keys: &[PublicKey<'_>]) -> Result<Manifest, Refused> {
    if !head.starts_with(MAGIC) {
        return Err(Refused::NotAnUpdate);
    }
    let head: &[u8; HEAD] = head
        .get(..HEAD)
        .and_then(|h| h.try_into().ok())
        .ok_or(Refused::Damaged)?;
    if keys.is_empty() {
        return Err(Refused::NoKeys);
    }
    if head[SIGNED_END..].iter().any(|&b| b != 0)
        || !keys.iter().any(|key| key.signed(head, CONTEXT))
    {
        return Err(Refused::Signature);
    }
    Manifest::unproven(head)
}

#[cfg(all(test, feature = "sign"))]
mod tests;
