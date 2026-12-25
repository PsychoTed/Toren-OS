// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reads images made by each file system's own tools (tests/make-images.sh)
//! and checks the tree they hold.

use std::cell::Cell;
use std::io::Read as _;
use std::rc::Rc;

use foreign_fs::{BLOCK, Disk, Entry, EntryKind, Error, IoError, Kind, Volume, probe};

struct ImageDisk {
    data: Vec<u8>,
    reads: Rc<Cell<u64>>,
    /// Reads at or after this offset fail, as on a disk with bad sectors.
    bad_from: Rc<Cell<u64>>,
}

impl Disk for ImageDisk {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
        assert_eq!(offset % BLOCK as u64, 0);
        assert!(buf.len() <= BLOCK);
        self.reads.set(self.reads.get() + 1);
        if offset >= self.bad_from.get() {
            return Err(IoError);
        }
        let start = usize::try_from(offset).unwrap();
        buf.copy_from_slice(&self.data[start..start + buf.len()]);
        Ok(())
    }
}

fn image(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/images/{name}.img.gz", env!("CARGO_MANIFEST_DIR"));
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(file)
        .read_to_end(&mut data)
        .unwrap();
    data
}

fn open(name: &str) -> (Volume<ImageDisk>, Rc<Cell<u64>>) {
    let reads = Rc::new(Cell::new(0));
    let disk = ImageDisk {
        data: image(name),
        reads: reads.clone(),
        bad_from: Rc::new(Cell::new(u64::MAX)),
    };
    (
        Volume::open(disk).unwrap_or_else(|e| panic!("{name}: {e}")),
        reads,
    )
}

fn pattern(n: usize, seed: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ((i * 7 + i / 4096 + seed) % 256) as u8)
        .collect()
}

fn list(volume: &mut Volume<ImageDisk>, path: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    volume
        .read_dir(path, &mut |entry| {
            entries.push(entry);
            true
        })
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn read_all(volume: &mut Volume<ImageDisk>, path: &str) -> Vec<u8> {
    let size = volume.metadata(path).unwrap().size;
    let mut data = vec![0; usize::try_from(size).unwrap()];
    // Odd chunk sizes, so reads start and end inside clusters and blocks.
    let mut done = 0;
    while done < data.len() {
        let end = (done + 12_345).min(data.len());
        let n = volume
            .read(path, done as u64, &mut data[done..end])
            .unwrap();
        assert_eq!(n, end - done, "{path} at {done}");
        done = end;
    }
    let mut past = [0u8; 8];
    assert_eq!(volume.read(path, size, &mut past), Ok(0));
    assert_eq!(volume.read(path, size + 100, &mut past), Ok(0));
    data
}

const UNICODE_NAME: &str = "Lång fil med åäö och 😀.txt";

/// The tree tests/make-images.sh writes into every image.
fn check_common_tree(name: &str) {
    let (mut volume, _) = open(name);
    let mut root = list(&mut volume, "/");
    // Extras of single images, checked in their own tests.
    root.retain(|entry| {
        !["link", "packed", "lost+found", "contiguous.bin"].contains(&entry.name.as_str())
    });
    let names: Vec<&str> = root.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        names,
        ["Docs", "big.bin", "empty.txt", "hello.txt", "many"],
        "{name}"
    );
    for entry in &root {
        assert!(!entry.name_lossy);
        let year_2020 = 1_577_836_800;
        assert!(
            entry.modified.is_some_and(|t| t > year_2020),
            "{name}: {entry:?}"
        );
    }
    assert_eq!(root[0].kind, EntryKind::Directory);
    assert_eq!(root[1].kind, EntryKind::File);
    assert_eq!(root[1].size, 300 * 1024);
    assert_eq!(root[2].size, 0);

    assert_eq!(read_all(&mut volume, "/hello.txt"), b"Hello from Toren!\n");
    assert_eq!(read_all(&mut volume, "/empty.txt"), b"");
    assert_eq!(
        read_all(&mut volume, "/big.bin"),
        pattern(300 * 1024, 0),
        "{name}"
    );
    assert_eq!(
        read_all(&mut volume, "/Docs/sub/deep/pattern.bin"),
        pattern(10000, 3)
    );

    let docs = list(&mut volume, "/Docs");
    let docs_names: Vec<&str> = docs.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(docs_names, [UNICODE_NAME, "sub"]);
    let path = format!("/Docs/{UNICODE_NAME}");
    assert_eq!(read_all(&mut volume, &path), "Räksmörgås\n".as_bytes());

    let many = list(&mut volume, "/many");
    assert_eq!(many.len(), 300, "{name}");
    for (i, entry) in many.iter().enumerate() {
        assert_eq!(
            entry.name,
            format!("file number {i:03} with a long name.txt")
        );
        assert_eq!(entry.size, format!("{i}\n").len() as u64);
    }
    let last = "/many/file number 299 with a long name.txt";
    assert_eq!(read_all(&mut volume, last), b"299\n");

    // Stopping early stops.
    let mut seen = 0;
    volume
        .read_dir("/many", &mut |_| {
            seen += 1;
            seen < 5
        })
        .unwrap();
    assert_eq!(seen, 5);

    // Errors are the same on every file system.
    let mut buf = [0u8; 4];
    assert_eq!(volume.read("/nope.txt", 0, &mut buf), Err(Error::NotFound));
    assert_eq!(volume.read("/Docs", 0, &mut buf), Err(Error::IsADirectory));
    assert_eq!(volume.read("/", 0, &mut buf), Err(Error::IsADirectory));
    assert_eq!(
        volume.metadata("/hello.txt/x").map(|_| ()),
        Err(Error::NotADirectory)
    );
    assert_eq!(
        volume.read_dir("/hello.txt", &mut |_| true),
        Err(Error::NotADirectory)
    );
    assert_eq!(
        volume.metadata("/Docs/../hello.txt").map(|_| ()),
        Err(Error::BadPath)
    );
    assert_eq!(volume.metadata("/").unwrap().kind, EntryKind::Directory);
}

#[test]
fn fat12() {
    check_common_tree("fat12");
}

#[test]
fn fat16() {
    check_common_tree("fat16");
}

#[test]
fn fat32() {
    check_common_tree("fat32");
    let (volume, _) = open("fat32");
    assert_eq!(volume.info().kind, Kind::Fat);
    assert_eq!(volume.info().label, "TORENTEST");
    assert!(!volume.info().dirty);
}

#[test]
fn fat_and_exfat_names_are_case_insensitive() {
    for name in ["fat32", "exfat"] {
        let (mut volume, _) = open(name);
        assert_eq!(read_all(&mut volume, "/HELLO.TXT"), b"Hello from Toren!\n");
        let deep = read_all(&mut volume, "/docs/SUB/Deep/PATTERN.bin");
        assert_eq!(deep, pattern(10000, 3));
        let path = "/DOCS/LÅNG FIL MED ÅÄÖ OCH 😀.TXT";
        assert_eq!(
            read_all(&mut volume, path),
            "Räksmörgås\n".as_bytes(),
            "{name}"
        );
    }
}

#[test]
fn ext2() {
    check_common_tree("ext2");
}

#[test]
fn ext4() {
    check_common_tree("ext4");
    let (mut volume, _) = open("ext4");
    assert_eq!(volume.info().kind, Kind::Ext);
    assert_eq!(volume.info().label, "torentest");
    let link = volume.metadata("/link").unwrap();
    assert_eq!(link.kind, EntryKind::Symlink);
    assert_eq!(link.size, "hello.txt".len() as u64);
    assert!(
        list(&mut volume, "/")
            .iter()
            .any(|entry| entry.name == "link" && entry.kind == EntryKind::Symlink)
    );
    let mut buf = [0u8; 4];
    assert!(matches!(
        volume.read("/link", 0, &mut buf),
        Err(Error::Unsupported(_))
    ));
    // ext4 names are case-sensitive.
    assert_eq!(
        volume.metadata("/HELLO.TXT").map(|_| ()),
        Err(Error::NotFound)
    );
}

#[test]
fn ntfs() {
    check_common_tree("ntfs");
}

#[test]
fn ntfs_details() {
    let (mut volume, _) = open("ntfs");
    assert_eq!(volume.info().kind, Kind::Ntfs);
    assert_eq!(volume.info().label, "TORENTEST");
    assert!(!volume.info().dirty);
    // Metadata files ($MFT, $Bitmap, ...) are hidden, as in Windows.
    assert!(
        list(&mut volume, "/")
            .iter()
            .all(|entry| !entry.name.starts_with('$'))
    );
    assert_eq!(volume.metadata("/$MFT").map(|_| ()), Err(Error::NotFound));
    assert_eq!(read_all(&mut volume, "/HELLO.TXT"), b"Hello from Toren!\n");
    // A compressed file is refused, never returned as its raw compressed bytes.
    let packed = volume.metadata("/packed/compressed.txt").unwrap();
    assert_eq!(packed.size, 12 * 4000);
    let mut buf = [0u8; 16];
    assert_eq!(
        volume.read("/packed/compressed.txt", 0, &mut buf),
        Err(Error::Unsupported("NTFS-compressed file"))
    );
}

/// An index root's record size is a number from the disk, and that much memory is taken (DOS-282).
#[test]
fn ntfs_index_record_of_4_gib_is_corrupt() {
    let mut data = image("ntfs");
    // Every $INDEX_ROOT of file names: type of attribute, collation rule 1, 4 KiB records.
    let mut root = Vec::new();
    for number in [0x30u32, 1, 4096] {
        root.extend(number.to_le_bytes());
    }
    let roots: Vec<usize> = (0..data.len() - root.len())
        .step_by(8)
        .filter(|&at| data[at..at + root.len()] == root)
        .collect();
    assert!(!roots.is_empty());
    for at in roots {
        data[at + 8..at + 12].copy_from_slice(&u32::MAX.to_le_bytes());
    }
    let disk = ImageDisk {
        data,
        reads: Rc::new(Cell::new(0)),
        bad_from: Rc::new(Cell::new(u64::MAX)),
    };
    // Opening looks for hiberfil.sys in the root directory.
    assert_eq!(Volume::open(disk).err(), Some(Error::Corrupt));
}

#[test]
fn probe_recognizes_every_image() {
    for (name, kind) in [
        ("fat12", Kind::Fat),
        ("fat32", Kind::Fat),
        ("exfat", Kind::ExFat),
        ("ext2", Kind::Ext),
        ("ext4", Kind::Ext),
        ("ntfs", Kind::Ntfs),
    ] {
        let mut disk = ImageDisk {
            data: image(name),
            reads: Rc::new(Cell::new(0)),
            bad_from: Rc::new(Cell::new(u64::MAX)),
        };
        assert_eq!(probe(&mut disk), Ok(kind), "{name}");
    }
}

#[test]
fn reads_are_cached() {
    let (mut volume, reads) = open("fat32");
    let before = reads.get();
    let mut buf = [0u8; 4];
    for _ in 0..50 {
        volume.read("/hello.txt", 0, &mut buf).unwrap();
    }
    assert!(
        reads.get() - before < 10,
        "{} disk reads",
        reads.get() - before
    );
}

#[test]
fn fat_file_longer_than_its_cluster_chain_is_corrupt() {
    for name in ["fat12", "fat32"] {
        let mut data = image(name);
        // The 8.3 record of hello.txt: grow its size past its one cluster.
        let at = data.windows(11).position(|w| w == b"HELLO   TXT").unwrap();
        data[at + 28..at + 32].copy_from_slice(&100_000u32.to_le_bytes());
        let disk = ImageDisk {
            data,
            reads: Rc::new(Cell::new(0)),
            bad_from: Rc::new(Cell::new(u64::MAX)),
        };
        let mut volume = Volume::open(disk).unwrap();
        assert_eq!(volume.metadata("/hello.txt").unwrap().size, 100_000);
        let mut buf = vec![0u8; 100_000];
        assert_eq!(
            volume.read("/hello.txt", 0, &mut buf),
            Err(Error::Corrupt),
            "{name}"
        );
        // Inside the part that exists, reading works.
        assert_eq!(volume.read("/hello.txt", 0, &mut buf[..18]), Ok(18));
    }
}

#[test]
fn work_budget_is_per_call_and_refilled_per_entry() {
    for (name, limit) in [("fat32", 40), ("exfat", 40), ("ext4", 40), ("ntfs", 200)] {
        let (mut volume, _) = open(name);
        // Listing the 300 entries of /many needs more than 40 block reads in
        // all (about 200 on FAT32, 50 on ext4) but far fewer per entry: the
        // budget is refilled for each one. The NTFS crate reads a block in
        // many small pieces, and each of them counts.
        volume.set_work_limit(limit);
        assert_eq!(list(&mut volume, "/many").len(), 300, "{name}");
        // Reading 300 KiB needs at least 75 blocks: not within 40.
        volume.set_work_limit(40);
        let mut buf = vec![0u8; 300 * 1024];
        assert_eq!(
            volume.read("/big.bin", 0, &mut buf),
            Err(Error::TooMuchWork),
            "{name}"
        );
        // The next call gets a fresh budget.
        volume.set_work_limit(foreign_fs::WORK_LIMIT);
        assert_eq!(volume.read("/big.bin", 0, &mut buf), Ok(300 * 1024));
    }
}

#[test]
fn disk_errors_are_io_errors() {
    for name in ["fat12", "fat32", "exfat", "ext2", "ext4", "ntfs"] {
        let bad_from = Rc::new(Cell::new(u64::MAX));
        let disk = ImageDisk {
            data: image(name),
            reads: Rc::new(Cell::new(0)),
            bad_from: bad_from.clone(),
        };
        let mut volume = Volume::open(disk).unwrap();
        // Every block fails from now on; the cache still holds a few.
        bad_from.set(0);
        let mut buf = vec![0u8; 300 * 1024];
        assert_eq!(
            volume.read("/big.bin", 0, &mut buf),
            Err(Error::Io),
            "{name}"
        );
        assert_eq!(
            volume.read_dir("/many", &mut |_| true),
            Err(Error::Io),
            "{name}"
        );
    }
}

#[test]
fn exfat() {
    check_common_tree("exfat");
    let (volume, _) = open("exfat");
    assert_eq!(volume.info().kind, Kind::ExFat);
    assert_eq!(volume.info().label, "TORENTEST");
    assert!(!volume.info().dirty);
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

/// The byte offsets of the File and Stream Extension entries of the exFAT
/// entry set named `name` (found through its File Name entry).
fn exfat_set(data: &[u8], name: &str) -> (usize, usize) {
    let utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let text = data.windows(utf16.len()).position(|w| w == utf16).unwrap();
    let stream = text - 2 - 32;
    assert_eq!(data[stream], 0xC0);
    assert_eq!(data[stream - 32], 0x85);
    (stream - 32, stream)
}

/// Recompute an exFAT entry set's checksum after a change.
fn exfat_fix_checksum(data: &mut [u8], file: usize) {
    let len = (usize::from(data[file + 1]) + 1) * 32;
    let mut sum: u16 = 0;
    for (i, &byte) in data[file..file + len].iter().enumerate() {
        if i != 2 && i != 3 {
            sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
        }
    }
    data[file + 2..file + 4].copy_from_slice(&sum.to_le_bytes());
}

fn exfat_open(data: Vec<u8>) -> Volume<ImageDisk> {
    let disk = ImageDisk {
        data,
        reads: Rc::new(Cell::new(0)),
        bad_from: Rc::new(Cell::new(u64::MAX)),
    };
    Volume::open(disk).unwrap()
}

#[test]
fn exfat_contiguous_files_do_not_use_the_fat() {
    let mut data = image("exfat");
    let expected: Vec<u8> = (0..=255u8).cycle().take(16384).collect();
    let (file, stream) = exfat_set(&data, "contiguous.bin");
    let fat = usize::try_from(le32(&data, 80)).unwrap() << data[108];
    let first = le32(&data, stream + 20);
    let clusters = 16384 >> (data[108] + data[109]);
    // Mark it NoFatChain (fuse-exfat already does for a file written in one
    // piece, as Windows and Linux do) and fill its FAT entries with "bad
    // cluster": the reader must not follow them.
    data[stream + 1] |= 0x02;
    exfat_fix_checksum(&mut data, file);
    for i in 0..clusters {
        let at = fat + 4 * (first + i) as usize;
        data[at..at + 4].copy_from_slice(&0xFFFF_FFF7u32.to_le_bytes());
    }
    // The fragmented big.bin must go through the FAT, so both paths are tested.
    let (_, big) = exfat_set(&data, "big.bin");
    assert_eq!(data[big + 1] & 0x02, 0, "big.bin is not fragmented");
    let mut volume = exfat_open(data);
    assert_eq!(read_all(&mut volume, "/contiguous.bin"), expected);
}

#[test]
fn exfat_data_past_the_valid_length_reads_as_zeros() {
    let mut data = image("exfat");
    let (file, stream) = exfat_set(&data, "contiguous.bin");
    data[stream + 8..stream + 16].copy_from_slice(&1000u64.to_le_bytes());
    exfat_fix_checksum(&mut data, file);
    let mut volume = exfat_open(data);
    let content = read_all(&mut volume, "/contiguous.bin");
    assert_eq!(content.len(), 16384);
    let expected: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    assert_eq!(content[..1000], expected[..]);
    assert!(content[1000..].iter().all(|&b| b == 0));
    // The zeros are written, not left from the caller's buffer.
    let mut buf = vec![0xAA; 2000];
    assert_eq!(volume.read("/contiguous.bin", 500, &mut buf), Ok(2000));
    assert_eq!(buf[..500], expected[500..]);
    assert!(buf[500..].iter().all(|&b| b == 0));
}

#[test]
fn exfat_bad_entry_set_is_an_error_not_a_short_listing() {
    let mut data = image("exfat");
    let (file, _) = exfat_set(&data, "pattern.bin");
    data[file + 2] ^= 0xFF; // checksum
    let mut volume = exfat_open(data);
    assert_eq!(
        volume.read_dir("/Docs/sub/deep", &mut |_| true),
        Err(Error::Corrupt)
    );
    let mut data = image("exfat");
    let (_, stream) = exfat_set(&data, "pattern.bin");
    data[stream + 8] ^= 1; // a changed byte without a fixed checksum
    let mut volume = exfat_open(data);
    assert_eq!(
        volume.read_dir("/Docs/sub/deep", &mut |_| true),
        Err(Error::Corrupt)
    );
}

/// DOS-276: the first cluster in an entry set is a number anyone may have written there.
#[test]
fn exfat_first_cluster_outside_the_heap_is_corrupt() {
    let count = le32(&image("exfat"), 92);
    for first in [0, 1, count + 2, u32::MAX] {
        for contiguous in [false, true] {
            let mut data = image("exfat");
            for name in ["big.bin", "Docs"] {
                let (file, stream) = exfat_set(&data, name);
                data[stream + 20..stream + 24].copy_from_slice(&first.to_le_bytes());
                data[stream + 1] = data[stream + 1] & !0x02 | u8::from(contiguous) << 1;
                exfat_fix_checksum(&mut data, file);
            }
            let mut volume = exfat_open(data);
            let mut buf = [0; 100];
            assert_eq!(
                volume.read("/big.bin", 0, &mut buf),
                Err(Error::Corrupt),
                "first cluster {first}, contiguous {contiguous}"
            );
            assert_eq!(
                volume.read_dir("/Docs", &mut |_| true),
                Err(Error::Corrupt),
                "first cluster {first}, contiguous {contiguous}"
            );
        }
    }
}

#[test]
fn exfat_dirty_flag_and_boot_checksum() {
    let mut data = image("exfat");
    data[106] |= 0x02; // VolumeDirty: outside the boot checksum
    assert!(exfat_open(data).info().dirty);
    let mut data = image("exfat");
    data[100] ^= 1; // the serial number: inside the boot checksum
    let disk = ImageDisk {
        data,
        reads: Rc::new(Cell::new(0)),
        bad_from: Rc::new(Cell::new(u64::MAX)),
    };
    assert_eq!(Volume::open(disk).map(|_| ()), Err(Error::Corrupt));
}
