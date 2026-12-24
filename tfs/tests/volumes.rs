// SPDX-License-Identifier: MIT OR Apache-2.0
//! Volumes (step 8b): several file systems in one pool, each in its own subtree with its own
//! name-hash salt. Lifecycle, isolation, byte layout, freeing and power loss. See TFS_FORMAT.md
//! "Volumes" and TESTING.md.

use std::collections::BTreeMap;

use proptest::prelude::*;
use tfs::dev::sim::{CrashDevice, SimRng};
use tfs::dev::*;
use tfs::fs::*;
use tfs::space::DEFER_TXGS;
use tfs::tree::{Key, TreeError};

const POOL: [u8; 16] = [0x31; 16];
const DEV: [u8; 16] = [0x32; 16];

/// The `i`th salt: the same in every run, from the seeded generator.
fn salt(i: u8) -> [u8; SALT_SIZE] {
    let mut rng = SimRng::new(u64::from(i));
    core::array::from_fn(|_| rng.next_u64() as u8)
}

fn uuid(i: u8) -> [u8; 16] {
    [i; 16]
}

#[test]
fn create_list_remove_volumes() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    assert_eq!(fs.volumes().unwrap(), vec![]);
    let a = fs.create_volume(b"home", uuid(1), salt(1)).unwrap();
    let b = fs.create_volume(b"system", uuid(2), salt(2)).unwrap();
    assert_eq!((a, b), (VolId(1), VolId(2)));
    assert_eq!(
        fs.create_volume(b"home", uuid(3), salt(3)),
        Err(FsError::VolumeExists)
    );
    for bad in [&b""[..], b".", b"..", b"a/b", b"a\0", &[b'x'; 256]] {
        assert_eq!(
            fs.create_volume(bad, uuid(3), salt(3)),
            Err(FsError::InvalidName)
        );
    }
    assert_eq!(fs.volume_by_name(b"system").unwrap(), Some(b));
    assert_eq!(fs.volume_by_name(b"nope").unwrap(), None);
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    let list = fs.volumes().unwrap();
    assert_eq!(
        list,
        vec![
            VolumeInfo {
                id: a,
                name: b"home".to_vec(),
                uuid: uuid(1),
                name_policy: NAME_POLICY_BYTES,
                system: false,
                encryption_off: false,
            },
            VolumeInfo {
                id: b,
                name: b"system".to_vec(),
                uuid: uuid(2),
                name_policy: NAME_POLICY_BYTES,
                system: false,
                encryption_off: false,
            },
        ]
    );
    // Each volume has its own root directory.
    assert_eq!(fs.read_dir(a, ROOT_OBJ).unwrap(), vec![]);
    fs.remove_volume(a).unwrap();
    assert_eq!(fs.remove_volume(a), Err(FsError::NoSuchVolume));
    assert_eq!(fs.stat(a, ROOT_OBJ), Err(FsError::NoSuchVolume));
    assert_eq!(fs.stat(VolId(9), ROOT_OBJ), Err(FsError::NoSuchVolume));
    // Numbers are never reused, even after a remount.
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    let c = fs.create_volume(b"home", uuid(4), salt(4)).unwrap();
    assert_eq!(c, VolId(3));
    assert_eq!(fs.volumes().unwrap().len(), 2);
}

/// Volumes are separate: the same object numbers and names exist in both without touching each
/// other, and removing one leaves the other intact.
#[test]
fn volumes_are_isolated() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let a = fs.create_volume(b"a", uuid(1), salt(1)).unwrap();
    let b = fs.create_volume(b"b", uuid(2), salt(2)).unwrap();
    let fa = fs.create_at(a, ROOT_OBJ, b"f", None).unwrap();
    let fb = fs.create_at(b, ROOT_OBJ, b"f", None).unwrap();
    assert_eq!(fa, fb, "object numbers are per volume");
    fs.write(a, fa, 0, b"in a").unwrap();
    fs.write(b, fb, 0, &[7; 20_000]).unwrap();
    fs.commit().unwrap();
    assert_eq!(fs.read(a, fa, 0, 100).unwrap(), b"in a");
    assert_eq!(fs.read(b, fb, 0, 30_000).unwrap(), vec![7; 20_000]);
    fs.remove_volume(a).unwrap();
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.read(b, fb, 0, 30_000).unwrap(), vec![7; 20_000]);
    assert_eq!(fs.resolve(b, b"/f").unwrap(), fb);
}

/// The volume's salt decides where a name's entry lies: the same name gets different keys in
/// volumes with different salts, and the key follows TFS_FORMAT.md.
#[test]
fn salt_is_per_volume() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let a = fs.create_volume(b"a", uuid(1), salt(1)).unwrap();
    let b = fs.create_volume(b"b", uuid(2), salt(2)).unwrap();
    for v in [a, b] {
        fs.create_at(v, ROOT_OBJ, b"name", None).unwrap();
    }
    let (ha, hb) = (name_hash(&salt(1), b"name"), name_hash(&salt(2), b"name"));
    assert_ne!(ha, hb);
    let k = |h| Key::new(ROOT_OBJ, KIND_DIRENT, h);
    assert!(fs.volume_tree(a).get(k(ha)).unwrap().is_some());
    assert!(fs.volume_tree(a).get(k(hb)).unwrap().is_none());
    assert!(fs.volume_tree(b).get(k(hb)).unwrap().is_some());
}

/// The pool's super entry and a volume's record follow TFS_FORMAT.md byte for byte.
#[test]
fn volume_layout_matches_spec() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", uuid(0xAB), salt(0xCD)).unwrap();
    let meta = fs.tree().get(Key::new(0, 0, 0)).unwrap().unwrap();
    let mut want = vec![0u8; 32];
    want[0..8].copy_from_slice(b"TFS-VOLS");
    want[8..10].copy_from_slice(&1u16.to_le_bytes());
    want[16..24].copy_from_slice(&2u64.to_le_bytes());
    assert_eq!(meta, want);
    let rec = fs
        .tree()
        .get(Key::new(v.0, KIND_VOL_RECORD, 0))
        .unwrap()
        .unwrap();
    let mut want = vec![0u8; 64];
    want[0] = 1;
    want[1] = 0;
    want[2] = 4;
    want[8..24].copy_from_slice(&uuid(0xAB));
    want[24..56].copy_from_slice(&salt(0xCD));
    want.extend_from_slice(b"home");
    assert_eq!(rec, want);
    assert!(
        fs.tree()
            .has_subtree(Key::new(v.0, KIND_VOL_ROOT, 0))
            .unwrap()
    );
}

/// Damaged records and super entries are errors, never a panic or another volume's data.
#[test]
fn forged_volume_metadata_is_refused() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", uuid(1), salt(1)).unwrap();
    fs.commit().unwrap();
    let rk = Key::new(v.0, KIND_VOL_RECORD, 0);
    let good = fs.tree().get(rk).unwrap().unwrap();
    // Wrong version, unknown policy, reserved byte, length that does not match, invalid name.
    let mut cases = Vec::new();
    for (at, val) in [(0usize, 2u8), (1, 1), (5, 1), (60, 1), (2, 5)] {
        let mut r = good.clone();
        r[at] = val;
        cases.push(r);
    }
    let mut r = good.clone();
    r[64] = b'/';
    cases.push(r);
    cases.push(good[..63].to_vec());
    for r in cases {
        fs.tree().insert(rk, &r).unwrap();
        fs.tree().commit().unwrap();
        let (mut f2, _) = Fs::open(fs.into_device(), false).unwrap();
        assert_eq!(
            f2.stat(v, ROOT_OBJ),
            Err(FsError::InvalidVolume { vol: v }),
            "{r:?}"
        );
        assert_eq!(f2.volumes(), Err(FsError::InvalidVolume { vol: v }));
        fs = f2;
    }
    // A record without its subtree.
    fs.tree().insert(rk, &good).unwrap();
    fs.tree()
        .remove_subtree(Key::new(v.0, KIND_VOL_ROOT, 0))
        .unwrap();
    fs.tree().commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.stat(v, ROOT_OBJ), Err(FsError::InvalidVolume { vol: v }));
    // A damaged pool super entry: the pool does not mount.
    fs.tree().insert(Key::new(0, 0, 0), b"nej").unwrap();
    fs.tree().commit().unwrap();
    assert_eq!(
        Fs::open(fs.into_device(), false).err(),
        Some(FsError::InvalidMeta)
    );
}

/// Removing a volume frees every block it used: after the TRIM delay the pool has exactly as
/// many free blocks as before the volume was created.
#[test]
fn removing_a_volume_frees_everything() {
    let mut fs = Fs::create(MemDevice::new(8192), POOL, DEV, true).unwrap();
    let keep = fs.create_volume(b"keep", uuid(1), salt(1)).unwrap();
    for _ in 0..=DEFER_TXGS {
        fs.commit().unwrap();
    }
    let before = fs.tree().space().free_blocks();
    let v = fs.create_volume(b"tmp", uuid(2), salt(2)).unwrap();
    let d = fs.mkdir(v, ROOT_OBJ, b"d").unwrap();
    for i in 0..40u8 {
        let f = fs
            .create_at(v, d, &[b'a' + i % 26, b'0' + i / 26], Some(12))
            .unwrap();
        fs.write(v, f, 0, &vec![i; 1000 + 3000 * i as usize])
            .unwrap();
        if i % 8 == 0 {
            fs.commit().unwrap();
        }
    }
    fs.commit().unwrap();
    assert!(fs.tree().space().free_blocks() < before);
    fs.remove_volume(v).unwrap();
    for _ in 0..=DEFER_TXGS {
        fs.commit().unwrap();
    }
    assert_eq!(fs.tree().space().free_blocks(), before);
    assert_eq!(fs.read_dir(keep, ROOT_OBJ).unwrap(), vec![]);
}

/// Plain-value tree operations cannot reach into a volume by accident: its subtree key refuses
/// them.
#[test]
fn volume_subtree_is_not_a_plain_value() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", uuid(1), salt(1)).unwrap();
    let k = Key::new(v.0, KIND_VOL_ROOT, 0);
    assert_eq!(fs.tree().insert(k, b"x"), Err(TreeError::IsSubtree));
    assert_eq!(fs.tree().remove(k), Err(TreeError::IsSubtree));
}

// ---------------------------------------------------------------- model

#[derive(Debug, Clone)]
enum Op {
    Create(u8),
    Remove(u8),
    Write(u8, u8, u16),
    Commit,
    Reopen,
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        2 => (0..4u8).prop_map(Op::Create),
        1 => (0..4u8).prop_map(Op::Remove),
        6 => (0..4u8, 0..4u8, 1..6000u16).prop_map(|(v, f, n)| Op::Write(v, f, n)),
        1 => Just(Op::Commit),
        1 => Just(Op::Reopen),
    ];
    prop::collection::vec(op, 1..60)
}

/// Model: volume name → (id, file name → contents).
type Model = BTreeMap<u8, (VolId, BTreeMap<u8, Vec<u8>>)>;

/// After a commit, the space counter of `v` equals the blocks its trees hold, counted by
/// reading every node.
fn assert_space<D: BlockDevice>(fs: &mut Fs<D>, v: VolId) {
    let counted = fs.count_volume_space(v).unwrap();
    assert_eq!(fs.volume_space(v).unwrap().used, counted, "space of {v:?}");
}

fn vname(n: u8) -> Vec<u8> {
    vec![b'v', b'0' + n]
}

fn assert_same<D: BlockDevice>(fs: &mut Fs<D>, m: &Model) {
    let got: Vec<_> = fs
        .volumes()
        .unwrap()
        .into_iter()
        .map(|v| (v.name, v.id))
        .collect();
    let mut want: Vec<_> = m.iter().map(|(n, (id, _))| (vname(*n), *id)).collect();
    want.sort_by_key(|w| w.1);
    assert_eq!(got, want);
    for (id, files) in m.values() {
        let entries = fs.read_dir(*id, ROOT_OBJ).unwrap();
        assert_eq!(entries.len(), files.len());
        for (name, data) in files {
            let f = fs.resolve(*id, &[b'/', b'f', b'0' + name]).unwrap();
            assert_eq!(&fs.read(*id, f, 0, data.len() + 1).unwrap(), data);
        }
    }
}

proptest! {
    /// Random volume creation, removal and file writes against a model, with commits and
    /// remounts. At the end every volume is removed and, once the TRIM delay has passed, the
    /// pool has as many free blocks as an empty one.
    #[test]
    fn volumes_match_model(ops in arb_ops()) {
        let mut fs = Fs::create(MemDevice::new(8192), POOL, DEV, true).unwrap();
        for _ in 0..=DEFER_TXGS {
            fs.commit().unwrap();
        }
        let empty = fs.tree().space().free_blocks();
        let mut m = Model::new();
        let mut committed = m.clone();
        let mut next = 1u64;
        let mut committed_next = next;
        for (i, op) in ops.iter().enumerate() {
            match *op {
                Op::Create(n) => {
                    let r = fs.create_volume(&vname(n), uuid(n), salt(n));
                    if let std::collections::btree_map::Entry::Vacant(e) = m.entry(n) {
                        prop_assert_eq!(r, Ok(VolId(next)));
                        e.insert((VolId(next), BTreeMap::new()));
                        next += 1;
                    } else {
                        prop_assert_eq!(r, Err(FsError::VolumeExists));
                    }
                }
                Op::Remove(n) => {
                    let id = m.get(&n).map(|e| e.0).unwrap_or(VolId(999));
                    let r = fs.remove_volume(id);
                    if m.remove(&n).is_some() {
                        prop_assert_eq!(r, Ok(()));
                    } else {
                        prop_assert_eq!(r, Err(FsError::NoSuchVolume));
                    }
                }
                Op::Write(n, f, len) => {
                    let Some((id, files)) = m.get_mut(&n) else { continue };
                    let data = vec![i as u8; len as usize];
                    let path = [b'/', b'f', b'0' + f];
                    let obj = match fs.resolve(*id, &path) {
                        Ok(o) => o,
                        Err(FsError::NoSuchName) => fs.create_at(*id, ROOT_OBJ, &path[1..], Some(12)).unwrap(),
                        Err(e) => panic!("{e}"),
                    };
                    fs.truncate(*id, obj, 0).unwrap();
                    fs.write(*id, obj, 0, &data).unwrap();
                    files.insert(f, data);
                }
                Op::Commit => {
                    fs.commit().unwrap();
                    committed = m.clone();
                    committed_next = next;
                }
                Op::Reopen => {
                    fs = Fs::open(fs.into_device(), true).unwrap().0;
                    m = committed.clone();
                    next = committed_next;
                }
            }
            assert_same(&mut fs, &m);
            if matches!(op, Op::Commit | Op::Reopen) {
                for (id, _) in m.values() {
                    assert_space(&mut fs, *id);
                }
            }
        }
        for (_, (id, _)) in std::mem::take(&mut m) {
            fs.remove_volume(id).unwrap();
        }
        for _ in 0..=DEFER_TXGS {
            fs.commit().unwrap();
        }
        prop_assert_eq!(fs.tree().space().free_blocks(), empty);
    }
}

// ---------------------------------------------------------------- power loss

fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Model>, u64, bool) {
    let mut snaps = BTreeMap::new();
    let mut fs = match Fs::create(&mut *dev, POOL, DEV, true) {
        Ok(f) => f,
        Err(_) => return (snaps, 0, false),
    };
    let mut acked = fs.tree().pool().txg();
    let mut m = Model::new();
    snaps.insert(acked, m.clone());
    let mut rng = SimRng::new(53);
    let mut next = 1u64;
    for round in 0..30u64 {
        let r: Result<(), FsError> = (|| {
            let n = rng.below(3) as u8;
            match rng.below(6) {
                0 => {
                    if let Some((id, _)) = m.remove(&n) {
                        fs.remove_volume(id)?;
                    }
                }
                1 | 2 if !m.contains_key(&n) => {
                    let id = fs.create_volume(&vname(n), uuid(n), salt(n))?;
                    assert_eq!(id, VolId(next));
                    next += 1;
                    m.insert(n, (id, BTreeMap::new()));
                }
                _ => {
                    if let Some((id, files)) = m.get_mut(&n) {
                        let f = rng.below(3) as u8;
                        let name = [b'f', b'0' + f];
                        let data = vec![round as u8; 1 + rng.below(9000) as usize];
                        let obj = match fs.lookup(*id, ROOT_OBJ, &name)? {
                            Some(e) => e.obj,
                            None => fs.create_at(*id, ROOT_OBJ, &name, None)?,
                        };
                        fs.truncate(*id, obj, 0)?;
                        fs.write(*id, obj, 0, &data)?;
                        files.insert(f, data);
                    }
                }
            }
            Ok(())
        })();
        if r.is_err() {
            break;
        }
        snaps.insert(fs.tree().pool().next_txg(), m.clone());
        match fs.commit() {
            Ok(t) => acked = t,
            Err(_) => break,
        }
    }
    (snaps, acked, true)
}

/// Power loss at every call while volumes are created, filled and removed (with TRIM): after
/// mounting, every volume and its files are exactly the committed or the in-flight
/// transaction's.
#[test]
fn power_cut_at_every_point_with_volumes() {
    let mut full = CrashDevice::new(1024);
    let (_, acked, _) = crash_workload(&mut full);
    assert!(acked > 25, "{acked}");
    for cut in 1..=full.ops() {
        let mut dev = CrashDevice::new(1024);
        dev.cut_power_after(cut);
        let (snaps, acked, created) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 11 + 7);
        let img = dev.crash_image(&mut rng, cut % 3 == 0);
        match Fs::open(img, true) {
            Ok((mut fs, _)) => {
                let txg = fs.tree().pool().txg();
                if created {
                    assert!(
                        txg == acked || txg == acked + 1,
                        "cut at {cut}: txg {txg}, committed {acked}"
                    );
                }
                let want = snaps.get(&txg).cloned().unwrap_or_default();
                assert_same(&mut fs, &want);
                for (id, _) in want.values() {
                    assert_space(&mut fs, *id);
                }
                let v = fs.create_volume(b"after", uuid(9), salt(9)).unwrap();
                fs.create_at(v, ROOT_OBJ, b"x", None).unwrap();
                fs.commit().unwrap();
            }
            Err(e) => assert!(!created, "cut at {cut}: {e}"),
        }
    }
}

/// The space entry: byte layout, an exact count before and after a commit, and damaged entries
/// refused (also by a commit that would update one, before anything is written).
#[test]
fn space_entry_layout_and_counting() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"home", uuid(1), salt(1)).unwrap();
    let k = Key::new(v.0, KIND_VOL_SPACE, 0);
    assert_eq!(
        fs.tree().get(k).unwrap().unwrap(),
        vec![1u8].into_iter().chain([0; 31]).collect::<Vec<_>>()
    );
    let f = fs.create_at(v, ROOT_OBJ, b"f", Some(12)).unwrap();
    fs.write(v, f, 0, &[7; 20_000]).unwrap();
    // Before the commit the count already includes what it will write.
    let pending = fs.volume_space(v).unwrap().used;
    fs.commit().unwrap();
    assert_eq!(fs.volume_space(v).unwrap().used, pending);
    assert_eq!(fs.count_volume_space(v).unwrap(), pending);
    let raw = fs.tree().get(k).unwrap().unwrap();
    assert_eq!(raw[0], 1);
    assert_eq!(u64::from_le_bytes(raw[8..16].try_into().unwrap()), pending);
    // 5 data blocks of 4 KiB plus at least one node (two copies).
    assert!(pending >= 5 + 2, "{pending}");
    // Damaged: refused when read and by a commit that must update it.
    // (A write is admitted against the entry, so it is refused too; the commit test makes
    // its change first.)
    for i in [0usize, 1, 7] {
        let mut bad = raw.clone();
        bad[i] ^= 1;
        fs.tree().insert(k, &raw).unwrap();
        fs.write(v, f, 0, b"x").unwrap();
        fs.tree().insert(k, &bad).unwrap();
        assert_eq!(
            fs.volume_space(v),
            Err(FsError::InvalidVolume { vol: v }),
            "byte {i}"
        );
        assert_eq!(
            fs.write(v, f, 0, b"y"),
            Err(FsError::InvalidVolume { vol: v }),
            "byte {i}"
        );
        assert_eq!(
            fs.commit(),
            Err(FsError::InvalidVolume { vol: v }),
            "byte {i}"
        );
        // A failed commit aborts the transaction until it is dropped.
        assert_eq!(fs.write(v, f, 0, b"z"), Err(FsError::Aborted), "byte {i}");
        fs.discard().unwrap();
        assert_eq!(fs.tree().get(k).unwrap().unwrap(), raw, "byte {i}");
    }
    let mut short = raw.clone();
    short.pop();
    fs.tree().insert(k, &short).unwrap();
    assert_eq!(fs.volume_space(v), Err(FsError::InvalidVolume { vol: v }));
    // A count below what is freed is refused rather than wrapped.
    let mut low = raw.clone();
    low[8..16].copy_from_slice(&0u64.to_le_bytes());
    fs.tree().insert(k, &low).unwrap();
    fs.unlink(v, ROOT_OBJ, b"f").unwrap();
    assert_eq!(fs.commit(), Err(FsError::InvalidVolume { vol: v }));
}

/// A count near the end of its range in one volume's entry (a damaged or made-up disk) gives an
/// error when another volume is written to. It used to overflow, which stops the storage server.
#[test]
fn used_count_that_overflows_is_refused_from_another_volume() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let a = fs.create_volume(b"a", uuid(1), salt(1)).unwrap();
    let b = fs.create_volume(b"b", uuid(2), salt(2)).unwrap();
    let fa = fs.create_at(a, ROOT_OBJ, b"f", Some(12)).unwrap();
    let fb = fs.create_at(b, ROOT_OBJ, b"f", Some(12)).unwrap();
    fs.set_volume_limits(a, 0, 100).unwrap();
    fs.commit().unwrap();
    // `a` has a change waiting, so its count is added to what the change writes.
    fs.write(a, fa, 0, &[7; 20_000]).unwrap();
    let k = Key::new(a.0, KIND_VOL_SPACE, 0);
    let mut high = fs.tree().get(k).unwrap().unwrap();
    high[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    fs.tree().insert(k, &high).unwrap();
    let refused = Err(FsError::InvalidVolume { vol: a });
    assert_eq!(fs.write(b, fb, 0, b"x"), refused);
    assert_eq!(fs.set_volume_limits(b, 0, 10), refused);
}
