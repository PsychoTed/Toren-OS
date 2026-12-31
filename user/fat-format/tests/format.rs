// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every size that is a border case, checked by the tools of other systems (`fsck.fat`, `fsck.exfat`) and by
//! what reads and writes them in Toren, and a power cut after every single write.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::process::Command;

use fat_format::{BLOCK, Device, Error, Kind, Partition, format, name_fits, size_fits};
use foreign_fs::{IoError, WritableVolume};

/// A sparse file that is a disk, and that fails from write number `left` on.
struct Image {
    file: File,
    path: PathBuf,
    size: u64,
    left: usize,
    writes: usize,
}

impl Image {
    fn new(name: &str, size: u64) -> Image {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        file.set_len(size).unwrap();
        Image {
            file,
            path,
            size,
            left: usize::MAX,
            writes: 0,
        }
    }

    /// What `tool` says of it.
    fn check(&self, tool: &str) {
        let out = Command::new(tool)
            .arg("-n")
            .arg(&self.path)
            .output()
            .unwrap_or_else(|e| panic!("{tool}: {e}"));
        let said = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{tool}: {said}");
        for word in [
            "differ", "Invalid", "invalid", "corrupt", "ERROR", "Warning",
        ] {
            assert!(!said.contains(word), "{tool}: {said}");
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Device for Image {
    type Error = ();

    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), ()> {
        assert!(offset.is_multiple_of(BLOCK as u64) && data.len().is_multiple_of(BLOCK));
        assert!(offset + data.len() as u64 <= self.size, "past the end");
        self.left = self.left.checked_sub(1).ok_or(())?;
        self.writes += 1;
        // A file has no room for a table of 512 MiB that is nearly all zeros.
        let mut old = vec![0; data.len()];
        self.file.read_exact_at(&mut old, offset).map_err(drop)?;
        if old != data {
            self.file.write_all_at(data, offset).map_err(drop)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), ()> {
        Ok(())
    }
}

/// The same file for `foreign-fs`, which wants a disk of its own.
struct Volume(File, u64);

impl Image {
    fn volume(&self) -> Volume {
        Volume(self.file.try_clone().unwrap(), self.size)
    }
}

impl foreign_fs::Disk for Volume {
    fn size(&self) -> u64 {
        self.1
    }

    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.0.read_exact_at(buf, offset).map_err(|_| IoError)
    }
}

impl foreign_fs::DiskWrite for Volume {
    fn write_block(&mut self, offset: u64, data: &[u8]) -> Result<(), IoError> {
        self.0.write_all_at(data, offset).map_err(|_| IoError)
    }

    fn flush(&mut self) -> Result<(), IoError> {
        Ok(())
    }
}

const TOOLS: [(Kind, &str); 2] = [(Kind::Fat32, "fsck.fat"), (Kind::ExFat, "fsck.exfat")];

fn partition(size: u64, sector_size: u32, name: &str) -> Partition<'_> {
    Partition {
        first: 2048,
        sectors: size / u64::from(sector_size),
        sector_size,
        serial: 0x1234_abcd,
        name,
    }
}

fn made(kind: Kind, size: u64, sector_size: u32, name: &str) -> Image {
    let mut image = Image::new(
        &format!("{kind:?}-{size}-{sector_size}-{}.img", std::process::id()),
        size,
    );
    // What was there before must not shine through.
    let len = size.min(3 << 20) as usize;
    image.file.write_all_at(&vec![0xa5; len], 0).unwrap();
    image
        .file
        .write_all_at(&vec![0xa5; len], size - len as u64)
        .unwrap();
    let part = partition(size, sector_size, name);
    format(&mut image, kind, &part, &mut vec![0xff; 64 << 10])
        .unwrap_or_else(|e| panic!("{kind:?} {size}: {e:?}"));
    image
}

#[test]
fn other_systems_find_nothing_wrong() {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    // The sizes at both sides of where the clusters get larger, and odd ones.
    let sizes = [
        8 * MIB,
        34 * MIB,
        64 * MIB,
        100 * MIB + 512 * 3,
        256 * MIB - 4096,
        256 * MIB,
        300 * MIB,
        GIB - 512,
        GIB,
        8 * GIB - 4096,
        8 * GIB,
        16 * GIB,
        32 * GIB - 4096,
        32 * GIB,
        931 * GIB + 4096,
        2048 * GIB - 4096,
        4000 * GIB,
    ];
    let mut checked = [0; 2];
    for size in sizes {
        for sector_size in [512, 4096] {
            for (n, (kind, tool)) in TOOLS.into_iter().enumerate() {
                let size = size / u64::from(sector_size) * u64::from(sector_size);
                if size_fits(kind, size / u64::from(sector_size), sector_size).is_err() {
                    continue;
                }
                let image = made(kind, size, sector_size, "Games");
                image.check(tool);
                checked[n] += 1;
            }
        }
    }
    assert_eq!(checked, [26, 34]);
}

#[test]
fn sizes_that_cannot_be() {
    assert_eq!(
        size_fits(Kind::Fat32, (32 << 20) / 512, 512),
        Err(Error::TooSmall)
    );
    assert_eq!(
        size_fits(Kind::Fat32, (200 << 20) / 4096, 4096),
        Err(Error::TooSmall)
    );
    assert_eq!(size_fits(Kind::Fat32, 1 << 32, 512), Err(Error::TooLarge));
    assert_eq!(
        size_fits(Kind::ExFat, (8 << 20) / 512 - 1, 512),
        Err(Error::TooSmall)
    );
    assert_eq!(size_fits(Kind::ExFat, u64::MAX, 512), Err(Error::TooLarge));
    for kind in [Kind::Fat32, Kind::ExFat] {
        assert_eq!(size_fits(kind, 0, 512), Err(Error::TooSmall));
        assert_eq!(size_fits(kind, 1 << 20, 520), Err(Error::Unsupported));
    }
}

#[test]
fn toren_writes_files_in_it() {
    for (kind, tool) in TOOLS {
        for sector_size in [512, 4096] {
            let image = made(kind, 400 << 20, sector_size, "");
            let mut volume = WritableVolume::open(image.volume()).unwrap();
            volume.create_dir("/Pictures").unwrap();
            let mut left = 300_000;
            let mut source = |buf: &mut [u8]| {
                let len = buf.len().min(left);
                buf[..len].fill(7);
                left -= len;
                Ok(len)
            };
            volume
                .create_file("/Pictures/a long name.jpg", &mut source)
                .unwrap();
            volume.close().unwrap();
            let mut volume = foreign_fs::Volume::open(image.volume()).unwrap();
            assert_eq!(
                volume.metadata("/Pictures/a long name.jpg").unwrap().size,
                300_000
            );
            image.check(tool);
        }
    }
}

#[test]
fn a_power_cut_leaves_nothing_or_all() {
    for ((kind, _), size) in TOOLS.into_iter().zip([40 << 20, 8 << 20]) {
        let before = made(Kind::ExFat, size, 512, "Old");
        let part = partition(size, 512, "New");
        let mut buf = vec![0; BLOCK];
        let mut whole = Image::new(&format!("whole-{kind:?}.img"), size);
        format(&mut whole, kind, &part, &mut buf).unwrap();
        for left in 0..whole.writes {
            // Each on top of the one before it: the first `left` writes are the same again.
            let mut image = Image {
                file: before.file.try_clone().unwrap(),
                path: PathBuf::new(),
                size,
                left,
                writes: 0,
            };
            assert_eq!(
                format(&mut image, kind, &part, &mut buf),
                Err(Error::Device(()))
            );
            let seen = foreign_fs::Volume::open(image.volume()).is_ok();
            assert_eq!(
                seen,
                left == 0,
                "{kind:?} after {left} of {} writes",
                whole.writes
            );
        }
    }
}

#[test]
fn names() {
    for name in ["", "Games", "MY DISK", "a-b_c"] {
        assert!(
            name_fits(Kind::Fat32, name) && name_fits(Kind::ExFat, name),
            "{name}"
        );
    }
    assert!(!name_fits(Kind::Fat32, "Spelgömma") && name_fits(Kind::ExFat, "Spelgömma"));
    for name in ["twelve chars", " a", "a ", "a/b", "a\nb", "a:b"] {
        assert!(
            !name_fits(Kind::Fat32, name) && !name_fits(Kind::ExFat, name),
            "{name}"
        );
    }
}
