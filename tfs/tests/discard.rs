// SPDX-License-Identifier: MIT OR Apache-2.0
//! `Fs::discard` / `Tree::discard`: after a failed change or a failed commit the pending
//! transaction is dropped in memory and work continues from the last commit, without a mount
//! (after `Aborted`: see tests/atomic.rs).
//! Space taken by the failed commit is free again, staged volume keys are not published, and a
//! failed superblock write still needs a mount. See TESTING.md.

use std::sync::{Arc, Mutex};

use tfs::crypto::{Entropy, EntropyError};
use tfs::dev::sim::{FaultDevice, SimRng};
use tfs::dev::*;
use tfs::fs::*;
use tfs::keys::*;
use tfs::pool::PoolError;
use tfs::tree::{Key, TreeError};

const POOL: [u8; 16] = [0x71; 16];
const DEV: [u8; 16] = [0x72; 16];
const V: VolId = VolId(1);
const RECOVERY: [u8; 32] = [0x73; 32];

/// A test salt drawn from a seeded generator (a real volume's salt comes from a secure
/// random source).
fn salt(seed: u64) -> [u8; SALT_SIZE] {
    let mut r = SimRng::new(seed);
    core::array::from_fn(|_| r.next_u64() as u8)
}

fn scan<D: BlockDevice>(fs: &mut Fs<D>, v: VolId) -> Vec<(Key, Vec<u8>)> {
    fs.volume_tree(v).scan().unwrap()
}

/// Free and pending (deferred) blocks: what a leaked or lost allocation would change.
fn space<D: BlockDevice>(fs: &mut Fs<D>) -> (u64, u64) {
    let s = fs.tree().space();
    (s.free_blocks(), s.pending_blocks())
}

/// A committed pool with one volume and a few files.
fn base() -> MemDevice {
    let mut fs = Fs::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    assert_eq!(fs.create_volume(b"v", [1; 16], salt(2)).unwrap(), V);
    let d = fs.mkdir(V, ROOT_OBJ, b"d").unwrap();
    let f = fs.create_at(V, d, b"f", Some(12)).unwrap();
    fs.write(V, f, 0, &[0x11; 4 * 4096]).unwrap();
    fs.commit().unwrap();
    fs.into_device()
}

/// A change that writes data and several nodes.
fn change<D: BlockDevice>(fs: &mut Fs<D>) -> Result<(), FsError> {
    let f = fs.resolve(V, b"/d/f")?;
    fs.write(V, f, 1000, &[0x22; 3 * 4096])?;
    let g = fs.create_at(V, ROOT_OBJ, b"g", None)?;
    fs.write(V, g, 0, b"new file")
}

fn fail_data_writes<D: BlockDevice>(fs: &mut Fs<FaultDevice<D>>, from: u64, to: u64) {
    for b in from..to {
        fs.tree().pool().device_mut().unwrap().fail_writes(b);
    }
}

/// A commit failing on a write error anywhere in the data region (one block, or every block
/// from one on, so that some of its blocks reach the disk first) is dropped by `discard`: the
/// state and the free space are those of the last commit, the pool takes changes again, and
/// committing the same change afterwards gives the same result as without the failure.
#[test]
fn a_failed_commit_is_discarded_in_memory() {
    let img = base();
    let (mut fs, _) = Fs::open(img.clone(), false).unwrap();
    let before = scan(&mut fs, V);
    let before_space = space(&mut fs);
    change(&mut fs).unwrap();
    fs.commit().unwrap();
    let after = scan(&mut fs, V);
    let data = fs.tree().space().region();
    let mut failures = 0;
    for b in data.start..data.end() {
        for wide in [false, true] {
            let (mut fs, _) = Fs::open(FaultDevice::new(img.clone()), false).unwrap();
            change(&mut fs).unwrap();
            fail_data_writes(&mut fs, b, if wide { data.end() } else { b + 1 });
            let what = format!("faults from block {b} (wide {wide})");
            if fs.commit().is_ok() {
                // The commit wrote no block there.
                assert_eq!(scan(&mut fs, V), after, "{what}");
                continue;
            }
            failures += 1;
            assert!(fs.tree().pool().device_mut().is_err());
            assert_eq!(fs.commit(), Err(FsError::Aborted), "{what}");
            assert_eq!(change(&mut fs), Err(FsError::Aborted), "{what}");
            fs.discard().unwrap();
            assert_eq!(scan(&mut fs, V), before, "{what}");
            assert_eq!(space(&mut fs), before_space, "{what}");
            fs.tree().pool().device_mut().unwrap().clear();
            change(&mut fs).unwrap();
            fs.commit().unwrap();
            assert_eq!(scan(&mut fs, V), after, "{what}");
            let dev = fs.into_device().into_inner();
            let (mut fs, _) = Fs::open(dev, false).unwrap();
            assert_eq!(scan(&mut fs, V), after, "after remount: {what}");
            assert_eq!(fs.tree().scrub().unwrap().bad_copies, 0, "{what}");
        }
    }
    assert!(failures > 0);
}

/// Failing again and again neither leaks nor loses space.
#[test]
fn repeated_failed_commits_keep_space_exact() {
    let (mut fs, _) = Fs::open(FaultDevice::new(base()), false).unwrap();
    let mut before = space(&mut fs);
    let data = fs.tree().space().region();
    let mut failures = 0;
    for i in 0..200 {
        change(&mut fs).unwrap();
        // A different block each time, so different amounts get written first.
        fail_data_writes(&mut fs, data.start + (i * 7) % data.len, data.end());
        if fs.commit().is_ok() {
            // No block written there: the change is simply committed.
            fs.tree().pool().device_mut().unwrap().clear();
            fs.unlink(V, ROOT_OBJ, b"g").unwrap();
            fs.commit().unwrap();
            before = space(&mut fs);
            continue;
        }
        failures += 1;
        assert!(fs.tree().pool().device_mut().is_err());
        fs.discard().unwrap();
        fs.tree().pool().device_mut().unwrap().clear();
        assert_eq!(space(&mut fs), before, "round {i}");
    }
    assert!(failures >= 50, "{failures}");
    // Discarding with nothing pending changes nothing.
    fs.discard().unwrap();
    assert_eq!(space(&mut fs), before);
    change(&mut fs).unwrap();
    fs.commit().unwrap();
}

/// A failed superblock write may or may not have reached the disk: only a mount can tell,
/// so `discard` refuses and the pool stays failed.
#[test]
fn a_failed_superblock_write_needs_a_mount() {
    let (mut fs, _) = Fs::open(FaultDevice::new(base()), false).unwrap();
    let before = scan(&mut fs, V);
    change(&mut fs).unwrap();
    let ring = fs.tree().pool().label().geometry.ring_a;
    fail_data_writes(&mut fs, ring.start, ring.end());
    assert!(fs.commit().is_err());
    assert_eq!(
        fs.discard(),
        Err(FsError::Tree(TreeError::Pool(PoolError::Failed)))
    );
    assert_eq!(fs.commit(), Err(FsError::Aborted));
    let dev = fs.into_device().into_inner();
    let (mut fs, _) = Fs::open(dev, false).unwrap();
    assert_eq!(scan(&mut fs, V), before);
}

#[derive(Clone)]
struct TestRng(Arc<Mutex<SimRng>>);

impl Entropy for TestRng {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        let mut r = self.0.lock().unwrap();
        for b in buf.iter_mut() {
            *b = r.next_u64() as u8;
        }
        Ok(())
    }
}

fn sealed(seed: u64) -> Fs<FaultDevice<MemDevice>> {
    println!("entropy seed {seed}");
    let rng = TestRng(Arc::new(Mutex::new(SimRng::new(seed))));
    let ks = Keystore::create(POOL, &RECOVERY, &mut rng.clone()).unwrap();
    let dev = FaultDevice::new(MemDevice::new(4096));
    Fs::create_sealed(dev, POOL, DEV, false, ks, Box::new(rng)).unwrap()
}

fn reopen(dev: MemDevice) -> Fs<MemDevice> {
    let rng = TestRng(Arc::new(Mutex::new(SimRng::new(92))));
    Fs::open_sealed(dev, false, Secret::Recovery(&RECOVERY), Box::new(rng))
        .unwrap()
        .0
}

fn gens<D: BlockDevice>(fs: &mut Fs<D>) -> Vec<u32> {
    fs.tree().keystore().unwrap().key_gens()
}

/// A volume key staged by `create_volume` is dropped with a discarded transaction when the
/// failed commit never reached the key area; the next volume gets a fresh generation and
/// the pool opens with only the keys that were committed.
#[test]
fn a_discarded_volume_key_is_never_published() {
    let mut fs = sealed(81);
    let before = gens(&mut fs);
    let v = fs.create_volume(b"a", [3; 16], salt(4)).unwrap();
    assert_eq!(gens(&mut fs).len(), before.len() + 1);
    let data = fs.tree().space().region();
    fail_data_writes(&mut fs, data.start, data.end());
    assert!(fs.commit().is_err());
    assert!(fs.tree().pool().device_mut().is_err());
    fs.discard().unwrap();
    assert_eq!(gens(&mut fs), before);
    // The ring no longer holds the dropped key either.
    assert_eq!(fs.tree().keys_mut().unwrap().key_gens(), before);
    assert_eq!(fs.volumes().unwrap(), vec![]);
    fs.tree().pool().device_mut().unwrap().clear();
    assert_eq!(fs.create_volume(b"b", [5; 16], salt(6)).unwrap(), v);
    let f = fs.create_at(v, ROOT_OBJ, b"f", None).unwrap();
    fs.write(v, f, 0, b"sealed").unwrap();
    fs.commit().unwrap();
    let committed = gens(&mut fs);
    assert_eq!(committed.len(), before.len() + 1);
    let mut fs = reopen(fs.into_device().into_inner());
    assert_eq!(gens(&mut fs), committed);
    assert_eq!(fs.volume_by_name(b"b").unwrap(), Some(v));
    let f = fs.resolve(v, b"/f").unwrap();
    assert_eq!(fs.read(v, f, 0, 6).unwrap(), b"sealed");
}

/// If the failed commit had started writing the key area, the staged key may be on disk: it
/// stays in the key table (unused, like a crash at that point, TFS-024) and the area is
/// written again with the next commit. Nothing else of the transaction survives.
#[test]
fn a_key_area_write_failure_keeps_the_staged_key() {
    let mut fs = sealed(82);
    let before = gens(&mut fs);
    fs.create_volume(b"a", [3; 16], salt(4)).unwrap();
    let staged = gens(&mut fs);
    let ks = fs.tree().pool().label().geometry.keyslots_a;
    fail_data_writes(&mut fs, ks.start, ks.end());
    assert!(fs.commit().is_err());
    assert!(fs.tree().pool().device_mut().is_err());
    fs.discard().unwrap();
    assert_eq!(gens(&mut fs), staged);
    assert_eq!(fs.volumes().unwrap(), vec![]);
    fs.tree().pool().device_mut().unwrap().clear();
    // The next commit writes the key area again, even with nothing else to write it for.
    fs.commit().unwrap();
    let mut fs = reopen(fs.into_device().into_inner());
    assert_eq!(gens(&mut fs), staged);
    let v = fs.create_volume(b"b", [5; 16], salt(6)).unwrap();
    fs.commit().unwrap();
    let committed = gens(&mut fs);
    assert_eq!(committed.len(), before.len() + 2);
    let mut fs = reopen(fs.into_device());
    assert_eq!(gens(&mut fs), committed);
    assert_eq!(fs.volume_by_name(b"b").unwrap(), Some(v));
}

/// A snapshot whose commit failed is not made by a later commit, and a removal of a
/// snapshot that is discarded leaves the snapshot and what it keeps exactly as before.
#[test]
fn discarded_snapshot_changes_leave_snapshots_as_committed() {
    let (mut fs, _) = Fs::open(FaultDevice::new(base()), false).unwrap();
    let keys = |fs: &mut Fs<FaultDevice<MemDevice>>| {
        fs.tree()
            .range_keys(Key::new(1, 0, 0), Key::MAX, usize::MAX)
            .unwrap()
    };
    let before = keys(&mut fs);
    let data = fs.tree().space().region();
    fail_data_writes(&mut fs, data.start, data.end());
    assert!(fs.snapshot(V, b"s").is_err());
    fs.discard().unwrap();
    fs.tree().pool().device_mut().unwrap().clear();
    change(&mut fs).unwrap();
    fs.commit().unwrap();
    assert_eq!(fs.snapshots(V).unwrap(), vec![]);
    assert_eq!(keys(&mut fs), before);

    let sid = fs.snapshot(V, b"s").unwrap();
    let root = Key::new(V.0, KIND_VOL_ROOT, 0);
    let snap = Key::new(V.0, KIND_SNAP_ROOT, sid);
    let kept = (fs.tree().keep(root), fs.tree().keep(snap));
    assert_ne!(kept.0, 0);
    fs.remove_snapshot(V, sid).unwrap();
    assert_eq!(fs.tree().keep(root), 0);
    fs.discard().unwrap();
    assert_eq!((fs.tree().keep(root), fs.tree().keep(snap)), kept);
    assert_eq!(fs.snapshots(V).unwrap().len(), 1);
}

/// `Tree::discard` also drops a clone that was asked for but not yet made by a commit.
#[test]
fn a_discarded_clone_is_never_made() {
    use tfs::tree::Tree;
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let (src, dst) = (Key::new(1, 2, 0), Key::new(1, 4, 9));
    t.create_subtree(src).unwrap();
    t.sub(src).insert(5, b"x").unwrap();
    t.commit().unwrap();
    t.clone_subtree(src, dst).unwrap();
    t.discard().unwrap();
    t.commit().unwrap();
    assert!(!t.has_subtree(dst).unwrap());
    assert_eq!(t.keep(src), 0);
}
