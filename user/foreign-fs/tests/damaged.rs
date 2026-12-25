// SPDX-License-Identifier: MIT OR Apache-2.0
//! Damaged volumes: random bytes overwritten in each test image's used blocks.
//! Whatever the bytes say, every call must return (the work budget) and must
//! not panic: in Toren a panic aborts the file system server, which fails
//! closed (the volume becomes unavailable) but is still a bug. Failing cases
//! print the image and the damage, so they can be replayed.
//!
//! Panics inside the crates that are known and reported upstream are listed
//! in [`KNOWN_UPSTREAM_PANICS`] and tolerated; any other panic fails.

use std::cell::{Cell, RefCell};
use std::io::Read as _;
use std::panic;
use std::sync::{Once, OnceLock};

use foreign_fs::{BLOCK, Disk, DiskWrite, EntryKind, IoError, Volume, WritableVolume};
use proptest::prelude::*;
use proptest::test_runner::TestRunner;

struct ImageDisk(Vec<u8>);

impl Disk for ImageDisk {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let start = usize::try_from(offset).unwrap();
        assert_eq!(start % BLOCK, 0);
        buf.copy_from_slice(&self.0[start..start + buf.len()]);
        Ok(())
    }
}

impl DiskWrite for ImageDisk {
    fn write_block(&mut self, offset: u64, buf: &[u8]) -> Result<(), IoError> {
        let start = usize::try_from(offset).unwrap();
        self.0[start..start + buf.len()].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        Ok(())
    }
}

/// `crate-version/src/file.rs:line` of panics in the parsers that damaged
/// volumes reach, found by this test, with the upstream report. Remove an
/// entry when the crate is upgraded to a version that fixes it.
const KNOWN_UPSTREAM_PANICS: [&str; 1] = [
    // A file whose size is larger than its extents map: `file_blocks.next().unwrap()`.
    "ext4-view-1.0.0/src/file.rs:132",
];

thread_local! {
    static PANIC_AT: RefCell<Option<String>> = const { RefCell::new(None) };
    static RECORDING: Cell<bool> = const { Cell::new(false) };
}

/// Remember where a panic in [`no_new_panic`] happened instead of printing it. Others are
/// printed as usual: the tests report their failing case that way.
fn record_panics() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !RECORDING.get() {
                return usual(info);
            }
            let at = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            let message = info.payload_as_str().unwrap_or("").to_string();
            PANIC_AT.with(|cell| *cell.borrow_mut() = Some(format!("{at} {message}")));
        }));
    });
}

/// Run `f`; a panic fails unless it is a known upstream one.
fn no_new_panic(f: impl FnOnce()) -> Result<(), String> {
    record_panics();
    PANIC_AT.with(|cell| *cell.borrow_mut() = None);
    RECORDING.set(true);
    let returned = panic::catch_unwind(panic::AssertUnwindSafe(f)).is_ok();
    RECORDING.set(false);
    if returned {
        return Ok(());
    }
    let at = PANIC_AT
        .with(|cell| cell.borrow_mut().take())
        .unwrap_or_default();
    if KNOWN_UPSTREAM_PANICS.iter().any(|known| at.contains(known)) {
        Ok(())
    } else {
        Err(at)
    }
}

const IMAGES: [&str; 7] = ["fat12", "fat16", "fat32", "exfat", "ext2", "ext4", "ntfs"];

fn images() -> &'static Vec<Vec<u8>> {
    static IMAGES_DATA: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    IMAGES_DATA.get_or_init(|| {
        IMAGES
            .iter()
            .map(|name| {
                let path = format!("{}/tests/images/{name}.img.gz", env!("CARGO_MANIFEST_DIR"));
                let mut data = Vec::new();
                flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
                    .read_to_end(&mut data)
                    .unwrap();
                data
            })
            .collect()
    })
}

/// The blocks of an image that hold anything: metadata, and some file
/// data. Damage goes there, not into the empty space that fills most of it.
fn used_blocks(image: &[u8]) -> Vec<usize> {
    image
        .chunks(BLOCK)
        .enumerate()
        .filter(|(_, block)| block.iter().any(|&b| b != 0))
        .map(|(i, _)| i)
        .collect()
}

/// Walk the whole tree the way a file manager would, reading the start of
/// every file. Errors are fine; only panics and hangs are failures.
fn walk(volume: &mut Volume<ImageDisk>) {
    let mut stack = vec![String::from("/")];
    let mut visited = 0;
    while let Some(dir) = stack.pop() {
        let mut children = Vec::new();
        let _ = volume.read_dir(&dir, &mut |entry| {
            children.push(entry);
            true
        });
        for entry in children {
            visited += 1;
            if visited > 2000
                || entry.name_lossy
                || entry.name.is_empty()
                || entry.name.contains('/')
            {
                continue;
            }
            let path = if dir == "/" {
                format!("/{}", entry.name)
            } else {
                format!("{dir}/{}", entry.name)
            };
            let _ = volume.metadata(&path);
            match entry.kind {
                EntryKind::Directory if stack.len() < 64 && path.len() < 1024 => stack.push(path),
                EntryKind::File => {
                    let mut buf = vec![0u8; 20_000];
                    let _ = volume.read(&path, 0, &mut buf);
                    let _ = volume.read(&path, entry.size.saturating_sub(100), &mut buf);
                }
                _ => {}
            }
        }
    }
}

/// Cases per run. Fixed here, not taken from `PROPTEST_CASES` (CI sets 2048
/// for the cheap property tests): each case walks a whole file system. With
/// the parsers optimized in the test profile (user/Cargo.toml) 256 cases take
/// about 15 s. The seed still comes from `PROPTEST_RNG_SEED`, so every CI run
/// tries different damage. Longer runs: `DAMAGED_CASES=20000`.
fn cases() -> u32 {
    std::env::var("DAMAGED_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(256)
}

#[test]
fn damaged_volumes_never_panic_or_hang() {
    let config = ProptestConfig {
        cases: cases(),
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    let mut runner = TestRunner::new(config);
    let strategy = (
        0..IMAGES.len(),
        prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..64),
    );
    let result = runner.run(&strategy, |(which, damage)| {
        let mut data = images()[which].clone();
        let blocks = used_blocks(&data);
        for (at, value) in &damage {
            let spot = at.index(blocks.len() * BLOCK);
            let offset = blocks[spot / BLOCK] * BLOCK + spot % BLOCK;
            if offset < data.len() {
                data[offset] = *value;
            }
        }
        let outcome = no_new_panic(|| {
            if let Ok(mut volume) = Volume::open(ImageDisk(data)) {
                walk(&mut volume);
            }
        });
        prop_assert!(
            outcome.is_ok(),
            "{}: panic at {}",
            IMAGES[which],
            outcome.unwrap_err()
        );
        Ok(())
    });
    if let Err(failure) = result {
        panic!("{failure}");
    }
}

/// Every exFAT entry set in `image`: the offset of its File entry and its length in bytes.
fn exfat_sets(image: &[u8]) -> Vec<(usize, usize)> {
    (0..image.len() - 64)
        .step_by(32)
        .filter(|&at| image[at] == 0x85 && image[at + 32] == 0xC0)
        .map(|at| (at, (usize::from(image[at + 1]) + 1) * 32))
        .filter(|&(at, len)| at + len <= image.len())
        .filter(|&(at, len)| exfat_checksum(&image[at..at + len]) == image[at + 2..at + 4])
        .collect()
}

fn exfat_checksum(set: &[u8]) -> [u8; 2] {
    let mut sum: u16 = 0;
    for (i, &byte) in set.iter().enumerate() {
        if i != 2 && i != 3 {
            sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
        }
    }
    sum.to_le_bytes()
}

/// Change what is there: a file and a directory in every directory, then remove everything.
fn change_all(volume: &mut WritableVolume<ImageDisk>, tree: &[(String, EntryKind)]) {
    for (path, kind) in tree {
        if *kind == EntryKind::Directory {
            let mut left = 3000;
            let _ = volume.create_file(&format!("{path}/new file.bin"), &mut |buf| {
                let n = buf.len().min(left);
                left -= n;
                Ok(n)
            });
            let _ = volume.create_dir(&format!("{path}/new directory"));
        }
    }
    for (path, _) in tree.iter().rev() {
        let _ = volume.remove(path);
    }
}

/// The names in the image, parents first. Taken from the undamaged one.
fn tree(image: &[u8]) -> Vec<(String, EntryKind)> {
    let mut volume = Volume::open(ImageDisk(image.to_vec())).unwrap();
    let mut found = vec![(String::new(), EntryKind::Directory)];
    let mut next = 0;
    while next < found.len() {
        let (dir, kind) = found[next].clone();
        next += 1;
        if kind == EntryKind::Directory {
            let path = if dir.is_empty() { "/" } else { &dir };
            volume
                .read_dir(path, &mut |entry| {
                    found.push((format!("{dir}/{}", entry.name), entry.kind));
                    true
                })
                .unwrap();
        }
    }
    found
}

/// Random bytes in an exFAT entry set almost never pass its checksum, so the test above does
/// not reach what is behind it. Here the numbers in the sets are wrong and the checksums right,
/// as on a stick that someone has prepared (DOS-276). Reads and writes.
#[test]
fn exfat_sets_with_wrong_numbers_never_panic_or_hang() {
    let image = &images()[IMAGES.iter().position(|&name| name == "exfat").unwrap()];
    let sets = exfat_sets(image);
    let tree = tree(image);
    assert!(sets.len() > 5, "only {} entry sets found", sets.len());
    // Fields of the File and Stream Extension entries: offset in the set and length.
    const FIELDS: [(usize, usize); 9] = [
        (1, 1),       // SecondaryCount
        (4, 2),       // FileAttributes
        (12, 4),      // LastModifiedTimestamp
        (23, 1),      // LastModifiedUtcOffset
        (32 + 1, 1),  // GeneralSecondaryFlags
        (32 + 3, 1),  // NameLength
        (32 + 8, 8),  // ValidDataLength
        (32 + 20, 4), // FirstCluster
        (32 + 24, 8), // DataLength
    ];
    const FIRST_CLUSTER: usize = 7;
    let number = prop_oneof![
        0u64..8,
        (0u64..8).prop_map(|n| u64::MAX - n),
        (0u32..64).prop_map(|n| 1 << n),
        (0u64..4096).prop_map(|n| n * 512),
        any::<u64>(),
    ];
    let strategy = prop::collection::vec(
        (
            any::<prop::sample::Index>(),
            // Half of the damage is to where the data is: that is what is followed.
            prop_oneof![0..FIELDS.len(), Just(FIRST_CLUSTER)],
            number,
            prop::option::of(any::<bool>()),
        ),
        1..6,
    );
    let mut runner = TestRunner::new(ProptestConfig {
        // Each case also writes, so it takes twice as long as one above.
        cases: cases().div_ceil(2),
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let result = runner.run(&strategy, |damage| {
        let mut data = image.clone();
        for (which, field, value, contiguous) in &damage {
            let (at, _) = sets[which.index(sets.len())];
            let (offset, len) = FIELDS[*field];
            data[at + offset..at + offset + len].copy_from_slice(&value.to_le_bytes()[..len]);
            // A chain in the FAT or not (NoFatChain); a set without either is refused early.
            if let Some(contiguous) = contiguous {
                data[at + 33] = 1 | u8::from(*contiguous) << 1;
            }
            let len = (usize::from(data[at + 1]) + 1) * 32;
            if let Some(set) = data.get(at..at + len) {
                let sum = exfat_checksum(set);
                data[at + 2..at + 4].copy_from_slice(&sum);
            }
        }
        let outcome = no_new_panic(|| {
            if let Ok(mut volume) = Volume::open(ImageDisk(data.clone())) {
                walk(&mut volume);
            }
            if let Ok(mut volume) = WritableVolume::open(ImageDisk(data)) {
                change_all(&mut volume, &tree);
                let _ = volume.close();
            }
        });
        prop_assert!(outcome.is_ok(), "panic at {}", outcome.unwrap_err());
        Ok(())
    });
    if let Err(failure) = result {
        panic!("{failure}");
    }
}

/// Random bytes rarely make a length wrong by just a little, or put it at the end of its record.
/// Here every damage is a number in an NTFS file or index record, near the limits (DOS-282).
#[test]
fn ntfs_records_with_wrong_numbers_never_panic_or_hang() {
    let image = &images()[IMAGES.iter().position(|&name| name == "ntfs").unwrap()];
    // A record starts on a sector; its own size does not matter here.
    let records: Vec<usize> = (0..image.len())
        .step_by(512)
        .filter(|&at| matches!(&image[at..at + 4], b"FILE" | b"INDX"))
        .collect();
    assert!(records.len() > 300, "only {} records found", records.len());
    let number = prop_oneof![
        0u64..64,
        (0u64..64).prop_map(|n| u64::MAX - n),
        (0u64..16).prop_map(|n| 1016 + n),
        (0u32..64).prop_map(|n| 1 << n),
        any::<u64>(),
    ];
    let strategy = prop::collection::vec(
        (
            // A few records are read by every walk: the first ones, up to the root directory.
            prop_oneof![
                (0usize..12).prop_map(Ok),
                any::<prop::sample::Index>().prop_map(Err)
            ],
            // Numbers are aligned to their size.
            (0usize..256, prop::sample::select(vec![1usize, 2, 4, 8])),
            number,
        ),
        1..6,
    );
    let mut runner = TestRunner::new(ProptestConfig {
        cases: cases(),
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let result = runner.run(&strategy, |damage| {
        let mut data = image.clone();
        for (which, (place, len), value) in &damage {
            let at = match which {
                Ok(first) => records[*first],
                Err(any) => records[any.index(records.len())],
            } + place * 2 / len * len;
            data[at..at + len].copy_from_slice(&value.to_le_bytes()[..*len]);
        }
        let outcome = no_new_panic(|| {
            if let Ok(mut volume) = Volume::open(ImageDisk(data)) {
                walk(&mut volume);
            }
        });
        prop_assert!(outcome.is_ok(), "panic at {}", outcome.unwrap_err());
        Ok(())
    });
    if let Err(failure) = result {
        panic!("{failure}");
    }
}

#[test]
fn undamaged_walks_finish() {
    for data in images() {
        let mut volume = Volume::open(ImageDisk(data.clone())).unwrap();
        walk(&mut volume);
    }
}
