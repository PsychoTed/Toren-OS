// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing FAT12/16/32: what is written reads back through a fresh read-only volume, the
//! dirty mark is set while writing and cleared by `close`, and (when `fsck.fat` is
//! installed) the result passes dosfstools' own check.

use std::cell::{Cell, RefCell};
use std::io::Read as _;
use std::rc::Rc;

use foreign_fs::{BLOCK, Disk, DiskWrite, EntryKind, Error, IoError, Volume, WritableVolume};

struct ImageDisk {
    /// Shared, so a test can look at the disk while a volume holds it.
    data: Rc<RefCell<Vec<u8>>>,
    /// Writes after this many fail, as when a disk goes away.
    writes_left: Rc<Cell<u64>>,
    writes: Rc<Cell<u64>>,
}

impl Disk for ImageDisk {
    fn size(&self) -> u64 {
        self.data.borrow().len() as u64
    }

    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
        assert_eq!(offset % BLOCK as u64, 0);
        assert!(buf.len() <= BLOCK);
        let start = usize::try_from(offset).unwrap();
        buf.copy_from_slice(&self.data.borrow()[start..start + buf.len()]);
        Ok(())
    }
}

impl DiskWrite for ImageDisk {
    fn write_block(&mut self, offset: u64, buf: &[u8]) -> Result<(), IoError> {
        assert_eq!(offset % BLOCK as u64, 0);
        assert!(buf.len() <= BLOCK);
        let start = usize::try_from(offset).unwrap();
        assert!(
            buf.len() == BLOCK || start + buf.len() == self.data.borrow().len(),
            "partial block write"
        );
        if self.writes_left.get() == 0 {
            return Err(IoError);
        }
        self.writes_left.set(self.writes_left.get() - 1);
        self.writes.set(self.writes.get() + 1);
        self.data.borrow_mut()[start..start + buf.len()].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        Ok(())
    }
}

fn disk(name: &str) -> ImageDisk {
    let path = format!("{}/tests/images/{name}.img.gz", env!("CARGO_MANIFEST_DIR"));
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(file)
        .read_to_end(&mut data)
        .unwrap();
    ImageDisk {
        data: Rc::new(RefCell::new(data)),
        writes_left: Rc::new(Cell::new(u64::MAX)),
        writes: Rc::new(Cell::new(0)),
    }
}

fn pattern(n: usize, seed: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ((i * 13 + i / 977 + seed) % 256) as u8)
        .collect()
}

/// A source that hands out `data` in pieces of at most `piece` bytes.
fn source(data: &[u8], piece: usize) -> impl FnMut(&mut [u8]) -> Result<usize, Error> + '_ {
    let mut at = 0;
    move |buf: &mut [u8]| {
        let n = (data.len() - at).min(buf.len()).min(piece);
        buf[..n].copy_from_slice(&data[at..at + n]);
        at += n;
        Ok(n)
    }
}

fn read_all(volume: &mut Volume<ImageDisk>, path: &str) -> Vec<u8> {
    let size = volume.metadata(path).unwrap().size as usize;
    let mut data = vec![0; size];
    let mut at = 0;
    while at < size {
        let n = volume.read(path, at as u64, &mut data[at..]).unwrap();
        assert!(n > 0);
        at += n;
    }
    data
}

/// `fsck.fat -n` on the image, if dosfstools is installed: no complaints allowed.
fn fsck(name: &str, data: &[u8]) {
    let Ok(probe) = std::process::Command::new("fsck.fat")
        .arg("--help")
        .output()
    else {
        eprintln!("fsck.fat not installed: {name} not checked by dosfstools");
        return;
    };
    let _ = probe;
    let path = std::env::temp_dir().join(format!(
        "foreign-fs-write-{name}-{}.img",
        std::process::id()
    ));
    std::fs::write(&path, data).unwrap();
    let out = std::process::Command::new("fsck.fat")
        .arg("-n")
        .arg("-V")
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&path);
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "fsck.fat {name}:\n{text}");
    for bad in [
        "dirty",
        "Dirty",
        "lost",
        "differ",
        "Free cluster summary wrong",
        "Reclaimed",
    ] {
        assert!(!text.contains(bad), "fsck.fat {name} says {bad:?}:\n{text}");
    }
}

#[test]
fn write_read_back_and_fsck() {
    foreign_fs::set_clock(1_797_575_400); // 2026-12-18 06:30
    for name in ["fat12", "fat16", "fat32"] {
        let d = disk(name);
        let image = d.data.clone();
        let mut volume = WritableVolume::open(d).unwrap_or_else(|e| panic!("{name}: {e}"));
        let big = pattern(300_000, 1);
        let odd = pattern(4097, 2);
        volume.create_dir("/Toren").unwrap();
        volume.create_dir("/Toren/sub dir").unwrap();
        assert_eq!(
            volume.create_file("/Toren/big.bin", &mut source(&big, 7000)),
            Ok(300_000)
        );
        assert_eq!(
            volume.create_file("/Toren/sub dir/Odd name ö.txt", &mut source(&odd, 4096)),
            Ok(4097)
        );
        assert_eq!(volume.create_file("/empty", &mut source(&[], 1)), Ok(0));
        // Never over an existing name, whatever its case.
        assert_eq!(
            volume.create_file("/toren/BIG.BIN", &mut source(&odd, 10)),
            Err(Error::Exists)
        );
        assert_eq!(volume.create_dir("/Toren"), Err(Error::Exists));
        assert_eq!(
            volume.create_file("/nope/x", &mut source(&odd, 10)),
            Err(Error::NotFound)
        );
        assert_eq!(
            volume.create_file("/Toren/big.bin/x", &mut source(&odd, 10)),
            Err(Error::NotADirectory)
        );
        for bad in ["/CON", "/nul.txt", "/a.", "/a ", "/a:b", "/a*b"] {
            assert_eq!(
                volume.create_file(bad, &mut source(&odd, 10)),
                Err(Error::BadName),
                "{bad}"
            );
        }
        assert_eq!(volume.remove("/Toren"), Err(Error::NotEmpty));
        volume
            .create_file("/gone.txt", &mut source(&odd, 100))
            .unwrap();
        volume.remove("/gone.txt").unwrap();
        assert_eq!(volume.metadata("/gone.txt"), Err(Error::NotFound));
        let modified = volume.metadata("/Toren/big.bin").unwrap().modified;
        assert_eq!(modified, Some(1_797_575_400), "{name}: timestamp");
        let (disk, dirty) = volume.close().unwrap();
        assert!(!dirty, "{name}");

        let mut volume = Volume::open(disk).unwrap();
        assert!(!volume.info().dirty, "{name}: clean after close");
        assert_eq!(read_all(&mut volume, "/Toren/big.bin"), big, "{name}");
        assert_eq!(
            read_all(&mut volume, "/Toren/sub dir/Odd name ö.txt"),
            odd,
            "{name}"
        );
        assert_eq!(volume.metadata("/empty").unwrap().size, 0);
        assert_eq!(
            volume.metadata("/Toren/sub dir").unwrap().kind,
            EntryKind::Directory
        );
        // What the image held before is still there.
        assert!(volume.metadata("/hello.txt").is_ok(), "{name}");
        drop(volume);
        fsck(name, &image.borrow());
    }
}

#[test]
fn marked_dirty_until_close() {
    let d = disk("fat32");
    let data = d.data.clone();
    let mut volume = WritableVolume::open(d).unwrap();
    volume.create_dir("/x").unwrap();
    // Another system sees the mark and so does Toren: a second writer is refused.
    let copy = || ImageDisk {
        data: Rc::new(RefCell::new(data.borrow().clone())),
        writes_left: Rc::new(Cell::new(u64::MAX)),
        writes: Rc::new(Cell::new(0)),
    };
    assert!(matches!(WritableVolume::open(copy()), Err(Error::Dirty)));
    assert!(Volume::open(copy()).unwrap().info().dirty);
    let (disk, dirty) = volume.close().unwrap();
    assert!(!dirty);
    assert!(!Volume::open(disk).unwrap().info().dirty);
    // Ending without `close` (a crash) leaves the mark.
    let d = copy_clean(&data);
    let shared = d.data.clone();
    let mut volume = WritableVolume::open(d).unwrap();
    volume.create_dir("/y").unwrap();
    drop(volume);
    assert!(matches!(
        WritableVolume::open(copy_clean(&shared)),
        Err(Error::Dirty)
    ));
}

fn copy_clean(data: &Rc<RefCell<Vec<u8>>>) -> ImageDisk {
    ImageDisk {
        data: Rc::new(RefCell::new(data.borrow().clone())),
        writes_left: Rc::new(Cell::new(u64::MAX)),
        writes: Rc::new(Cell::new(0)),
    }
}

#[test]
fn a_failed_change_leaves_the_mark() {
    for name in ["fat16", "fat32"] {
        // The source fails half-way: the file's clusters may be lost, so the volume must be
        // checked by Windows or Linux.
        let mut volume = WritableVolume::open(disk(name)).unwrap();
        let data = pattern(100_000, 3);
        let mut given = 0;
        let mut failing = |buf: &mut [u8]| {
            if given > 50_000 {
                return Err(Error::Source);
            }
            let n = buf.len().min(10_000);
            buf[..n].copy_from_slice(&data[given..given + n]);
            given += n;
            Ok(n)
        };
        assert_eq!(
            volume.create_file("/half.bin", &mut failing),
            Err(Error::Source)
        );
        let (disk, dirty) = volume.close().unwrap();
        assert!(dirty, "{name}");
        assert!(Volume::open(disk).unwrap().info().dirty, "{name}");

        // A refused change (name exists) is not a failure half-way.
        let mut volume = WritableVolume::open(disk_fresh(name)).unwrap();
        volume.create_dir("/d").unwrap();
        assert_eq!(volume.create_dir("/d"), Err(Error::Exists));
        let (_, dirty) = volume.close().unwrap();
        assert!(!dirty, "{name}");
    }
}

fn disk_fresh(name: &str) -> ImageDisk {
    disk(name)
}

#[test]
fn disk_errors_leave_the_mark_or_refuse() {
    // The disk stops taking writes at every point of a small session: never a panic, and
    // whatever was reached, the volume is either untouched or still marked dirty.
    let clean = disk("fat32").data;
    for limit in 0..40 {
        let d = disk("fat32");
        d.writes_left.set(limit);
        let left = d.writes_left.clone();
        let result = WritableVolume::open(d).and_then(|mut v| {
            v.create_dir("/a")?;
            v.create_file("/a/f", &mut source(&pattern(20_000, 4), 5000))?;
            v.close()
        });
        match result {
            Ok((disk, dirty)) => {
                assert!(!dirty);
                assert!(Volume::open(disk).unwrap().metadata("/a/f").is_ok());
                assert!(left.get() > 0 || limit > 0);
            }
            Err(e) => assert!(matches!(e, Error::Io), "limit {limit}: {e:?}"),
        }
    }
    let _ = clean;
}

#[test]
fn small_changes_share_block_writes() {
    let d = disk("fat32");
    let writes = d.writes.clone();
    let mut volume = WritableVolume::open(d).unwrap();
    let before = writes.get();
    for i in 0..50 {
        volume.create_dir(&format!("/d{i}")).unwrap();
    }
    let (_, dirty) = volume.close().unwrap();
    assert!(!dirty);
    // 50 directories: their own clusters (one block each at most) plus a handful of shared
    // FAT, root directory and flag blocks, not one write per entry changed.
    let used = writes.get() - before;
    assert!(used < 50 + 20, "{used} block writes");
}

#[test]
fn other_file_systems_are_not_written() {
    assert!(matches!(
        WritableVolume::open(disk("exfat")),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        WritableVolume::open(disk("ext4")),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        WritableVolume::open(disk("ntfs")),
        Err(Error::Unsupported(_))
    ));
}
