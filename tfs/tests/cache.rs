// SPDX-License-Identifier: MIT OR Apache-2.0
//! The memory for tree nodes ([`tfs::tree::Tree::cache_nodes`]) saves reads and changes nothing else.

use std::sync::{Arc, Mutex};

use tfs::crypto::{Entropy, EntropyError};
use tfs::dev::sim::SimRng;
use tfs::dev::*;
use tfs::fs::*;
use tfs::keys::{Keystore, Secret};
use tfs::tree::{Key, TreeError};

const POOL: [u8; 16] = [0x51; 16];
const DEV: [u8; 16] = [0x52; 16];
const RECOVERY: [u8; 32] = [0x53; 32];

type Disk = CountingDevice<MemDevice>;

#[derive(Clone)]
struct TestRng(Arc<Mutex<SimRng>>);

impl TestRng {
    fn new(seed: u64) -> Box<Self> {
        Box::new(Self(Arc::new(Mutex::new(SimRng::new(seed)))))
    }
}

impl Entropy for TestRng {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        let mut r = self.0.lock().unwrap();
        for b in buf.iter_mut() {
            *b = r.next_u64() as u8;
        }
        Ok(())
    }
}

fn new_fs(sealed: bool, blocks: u64, nodes: usize) -> (Fs<Disk>, VolId) {
    let dev = CountingDevice::new(MemDevice::new(blocks));
    let mut fs = if sealed {
        let mut rng = TestRng::new(7);
        let keys = Keystore::create(POOL, &RECOVERY, &mut *rng).unwrap();
        Fs::create_sealed(dev, POOL, DEV, false, keys, rng).unwrap()
    } else {
        Fs::create(dev, POOL, DEV, false).unwrap()
    };
    fs.tree().cache_nodes(nodes);
    let mut rng = SimRng::new(9);
    let salt = std::array::from_fn(|_| rng.next_u64() as u8);
    let vol = fs.create_volume(b"home", [2; 16], salt).unwrap();
    fs.commit().unwrap();
    (fs, vol)
}

fn blocks_read(fs: &mut Fs<Disk>) -> u64 {
    fs.tree().pool().device_ref().stats().blocks_read
}

/// Files in the root directory, and one transaction.
fn fill(fs: &mut Fs<Disk>, vol: VolId, files: u32) {
    for i in 0..files {
        let name = format!("file {i}");
        let file = fs.create_at(vol, ROOT_OBJ, name.as_bytes(), None).unwrap();
        fs.write(vol, file, 0, &[i as u8; 700]).unwrap();
    }
    fs.commit().unwrap();
}

fn stat(fs: &mut Fs<Disk>, vol: VolId, name: &str) -> Inode {
    let file = fs.lookup(vol, ROOT_OBJ, name.as_bytes()).unwrap().unwrap();
    fs.stat(vol, file.obj).unwrap()
}

#[test]
fn the_second_look_reads_nothing() {
    for sealed in [false, true] {
        let (mut fs, vol) = new_fs(sealed, 4096, 64);
        fill(&mut fs, vol, 100);
        // None of those that were just written.
        fs.tree().cache_nodes(64);
        let before = blocks_read(&mut fs);
        let first = stat(&mut fs, vol, "file 40");
        let between = blocks_read(&mut fs);
        assert!(between > before);
        assert_eq!(stat(&mut fs, vol, "file 40"), first);
        assert_eq!(blocks_read(&mut fs), between);

        fs.tree().cache_nodes(0);
        assert_eq!(stat(&mut fs, vol, "file 40"), first);
        assert!(blocks_read(&mut fs) > between);
    }
}

/// Each transaction writes the nodes on the way to what has changed anew.
#[test]
fn what_was_just_written_is_not_read() {
    for sealed in [false, true] {
        let (mut fs, vol) = new_fs(sealed, 4096, 256);
        fill(&mut fs, vol, 100);
        let before = blocks_read(&mut fs);
        let all: Vec<_> = (0..100)
            .map(|i| stat(&mut fs, vol, &format!("file {i}")))
            .collect();
        assert_eq!(blocks_read(&mut fs), before);
        // The disk says the same.
        fs.tree().cache_nodes(0);
        for (i, inode) in all.iter().enumerate() {
            assert_eq!(stat(&mut fs, vol, &format!("file {i}")), *inode);
        }
    }
}

/// The same random work without and with a memory, which is small, so that nodes come and go. Every
/// answer is the same, and at last every byte on the disk.
#[test]
fn everything_else_is_the_same() {
    for (seed, sealed, nodes) in [(1, false, 1), (2, true, 3), (3, false, 40), (4, true, 40)] {
        println!("seed {seed}, sealed {sealed}, {nodes} nodes");
        // Small, so that blocks are soon used again.
        let (mut plain, vol) = new_fs(sealed, 700, 0);
        let (mut cached, _) = new_fs(sealed, 700, nodes);
        let mut both = [&mut plain, &mut cached];
        let mut rng = SimRng::new(seed);
        let mut snapshots: Vec<u64> = Vec::new();
        for step in 0..3000 {
            let (what, pick, size) = (rng.below(100), rng.below(30), rng.below(9000) as usize);
            let name = format!("{pick:0100}");
            let handle = snapshots
                .get(pick as usize % snapshots.len().max(1))
                .copied();
            let answers = both.each_mut().map(|fs| match what {
                0..30 => format!("{:?}", write(fs, vol, name.as_bytes(), size)),
                30..40 => format!("{:?}", fs.unlink(vol, ROOT_OBJ, name.as_bytes())),
                40..60 => format!("{:?}", read(fs, vol, name.as_bytes())),
                60..65 => format!("{:?}", fs.read_dir(vol, ROOT_OBJ)),
                // The past, next to what has changed since.
                65..75 => format!(
                    "{:?}",
                    handle.map(|id| {
                        let old = fs.open_snapshot(vol, id)?;
                        let data = read(fs, old, name.as_bytes());
                        fs.close_snapshot(old)?;
                        data
                    })
                ),
                75..78 => format!("{:?}", fs.snapshot(vol, format!("{step}").as_bytes())),
                78..81 => format!("{:?}", handle.map(|id| fs.remove_snapshot(vol, id))),
                81..90 => format!("{:?}", fs.discard()),
                _ => format!("{:?}", fs.commit()),
            });
            assert_eq!(answers[0], answers[1], "step {step}");
            snapshots = both[0]
                .snapshots(vol)
                .unwrap()
                .iter()
                .map(|s| s.id)
                .collect();
        }
        for fs in &mut both {
            let _ = fs.discard();
            fs.commit().unwrap();
            assert_eq!(fs.tree().scrub().unwrap().bad_copies, 0);
        }
        assert!(blocks_read(both[1]) < blocks_read(both[0]));
        let [plain, cached] = [plain, cached].map(|fs| fs.into_device().into_inner());
        assert!(plain == cached, "the disks differ");
    }
}

fn write(fs: &mut Fs<Disk>, vol: VolId, name: &[u8], size: usize) -> Result<u64, FsError> {
    let file = match fs.lookup(vol, ROOT_OBJ, name)? {
        Some(e) => e.obj,
        None => fs.create_at(vol, ROOT_OBJ, name, Some(12))?,
    };
    fs.truncate(vol, file, 0)?;
    fs.write(vol, file, 0, &vec![size as u8; size])?;
    Ok(file)
}

fn read(fs: &mut Fs<Disk>, vol: VolId, name: &[u8]) -> Result<Option<Vec<u8>>, FsError> {
    let Some(file) = fs.lookup(vol, ROOT_OBJ, name)? else {
        return Ok(None);
    };
    let size = fs.stat(vol, file.obj)?.size as usize;
    fs.read(vol, file.obj, 0, size).map(Some)
}

/// What is in memory does not hide from a scrub what has happened to the disk.
#[test]
fn a_scrub_reads_the_disk() {
    let (mut fs, vol) = new_fs(false, 4096, 64);
    fill(&mut fs, vol, 100);
    let first = stat(&mut fs, vol, "file 40");
    let root = fs.tree().pool().root().unwrap();
    let dev = fs.tree().pool().device_mut().unwrap();
    dev.write(root.addr0.block, &[0xff; 4096]).unwrap();
    assert_eq!(stat(&mut fs, vol, "file 40"), first);
    let report = fs.tree().scrub().unwrap();
    assert_eq!((report.bad_copies, report.repaired), (1, 1));
    assert_eq!(fs.tree().scrub().unwrap().bad_copies, 0);
}

/// New keys: nothing of what the old ones opened stays.
#[test]
fn a_new_key_ring_empties_the_memory() {
    let (mut fs, vol) = new_fs(true, 4096, 64);
    fill(&mut fs, vol, 100);
    stat(&mut fs, vol, "file 40");
    let before = blocks_read(&mut fs);
    stat(&mut fs, vol, "file 40");
    assert_eq!(blocks_read(&mut fs), before);
    fs.tree().retire_key_gens().unwrap();
    let before = blocks_read(&mut fs);
    stat(&mut fs, vol, "file 40");
    assert!(blocks_read(&mut fs) > before);
}

/// A pool that is opened again starts without, whatever was in memory before.
#[test]
fn a_mount_checks_the_disk() {
    let (mut fs, vol) = new_fs(true, 4096, 64);
    fill(&mut fs, vol, 100);
    stat(&mut fs, vol, "file 40");
    let root = fs.tree().pool().root().unwrap();
    let mut dev = fs.into_device();
    for addr in [root.addr0, root.addr1] {
        dev.write(addr.block, &[0xff; 4096]).unwrap();
    }
    let (_, report) =
        Fs::open_sealed(dev, false, Secret::Recovery(&RECOVERY), TestRng::new(8)).unwrap();
    assert_eq!(report.rewound, 1);
}

#[test]
fn trees_without_a_pool_of_files_have_it_too() -> Result<(), TreeError> {
    let dev = CountingDevice::new(MemDevice::new(512));
    let mut tree = tfs::tree::Tree::create(dev, POOL, DEV, false)?;
    tree.cache_nodes(1);
    for n in 0..200 {
        tree.insert(Key::new(n, 1, 0), &[n as u8; 100])?;
    }
    tree.commit()?;
    // One node: the root and the leaves take turns.
    for n in (0..200).rev() {
        assert_eq!(tree.get(Key::new(n, 1, 0))?, Some(vec![n as u8; 100]));
    }
    Ok(())
}
