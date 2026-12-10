// SPDX-License-Identifier: MIT OR Apache-2.0
//! Subtrees (step 8a): B-trees whose root pointer is a value in the pool's tree. Operations,
//! byte layout, a model test, power loss at every call, forged trees and freeing. See
//! TFS_FORMAT.md "Subtrees" and TESTING.md.

use std::collections::BTreeMap;

use proptest::prelude::*;
use tfs::dev::sim::{CrashDevice, SimRng};
use tfs::dev::*;
use tfs::format::*;
use tfs::pool::Pool;
use tfs::space::DEFER_TXGS;
use tfs::tree::*;

const POOL: Uuid = [0x57; 16];
const DEV: Uuid = [0x58; 16];

fn key(obj: u64, kind: u8, off: u64) -> Key {
    Key::new(obj, kind, off)
}

fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut r = SimRng::new(seed);
    (0..len).map(|_| r.next_u64() as u8).collect()
}

/// Model: a key in the pool's tree holds a plain value or a subtree.
#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Val(Vec<u8>),
    Sub(BTreeMap<Key, Vec<u8>>),
}

type Model = BTreeMap<Key, Entry>;

/// The whole tree, including every subtree, matches the model.
fn assert_same<D: BlockDevice>(t: &mut Tree<D>, m: &Model) {
    let keys = t.range_keys(Key::MIN, Key::MAX, usize::MAX).unwrap();
    assert_eq!(keys, m.keys().copied().collect::<Vec<_>>());
    for (k, e) in m {
        match e {
            Entry::Val(v) => {
                assert!(!t.has_subtree(*k).unwrap());
                assert_eq!(t.get(*k).unwrap().as_ref(), Some(v), "{k:?}");
            }
            Entry::Sub(sm) => {
                assert!(t.has_subtree(*k).unwrap());
                assert_eq!(t.get(*k), Err(TreeError::IsSubtree));
                let got = t.sub(*k).scan().unwrap();
                let want: Vec<_> = sm.iter().map(|(k, v)| (*k, v.clone())).collect();
                assert!(got == want, "subtree {k:?} differs from the model");
            }
        }
    }
}

fn root_of(img: &[u8]) -> (BlockPtr, Geometry, u64) {
    let (p, _) = Pool::open(MemDevice::from_image(img.to_vec()).unwrap()).unwrap();
    (p.root().unwrap(), p.label().geometry, p.txg())
}

fn block(img: &[u8], b: u64) -> &[u8] {
    &img[b as usize * BLOCK_SIZE..][..BLOCK_SIZE]
}

/// Writes a superblock for `txg` with `root` into both rings.
fn write_uberblock(img: &mut [u8], g: &Geometry, txg: u64, root: BlockPtr) {
    let ub = Uberblock {
        pool_uuid: POOL,
        txg,
        features: Features::default(),
        root: Some(root),
        mac_alg: MacAlg::None,
    };
    let b = ub.encode().unwrap();
    let slot = Uberblock::slot_for(txg) as usize;
    for ring in [g.ring_a.start, g.ring_b.start] {
        img[(ring as usize + slot) * BLOCK_SIZE..][..BLOCK_SIZE].copy_from_slice(&b);
    }
}

// ---------------------------------------------------------------- basics

#[test]
fn subtree_operations_and_errors() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let s = key(10, 0, 0);
    t.insert(key(1, 0, 0), b"plain").unwrap();
    assert_eq!(t.sub(s).get(key(1, 0, 0)), Err(TreeError::NoSubtree));
    assert_eq!(
        t.sub(key(1, 0, 0)).get(key(1, 0, 0)),
        Err(TreeError::NoSubtree)
    );
    assert_eq!(t.create_subtree(key(1, 0, 0)), Err(TreeError::KeyExists));
    t.create_subtree(s).unwrap();
    assert_eq!(t.create_subtree(s), Err(TreeError::KeyExists));
    assert!(t.has_subtree(s).unwrap());
    assert_eq!(t.sub(s).scan().unwrap(), vec![]);
    // The same keys inside and outside are separate.
    t.sub(s).insert(key(1, 0, 0), b"inner").unwrap();
    t.sub(s).insert_data(key(2, 0, 0), &bytes(1, 9000)).unwrap();
    assert_eq!(t.get(key(1, 0, 0)).unwrap().unwrap(), b"plain");
    assert_eq!(t.sub(s).get(key(1, 0, 0)).unwrap().unwrap(), b"inner");
    // Plain-value operations refuse the subtree's key, and change nothing.
    assert_eq!(t.get(s), Err(TreeError::IsSubtree));
    assert_eq!(t.insert(s, b"x"), Err(TreeError::IsSubtree));
    assert_eq!(t.insert_data(s, b"x"), Err(TreeError::IsSubtree));
    assert_eq!(t.remove(s), Err(TreeError::IsSubtree));
    assert_eq!(t.remove_subtree(key(1, 0, 0)), Err(TreeError::NoSubtree));
    assert_eq!(t.remove_subtree(key(11, 0, 0)), Err(TreeError::NoSubtree));
    assert_eq!(
        t.range_keys(Key::MIN, Key::MAX, 10).unwrap(),
        vec![key(1, 0, 0), s]
    );
    assert_eq!(t.range(Key::MIN, Key::MAX, 10), Err(TreeError::IsSubtree));
    t.commit().unwrap();
    let (mut t, _) = Tree::open(t.into_device(), false).unwrap();
    assert_eq!(t.sub(s).get(key(2, 0, 0)).unwrap().unwrap(), bytes(1, 9000));
    assert_eq!(
        t.sub(s).range_keys(Key::MIN, Key::MAX, 10).unwrap(),
        vec![key(1, 0, 0), key(2, 0, 0)]
    );
    // Emptying a subtree keeps it (empty root), removing it drops the key.
    t.sub(s).remove(key(1, 0, 0)).unwrap();
    t.sub(s).remove(key(2, 0, 0)).unwrap();
    assert!(t.has_subtree(s).unwrap());
    t.commit().unwrap();
    let (mut t, _) = Tree::open(t.into_device(), false).unwrap();
    assert!(t.has_subtree(s).unwrap());
    assert_eq!(t.sub(s).scan().unwrap(), vec![]);
    t.remove_subtree(s).unwrap();
    assert!(!t.has_subtree(s).unwrap());
    assert_eq!(t.sub(s).get(key(1, 0, 0)), Err(TreeError::NoSubtree));
}

/// The leaf entry and the pointers follow TFS_FORMAT.md: `vkind` 2, a 128-byte pointer with
/// `type` 3, and the subtree's own interior pointers also `type` 3.
#[test]
fn subtree_layout_matches_spec() {
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let s = key(5, 0, 0);
    t.create_subtree(s).unwrap();
    for i in 0..200u64 {
        t.sub(s).insert(key(i, 0, 0), &bytes(i, 100)).unwrap();
    }
    t.commit().unwrap();
    let img = t.into_device().into_image();
    let (root, _, _) = root_of(&img);
    assert_eq!((root.obj_type, root.level), (ObjectType::TreeNode, 0));
    let leaf = block(&img, root.addr0.block);
    // Header 16 bytes, then key (17), vkind, len (2), value.
    assert_eq!(&leaf[16..33], &{
        let mut k = [0u8; 17];
        k[0..8].copy_from_slice(&5u64.to_le_bytes());
        k
    });
    assert_eq!(leaf[33], 2, "vkind");
    assert_eq!(u16::from_le_bytes([leaf[34], leaf[35]]), 128);
    let sp = BlockPtr::decode(leaf[36..164].try_into().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(sp.obj_type, ObjectType::SubtreeNode);
    assert!(sp.level >= 1, "200 entries need more than a leaf");
    assert!(!sp.addr1.is_none(), "subtree nodes have two copies");
    let node = block(&img, sp.addr0.block);
    assert_eq!(node[9], 1, "interior");
    let child = BlockPtr::decode(node[16 + 17..16 + 17 + 128].try_into().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(child.obj_type, ObjectType::SubtreeNode);
    assert_eq!(child.level, sp.level - 1);
    // `type` 3 is byte 55 of the pointer.
    assert_eq!(leaf[36 + 55], 3);
}

// ---------------------------------------------------------------- forged trees

/// A pool's root pointer with `type` 3 (a subtree node) is not a valid tree: mounting falls back
/// to the previous transaction.
#[test]
fn root_with_subtree_type_is_rejected() {
    let mut t = Tree::create(MemDevice::new(1024), POOL, DEV, false).unwrap();
    t.insert(key(1, 0, 0), b"a").unwrap();
    t.commit().unwrap();
    let mut img = t.into_device().into_image();
    let (root, g, txg) = root_of(&img);
    let mut forged = root;
    forged.obj_type = ObjectType::SubtreeNode;
    write_uberblock(&mut img, &g, txg + 1, forged);
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (1, txg));
    assert_eq!(t.get(key(1, 0, 0)).unwrap().unwrap(), b"a");
}

/// Trees nest one level: a subtree pointer to a leaf that itself holds a subtree (here the
/// pool's own old root leaf) is a damaged tree, even with matching checksums. Mounting falls
/// back to the previous transaction.
#[test]
fn nested_subtree_is_rejected() {
    let mut t = Tree::create(MemDevice::new(1024), POOL, DEV, false).unwrap();
    t.create_subtree(key(1, 0, 0)).unwrap();
    t.sub(key(1, 0, 0)).insert(key(1, 0, 0), b"in").unwrap();
    t.commit().unwrap();
    let free = t.space().free_extents().next().unwrap();
    let mut img = t.into_device().into_image();
    let (root, g, txg) = root_of(&img);
    // New pool leaf: one entry at key (2,0,0) whose subtree pointer is the old root leaf.
    let mut inner = root;
    inner.obj_type = ObjectType::SubtreeNode;
    let mut leaf = [0u8; BLOCK_SIZE];
    leaf[0..8].copy_from_slice(b"TFS-NODE");
    leaf[10..12].copy_from_slice(&1u16.to_le_bytes());
    leaf[16..24].copy_from_slice(&2u64.to_le_bytes());
    leaf[33] = 2;
    leaf[34..36].copy_from_slice(&128u16.to_le_bytes());
    leaf[36..164].copy_from_slice(&BlockPtr::encode(Some(&inner)));
    let (a0, a1) = (free.0, free.0 + 1);
    for a in [a0, a1] {
        img[a as usize * BLOCK_SIZE..][..BLOCK_SIZE].copy_from_slice(&leaf);
    }
    let mut forged = root;
    forged.addr0.block = a0;
    forged.addr1.block = a1;
    forged.birth_txg = txg + 1;
    forged.cksum = sha384_trunc128(&leaf);
    write_uberblock(&mut img, &g, txg + 1, forged);
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (1, txg));
    assert_eq!(
        t.sub(key(1, 0, 0)).get(key(1, 0, 0)).unwrap().unwrap(),
        b"in"
    );
}

/// Inside a subtree every node pointer has `type` 3. A subtree interior node whose child pointer
/// says `type` 1 is damaged even with matching checksums: mounting falls back.
#[test]
fn subtree_child_with_tree_type_is_rejected() {
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let s = key(5, 0, 0);
    t.create_subtree(s).unwrap();
    for i in 0..200u64 {
        t.sub(s).insert(key(i, 0, 0), &bytes(i, 100)).unwrap();
    }
    t.commit().unwrap();
    let mut img = t.into_device().into_image();
    let (root, g, txg) = root_of(&img);
    let mut leaf = block(&img, root.addr0.block).to_vec();
    let mut sp = BlockPtr::decode(leaf[36..164].try_into().unwrap())
        .unwrap()
        .unwrap();
    let mut node = block(&img, sp.addr0.block).to_vec();
    assert_eq!(node[16 + 17 + 55], 3);
    node[16 + 17 + 55] = 1;
    sp.cksum = sha384_trunc128(&node);
    leaf[36..164].copy_from_slice(&BlockPtr::encode(Some(&sp)));
    let mut forged = root;
    forged.cksum = sha384_trunc128(&leaf);
    for (blk, bytes) in [
        (sp.addr0.block, &node),
        (sp.addr1.block, &node),
        (root.addr0.block, &leaf),
        (root.addr1.block, &leaf),
    ] {
        img[blk as usize * BLOCK_SIZE..][..BLOCK_SIZE].copy_from_slice(bytes);
    }
    write_uberblock(&mut img, &g, txg + 1, forged);
    // Transaction `txg` used the same blocks, now overwritten, so only the empty tree of
    // transaction 1 is intact.
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (2, 1));
}

/// A damaged subtree node makes the whole tree damaged at mount (it is walked like the rest),
/// and scrubbing reads both copies of subtree nodes too.
#[test]
fn subtree_nodes_are_walked_and_scrubbed() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let s = key(3, 0, 0);
    t.create_subtree(s).unwrap();
    for i in 0..100u64 {
        t.sub(s).insert(key(i, 0, 0), &bytes(i, 100)).unwrap();
    }
    t.commit().unwrap();
    t.insert(key(1, 0, 0), b"newer").unwrap();
    t.commit().unwrap();
    let mut img = t.into_device().into_image();
    let (root, _, txg) = root_of(&img);
    let leaf = block(&img, root.addr0.block).to_vec();
    // The subtree entry is the second one: (1,0,0) inline "newer" comes first.
    let at = 16 + 17 + 3 + 5;
    assert_eq!(leaf[at + 17], 2);
    let sp = BlockPtr::decode(leaf[at + 20..at + 148].try_into().unwrap())
        .unwrap()
        .unwrap();
    // One damaged copy: repaired by scrubbing.
    img[sp.addr1.block as usize * BLOCK_SIZE + 100] ^= 1;
    let (mut t, r) = Tree::open(MemDevice::from_image(img.clone()).unwrap(), true).unwrap();
    assert_eq!(r.rewound, 0);
    let rep = t.scrub().unwrap();
    assert_eq!((rep.bad_copies, rep.repaired), (1, 1), "{rep:?}");
    // Both copies damaged: the newest tree is damaged, and so is the one before it, which shares
    // the subtree. Mounting falls back to transaction 1 (the empty tree from creation).
    img[sp.addr0.block as usize * BLOCK_SIZE + 100] ^= 1;
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (2, 1), "newest was {txg}");
    assert_eq!(t.range_keys(Key::MIN, Key::MAX, 10).unwrap(), vec![]);
}

// ---------------------------------------------------------------- model

#[derive(Debug, Clone)]
enum Op {
    CreateSub(u8),
    RemoveSub(u8),
    /// Target (`None` = pool tree), key, length, in data blocks.
    Insert(Option<u8>, u8, u16, bool),
    Remove(Option<u8>, u8),
    Commit,
    Reopen,
}

fn sub_key(s: u8) -> Key {
    key(100 + u64::from(s % 3), 0, 0)
}

fn inner_key(k: u8) -> Key {
    key(u64::from(k % 8), 0, u64::from(k / 8 % 8))
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    let target = prop_oneof![1 => Just(None), 4 => (0..3u8).prop_map(Some)];
    let op = prop_oneof![
        2 => (0..3u8).prop_map(Op::CreateSub),
        1 => (0..3u8).prop_map(Op::RemoveSub),
        8 => (target.clone(), any::<u8>(), 1..1500u16, any::<bool>())
            .prop_map(|(t, k, l, d)| Op::Insert(t, k, l, d)),
        3 => (target, any::<u8>()).prop_map(|(t, k)| Op::Remove(t, k)),
        1 => Just(Op::Commit),
        1 => Just(Op::Reopen),
    ];
    prop::collection::vec(op, 1..120)
}

/// Applies `op` to the model; `None` means the tree must refuse it.
fn model_apply(m: &mut Model, op: &Op, seed: u64) -> Option<()> {
    match *op {
        Op::CreateSub(s) => {
            if m.contains_key(&sub_key(s)) {
                return None;
            }
            m.insert(sub_key(s), Entry::Sub(BTreeMap::new()));
        }
        Op::RemoveSub(s) => match m.get(&sub_key(s)) {
            Some(Entry::Sub(_)) => {
                m.remove(&sub_key(s));
            }
            _ => return None,
        },
        Op::Insert(target, k, len, data) => {
            let v = bytes(seed, len as usize);
            if !data && v.len() > MAX_VALUE {
                return None;
            }
            match target {
                None => {
                    // Plain keys in the pool's tree may collide with subtree keys only
                    // through `sub_key`, which `inner_key` never produces.
                    m.insert(inner_key(k), Entry::Val(v));
                }
                Some(s) => match m.get_mut(&sub_key(s)) {
                    Some(Entry::Sub(sm)) => {
                        sm.insert(inner_key(k), v);
                    }
                    _ => return None,
                },
            }
        }
        Op::Remove(target, k) => match target {
            None => {
                m.remove(&inner_key(k));
            }
            Some(s) => match m.get_mut(&sub_key(s)) {
                Some(Entry::Sub(sm)) => {
                    sm.remove(&inner_key(k));
                }
                _ => return None,
            },
        },
        Op::Commit | Op::Reopen => {}
    }
    Some(())
}

fn tree_apply<D: BlockDevice>(t: &mut Tree<D>, op: &Op, seed: u64) -> Result<(), TreeError> {
    match *op {
        Op::CreateSub(s) => t.create_subtree(sub_key(s)),
        Op::RemoveSub(s) => t.remove_subtree(sub_key(s)),
        Op::Insert(target, k, len, data) => {
            let v = bytes(seed, len as usize);
            let k = inner_key(k);
            match (target, data) {
                (None, false) => t.insert(k, &v),
                (None, true) => t.insert_data(k, &v),
                (Some(s), false) => t.sub(sub_key(s)).insert(k, &v),
                (Some(s), true) => t.sub(sub_key(s)).insert_data(k, &v),
            }
            .map(|_| ())
        }
        Op::Remove(target, k) => match target {
            None => t.remove(inner_key(k)),
            Some(s) => t.sub(sub_key(s)).remove(inner_key(k)),
        }
        .map(|_| ()),
        Op::Commit | Op::Reopen => Ok(()),
    }
}

/// Free blocks of an empty pool once every freed block has passed the TRIM delay.
fn empty_pool_free() -> u64 {
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    for _ in 0..=DEFER_TXGS {
        t.commit().unwrap();
    }
    t.space().free_blocks()
}

proptest! {
    /// Random operations on the pool's tree and three subtrees against the model. A refused
    /// operation changes nothing. At the end everything is removed, and once the TRIM delay has
    /// passed the pool has exactly as many free blocks as an empty pool: nothing leaked.
    #[test]
    fn subtrees_match_model(ops in arb_ops(), trim in any::<bool>()) {
        let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, trim).unwrap();
        let mut m = Model::new();
        let mut committed = m.clone();
        for (i, op) in ops.iter().enumerate() {
            let seed = i as u64;
            match op {
                Op::Commit => {
                    t.commit().unwrap();
                    committed = m.clone();
                    continue;
                }
                Op::Reopen => {
                    let live = t.space().free_blocks() + t.space().pending_blocks();
                    let clean = m == committed;
                    t = Tree::open(t.into_device(), trim).unwrap().0;
                    m = committed.clone();
                    if clean {
                        prop_assert_eq!(
                            t.space().free_blocks() + t.space().pending_blocks(),
                            live
                        );
                    }
                    assert_same(&mut t, &m);
                    continue;
                }
                _ => {}
            }
            let want = model_apply(&mut m, op, seed);
            let got = tree_apply(&mut t, op, seed);
            prop_assert_eq!(got.is_ok(), want.is_some(), "{:?}: {:?}", op, got);
            assert_same(&mut t, &m);
        }
        for k in m.keys().copied().collect::<Vec<_>>() {
            match m.remove(&k).unwrap() {
                Entry::Val(_) => t.remove(k).map(|_| ()).unwrap(),
                Entry::Sub(_) => t.remove_subtree(k).unwrap(),
            }
        }
        for _ in 0..=DEFER_TXGS {
            t.commit().unwrap();
        }
        prop_assert_eq!(t.space().free_blocks(), empty_pool_free());
        let (mut t, _) = Tree::open(t.into_device(), trim).unwrap();
        assert_same(&mut t, &m);
    }
}

// ---------------------------------------------------------------- power loss

fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Model>, u64, bool) {
    let mut snaps = BTreeMap::new();
    let mut t = match Tree::create(&mut *dev, POOL, DEV, true) {
        Ok(t) => t,
        Err(_) => return (snaps, 0, false),
    };
    let mut m = Model::new();
    snaps.insert(1, m.clone());
    let mut acked = 1;
    let mut rng = SimRng::new(29);
    'outer: for round in 2..40u64 {
        for j in 0..4 {
            let op = match rng.below(10) {
                0 => Op::CreateSub(rng.below(3) as u8),
                1 => Op::RemoveSub(rng.below(3) as u8),
                2 => Op::Remove(Some(rng.below(3) as u8), rng.below(64) as u8),
                _ => Op::Insert(
                    Some(rng.below(3) as u8),
                    rng.below(64) as u8,
                    1 + rng.below(9000) as u16,
                    rng.below(2) == 0,
                ),
            };
            let seed = round * 10 + j;
            let mut m2 = m.clone();
            if model_apply(&mut m2, &op, seed).is_none() {
                continue;
            }
            if tree_apply(&mut t, &op, seed).is_err() {
                break 'outer;
            }
            m = m2;
        }
        snaps.insert(round, m.clone());
        match t.commit() {
            Ok(txg) => acked = txg,
            Err(_) => break,
        }
    }
    (snaps, acked, true)
}

/// Power loss at every call while subtrees are created, filled and removed (with TRIM): after
/// mounting, the pool's tree and every subtree are exactly the committed or the in-flight
/// transaction's, and new writes never overwrite blocks still in use.
#[test]
fn power_cut_at_every_point_with_subtrees() {
    let mut full = CrashDevice::new(1024);
    let (_, acked, _) = crash_workload(&mut full);
    assert_eq!(acked, 39);
    for cut in 1..=full.ops() {
        let mut dev = CrashDevice::new(1024);
        dev.cut_power_after(cut);
        let (snaps, acked, created) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 7 + 1);
        let img = dev.crash_image(&mut rng, cut % 2 == 0);
        match Tree::open(img, true) {
            Ok((mut t, _)) => {
                let txg = t.pool().txg();
                assert!(
                    txg == acked || txg == acked + 1,
                    "cut at {cut}: txg {txg}, committed {acked}"
                );
                let mut want = snaps.get(&txg).cloned().unwrap_or_default();
                assert_same(&mut t, &want);
                let s = key(200, 0, 0);
                t.create_subtree(s).unwrap();
                t.sub(s)
                    .insert_data(key(1, 0, 0), &bytes(cut, 9000))
                    .unwrap();
                t.commit().unwrap();
                let (mut t2, _) = Tree::open(t.into_device(), true).unwrap();
                want.insert(
                    s,
                    Entry::Sub([(key(1, 0, 0), bytes(cut, 9000))].into_iter().collect()),
                );
                assert_same(&mut t2, &want);
            }
            Err(e) => assert!(!created, "cut at {cut}: committed pool did not mount: {e}"),
        }
    }
}
