// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dated "this is the latest version" (ADR-0058 section 8). A key on GitHub signs one every day. It can never sign
//! an update: its key file, its signatures' context and what it signs are all of another kind.
//!
//! A notice is laid out as the head of an update file, with [`Notice`] in the manifest's place. The file that Toren fetches
//! is the notice and then the head of the update file that it names, [`FILE`] bytes. So everybody asks for the same thing,
//! whether they have the latest version or not, and the two always belong together.

use super::*;

const MAGIC: &[u8; 16] = b"TOREN-NOTICE-1\0\0";
pub(super) const CONTEXT: &[u8] = b"toren-notice-1";
pub(super) const KEY_MAGIC: &[u8; 16] = b"TOREN-NOTICE-PUB";
/// The one channel there is. Test versions could get another (ADR-0058).
const CHANNEL: &[u8; 16] = b"release\0\0\0\0\0\0\0\0\0";

pub const DAY: u64 = 24 * 60 * 60;
/// How old the newest notice may be before Toren says that it cannot know which version is the latest.
pub const MAX_AGE: u64 = 7 * DAY;

/// The size of the file with a notice and a head.
pub const FILE: usize = 2 * HEAD;

/// Which version is the latest, and since when that is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub version: Version,
    /// As [`System::made`].
    pub made: u64,
    /// SHA-384 of the update file's first [`HEAD`] bytes.
    pub head_sha384: [u8; 48],
    /// When this was signed, in seconds since 1970.
    pub signed: u64,
}

/// Why a notice says nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    /// Not a notice, or not signed with a trusted key.
    NotGenuine,
    /// Signed, but of a form this version does not know, or for another processor or channel.
    Unknown,
    /// Older than one that was seen before.
    Older,
    /// From a time that has not come yet.
    Future,
}

/// The public half of the key for notices. It has a type of its own, so that it cannot be used for updates.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NoticeKey<'a>(PublicKey<'a>);

impl<'a> NoticeKey<'a> {
    /// As [`PublicKey::parse`], but only for a notice key's file.
    pub fn parse(file: &'a [u8]) -> Option<NoticeKey<'a>> {
        PublicKey::with_magic(file, KEY_MAGIC).map(NoticeKey)
    }

    pub fn fingerprint(&self) -> [u8; 8] {
        self.0.fingerprint()
    }
}

impl Notice {
    /// In this order, little-endian: magic, product, processor and channel (16 bytes each), the version (three `u32`),
    /// a `u32` of 0, made `u64`, the head's SHA-384, signed `u64`. The rest is zero.
    pub fn to_bytes(&self) -> [u8; MANIFEST] {
        let mut bytes = [0; MANIFEST];
        let mut w = Writer(&mut bytes, 0);
        w.put(MAGIC);
        w.put(PRODUCT);
        w.put(&arch());
        w.put(CHANNEL);
        for part in self.version.0 {
            w.put(&part.to_le_bytes());
        }
        w.put(&[0; 4]);
        w.put(&self.made.to_le_bytes());
        w.put(&self.head_sha384);
        w.put(&self.signed.to_le_bytes());
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Option<Notice> {
        let mut r = Reader(bytes.get(4 * 16..)?);
        let version = Version([r.u32()?, r.u32()?, r.u32()?]);
        r.u32()?;
        let notice = Notice {
            version,
            made: r.u64()?,
            head_sha384: r.take()?,
            signed: r.u64()?,
        };
        // Product, processor and channel too: they are the same or the bytes differ.
        (notice.to_bytes() == *bytes).then_some(notice)
    }

    /// The notice in `file`, if one of `keys` signed it. `newest` is when the newest one so far was signed (0: none
    /// yet), and `now` the time, both in seconds since 1970.
    pub fn open(
        file: &[u8],
        keys: &[NoticeKey<'_>],
        newest: u64,
        now: u64,
    ) -> Result<Notice, Unusable> {
        let file: &[u8; HEAD] = file.try_into().map_err(|_| Unusable::NotGenuine)?;
        let is_signed = file.starts_with(MAGIC)
            && file[SIGNED_END..].iter().all(|&b| b == 0)
            && keys.iter().any(|key| key.0.signed(file, CONTEXT));
        if !is_signed {
            return Err(Unusable::NotGenuine);
        }
        let notice = Notice::from_bytes(&file[..MANIFEST]).ok_or(Unusable::Unknown)?;
        if notice.signed < newest {
            return Err(Unusable::Older);
        }
        // Or a thief could sign one for the year 2099, after which no real one would be accepted. A clock behind
        // `newest` is wrong.
        if notice.signed > now.max(newest).saturating_add(DAY) {
            return Err(Unusable::Future);
        }
        Ok(notice)
    }

    /// Is there a newer version than `running`?
    pub fn is_news(&self, running: &System) -> bool {
        (self.version, self.made) > (running.version, running.made)
    }

    /// The manifest in `head`, if that is the head this notice names and one of the **main** `keys` signed it. Only
    /// then may anybody be told of the version.
    pub fn named(&self, head: &[u8], keys: &[PublicKey<'_>]) -> Result<Manifest, Refused> {
        if head.len() != HEAD || Sha384::digest(head)[..] != self.head_sha384[..] {
            return Err(Refused::Damaged);
        }
        let manifest = super::open(head, keys)?;
        let same = (manifest.system.version, manifest.system.made) == (self.version, self.made);
        same.then_some(manifest).ok_or(Refused::Malformed)
    }
}

/// What a fetched file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// `running` is the latest.
    None,
    /// The notice is genuine, but too old to say that nothing newer exists.
    Stale,
    /// There is a newer version, signed with the main key.
    Newer(System),
}

/// Read a fetched file (see [`Notice::open`]). `main` are the keys for updates.
pub fn read(
    file: &[u8],
    notices: &[NoticeKey<'_>],
    main: &[PublicKey<'_>],
    running: &System,
    newest: u64,
    now: u64,
) -> Result<(Notice, News), Unusable> {
    if file.len() != FILE {
        return Err(Unusable::NotGenuine);
    }
    let (notice, head) = file.split_at(HEAD);
    let notice = Notice::open(notice, notices, newest, now)?;
    let news = if notice.is_news(running) {
        let named = notice.named(head, main).map_err(|_| Unusable::NotGenuine)?;
        News::Newer(named.system)
    } else if is_stale(notice.signed, now) {
        News::Stale
    } else {
        News::None
    };
    Ok((notice, news))
}

/// Is it so long since the newest notice was signed that it says nothing any more?
pub fn is_stale(newest: u64, now: u64) -> bool {
    now.saturating_sub(newest) > MAX_AGE
}
