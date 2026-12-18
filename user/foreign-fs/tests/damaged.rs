// SPDX-License-Identifier: MIT OR Apache-2.0
//! Damaged volumes: random bytes overwritten in each test image's used blocks.
//! Whatever the bytes say, every call must return (the work budget) and must
//! not panic: in Toren a panic aborts the file system server, which fails
//! closed (the volume becomes unavailable) but is still a bug. Failing cases
//! print the image and the damage, so they can be replayed.
//!
//! Panics inside the crates that are known and reported upstream are listed
//! in [`KNOWN_UPSTREAM_PANICS`] and tolerated; any other panic fails.

use std::cell::RefCell;
use std::io::Read as _;
use std::panic;
use std::sync::{Once, OnceLock};

use foreign_fs::{BLOCK, Disk, EntryKind, IoError, Volume};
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

/// `crate-version/src/file.rs:line` of panics in the parsers that damaged
/// volumes reach, found by this test, with the upstream report. Remove an
/// entry when the crate is upgraded to a version that fixes it.
const KNOWN_UPSTREAM_PANICS: [&str; 3] = [
    // A file whose size is larger than its extents map: `file_blocks.next().unwrap()`.
    "ext4-view-1.0.0/src/file.rs:132",
    // An index entry whose key length exceeds the entry: slice out of range.
    "ntfs-0.4.0/src/index_entry.rs:205",
    // A failed read (device error or exhausted budget) inside a binrw-derived
    // structure arrives as a non-I/O binrw error: `unreachable!`.
    "ntfs-0.4.0/src/error.rs:236",
];

thread_local! {
    static PANIC_AT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Remember where a panic happened instead of printing it.
fn record_panics() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        panic::set_hook(Box::new(|info| {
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
    if panic::catch_unwind(panic::AssertUnwindSafe(f)).is_ok() {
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

#[test]
fn undamaged_walks_finish() {
    for data in images() {
        let mut volume = Volume::open(ImageDisk(data.clone())).unwrap();
        walk(&mut volume);
    }
}
