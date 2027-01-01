// SPDX-License-Identifier: MIT OR Apache-2.0
//! Replacing the boot loader in the EFI system partition of an installed disk, for `update` from a stick
//! (docs/INSTALLER.md, "The boot loader in the first partition").
//!
//! There is one of it, so the disk must start at every moment. The new one goes into free clusters, then comes its
//! chain in the allocation tables, and last the one sector of the folder that says where the file begins and how long it is.
//! Cut off before that, the old file is as it was. Only then are the old clusters given back. What a cut can
//! leave is clusters that nobody uses.
//!
//! Only for FAT32, and only for a file that exists: no general writer.

use alloc::vec;
use alloc::vec::Vec;

pub const BLOCK: usize = 4096;
const SECTOR: u64 = 512;
/// `/EFI/BOOT/BOOTX64.EFI`, as the folders have the names.
const PATH: [&[u8; 11]; 3] = [b"EFI        ", b"BOOT       ", b"BOOTX64 EFI"];
const ENTRY: usize = 32;
const END: u32 = 0x0FFF_FFFF;
/// More than any boot loader, and less than the partition.
const FILE_MAX: u32 = 8 << 20;
/// An allocation table that is larger is not in a partition that Toren made.
const TABLE_MAX: u64 = 4 << 20;

/// Firmware keeps a few folders there at most.
const FOLDERS_MAX: usize = 1000;

const DAMAGED: &str = "the start partition is damaged";
const FULL: &str = "the start partition has no room for the new boot loader";

/// Why there is no new boot loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The old one is as it was.
    Kept(&'static str),
    /// The sector that names the file could not be written, so the disk may not start.
    Unsure(&'static str),
}

/// The partition, or an image of one.
pub trait Blocks {
    fn blocks(&self) -> u64;
    fn read(&mut self, number: u64, data: &mut [u8; BLOCK]) -> Result<(), &'static str>;
    /// Durable, and read back, when it returns.
    fn write(&mut self, number: u64, data: &[u8; BLOCK]) -> Result<(), &'static str>;
}

fn read_at(disk: &mut impl Blocks, mut at: u64, out: &mut [u8]) -> Result<(), &'static str> {
    let mut block = [0u8; BLOCK];
    let mut rest = out;
    while !rest.is_empty() {
        let from = (at % BLOCK as u64) as usize;
        let len = rest.len().min(BLOCK - from);
        if at / BLOCK as u64 >= disk.blocks() {
            return Err(DAMAGED);
        }
        disk.read(at / BLOCK as u64, &mut block)?;
        let (now, later) = rest.split_at_mut(len);
        now.copy_from_slice(&block[from..from + len]);
        rest = later;
        at += len as u64;
    }
    Ok(())
}

/// Blocks that stay as they are, are not written.
fn write_at(disk: &mut impl Blocks, mut at: u64, data: &[u8]) -> Result<(), &'static str> {
    let mut block = [0u8; BLOCK];
    let mut rest = data;
    while !rest.is_empty() {
        let from = (at % BLOCK as u64) as usize;
        let (now, later) = rest.split_at(rest.len().min(BLOCK - from));
        if at / BLOCK as u64 >= disk.blocks() {
            return Err(DAMAGED);
        }
        disk.read(at / BLOCK as u64, &mut block)?;
        if block[from..from + now.len()] != *now {
            block[from..from + now.len()].copy_from_slice(now);
            disk.write(at / BLOCK as u64, &block)?;
        }
        rest = later;
        at += now.len() as u64;
    }
    Ok(())
}

fn u16_at(data: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([data[at], data[at + 1]]))
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn first_cluster(entry: &[u8; ENTRY]) -> u32 {
    (u16_at(entry, 20) << 16 | u16_at(entry, 26)) & END
}

struct Fat {
    cluster_bytes: u64,
    /// Where each copy of the table begins.
    copies: Vec<u64>,
    data: u64,
    /// One for each cluster, and the two before the first.
    table: Vec<u32>,
    root: u32,
}

impl Fat {
    fn open(disk: &mut impl Blocks) -> Result<Fat, &'static str> {
        let mut boot = [0u8; SECTOR as usize];
        read_at(disk, 0, &mut boot)?;
        let clusters = u64::from(boot[13]);
        let (reserved, count) = (u64::from(u16_at(&boot, 14)), u64::from(boot[16]));
        let length = u64::from(u32_at(&boot, 36)) * SECTOR;
        let sectors = u64::from(u32_at(&boot, 32));
        let sound = boot[510..] == [0x55, 0xAA]
            && boot[82..90] == *b"FAT32   "
            && u64::from(u16_at(&boot, 11)) == SECTOR
            && clusters.is_power_of_two()
            && reserved > 1
            && (1..=2).contains(&count)
            // Both copies are in use, and equal.
            && boot[40] & 0x80 == 0
            && (1..=TABLE_MAX).contains(&length)
            && sectors * SECTOR <= disk.blocks() * BLOCK as u64;
        let data = reserved * SECTOR + count * length;
        let room = (sectors * SECTOR).checked_sub(data).filter(|_| sound);
        let cluster_bytes = clusters * SECTOR;
        let entries = room.ok_or(DAMAGED)? / cluster_bytes + 2;
        if entries * 4 > length {
            return Err(DAMAGED);
        }
        let mut bytes = vec![0u8; entries as usize * 4];
        read_at(disk, reserved * SECTOR, &mut bytes)?;
        let (table, _) = bytes.as_chunks::<4>();
        Ok(Fat {
            cluster_bytes,
            copies: (0..count).map(|n| reserved * SECTOR + n * length).collect(),
            data,
            table: table.iter().map(|&e| u32::from_le_bytes(e)).collect(),
            root: u32_at(&boot, 44),
        })
    }

    fn place(&self, cluster: u32) -> u64 {
        self.data + u64::from(cluster - 2) * self.cluster_bytes
    }

    fn chain(&self, first: u32) -> Result<Vec<u32>, &'static str> {
        let mut chain = Vec::new();
        let mut at = first;
        while at < 0x0FFF_FFF8 {
            if at < 2 || chain.len() >= self.table.len() {
                return Err(DAMAGED);
            }
            let next = self.table.get(at as usize).ok_or(DAMAGED)? & END;
            chain.push(at);
            at = next;
        }
        Ok(chain)
    }

    /// The boot loader's entry in its folder: where it is in the partition, its first cluster and its size.
    fn find(&self, disk: &mut impl Blocks) -> Result<(u64, u32, u32), &'static str> {
        let mut folder = self.root;
        let mut cluster = vec![0u8; self.cluster_bytes as usize];
        for (depth, name) in PATH.iter().enumerate() {
            let mut found = None;
            'folder: for number in self.chain(folder)? {
                read_at(disk, self.place(number), &mut cluster)?;
                for (n, entry) in cluster.as_chunks::<ENTRY>().0.iter().enumerate() {
                    if entry[0] == 0 {
                        break 'folder;
                    }
                    // Not a part of a long name, nor the volume's. A folder where there must be one.
                    let is_folder = entry[11] & 0x10 != 0;
                    if entry[..11] == **name
                        && entry[11] & 0x08 == 0
                        && is_folder == (depth + 1 < PATH.len())
                    {
                        let first = first_cluster(entry);
                        found = Some((
                            self.place(number) + (n * ENTRY) as u64,
                            first,
                            u32_at(entry, 28),
                        ));
                        break 'folder;
                    }
                }
            }
            let found = found.ok_or(DAMAGED)?;
            if depth + 1 == PATH.len() {
                return Ok(found);
            }
            folder = found.1;
        }
        Err(DAMAGED)
    }

    /// Neighbouring clusters, as ranges in the partition.
    fn ranges(&self, clusters: &[u32]) -> Vec<(u64, usize)> {
        let length = self.cluster_bytes as usize;
        clusters
            .chunk_by(|a, b| a + 1 == *b)
            .map(|run| (self.place(run[0]), run.len() * length))
            .collect()
    }

    /// Whether the file's old clusters are its alone, and the new ones really nobody's. In a damaged file system giving the old ones
    /// back could take them from another file.
    fn is_alone(
        &self,
        disk: &mut impl Blocks,
        own: u64,
        old: &[u32],
        free: &[u32],
    ) -> Result<bool, &'static str> {
        let mut ours = vec![false; self.table.len()];
        for &cluster in old.iter().chain(free) {
            ours[cluster as usize] = true;
        }
        let points = |&&next: &&u32| ours.get((next & END) as usize) == Some(&true);
        // Each but the first is named by the one before it in the chain.
        if self.table.iter().filter(points).count() != old.len() - 1 {
            return Ok(false);
        }
        let mut folders = vec![self.root];
        let mut at = 0;
        while let Some(&folder) = folders.get(at) {
            at += 1;
            'folder: for number in self.chain(folder)? {
                let mut cluster = vec![0u8; self.cluster_bytes as usize];
                read_at(disk, self.place(number), &mut cluster)?;
                for (n, entry) in cluster.as_chunks::<ENTRY>().0.iter().enumerate() {
                    if entry[0] == 0 {
                        break 'folder;
                    }
                    // Deleted, the folder itself and the one above it, and names.
                    if matches!(entry[0], 0xE5 | b'.') || entry[11] & 0x08 != 0 {
                        continue;
                    }
                    let first = first_cluster(entry);
                    if ours.get(first as usize) == Some(&true)
                        && self.place(number) + (n * ENTRY) as u64 != own
                    {
                        return Ok(false);
                    }
                    if entry[11] & 0x10 != 0 {
                        if folders.len() >= FOLDERS_MAX {
                            return Ok(false);
                        }
                        folders.push(first);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Set these entries in every copy of the table.
    fn set(
        &mut self,
        disk: &mut impl Blocks,
        entries: impl Iterator<Item = (u32, u32)>,
    ) -> Result<(), &'static str> {
        let (mut low, mut high) = (usize::MAX, 0);
        for (cluster, value) in entries {
            let entry = &mut self.table[cluster as usize];
            // The upper four bits are not ours.
            *entry = *entry & !END | value;
            low = low.min(cluster as usize);
            high = high.max(cluster as usize + 1);
        }
        if low >= high {
            return Ok(());
        }
        let bytes: Vec<u8> = self.table[low..high]
            .iter()
            .flat_map(|e| e.to_le_bytes())
            .collect();
        // The first copy last: that is the one which is read.
        for copy in self.copies.iter().rev() {
            write_at(disk, copy + low as u64 * 4, &bytes)?;
        }
        Ok(())
    }
}

/// The boot loader.
pub fn read(disk: &mut impl Blocks) -> Result<Vec<u8>, &'static str> {
    let fat = Fat::open(disk)?;
    let (_, first, size) = fat.find(disk)?;
    if size == 0 || size > FILE_MAX {
        return Err(DAMAGED);
    }
    let mut file = vec![0u8; size as usize];
    let chain = fat.chain(first)?;
    if chain.len() as u64 != u64::from(size).div_ceil(fat.cluster_bytes) {
        return Err(DAMAGED);
    }
    let mut rest = &mut file[..];
    for (at, length) in fat.ranges(&chain) {
        let (now, later) = rest.split_at_mut(length.min(rest.len()));
        read_at(disk, at, now)?;
        rest = later;
    }
    Ok(file)
}

/// Whether a program has a signature for Secure Boot (a certificate table in its PE header). Nobody checks it here.
pub fn is_signed(program: &[u8]) -> bool {
    let number = |at: usize| {
        let bytes = program.get(at..at.checked_add(4)?)?;
        Some(u32_at(bytes, 0) as usize)
    };
    // The header's place; then its signature (4 bytes) and the file header (20). PE32+ has its table of directories 112
    // bytes further on, and the certificates are the fifth: where, and how long.
    let length = |header: usize| {
        let optional = header.checked_add(24)?;
        let is_plus = number(optional)? & 0xFFFF == 0x20B;
        (number(header)? == 0x4550 && is_plus).then(|| number(optional + 112 + 4 * 8 + 4))?
    };
    number(0x3C)
        .and_then(length)
        .is_some_and(|length| length > 0)
}

/// Put `new` in the boot loader's place.
pub fn replace(disk: &mut impl Blocks, new: &[u8]) -> Result<(), Failure> {
    let (mut fat, entry, old, first) = prepare(disk, new).map_err(Failure::Kept)?;
    // One sector of the folder: from here it is the new one.
    let at = entry % SECTOR;
    let mut sector = [0u8; SECTOR as usize];
    read_at(disk, entry - at, &mut sector).map_err(Failure::Kept)?;
    let fields = &mut sector[at as usize..][..ENTRY];
    fields[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
    fields[26..28].copy_from_slice(&(first as u16).to_le_bytes());
    fields[28..32].copy_from_slice(&(new.len() as u32).to_le_bytes());
    write_at(disk, entry - at, &sector).map_err(Failure::Unsure)?;
    // The new one is in place. If this fails, some clusters stay unused.
    let _ = fat.set(disk, old.into_iter().map(|cluster| (cluster, 0)));
    Ok(())
}

/// Write `new` into free clusters, with their chain. Returns where the file's entry is, its old clusters and its new first one.
fn prepare(disk: &mut impl Blocks, new: &[u8]) -> Result<(Fat, u64, Vec<u32>, u32), &'static str> {
    let mut fat = Fat::open(disk)?;
    let (entry, first, size) = fat.find(disk)?;
    let old = fat.chain(first)?;
    if size == 0 || old.len() as u64 != u64::from(size).div_ceil(fat.cluster_bytes) {
        return Err(DAMAGED);
    }
    let needed = new.len().div_ceil(fat.cluster_bytes as usize);
    let free: Vec<u32> = (2..fat.table.len() as u32)
        .filter(|&n| fat.table[n as usize] & END == 0)
        .take(needed)
        .collect();
    if needed == 0 || new.len() > FILE_MAX as usize || free.len() < needed {
        return Err(FULL);
    }
    if !fat.is_alone(disk, entry, &old, &free)? {
        return Err(DAMAGED);
    }
    // The firmware's number of free clusters (FSInfo) is only advice, and lies in the block of the boot sector: it stays.
    let mut rest = new;
    for (at, length) in fat.ranges(&free) {
        let (now, later) = rest.split_at(length.min(rest.len()));
        write_at(disk, at, now)?;
        rest = later;
    }
    let next = free.iter().skip(1).copied().chain([END]);
    fat.set(disk, free.iter().copied().zip(next))?;
    Ok((fat, entry, old, free[0]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fat_format::{Kind, Partition};
    use foreign_fs::{Disk, DiskWrite, IoError, Volume, WritableVolume};

    const PATH: &str = "/EFI/BOOT/BOOTX64.EFI";

    /// A partition of 36 MiB, which stops to write after so many writes.
    #[derive(Clone)]
    struct Image(Vec<u8>, usize);

    impl Blocks for Image {
        fn blocks(&self) -> u64 {
            (self.0.len() / BLOCK) as u64
        }
        fn read(&mut self, number: u64, data: &mut [u8; BLOCK]) -> Result<(), &'static str> {
            data.copy_from_slice(&self.0[number as usize * BLOCK..][..BLOCK]);
            Ok(())
        }
        fn write(&mut self, number: u64, data: &[u8; BLOCK]) -> Result<(), &'static str> {
            self.1 = self.1.checked_sub(1).ok_or("cut off")?;
            self.0[number as usize * BLOCK..][..BLOCK].copy_from_slice(data);
            Ok(())
        }
    }

    impl Disk for Image {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
            buf.copy_from_slice(&self.0[offset as usize..][..buf.len()]);
            Ok(())
        }
    }

    impl DiskWrite for Image {
        fn write_block(&mut self, offset: u64, data: &[u8]) -> Result<(), IoError> {
            self.0[offset as usize..][..data.len()].copy_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), IoError> {
            Ok(())
        }
    }

    impl fat_format::Device for Image {
        type Error = ();
        fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), ()> {
            self.0[offset as usize..][..data.len()].copy_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }

    fn loader(seed: u8, len: usize) -> Vec<u8> {
        (0..len).map(|n| (n / 7) as u8 ^ seed).collect()
    }

    fn partition(old: &[u8]) -> Image {
        let mut image = Image(vec![0; 36 << 20], usize::MAX);
        let partition = Partition {
            first: 2048,
            sectors: (36 << 20) / 512,
            sector_size: 512,
            serial: 7,
            name: "TOREN",
        };
        let mut buf = vec![0; 1 << 16];
        fat_format::format(&mut image, Kind::Fat32, &partition, &mut buf).unwrap();
        let mut volume = WritableVolume::open(image).ok().unwrap();
        volume.create_dir("/EFI").unwrap();
        volume.create_dir("/EFI/BOOT").unwrap();
        for (path, data) in [
            ("/EFI/BOOT/other-with-a-long-name.txt", &b"other"[..]),
            (PATH, old),
            ("/after.txt", b"after"),
        ] {
            let mut rest = data;
            let mut source = |out: &mut [u8]| {
                let len = rest.len().min(out.len());
                out[..len].copy_from_slice(&rest[..len]);
                rest = &rest[len..];
                Ok(len)
            };
            volume.create_file(path, &mut source).unwrap();
        }
        volume.close().ok().unwrap().0
    }

    /// As another program reads it.
    fn file(image: &Image, path: &str) -> Vec<u8> {
        let mut volume = Volume::open(image.clone()).ok().unwrap();
        let mut data = vec![0; volume.metadata(path).unwrap().size as usize];
        let mut at = 0;
        while at < data.len() {
            at += volume.read(path, at as u64, &mut data[at..]).unwrap();
        }
        data
    }

    fn free(image: &mut Image) -> usize {
        let fat = Fat::open(image).unwrap();
        fat.table[2..].iter().filter(|&&e| e & END == 0).count()
    }

    #[test]
    fn a_cut_at_any_write_leaves_the_old_or_the_new_one() {
        let (old, new) = (loader(1, 30_001), loader(2, 50_500));
        let before = partition(&old);
        assert_eq!(read(&mut before.clone()).unwrap(), old);
        let (mut writes, mut was_new, mut unsure, mut whole) = (0, false, 0, false);
        loop {
            let mut image = Image(before.0.clone(), writes);
            let result = replace(&mut image, &new);
            let done = result.is_ok();
            let now = file(&image, PATH);
            assert!(now == new || now == old && !was_new && !done, "{writes}");
            was_new = now == new;
            // What it says is what is there. Only giving the old clusters back may fail without a word.
            assert_eq!(done, was_new);
            match result {
                Ok(()) => whole |= image.1 == 0,
                Err(Failure::Kept(_)) => assert!(now == old),
                Err(Failure::Unsure(_)) => unsure += 1,
            }
            assert_eq!(image.0[..512], before.0[..512]);
            assert_eq!(read(&mut image).unwrap(), now);
            assert_eq!(
                file(&image, "/EFI/BOOT/other-with-a-long-name.txt"),
                b"other"
            );
            assert_eq!(file(&image, "/after.txt"), b"after");
            if done {
                let (left, all) = (free(&mut image), free(&mut before.clone()));
                // Everything was written.
                if left + new.len().div_ceil(512) == all + old.len().div_ceil(512) {
                    break;
                }
            }
            // Run again, it finishes.
            image.1 = usize::MAX;
            replace(&mut image, &new).unwrap();
            assert_eq!(file(&image, PATH), new);
            writes += 1;
        }
        // Neighbouring clusters are written together.
        assert!((15..40).contains(&writes), "{writes}");
        assert!(unsure == 1 && whole);
    }

    #[test]
    fn nothing_is_lost_and_the_tables_are_equal() {
        let mut image = partition(&loader(1, 100_000));
        let room = free(&mut image);
        for (seed, len) in [(2, 300_000), (3, 1), (4, 100_000)] {
            replace(&mut image, &loader(seed, len)).unwrap();
            assert_eq!(file(&image, PATH), loader(seed, len));
        }
        assert_eq!(free(&mut image), room);
        let fat = Fat::open(&mut image).unwrap();
        let len = fat.table.len() * 4;
        let copy = |n: usize| &image.0[fat.copies[n] as usize..][..len];
        assert_eq!(copy(0), copy(1));
    }

    #[test]
    fn without_room_or_sense_nothing_is_written() {
        let mut image = partition(&loader(1, 1000));
        let before = image.0.clone();
        assert_eq!(
            replace(&mut image, &loader(2, 40 << 20)),
            Err(Failure::Kept(FULL))
        );
        assert_eq!(replace(&mut image, &[]), Err(Failure::Kept(FULL)));
        assert!(image.0 == before);
        // A chain that loops, and something else than FAT32.
        let fat = Fat::open(&mut image).unwrap();
        let (_, first, _) = fat.find(&mut image).unwrap();
        let at = fat.copies[0] as usize + first as usize * 4;
        image.0[at..at + 4].copy_from_slice(&first.to_le_bytes());
        assert_eq!(replace(&mut image, b"new"), Err(Failure::Kept(DAMAGED)));
        image.0[510] = 0;
        assert!(read(&mut image).is_err());
    }

    #[test]
    fn clusters_that_another_file_has_too_are_not_given_back() {
        let image = partition(&loader(1, 5000));
        let fat = Fat::open(&mut image.clone()).unwrap();
        let (entry, first, _) = fat.find(&mut image.clone()).unwrap();
        let refused = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut image = image.clone();
            change(&mut image.0);
            let before = image.0.clone();
            assert_eq!(replace(&mut image, b"new"), Err(Failure::Kept(DAMAGED)));
            assert!(image.0 == before);
        };
        let table = fat.copies[0] as usize;
        // Another chain runs into it.
        refused(&|disk| {
            let other = table + 4 * (fat.table.len() - 1);
            disk[other..other + 4].copy_from_slice(&(first + 2).to_le_bytes());
        });
        // Another file begins in it: the first one in the root folder.
        refused(&|disk| {
            let root = fat.place(fat.root) as usize;
            let name = disk[root..].windows(11).position(|w| w == b"AFTER   TXT");
            let other = root + name.unwrap() + 26;
            disk[other..other + 2].copy_from_slice(&((first + 1) as u16).to_le_bytes());
        });
        // It is longer than its size says.
        refused(&|disk| disk[entry as usize + 28..][..4].copy_from_slice(&100u32.to_le_bytes()));
    }

    #[test]
    fn a_signature_is_seen() {
        let mut program = vec![0u8; 1024];
        assert!(!is_signed(&program));
        program[0x3C] = 0x80;
        program[0x80..0x84].copy_from_slice(b"PE\0\0");
        program[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        assert!(!is_signed(&program));
        program[0x98 + 148] = 8;
        assert!(is_signed(&program));
        assert!(!is_signed(&program[..0x98 + 148]));
        program[0x3C..0x40].fill(0xFF);
        assert!(!is_signed(&program));
        assert!(!is_signed(b"MZ"));
    }
}
