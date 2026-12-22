// SPDX-License-Identifier: MIT OR Apache-2.0

//! Linux structures as bytes. They are written field by field: no padding from this process ever
//! reaches the program, and no `unsafe` is needed. The tests compare every offset with
//! `linux-raw-sys`.

pub fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// `N` little-endian 64-bit words, which is what most small Linux structures are.
pub fn words<const N: usize>(bytes: &[u8]) -> Option<[u64; N]> {
    let (chunks, _) = bytes.as_chunks::<8>();
    let mut out = [0; N];
    for (word, chunk) in out.iter_mut().zip(chunks.get(..N)?) {
        *word = u64::from_le_bytes(*chunk);
    }
    Some(out)
}

/// The reverse of [`words`], `B` = 8 × `N`.
pub fn bytes<const N: usize, const B: usize>(words: [u64; N]) -> [u8; B] {
    const { assert!(N * 8 == B) };
    let mut out = [0; B];
    for (chunk, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(words) {
        *chunk = word.to_le_bytes();
    }
    out
}

const NS_PER_SEC: u64 = 1_000_000_000;

/// `struct timespec` for a time in nanoseconds.
pub fn timespec(ns: u64) -> [u8; 16] {
    bytes([ns / NS_PER_SEC, ns % NS_PER_SEC])
}

/// `struct timeval` for a time in nanoseconds.
pub fn timeval(ns: u64) -> [u8; 16] {
    bytes([ns / NS_PER_SEC, (ns % NS_PER_SEC) / 1000])
}

/// Nanoseconds in a `struct timespec`, `None` when it is not a valid duration. Times beyond the
/// range of `u64` become `u64::MAX`, which means "no limit".
pub fn parse_timespec(raw: &[u8]) -> Option<u64> {
    let [sec, ns] = words(raw)?;
    if i64::try_from(sec).is_err() || ns >= NS_PER_SEC {
        return None;
    }
    Some(sec.saturating_mul(NS_PER_SEC).saturating_add(ns))
}

/// Nanoseconds in a `struct timeval`.
pub fn parse_timeval(raw: &[u8]) -> Option<u64> {
    let [sec, us] = words(raw)?;
    let ns = us.checked_mul(1000).filter(|ns| *ns < NS_PER_SEC)?;
    parse_timespec(&bytes::<2, 16>([sec, ns]))
}

pub const STAT_SIZE: usize = 144;

/// The fields of `struct stat` that the library fills in; the rest are 0.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stat {
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u64,
    pub size: u64,
    pub mtime_ns: u64,
}

impl Stat {
    pub fn to_bytes(self) -> [u8; STAT_SIZE] {
        let time = [self.mtime_ns / NS_PER_SEC, self.mtime_ns % NS_PER_SEC];
        bytes::<18, STAT_SIZE>([
            self.dev,
            self.ino,
            self.nlink,
            u64::from(self.mode) | u64::from(self.uid) << 32,
            u64::from(self.gid),
            self.rdev,
            self.size,
            4096,
            // In 512-byte units, but disks give out whole blocks of 4 KiB.
            self.size.div_ceil(4096).saturating_mul(8),
            time[0],
            time[1],
            time[0],
            time[1],
            time[0],
            time[1],
            0,
            0,
            0,
        ])
    }
}

/// Length of each field in `struct new_utsname`, with its terminating zero.
const UTS_FIELD: usize = 65;
pub const UTSNAME_SIZE: usize = 390;

/// `struct new_utsname`. Fields that are too long are cut.
pub fn utsname(fields: [&str; 6]) -> [u8; UTSNAME_SIZE] {
    let mut out = [0; UTSNAME_SIZE];
    for (slot, text) in out.as_chunks_mut::<UTS_FIELD>().0.iter_mut().zip(fields) {
        let (_, room) = slot.split_last_mut().unwrap_or((&mut 0, &mut []));
        for (to, from) in room.iter_mut().zip(text.bytes()) {
            *to = from;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};
    use linux_raw_sys::general as raw;
    use linux_raw_sys::system::new_utsname;

    #[test]
    fn stat_matches_the_linux_layout() {
        let stat = Stat {
            dev: 1,
            ino: 2,
            nlink: 3,
            mode: 4,
            uid: 5,
            gid: 6,
            rdev: 7,
            size: 1025,
            mtime_ns: 9_000_000_010,
        };
        let b = stat.to_bytes();
        assert_eq!(size_of::<raw::stat>(), STAT_SIZE);
        let word = |at| u64_at(&b, at).unwrap();
        let half = |at| u32_at(&b, at).unwrap();
        assert_eq!(word(offset_of!(raw::stat, st_dev)), 1);
        assert_eq!(word(offset_of!(raw::stat, st_ino)), 2);
        assert_eq!(word(offset_of!(raw::stat, st_nlink)), 3);
        assert_eq!(half(offset_of!(raw::stat, st_mode)), 4);
        assert_eq!(half(offset_of!(raw::stat, st_uid)), 5);
        assert_eq!(half(offset_of!(raw::stat, st_gid)), 6);
        assert_eq!(word(offset_of!(raw::stat, st_rdev)), 7);
        assert_eq!(word(offset_of!(raw::stat, st_size)), 1025);
        assert_eq!(word(offset_of!(raw::stat, st_blksize)), 4096);
        assert_eq!(word(offset_of!(raw::stat, st_blocks)), 8);
        for at in [
            offset_of!(raw::stat, st_atime),
            offset_of!(raw::stat, st_mtime),
            offset_of!(raw::stat, st_ctime),
        ] {
            assert_eq!((word(at), word(at + 8)), (9, 10));
        }
    }

    #[test]
    fn utsname_matches_the_linux_layout() {
        let long = "x".repeat(100);
        let b = utsname(["Linux", "toren", &long, "v", "x86_64", "d"]);
        assert_eq!(size_of::<new_utsname>(), UTSNAME_SIZE);
        assert!(b.starts_with(b"Linux\0"));
        let release = offset_of!(new_utsname, release);
        assert_eq!(
            &b[release..release + 65],
            &[b"x".repeat(64), vec![0]].concat()[..]
        );
        assert!(b[offset_of!(new_utsname, machine)..].starts_with(b"x86_64\0"));
        assert!(b[offset_of!(new_utsname, domainname)..].starts_with(b"d\0"));
    }

    #[test]
    fn times_convert_both_ways_and_refuse_nonsense() {
        assert_eq!(
            parse_timespec(&timespec(3_000_000_007)),
            Some(3_000_000_007)
        );
        assert_eq!(timeval(3_000_007_999), bytes([3, 7]));
        assert_eq!(parse_timespec(&bytes::<2, 16>([0, NS_PER_SEC])), None);
        assert_eq!(parse_timespec(&bytes::<2, 16>([u64::MAX, 0])), None);
        assert_eq!(
            parse_timespec(&bytes::<2, 16>([i64::MAX as u64, 0])),
            Some(u64::MAX)
        );
        assert_eq!(parse_timespec(&[0; 15]), None);
    }
}
