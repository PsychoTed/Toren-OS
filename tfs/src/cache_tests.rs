// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use crate::format::{BlockAddr, ChecksumAlg, CompressionAlg, EncryptionAlg, ObjectType};
use alloc::collections::VecDeque;

fn pointer(block: u64, txg: u64) -> BlockPtr {
    let addr0 = BlockAddr { device: 0, block };
    BlockPtr {
        addr0,
        addr1: addr0,
        lsize: BLOCK_SIZE as u32,
        psize: BLOCK_SIZE as u32,
        birth_txg: txg,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::WRITE,
        obj_type: ObjectType::TreeNode,
        level: 0,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [0; 16],
        tag: [0; 16],
    }
}

fn bytes(block: u64, txg: u64) -> [u8; BLOCK_SIZE] {
    let mut bytes = [0; BLOCK_SIZE];
    bytes[..8].copy_from_slice(&block.to_le_bytes());
    bytes[BLOCK_SIZE - 8..].copy_from_slice(&txg.to_le_bytes());
    bytes
}

/// The same answers as a plain list in the order of use, whatever comes.
#[test]
fn keeps_what_was_used_last() {
    for limit in [1, 2, 7, PIECE, PIECE + 3, 3 * PIECE] {
        let mut cache = NodeCache::new(limit);
        let mut list: VecDeque<(u64, u64)> = VecDeque::new();
        let mut random = 1u64;
        for step in 0..40 * limit as u64 {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let (block, txg) = ((random >> 33) % (2 * limit as u64), (random >> 60) % 2);
            let found = list.iter().position(|one| *one == (block, txg));
            let (ptr, node) = (pointer(block, txg), bytes(block, txg));
            assert_eq!(cache.get(&ptr), found.map(|_| &node));
            if let Some(at) = found {
                let one = list.remove(at).unwrap();
                list.push_front(one);
            } else {
                cache.put(&ptr, &node);
                list.retain(|one| one.0 != block);
                list.push_front((block, txg));
                list.truncate(limit);
            }
            assert_eq!(
                cache.entries.len(),
                cache.nodes.iter().map(Vec::len).sum::<usize>()
            );
            if step % 997 == 996 {
                cache.clear();
                list.clear();
            }
        }
    }
}

#[test]
fn takes_memory_only_for_what_it_has() {
    let mut cache = NodeCache::new(10 * PIECE);
    assert_eq!(cache.nodes.len(), 0);
    for block in 0..=PIECE as u64 {
        cache.put(&pointer(block, 1), &bytes(block, 1));
    }
    assert_eq!(cache.nodes.len(), 2);
    // None is kept without room.
    let mut none = NodeCache::new(0);
    none.put(&pointer(1, 1), &bytes(1, 1));
    assert_eq!(none.get(&pointer(1, 1)), None);
}
