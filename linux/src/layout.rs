// SPDX-License-Identifier: MIT OR Apache-2.0

//! Linux structures as bytes. They are written field by field: no padding from this process ever
//! reaches the program, and no `unsafe` is needed. The tests compare every offset with
//! `linux-raw-sys`.

use linux_raw_sys::general as raw;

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
            self.blocks(),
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

pub const STATX_SIZE: usize = 256;

impl Stat {
    /// The same as `struct statx`, with everything that `struct stat` has.
    pub fn to_statx(self) -> [u8; STATX_SIZE] {
        let time = [self.mtime_ns / NS_PER_SEC, self.mtime_ns % NS_PER_SEC];
        let device = |device: u64| (device >> 8 & 0xFFF) | (device & 0xFF) << 32;
        let mut fields = [0; STATX_SIZE / 8];
        let known = [
            u64::from(raw::STATX_BASIC_STATS) | 4096 << 32,
            0,
            u64::from(self.nlink as u32) | u64::from(self.uid) << 32,
            u64::from(self.gid) | u64::from(self.mode as u16) << 32,
            self.ino,
            self.size,
            self.blocks(),
            0,
            // Read, created (not known), changed and written.
            time[0],
            time[1],
            0,
            0,
            time[0],
            time[1],
            time[0],
            time[1],
            device(self.rdev),
            device(self.dev),
        ];
        for (field, value) in fields.iter_mut().zip(known) {
            *field = value;
        }
        bytes(fields)
    }

    /// In 512-byte units, but disks give out whole blocks of 4 KiB.
    fn blocks(self) -> u64 {
        self.size.div_ceil(4096).saturating_mul(8)
    }
}

pub const SYSINFO_SIZE: usize = 112;

/// The memory a program is told it has, `[total, free]` in bytes, from the real `[total, free]`. With a
/// common total set (ADR-0068, for the browser and apps under it) the total is that fixed value -- the same
/// on every Toren machine, so a web page cannot tell them apart -- and free is held to no more than it. `None`
/// leaves the real memory unchanged, for ordinary Linux programs. The one place both `/proc/meminfo` and the
/// `sysinfo` call pass through, so they always report the same total.
pub fn seen_memory(common_total: Option<u64>, [total, free]: [u64; 2]) -> [u64; 2] {
    match common_total {
        Some(common) => [common, free.min(common)],
        None => [total, free],
    }
}

/// `struct sysinfo`: seconds since the start, and bytes of memory.
pub fn sysinfo(uptime: u64, [total, free]: [u64; 2]) -> [u8; SYSINFO_SIZE] {
    // One program, and memory counted in units of one byte.
    bytes([uptime, 0, 0, 0, total, free, 0, 0, 0, 0, 1, 0, 0, 1])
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
    use linux_raw_sys::system::{new_utsname, sysinfo as sysinfo_raw};

    #[test]
    fn statx_and_sysinfo_match_the_linux_layout() {
        let stat = Stat {
            dev: 0x102,
            ino: 2,
            nlink: 3,
            mode: 4,
            uid: 5,
            gid: 6,
            rdev: 0x708,
            size: 1025,
            mtime_ns: 9_000_000_010,
        };
        let b = stat.to_statx();
        assert_eq!(size_of::<raw::statx>(), STATX_SIZE);
        let word = |at| u64_at(&b, at).unwrap();
        let half = |at| u32_at(&b, at).unwrap();
        assert_eq!(half(offset_of!(raw::statx, stx_mask)), 0x7FF);
        assert_eq!(half(offset_of!(raw::statx, stx_blksize)), 4096);
        assert_eq!(half(offset_of!(raw::statx, stx_nlink)), 3);
        assert_eq!(half(offset_of!(raw::statx, stx_uid)), 5);
        assert_eq!(half(offset_of!(raw::statx, stx_gid)), 6);
        assert_eq!(half(offset_of!(raw::statx, stx_mode)), 4);
        assert_eq!(word(offset_of!(raw::statx, stx_ino)), 2);
        assert_eq!(word(offset_of!(raw::statx, stx_size)), 1025);
        assert_eq!(word(offset_of!(raw::statx, stx_blocks)), 8);
        for at in [
            offset_of!(raw::statx, stx_atime),
            offset_of!(raw::statx, stx_ctime),
            offset_of!(raw::statx, stx_mtime),
        ] {
            assert_eq!((word(at), half(at + 8)), (9, 10));
        }
        assert_eq!(word(offset_of!(raw::statx, stx_btime)), 0);
        assert_eq!(half(offset_of!(raw::statx, stx_rdev_major)), 7);
        assert_eq!(half(offset_of!(raw::statx, stx_rdev_minor)), 8);
        assert_eq!(half(offset_of!(raw::statx, stx_dev_major)), 1);
        assert_eq!(half(offset_of!(raw::statx, stx_dev_minor)), 2);

        let b = sysinfo(1, [2, 3]);
        assert_eq!(size_of::<sysinfo_raw>(), SYSINFO_SIZE);
        let word = |at| u64_at(&b, at).unwrap();
        assert_eq!(word(offset_of!(sysinfo_raw, uptime)), 1);
        assert_eq!(word(offset_of!(sysinfo_raw, totalram)), 2);
        assert_eq!(word(offset_of!(sysinfo_raw, freeram)), 3);
        assert_eq!(b[offset_of!(sysinfo_raw, procs)], 1);
        assert_eq!(b[offset_of!(sysinfo_raw, mem_unit)], 1);
    }

    #[test]
    fn a_common_memory_size_replaces_the_total_and_caps_the_free() {
        let real = [2 << 30, 3 << 30]; // free above a smaller common total, on purpose.
        // No common size: the real memory, unchanged.
        assert_eq!(seen_memory(None, real), real);
        // A common size: that total, and free held to no more than it.
        assert_eq!(seen_memory(Some(8 << 30), real), [8 << 30, 3 << 30]);
        assert_eq!(seen_memory(Some(1 << 30), real), [1 << 30, 1 << 30]);
    }

    #[test]
    fn meminfo_and_sysinfo_agree_on_the_total() {
        // Both /proc/meminfo and the sysinfo call go through seen_memory, so they must show the same total.
        let common = 8 << 30;
        let seen = seen_memory(Some(common), [2 << 30, 1 << 30]);

        let b = sysinfo(0, seen);
        let totalram = u64_at(&b, offset_of!(sysinfo_raw, totalram)).unwrap();
        assert_eq!(totalram, common); // bytes, mem_unit = 1.

        let text = crate::system_files::memory(seen);
        let total_line = text.lines().find(|l| l.starts_with("MemTotal:")).unwrap();
        let total_kb: u64 = total_line
            .trim_end_matches(" kB")
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(total_kb * 1024, common);
    }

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
