// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snapshots (step 8c): read-only clones of a volume that share its blocks. Lifecycle, read-only
//! handles, byte layout, rollback, freeing (no block is lost or freed while a snapshot uses it)
//! and power loss. See TFS_FORMAT.md "Snapshots" and TESTING.md.

use std::collections::BTreeMap;

use proptest::prelude::*;
use tfs::dev::sim::{CrashDevice, SimRng};
use tfs::dev::*;
use tfs::fs::*;
use tfs::space::DEFER_TXGS;
use tfs::tree::{Key, TreeError};

const POOL: [u8; 16] = [0x41; 16];
const DEV: [u8; 16] = [0x42; 16];
const SALT: [u8; SALT_SIZE] = [0x5a; SALT_SIZE];

/// File name → contents, all in the root directory.
type Files = BTreeMap<u8, Vec<u8>>;

fn fname(f: u8) -> [u8; 2] {
    [b'f', b'0' + f]
}

fn put<D: BlockDevice>(fs: &mut Fs<D>, v: VolId, f: u8, data: &[u8]) -> Result<(), FsError> {
    let obj = match fs.lookup(v, ROOT_OBJ, &fname(f))? {
        Some(e) => e.obj,
        None => fs.create_at(v, ROOT_OBJ, &fname(f), Some(12))?,
    };
    fs.truncate(v, obj, 0)?;
    fs.write(v, obj, 0, data)
}

fn assert_files<D: BlockDevice>(fs: &mut Fs<D>, v: VolId, want: &Files, what: &str) {
    let entries = fs.read_dir(v, ROOT_OBJ).unwrap();
    assert_eq!(entries.len(), want.len(), "{what}: {entries:?}");
    for (f, data) in want {
        let obj = fs
            .lookup(v, ROOT_OBJ, &fname(*f))
            .unwrap()
            .unwrap_or_else(|| panic!("{what}: f{f} missing"))
            .obj;
        assert_eq!(
            fs.read(v, obj, 0, data.len() + 1).unwrap(),
            *data,
            "{what}: f{f}"
        );
    }
}

fn assert_snapshot<D: BlockDevice>(fs: &mut Fs<D>, v: VolId, sid: u64, want: &Files) {
    let h = fs.open_snapshot(v, sid).unwrap();
    assert_files(fs, h, want, &format!("snapshot {sid}"));
    fs.close_snapshot(h).unwrap();
}

/// After a commit, the space counter of `v` equals the blocks its trees hold, counted by
/// reading every node.
fn assert_space<D: BlockDevice>(fs: &mut Fs<D>, v: VolId) {
    let counted = fs.count_volume_space(v).unwrap();
    assert_eq!(fs.volume_space(v).unwrap().used, counted, "space of {v:?}");
}

fn settle<D: BlockDevice>(fs: &mut Fs<D>) {
    for _ in 0..=DEFER_TXGS {
        fs.commit().unwrap();
    }
}

#[test]
fn snapshot_list_remove_rollback() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", [1; 16], SALT).unwrap();
    put(&mut fs, v, 0, b"one").unwrap();
    fs.set_time(77);
    let s1 = fs.snapshot(v, b"first").unwrap();
    // The snapshot commits: its number is that commit's txg.
    assert_eq!(fs.tree().pool().txg(), s1);
    assert_eq!(fs.snapshot(v, b"first"), Err(FsError::SnapshotExists));
    assert_eq!(fs.snapshot(v, b"a/b"), Err(FsError::InvalidName));
    assert_eq!(fs.snapshot(VolId(9), b"x"), Err(FsError::NoSuchVolume));
    put(&mut fs, v, 0, b"two").unwrap();
    put(&mut fs, v, 1, b"new").unwrap();
    let s2 = fs.snapshot(v, b"second").unwrap();
    put(&mut fs, v, 0, b"three").unwrap();
    assert_eq!(
        fs.snapshots(v).unwrap(),
        vec![
            SnapshotInfo {
                id: s1,
                name: b"first".to_vec(),
                created_ns: 77,
            },
            SnapshotInfo {
                id: s2,
                name: b"second".to_vec(),
                created_ns: 77,
            },
        ]
    );
    assert_snapshot(&mut fs, v, s1, &Files::from([(0, b"one".to_vec())]));
    let at_s2 = Files::from([(0, b"two".to_vec()), (1, b"new".to_vec())]);
    assert_snapshot(&mut fs, v, s2, &at_s2);
    // Rollback drops the uncommitted change and goes to the latest snapshot, object
    // numbering included.
    let next = fs.create_file(v, None).unwrap();
    fs.rollback(v).unwrap();
    assert_files(&mut fs, v, &at_s2, "after rollback");
    assert_eq!(fs.create_file(v, None).unwrap(), next);
    fs.rollback(v).unwrap();
    fs.remove_snapshot(v, s2).unwrap();
    assert_eq!(fs.remove_snapshot(v, s2), Err(FsError::NoSuchSnapshot));
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.snapshots(v).unwrap().len(), 1);
    assert_files(&mut fs, v, &at_s2, "after remount");
    // Now the latest snapshot is the first: a rollback goes there.
    fs.rollback(v).unwrap();
    assert_files(
        &mut fs,
        v,
        &Files::from([(0, b"one".to_vec())]),
        "rollback 2",
    );
    fs.remove_snapshot(v, s1).unwrap();
    assert_eq!(fs.rollback(v), Err(FsError::NoSuchSnapshot));
    assert_eq!(fs.open_snapshot(v, s1), Err(FsError::NoSuchSnapshot));
}

/// A snapshot handle reads like a volume but every change is refused, and it dies with its
/// snapshot.
#[test]
fn snapshot_handles_are_read_only() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", [1; 16], SALT).unwrap();
    let d = fs.mkdir(v, ROOT_OBJ, b"d").unwrap();
    let f = fs.create_at(v, d, b"f", None).unwrap();
    fs.write(v, f, 0, b"data").unwrap();
    let s = fs.snapshot(v, b"s").unwrap();
    let h = fs.open_snapshot(v, s).unwrap();
    assert!(h.0 >= SNAPSHOT_HANDLE_BASE);
    assert_eq!(fs.resolve(h, b"/d/f").unwrap(), f);
    assert_eq!(fs.parent(h, d).unwrap(), ROOT_OBJ);
    assert_eq!(fs.stat(h, f).unwrap().size, 4);
    let ro = Err(FsError::ReadOnly);
    assert_eq!(fs.write(h, f, 0, b"x"), ro);
    assert_eq!(fs.truncate(h, f, 0), ro);
    assert_eq!(fs.create_file(h, None).map(|_| ()), ro);
    assert_eq!(fs.create_at(h, d, b"g", None).map(|_| ()), ro);
    assert_eq!(fs.mkdir(h, d, b"g").map(|_| ()), ro);
    assert_eq!(fs.link(h, d, b"g", f), ro);
    assert_eq!(fs.unlink(h, d, b"f"), ro);
    assert_eq!(fs.rmdir(h, ROOT_OBJ, b"d"), ro);
    assert_eq!(fs.rename(h, d, b"f", d, b"g"), ro);
    assert_eq!(fs.remove_object(h, f), ro);
    // A handle is not a volume.
    assert_eq!(fs.snapshot(h, b"x"), Err(FsError::NoSuchVolume));
    assert_eq!(fs.remove_volume(h), Err(FsError::NoSuchVolume));
    // Changing the volume does not change the snapshot.
    fs.write(v, f, 0, b"DATA!").unwrap();
    fs.commit().unwrap();
    assert_eq!(fs.read(h, f, 0, 10).unwrap(), b"data");
    fs.remove_snapshot(v, s).unwrap();
    assert_eq!(fs.stat(h, f), Err(FsError::NoSuchVolume));
    assert_eq!(fs.close_snapshot(h), Err(FsError::NoSuchSnapshot));
    assert_eq!(fs.close_snapshot(v), Err(FsError::NoSuchSnapshot));
    // Removing the volume closes its handles too.
    let s = fs.snapshot(v, b"s2").unwrap();
    let h = fs.open_snapshot(v, s).unwrap();
    fs.remove_volume(v).unwrap();
    assert_eq!(fs.stat(h, f), Err(FsError::NoSuchVolume));
}

/// The tree-level rules under snapshots: a clone needs a source and a free destination, and a
/// rollback only takes over a committed clone whose blocks the destination keeps.
#[test]
fn clone_and_rollback_rules() {
    use tfs::tree::Tree;
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let (a, b, c) = (Key::new(1, 0, 0), Key::new(2, 0, 0), Key::new(3, 0, 0));
    t.create_subtree(a).unwrap();
    t.sub(a).insert(1u64, b"one").unwrap();
    t.insert(c, b"plain").unwrap();
    assert_eq!(t.clone_subtree(b, c), Err(TreeError::NoSubtree));
    assert_eq!(t.clone_subtree(a, c), Err(TreeError::KeyExists));
    t.clone_subtree(a, b).unwrap();
    assert_eq!(t.clone_subtree(a, b), Err(TreeError::KeyExists));
    let txg = t.commit().unwrap();
    assert_eq!((t.keep(a), t.keep(b)), (txg, txg));
    assert_eq!(t.sub(b).get(1u64).unwrap().unwrap(), b"one");
    // A clone with uncommitted changes is refused.
    t.sub(b).insert(2u64, b"two").unwrap();
    assert_eq!(t.rollback_subtree(a, b), Err(TreeError::NotAClone));
    t.commit().unwrap();
    // Committed now, but newer than what `a` keeps: refused too.
    assert_eq!(t.rollback_subtree(a, b), Err(TreeError::NotAClone));
    assert_eq!(t.rollback_subtree(a, c), Err(TreeError::NoSubtree));
    let now = t.pool().txg();
    t.set_keep(a, now);
    t.rollback_subtree(a, b).unwrap();
    assert_eq!(t.sub(a).get(2u64).unwrap().unwrap(), b"two");
}

/// Byte layout of a snapshot record, and the snapshot's subtree shares the volume's root.
#[test]
fn snapshot_layout_matches_spec() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", [1; 16], SALT).unwrap();
    fs.set_time(0x0102_0304_0506_0708);
    let s = fs.snapshot(v, b"snap").unwrap();
    let rec = fs
        .tree()
        .get(Key::new(v.0, KIND_SNAP_RECORD, s))
        .unwrap()
        .unwrap();
    let mut want = vec![0u8; 32];
    want[0] = 1;
    want[1] = 4;
    want[8..16].copy_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
    want.extend_from_slice(b"snap");
    assert_eq!(rec, want);
    let snap = Key::new(v.0, KIND_SNAP_ROOT, s);
    let live = Key::new(v.0, KIND_VOL_ROOT, 0);
    assert!(fs.tree().has_subtree(snap).unwrap());
    assert_eq!(fs.tree().insert(snap, b"x"), Err(TreeError::IsSubtree));
    // Same root node: nothing was copied.
    let b = fs.tree().subtree_birth(live).unwrap();
    assert_eq!(fs.tree().subtree_birth(snap).unwrap(), b);
    assert_eq!(fs.tree().keep(live), s);
    assert_eq!(fs.tree().keep(snap), s);
}

#[test]
fn forged_snapshot_record_is_refused() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", [1; 16], SALT).unwrap();
    let s = fs.snapshot(v, b"snap").unwrap();
    let k = Key::new(v.0, KIND_SNAP_RECORD, s);
    let good = fs.tree().get(k).unwrap().unwrap();
    for (i, x) in [(0, 2u8), (1, 5), (2, 1), (16, 1), (31, 1), (32, b'/')] {
        let mut bad = good.clone();
        bad[i] = x;
        fs.tree().insert(k, &bad).unwrap();
        assert_eq!(
            fs.snapshots(v),
            Err(FsError::InvalidVolume { vol: v }),
            "byte {i}"
        );
    }
    fs.tree().insert(k, &good).unwrap();
    assert_eq!(fs.snapshots(v).unwrap().len(), 1);
}

/// A change after a snapshot frees only blocks newer than the snapshot; everything the
/// snapshot uses stays allocated however often the volume is rewritten, and removing the
/// snapshot and the volume gives every block back.
#[test]
fn shared_blocks_are_freed_once() {
    let mut fs = Fs::create(MemDevice::new(8192), POOL, DEV, true).unwrap();
    settle(&mut fs);
    let empty = fs.tree().space().free_blocks();
    let v = fs.create_volume(b"home", [1; 16], SALT).unwrap();
    let mut files = Files::new();
    for f in 0..6u8 {
        let data = vec![f; 20_000 + 7_000 * f as usize];
        put(&mut fs, v, f, &data).unwrap();
        files.insert(f, data);
    }
    let s = fs.snapshot(v, b"s").unwrap();
    for round in 0..5u8 {
        for f in 0..6u8 {
            put(&mut fs, v, f, &vec![round; 9_000]).unwrap();
        }
        settle(&mut fs);
    }
    assert_snapshot(&mut fs, v, s, &files);
    let (mut fs, _) = Fs::open(fs.into_device(), true).unwrap();
    assert_snapshot(&mut fs, v, s, &files);
    fs.remove_snapshot(v, s).unwrap();
    fs.remove_volume(v).unwrap();
    settle(&mut fs);
    assert_eq!(fs.tree().space().free_blocks(), empty);
}

// ---------------------------------------------------------------- model

#[derive(Debug, Clone)]
enum Op {
    Write(u8, u16),
    Remove(u8),
    Snapshot,
    RemoveSnapshot(u8),
    Rollback,
    Commit,
    Reopen,
    /// Commit past the free delay, then remount: the free space rebuilt from what is reachable
    /// must equal the allocator's, so nothing leaked and nothing in use was freed.
    Settle,
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        6 => (0..4u8, 1..9000u16).prop_map(|(f, n)| Op::Write(f, n)),
        1 => (0..4u8).prop_map(Op::Remove),
        2 => Just(Op::Snapshot),
        1 => (0..8u8).prop_map(Op::RemoveSnapshot),
        1 => Just(Op::Rollback),
        1 => Just(Op::Commit),
        1 => Just(Op::Reopen),
        1 => Just(Op::Settle),
    ];
    prop::collection::vec(op, 1..50)
}

#[derive(Debug, Clone, Default)]
struct Model {
    live: Files,
    /// Snapshot number → files, oldest first.
    snaps: BTreeMap<u64, Files>,
}

fn assert_model<D: BlockDevice>(fs: &mut Fs<D>, v: VolId, m: &Model) {
    assert_files(fs, v, &m.live, "live");
    let ids: Vec<u64> = fs.snapshots(v).unwrap().iter().map(|s| s.id).collect();
    assert_eq!(ids, m.snaps.keys().copied().collect::<Vec<_>>());
    for (sid, files) in &m.snaps {
        assert_snapshot(fs, v, *sid, files);
    }
}

proptest! {
    /// Random writes, snapshots, snapshot removal and rollbacks against a model, with commits,
    /// remounts and settle checks. A second volume is never touched and must stay intact. At
    /// the end the volume is removed (with or without first removing its snapshots one by one)
    /// and the pool has as many free blocks as before it was created.
    #[test]
    fn snapshots_match_model(ops in arb_ops(), one_by_one in any::<bool>()) {
        let mut fs = Fs::create(MemDevice::new(8192), POOL, DEV, true).unwrap();
        let other = fs.create_volume(b"other", [2; 16], [7; SALT_SIZE]).unwrap();
        put(&mut fs, other, 0, &[9; 5000]).unwrap();
        settle(&mut fs);
        let empty = fs.tree().space().free_blocks();
        let v = fs.create_volume(b"home", [1; 16], SALT).unwrap();
        fs.commit().unwrap();
        let mut m = Model::default();
        let mut committed = m.clone();
        let mut name = 0u32;
        for (i, op) in ops.iter().enumerate() {
            match *op {
                Op::Write(f, len) => {
                    let data = vec![i as u8; len as usize];
                    put(&mut fs, v, f, &data).unwrap();
                    m.live.insert(f, data);
                }
                Op::Remove(f) => {
                    let r = fs.unlink(v, ROOT_OBJ, &fname(f));
                    if m.live.remove(&f).is_some() {
                        prop_assert_eq!(r, Ok(()));
                    } else {
                        prop_assert_eq!(r, Err(FsError::NoSuchName));
                    }
                }
                Op::Snapshot => {
                    name += 1;
                    let sid = fs.snapshot(v, format!("s{name}").as_bytes()).unwrap();
                    m.snaps.insert(sid, m.live.clone());
                    committed = m.clone();
                }
                Op::RemoveSnapshot(n) => {
                    let Some(&sid) = m.snaps.keys().nth(n as usize % m.snaps.len().max(1)) else {
                        prop_assert_eq!(fs.remove_snapshot(v, 1), Err(FsError::NoSuchSnapshot));
                        continue;
                    };
                    fs.remove_snapshot(v, sid).unwrap();
                    m.snaps.remove(&sid);
                }
                Op::Rollback => {
                    let r = fs.rollback(v);
                    match m.snaps.values().next_back() {
                        Some(files) => {
                            prop_assert_eq!(r, Ok(()));
                            m.live = files.clone();
                        }
                        None => prop_assert_eq!(r, Err(FsError::NoSuchSnapshot)),
                    }
                }
                Op::Commit => {
                    fs.commit().unwrap();
                    committed = m.clone();
                }
                Op::Reopen => {
                    fs = Fs::open(fs.into_device(), true).unwrap().0;
                    m = committed.clone();
                }
                Op::Settle => {
                    settle(&mut fs);
                    committed = m.clone();
                    let free = fs.tree().space().free_blocks();
                    fs = Fs::open(fs.into_device(), true).unwrap().0;
                    prop_assert_eq!(fs.tree().space().free_blocks(), free, "op {}", i);
                }
            }
            assert_model(&mut fs, v, &m);
            assert_files(&mut fs, other, &Files::from([(0, vec![9; 5000])]), "other");
            if matches!(op, Op::Commit | Op::Reopen | Op::Settle | Op::Snapshot) {
                assert_space(&mut fs, v);
                assert_space(&mut fs, other);
            }
        }
        if one_by_one {
            // Middle first, then the rest: each removal frees only what nothing else holds.
            let ids: Vec<u64> = m.snaps.keys().copied().collect();
            let mut order: Vec<u64> = ids.iter().copied().skip(ids.len() / 2).collect();
            order.extend(ids.iter().copied().take(ids.len() / 2));
            for sid in order {
                fs.remove_snapshot(v, sid).unwrap();
                m.snaps.remove(&sid);
                assert_model(&mut fs, v, &m);
            }
        }
        fs.remove_volume(v).unwrap();
        settle(&mut fs);
        prop_assert_eq!(fs.tree().space().free_blocks(), empty);
        let free = fs.tree().space().free_blocks();
        let mut fs = Fs::open(fs.into_device(), true).unwrap().0;
        prop_assert_eq!(fs.tree().space().free_blocks(), free);
        assert_files(&mut fs, other, &Files::from([(0, vec![9; 5000])]), "other");
    }
}

// ---------------------------------------------------------------- power loss

/// Expected state per txg: the model as of that commit.
fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Model>, u64, Option<VolId>) {
    let mut states = BTreeMap::new();
    let mut fs = match Fs::create(&mut *dev, POOL, DEV, true) {
        Ok(f) => f,
        Err(_) => return (states, 0, None),
    };
    let v = match fs.create_volume(b"home", [1; 16], SALT) {
        Ok(v) => v,
        Err(_) => return (states, 0, None),
    };
    let mut acked = fs.tree().pool().txg();
    let mut m = Model::default();
    states.insert(fs.tree().pool().next_txg(), m.clone());
    match fs.commit() {
        Ok(t) => acked = t,
        Err(_) => return (states, acked, Some(v)),
    }
    let mut rng = SimRng::new(61);
    for round in 0..30u64 {
        let r: Result<(), FsError> = (|| {
            match rng.below(8) {
                0 => {
                    if let Some(&sid) = m.snaps.keys().nth(rng.below(3) as usize) {
                        fs.remove_snapshot(v, sid)?;
                        m.snaps.remove(&sid);
                    }
                }
                1 if !m.snaps.is_empty() => {
                    fs.rollback(v)?;
                    m.live = m.snaps.values().next_back().unwrap().clone();
                }
                _ => {
                    let f = rng.below(3) as u8;
                    let data = vec![round as u8; 1 + rng.below(12_000) as usize];
                    put(&mut fs, v, f, &data)?;
                    m.live.insert(f, data);
                }
            }
            Ok(())
        })();
        if r.is_err() {
            break;
        }
        let next = fs.tree().pool().next_txg();
        if round % 4 == 1 {
            let mut after = m.clone();
            after.snaps.insert(next, m.live.clone());
            states.insert(next, after.clone());
            match fs.snapshot(v, format!("s{round}").as_bytes()) {
                Ok(t) => {
                    assert_eq!(t, next);
                    acked = t;
                    m = after;
                }
                Err(_) => break,
            }
        } else {
            states.insert(next, m.clone());
            match fs.commit() {
                Ok(t) => acked = t,
                Err(_) => break,
            }
        }
    }
    (states, acked, Some(v))
}

/// Power loss at every call while a volume is written, snapshotted, rolled back and its
/// snapshots removed (with TRIM): after mounting, the volume and every snapshot are exactly
/// the committed or the in-flight transaction's, and the pool keeps working.
#[test]
fn power_cut_at_every_point_with_snapshots() {
    let mut full = CrashDevice::new(1024);
    let (_, acked, _) = crash_workload(&mut full);
    assert!(acked > 25, "{acked}");
    for cut in 1..=full.ops() {
        let mut dev = CrashDevice::new(1024);
        dev.cut_power_after(cut);
        let (states, acked, vol) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 13 + 5);
        let img = dev.crash_image(&mut rng, cut % 3 == 0);
        let Ok((mut fs, _)) = Fs::open(img, true) else {
            assert!(acked == 0, "cut at {cut}: mount failed after txg {acked}");
            continue;
        };
        let txg = fs.tree().pool().txg();
        assert!(
            acked == 0 || txg == acked || txg == acked + 1,
            "cut at {cut}: txg {txg}, committed {acked}"
        );
        match (vol, states.get(&txg)) {
            (Some(v), Some(want)) => {
                assert_model(&mut fs, v, want);
                assert_space(&mut fs, v);
                put(&mut fs, v, 7, b"after").unwrap();
                fs.snapshot(v, b"after").unwrap();
                settle(&mut fs);
                let free = fs.tree().space().free_blocks();
                let (fs, _) = Fs::open(fs.into_device(), true).unwrap();
                let mut fs = fs;
                assert_eq!(fs.tree().space().free_blocks(), free, "cut at {cut}");
            }
            _ => assert!(fs.volumes().unwrap().is_empty(), "cut at {cut}"),
        }
    }
}

/// Removing subtrees charges what they free to their owners (the object number of each key),
/// and each shared block once.
#[test]
fn freed_space_is_charged_to_owners() {
    use tfs::tree::Tree;
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let (a, a2, b) = (Key::new(1, 2, 0), Key::new(1, 4, 9), Key::new(2, 2, 0));
    for k in [a, b] {
        t.create_subtree(k).unwrap();
        for i in 0..50u64 {
            t.sub(k).insert_data(i, &[i as u8; 5000]).unwrap();
        }
    }
    t.clone_subtree(a, a2).unwrap();
    t.commit().unwrap();
    assert!(t.pending_space().is_empty());
    let (sa, sb) = (
        t.subtrees_space(&[a, a2]).unwrap(),
        t.subtrees_space(&[b]).unwrap(),
    );
    assert_eq!(
        t.subtrees_space(&[a]).unwrap(),
        sa,
        "the clone shares everything"
    );
    t.remove_subtrees(&[a, a2, b]).unwrap();
    let p = t.pending_space();
    assert_eq!((p[&1].1, p[&2].1), (sa, sb));
}
