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
    root.retain(|entry| !["link", "packed", "lost+found"].contains(&entry.name.as_str()));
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
fn fat_names_are_case_insensitive() {
    let (mut volume, _) = open("fat32");
    assert_eq!(read_all(&mut volume, "/HELLO.TXT"), b"Hello from Toren!\n");
    assert_eq!(
        read_all(&mut volume, "/docs/SUB/Deep/PATTERN.bin"),
        pattern(10000, 3)
    );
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

#[test]
fn probe_recognizes_every_image() {
    for (name, kind) in [
        ("fat12", Kind::Fat),
        ("fat32", Kind::Fat),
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
    // NTFS is left out: the `ntfs` crate panics when a read fails inside one
    // of its binrw-derived structures, and an exhausted budget is a failed
    // read (docs/FOREIGN_FS.md, known upstream panics).
    for name in ["fat32", "ext4"] {
        let (mut volume, _) = open(name);
        // Listing the 300 entries of /many needs more than 40 block reads in
        // all (about 200 on FAT32, 50 on ext4) but far fewer per entry: the
        // budget is refilled for each one.
        volume.set_work_limit(40);
        assert_eq!(list(&mut volume, "/many").len(), 300, "{name}");
        // Reading 300 KiB needs at least 75 blocks: not within 40.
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
    // NTFS is left out for the reason given in the budget test above.
    for name in ["fat12", "fat32", "ext2", "ext4"] {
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
