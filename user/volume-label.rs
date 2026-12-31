// SPDX-License-Identifier: MIT OR Apache-2.0
//! The kind of file system in a partition, and the name that its user gave it ("Games", "System").
//! For the partition server (`part-server`, op `LABEL` in `block-protocol.rs`), so that a person can
//! recognize a disk before anything is done to it (docs/INSTALLER.md).
//!
//! The bytes are untrusted. No more than [`READS_MAX`] pieces are read whatever they say, each one
//! where the caller finds that it is inside the partition, and nothing here can index outside a
//! buffer. A damaged volume has no name; it is never an error. What reads files is `foreign-fs`,
//! which is a much larger parser and belongs in the program that opens the files.

/// What is read at a time, at a multiple of it.
pub const PIECE: usize = 512;
type Piece = [u8; PIECE];

/// Bytes of a name (UTF-8) at most: 32 characters of NTFS.
pub const NAME_MAX: usize = 96;

/// The most pieces that [`look`] reads.
pub const READS_MAX: usize = 4 + ROOT_PIECES as usize;
/// How much of a root directory is searched for the name, which is usually its first entry.
const ROOT_PIECES: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Unknown = 0,
    Fat = 1,
    ExFat = 2,
    Ntfs = 3,
    /// ext2, ext3 or ext4.
    Ext = 4,
    BitLocker = 5,
    Luks = 6,
    Btrfs = 7,
    Xfs = 8,
    Swap = 9,
}

impl Kind {
    pub fn from_byte(byte: u8) -> Kind {
        [
            Kind::Fat,
            Kind::ExFat,
            Kind::Ntfs,
            Kind::Ext,
            Kind::BitLocker,
            Kind::Luks,
            Kind::Btrfs,
            Kind::Xfs,
            Kind::Swap,
        ]
        .into_iter()
        .find(|&kind| kind as u8 == byte)
        .unwrap_or(Kind::Unknown)
    }

    /// "" for an unknown one.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Unknown => "",
            Kind::Fat => "FAT",
            Kind::ExFat => "exFAT",
            Kind::Ntfs => "NTFS",
            Kind::Ext => "ext2/3/4",
            Kind::BitLocker => "BitLocker",
            Kind::Luks => "LUKS",
            Kind::Btrfs => "btrfs",
            Kind::Xfs => "XFS",
            Kind::Swap => "Linux swap",
        }
    }
}

/// A name, shown safely: anyone may have written it, so nothing in it can control a screen.
pub struct Name {
    bytes: [u8; NAME_MAX],
    len: usize,
}

impl Name {
    const fn new() -> Self {
        Name {
            bytes: [0; NAME_MAX],
            len: 0,
        }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len])
            .unwrap_or("")
            .trim()
    }

    fn push(&mut self, c: char) {
        let c = if c.is_alphanumeric() || c == ' ' || c.is_ascii_graphic() {
            c
        } else {
            '?'
        };
        if let Some(to) = self.bytes.get_mut(self.len..self.len + c.len_utf8()) {
            c.encode_utf8(to);
            self.len += to.len();
        }
    }

    /// UTF-16LE up to a zero.
    fn utf16(&mut self, bytes: &[u8]) {
        let units = bytes.as_chunks::<2>().0.iter();
        let units = units
            .map(|&u| u16::from_le_bytes(u))
            .take_while(|&u| u != 0);
        char::decode_utf16(units).for_each(|c| self.push(c.unwrap_or('?')));
    }

    /// UTF-8, or something else in which every other byte is shown as one unknown character, up to a
    /// zero.
    fn utf8(&mut self, bytes: &[u8]) {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        for chunk in bytes[..end].utf8_chunks() {
            chunk.valid().chars().for_each(|c| self.push(c));
            chunk.invalid().iter().for_each(|_| self.push('?'));
        }
    }

    /// The 11 bytes of a FAT name, in a code page that the volume does not say.
    fn fat(&mut self, bytes: &[u8]) {
        if bytes != b"NO NAME    " {
            self.utf8(bytes);
        }
    }
}

/// `read` fills the buffer with the 512 bytes at an offset in the partition, a multiple of 512;
/// `false`: that is outside it. Its error, a disk that cannot be read, is the only one.
pub fn look<E>(
    mut read: impl FnMut(u64, &mut Piece) -> Result<bool, E>,
) -> Result<(Kind, Name), E> {
    let mut name = Name::new();
    let mut buf = [0; PIECE];
    let mut at = |offset: Option<u64>, buf: &mut Piece| match offset {
        Some(offset) => read(offset, buf),
        None => Ok(false),
    };
    if !at(Some(0), &mut buf)? {
        return Ok((Kind::Unknown, name));
    }
    let first = buf;
    let kind = match &first[3..11] {
        b"NTFS    " => Kind::Ntfs,
        b"EXFAT   " => Kind::ExFat,
        b"-FVE-FS-" => Kind::BitLocker,
        _ if first.starts_with(b"LUKS\xba\xbe") => Kind::Luks,
        _ if first.starts_with(b"XFSB") => Kind::Xfs,
        _ => Kind::Unknown,
    };
    match kind {
        Kind::Ntfs => ntfs(&first, &mut at, &mut name)?,
        Kind::ExFat => exfat(&first, &mut at, &mut name)?,
        // Only version 2 has one.
        Kind::Luks if first[6..8] == [0, 2] => name.utf8(&first[24..72]),
        Kind::Xfs => name.utf8(&first[108..120]),
        _ => {}
    }
    if kind != Kind::Unknown {
        return Ok((kind, name));
    }
    // The superblock of ext, or the head of swap space, is at 1024.
    if at(Some(1024), &mut buf)? {
        if buf[56..58] == [0x53, 0xef] {
            name.utf8(&buf[120..136]);
            return Ok((Kind::Ext, name));
        }
        let mut end = [0; PIECE];
        if at(Some(4096 - PIECE as u64), &mut end)? && end.ends_with(b"SWAPSPACE2") {
            name.utf8(&buf[28..44]);
            return Ok((Kind::Swap, name));
        }
    }
    if is_fat(&first) {
        fat(&first, &mut at, &mut name)?;
        return Ok((Kind::Fat, name));
    }
    if at(Some(0x1_0000), &mut buf)? && buf[0x40..0x48] == *b"_BHRfS_M" {
        name.utf8(&buf[0x12b..]);
        return Ok((Kind::Btrfs, name));
    }
    Ok((Kind::Unknown, name))
}

fn le16(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 2)
        .and_then(|b| b.try_into().ok())
        .map_or(0, |b| u64::from(u16::from_le_bytes(b)))
}

fn le32(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, |b| u64::from(u32::from_le_bytes(b)))
}

/// An offset rounded down to where a piece starts. Every structure here starts at one, unless damaged.
fn piece(offset: u64) -> u64 {
    offset / PIECE as u64 * PIECE as u64
}

/// The name is in the fourth record of the master file table, "$Volume".
fn ntfs<E>(
    boot: &Piece,
    read: &mut impl FnMut(Option<u64>, &mut Piece) -> Result<bool, E>,
    name: &mut Name,
) -> Result<(), E> {
    // A size is a number of clusters, or, when negative, the exponent of a power of two.
    let power = |byte: u8| 1u64.checked_shl(u32::from(byte.wrapping_neg()));
    let sector = le16(boot, 11);
    let cluster = match boot[13] {
        n @ 0..=0x80 => Some(sector * u64::from(n)),
        n => power(n).and_then(|sectors| sector.checked_mul(sectors)),
    };
    let record = match boot[64] {
        n @ 0..=0x7f => cluster.and_then(|cluster| cluster.checked_mul(u64::from(n))),
        n => power(n),
    };
    let table = le32(boot, 48) | le32(boot, 52) << 32;
    let start = cluster
        .and_then(|cluster| cluster.checked_mul(table))
        .and_then(|start| start.checked_add(record?.checked_mul(3)?))
        .map(piece);
    let mut data = [0u8; 2 * PIECE];
    let (pieces, _) = data.as_chunks_mut::<PIECE>();
    for (number, to) in (0u64..).zip(pieces) {
        if !read(
            start.and_then(|at| at.checked_add(number * PIECE as u64)),
            to,
        )? {
            return Ok(());
        }
    }
    if !data.starts_with(b"FILE") {
        return Ok(());
    }
    // The last two bytes of each piece are kept elsewhere, and a number is in their place.
    let list = le16(&data, 4) as usize;
    let number = [data.get(list), data.get(list + 1)].map(|b| b.copied());
    for piece in 0..2 {
        let end = (piece + 1) * PIECE - 2;
        let real = list + 2 * (piece + 1);
        let real = [data.get(real), data.get(real + 1)].map(|b| b.copied());
        if number != [Some(data[end]), Some(data[end + 1])] {
            return Ok(());
        }
        if let [Some(low), Some(high)] = real {
            (data[end], data[end + 1]) = (low, high);
        }
    }
    let mut at = le16(&data, 20) as usize;
    // Each attribute has at least 24 bytes, so this ends.
    while let Some(attribute) = data.get(at..).filter(|a| a.len() >= 24) {
        let len = le32(attribute, 4) as usize;
        let kind = le32(attribute, 0);
        if kind == 0xffff_ffff || len < 24 {
            break;
        }
        // "$VOLUME_NAME", which is always inside the record.
        if kind == 0x60 && attribute[8] == 0 {
            let from = le16(attribute, 20) as usize;
            let bytes = (le32(attribute, 16) as usize).min(64);
            if let Some(value) = attribute.get(from..from + bytes) {
                name.utf16(value);
            }
            break;
        }
        at += len;
    }
    Ok(())
}

/// The name is an entry in the root directory, of which the beginning is searched.
fn exfat<E>(
    boot: &Piece,
    read: &mut impl FnMut(Option<u64>, &mut Piece) -> Result<bool, E>,
    name: &mut Name,
) -> Result<(), E> {
    let (sector, cluster) = (boot[108], boot[109]);
    if !(9..=12).contains(&sector) || cluster > 25 - sector {
        return Ok(());
    }
    let heap = le32(boot, 88) << sector;
    let cluster = sector + cluster;
    let Some(root) = le32(boot, 96).checked_sub(2) else {
        return Ok(());
    };
    let start = (root << cluster).checked_add(heap);
    directory(start, 1 << cluster, read, |entry| {
        if entry[0] == 0x83 {
            name.utf16(&entry[2..2 + 2 * usize::from(entry[1]).min(11)]);
        }
        entry[0] == 0x83
    })?;
    Ok(())
}

/// What Linux checks before it trusts a FAT's first sector (fs/fat/inode.c).
fn is_fat(b: &Piece) -> bool {
    let jump = b[0] == 0xeb && b[2] == 0x90 || b[0] == 0xe9;
    jump && b[510..] == [0x55, 0xaa]
        && matches!(le16(b, 11), 512 | 1024 | 2048 | 4096)
        && b[13].is_power_of_two()
        && le16(b, 14) != 0
        && (1..=4).contains(&b[16])
        && (b[21] == 0xf0 || b[21] >= 0xf8)
}

/// The name is an entry in the root directory; one in the first sector may be from before it was changed.
fn fat<E>(
    boot: &Piece,
    read: &mut impl FnMut(Option<u64>, &mut Piece) -> Result<bool, E>,
    name: &mut Name,
) -> Result<(), E> {
    let (sector, cluster) = (le16(boot, 11), u64::from(boot[13]));
    let (reserved, tables) = (le16(boot, 14), u64::from(boot[16]));
    let small = le16(boot, 22);
    // FAT32 has its root directory among the files.
    let (table, before, len, kept) = if small == 0 {
        let before = le32(boot, 44).checked_sub(2).map(|n| n * cluster);
        (le32(boot, 36), before, cluster * sector, &boot[71..82])
    } else {
        (small, Some(0), le16(boot, 17) * 32, &boot[43..54])
    };
    let start = before.map(|before| (reserved + tables * table + before) * sector);
    let found = directory(start, len, read, |entry| {
        // A name, not a part of a long one, and not deleted.
        let is_name = entry[11] & 0x3f == 0x08 && entry[0] != 0xe5;
        if is_name {
            name.fat(&entry[..11]);
        }
        is_name
    })?;
    if !found {
        name.fat(kept);
    }
    Ok(())
}

/// Give `is_it` the 32-byte entries of a directory until it says yes, the directory ends, or enough was
/// read. `len`: how much of it lies in one piece on the disk.
fn directory<E>(
    start: Option<u64>,
    len: u64,
    read: &mut impl FnMut(Option<u64>, &mut Piece) -> Result<bool, E>,
    mut is_it: impl FnMut(&[u8; 32]) -> bool,
) -> Result<bool, E> {
    let mut buf = [0; PIECE];
    for number in 0..(len / PIECE as u64).min(ROOT_PIECES) {
        let at = start.and_then(|start| piece(start).checked_add(number * PIECE as u64));
        if !read(at, &mut buf)? {
            break;
        }
        for entry in buf.as_chunks::<32>().0 {
            if entry[0] == 0 {
                return Ok(false);
            }
            if is_it(entry) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;
    use std::{format, string::String, string::ToString, vec};

    fn of(data: &[u8]) -> (Kind, String) {
        let mut reads = 0;
        let (kind, name) = look(|at, buf| {
            reads += 1;
            assert_eq!(at % PIECE as u64, 0);
            let at = usize::try_from(at).unwrap_or(usize::MAX);
            let from = at.checked_add(PIECE).and_then(|end| data.get(at..end));
            if let Some(from) = from {
                buf.copy_from_slice(from);
            }
            Ok::<_, ()>(from.is_some())
        })
        .unwrap();
        assert!(reads <= READS_MAX, "{reads} reads");
        (kind, name.as_str().to_string())
    }

    /// The images of `foreign-fs`, which mkfs made.
    fn image(name: &str) -> Vec<u8> {
        let path = format!(
            "{}/../foreign-fs/tests/images/{name}.img.gz",
            env!("CARGO_MANIFEST_DIR")
        );
        let done = std::process::Command::new("gzip")
            .args(["-dc", &path])
            .output()
            .unwrap();
        assert!(done.status.success(), "{path}");
        done.stdout
    }

    const IMAGES: [(&str, Kind); 7] = [
        ("fat12", Kind::Fat),
        ("fat16", Kind::Fat),
        ("fat32", Kind::Fat),
        ("exfat", Kind::ExFat),
        ("ntfs", Kind::Ntfs),
        ("ext2", Kind::Ext),
        ("ext4", Kind::Ext),
    ];

    #[test]
    fn real_file_systems_say_their_names() {
        for (name, kind) in IMAGES {
            let found = of(&image(name));
            assert_eq!(found.0, kind, "{name}");
            std::println!("{name}: {:?}", found.1);
            assert!(!found.1.is_empty(), "{name}");
        }
    }

    /// Every byte that the names depend on, changed: no panic, no more reads.
    #[test]
    fn damage_is_harmless() {
        for (name, _) in IMAGES {
            let mut data = image(name);
            let mut places = Vec::new();
            look(|at, buf| {
                let at = at as usize;
                if at + PIECE > data.len() {
                    return Ok::<_, ()>(false);
                }
                buf.copy_from_slice(&data[at..at + PIECE]);
                places.push(at);
                Ok(true)
            })
            .unwrap();
            for at in places.into_iter().flat_map(|at| at..at + PIECE) {
                let was = data[at];
                for new in [0, 1, 0x7f, 0x80, 0xff, was ^ 0x10] {
                    data[at] = new;
                    of(&data);
                }
                data[at] = was;
            }
        }
        for byte in [0x00, 0xff] {
            assert_eq!(of(&vec![byte; 0x2_0000]), (Kind::Unknown, "".into()));
        }
        assert_eq!(of(&[]), (Kind::Unknown, "".into()));
    }

    #[test]
    fn others_and_what_a_screen_must_not_get() {
        let mut data = vec![0; 0x2_0000];
        data[0x1_0040..0x1_0048].copy_from_slice(b"_BHRfS_M");
        data[0x1_012b..0x1_0130].copy_from_slice(b"a\x1b[2J");
        assert_eq!(of(&data), (Kind::Btrfs, "a?[2J".into()));
        let mut data = vec![0; 8192];
        data[..8].copy_from_slice(b"LUKS\xba\xbe\0\x02");
        // A right-to-left override, and a byte that is no UTF-8.
        data[24..34].copy_from_slice("Å\u{202e}hem\u{e9}".as_bytes());
        data[33] = 0;
        assert_eq!(of(&data).0, Kind::Luks);
        assert_eq!(of(&data).1, "Å?hem?");
        let mut data = vec![0; 8192];
        data[4086..4096].copy_from_slice(b"SWAPSPACE2");
        data[1052..1056].copy_from_slice(b"swap");
        assert_eq!(of(&data), (Kind::Swap, "swap".into()));
        for kind in 0..=u8::MAX {
            let kind = Kind::from_byte(kind);
            assert_eq!(Kind::from_byte(kind as u8), kind);
        }
    }
}
