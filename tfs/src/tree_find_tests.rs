// SPDX-License-Identifier: MIT OR Apache-2.0
//! [`find`] in the bytes of a node against [`Node::decode`] and a search in its entries, and which bytes it is used on.

use super::*;
use crate::dev::MemDevice;
use proptest::prelude::*;

fn ptr(block: u64, obj_type: ObjectType, level: u8) -> BlockPtr {
    BlockPtr {
        addr0: BlockAddr { device: 0, block },
        addr1: BlockAddr {
            device: 0,
            block: block + 1000,
        },
        lsize: BLOCK_SIZE as u32,
        psize: BLOCK_SIZE as u32,
        birth_txg: 1,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::Sha384Trunc128,
        obj_type,
        level,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [7; 16],
        tag: [0; 16],
    }
}

fn key() -> impl Strategy<Value = Key> {
    // Close together, so that there are keys that differ in one field only.
    let number = || prop_oneof![0..6u64, Just(u64::MAX), any::<u64>()];
    (number(), 0..3u8, number()).prop_map(|(obj, kind, off)| Key::new(obj, kind, off))
}

fn val(ty: ObjectType) -> impl Strategy<Value = (u8, Vec<u8>)> {
    let pointer = |p: BlockPtr| BlockPtr::encode(Some(&p)).to_vec();
    let bytes = prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..40),
        proptest::collection::vec(any::<u8>(), 0..=MAX_VALUE),
    ];
    let data = (1..900u64).prop_map(move |b| (VAL_DATA, pointer(ptr(b, ObjectType::Data, 0))));
    let tree = prop::option::of((1..900u64, 0..3u8)).prop_map(move |t| match t {
        // Only the pool's own tree has subtrees.
        _ if ty != ObjectType::TreeNode => (VAL_INLINE, Vec::new()),
        None => (VAL_TREE, BlockPtr::encode(None).to_vec()),
        Some((b, level)) => (VAL_TREE, pointer(ptr(b, ObjectType::SubtreeNode, level))),
    });
    prop_oneof![4 => bytes.prop_map(|b| (VAL_INLINE, b)), 1 => data, 1 => tree]
}

/// A node with as many of the entries as there is room for, and its type.
fn node() -> impl Strategy<Value = (ObjectType, Node)> {
    let ty = prop_oneof![Just(ObjectType::TreeNode), Just(ObjectType::SubtreeNode)];
    ty.prop_flat_map(|ty| {
        let leaf = proptest::collection::btree_map(key(), val(ty), 1..200).prop_map(move |all| {
            let mut room = BLOCK_SIZE - HDR;
            let fits = all.into_iter().take_while(|(_, (_, d))| {
                let left = room.checked_sub(LEAF_ENTRY_HDR + d.len());
                room = left.unwrap_or(0);
                left.is_some()
            });
            let decoded =
                |(k, (kind, d)): (Key, (u8, Vec<u8>))| (k, Val::decode(kind, &d, ty).unwrap());
            (
                ty,
                Node {
                    level: 0,
                    entries: Entries::Leaf(fits.map(decoded).collect()),
                },
            )
        });
        let children = proptest::collection::btree_map(key(), 1..900u64, 1..=MAX_CHILDREN);
        let interior = (children, 1..=MAX_LEVEL).prop_map(move |(all, level)| {
            let child = |(k, b)| (k, Child::Clean(ptr(b, ty, level - 1)));
            (
                ty,
                Node {
                    level,
                    entries: Entries::Interior(all.into_iter().map(child).collect()),
                },
            )
        });
        prop_oneof![leaf, interior]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn finds_what_a_decoded_node_has((ty, node) in node(), others in proptest::collection::vec(key(), 0..20)) {
        let b = node.encode();
        let decoded = Node::decode(&b, node.level, ty).expect("a node that was just encoded");
        same_as_decoded(&b, ty, &decoded);
        for k in others {
            let has = match &decoded.entries {
                Entries::Leaf(e) => e.iter().any(|x| x.0 == k),
                Entries::Interior(e) => e[0].0 <= k,
            };
            prop_assert_eq!(!matches!(find(&b, ty, k), Some(Found::Nothing)), has);
        }
    }

    /// A damaged block that `decode` still takes gives the same answers. One that it does not take never gets
    /// to `find`, which must not panic all the same.
    #[test]
    fn damaged_blocks((ty, node) in node(), damage in proptest::collection::vec((0..BLOCK_SIZE, any::<u8>()), 1..4), head in any::<bool>()) {
        let mut b = node.encode();
        for (at, byte) in damage {
            b[if head { at % 64 } else { at }] = byte;
        }
        match Node::decode(&b, node.level, ty) {
            Some(decoded) => same_as_decoded(&b, ty, &decoded),
            None => for k in [Key::MIN, Key::new(3, 1, 3), Key::MAX] {
                let _ = find(&b, ty, k);
            },
        }
    }
}

/// The fullest nodes, and the emptiest.
#[test]
fn full_and_empty_nodes() {
    let ty = ObjectType::SubtreeNode;
    for n in [1, (BLOCK_SIZE - HDR) / LEAF_ENTRY_HDR] {
        let entries = (0..n as u64).map(|i| (Key::from(2 * i + 1), Val::Inline(Vec::new())));
        let node = Node {
            level: 0,
            entries: Entries::Leaf(entries.collect()),
        };
        let b = node.encode();
        same_as_decoded(&b, ty, &Node::decode(&b, 0, ty).unwrap());
    }
    for n in [1, MAX_CHILDREN] {
        let entries =
            (0..n as u64).map(|i| (Key::from(2 * i + 1), Child::Clean(ptr(i + 1, ty, 0))));
        let node = Node {
            level: 1,
            entries: Entries::Interior(entries.collect()),
        };
        let b = node.encode();
        same_as_decoded(&b, ty, &Node::decode(&b, 1, ty).unwrap());
    }
}

/// Only bytes that `load` accepted are kept, and only for the pointer that they were read through.
#[test]
fn keeps_only_what_was_checked() {
    let mut tree = Tree::create(MemDevice::new(2048), [1; 16], [2; 16], false).unwrap();
    tree.cache_nodes(8);
    tree.insert(Key::from(1), b"one").unwrap();
    tree.commit().unwrap();
    assert_eq!(
        tree.get(Key::from(1)).unwrap().as_deref(),
        Some(&b"one"[..])
    );
    let Some(Child::Clean(p)) = tree.root else {
        panic!("a written root")
    };
    assert!(checked(&p, &mut tree.stats).unwrap().is_some());

    // The same place with other contents: another pointer, which has to be read.
    let other = BlockPtr {
        cksum: [9; 16],
        ..p
    };
    assert!(checked(&other, &mut tree.stats).unwrap().is_none());
    assert!(load(tree.pool.device_mut().unwrap(), &other, &mut tree.stats).is_err());
    assert!(checked(&other, &mut tree.stats).unwrap().is_none());

    // A block whose checksum is right, but which is not a node of that level, is not kept.
    let wrong = BlockPtr { level: 1, ..p };
    assert!(matches!(
        load(tree.pool.device_mut().unwrap(), &wrong, &mut tree.stats),
        Err(TreeError::Corrupt { .. })
    ));
    assert!(checked(&wrong, &mut tree.stats).unwrap().is_none());

    // The next transaction writes the node anew.
    tree.insert(Key::from(1), b"two").unwrap();
    tree.commit().unwrap();
    assert_eq!(
        tree.get(Key::from(1)).unwrap().as_deref(),
        Some(&b"two"[..])
    );
}
