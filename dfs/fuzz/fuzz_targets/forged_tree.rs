// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ett träd där varje nod är godtyckliga byte men alla checksummor stämmer: en disk som någon
//! har skrivit avsiktligt (manipulerad USB-sticka, buggig annan implementation). Checksummor
//! skyddar inte mot det, så resten av koden måste klara det: nycklar i fel ordning mellan noder,
//! barn som delas av flera föräldrar, olika djup, tomma och överfulla noder.
//! Krav: ingen panik och ingen oändlig loop. Fel är tillåtna.
//!
//! Harnesset skriver noderna och sätter pekarna (adresser, checksummor, nivå, typ) så att
//! fuzzern bara behöver styra innehållet: nod `i`:s inre poster pekar på nod `j > i` (vald av
//! fuzzerns byte), så att det inte blir cykler, men väl delade barn. Ett lövs datavärden (sort 1,
//! 128 byte) får pekare till datablock med godtycklig längd och plats bakom noderna, med rätt
//! checksumma för det som står där.
#![no_main]

use arbitrary::Arbitrary;
use dfs::dev::{BlockDevice, MemDevice};
use dfs::format::*;
use dfs::pool::Pool;
use dfs::tree::{KEY_SIZE, MAX_DATA, Tree};
use libfuzzer_sys::fuzz_target;

const POOL: [u8; 16] = [5; 16];
const DEV: [u8; 16] = [6; 16];
const BLOCKS: u64 = 256;
const MAX_NODES: usize = 8;
const HDR: usize = 16;
const ENTRY: usize = KEY_SIZE + BLKPTR_SIZE;

#[derive(Debug, Arbitrary)]
struct Input {
    /// Nodernas byte (utfyllda med nollor). Nod 0 är roten.
    nodes: Vec<Vec<u8>>,
    trim: bool,
    ops: Vec<(u16, u8)>,
}

fuzz_target!(|input: Input| {
    let n = input.nodes.len().min(MAX_NODES);
    if n == 0 {
        return;
    }
    let mut blocks: Vec<Block> = input.nodes[..n]
        .iter()
        .map(|raw| {
            let mut b = [0u8; BLOCK_SIZE];
            let l = raw.len().min(BLOCK_SIZE);
            b[..l].copy_from_slice(&raw[..l]);
            b[0..8].copy_from_slice(b"DFS-NODE");
            b
        })
        .collect();
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let data = pool.label().geometry.data;
    // Nod i: kopior på data.start + 2i och + 2i + 1.
    let addr = |i: usize| (data.start + 2 * i as u64, data.start + 2 * i as u64 + 1);
    let ptr = |i: usize, b: &Block| BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: addr(i).0,
        },
        addr1: BlockAddr {
            device: 0,
            block: addr(i).1,
        },
        lsize: BLOCK_SIZE as u32,
        psize: BLOCK_SIZE as u32,
        birth_txg: 2,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::Sha384Trunc128,
        obj_type: ObjectType::TreeNode,
        level: b[8],
        nonce: [0; 12],
        salt: [0; 24],
        cksum: sha384_trunc128(b),
        tag: [0; 16],
    };
    // Bakifrån, så att barnens slutliga byte (och checksummor) är kända när föräldern sätts.
    for i in (0..n).rev() {
        if blocks[i][9] == 1 {
            let count = (u16::from_le_bytes([blocks[i][10], blocks[i][11]]) as usize)
                .min((BLOCK_SIZE - HDR) / ENTRY);
            for e in 0..count {
                let off = HDR + e * ENTRY + KEY_SIZE;
                if i + 1 >= n {
                    break;
                }
                let j = i + 1 + blocks[i][off] as usize % (n - i - 1);
                let p = ptr(j, &blocks[j]);
                blocks[i][off..off + BLKPTR_SIZE].copy_from_slice(&BlockPtr::encode(Some(&p)));
            }
        }
    }
    // Löv: sätt giltiga pekare till datablock (efter nodernas block) där posten säger data.
    let data_start = data.start + 2 * MAX_NODES as u64;
    let data_ptr = |sel: &[u8]| -> BlockPtr {
        let lsize = 1 + (u32::from_le_bytes([sel[0], sel[1], sel[2], 0]) % MAX_DATA as u32);
        let block = data_start + sel[3] as u64 % 64;
        let zeros = vec![0u8; lsize as usize];
        BlockPtr {
            addr0: BlockAddr { device: 0, block },
            addr1: BlockAddr::default(),
            lsize,
            psize: lsize,
            birth_txg: 2,
            key_gen: 0,
            enc: EncryptionAlg::None,
            comp: CompressionAlg::None,
            cksum_alg: ChecksumAlg::Sha384Trunc128,
            obj_type: ObjectType::Data,
            level: 0,
            nonce: [0; 12],
            salt: [0; 24],
            cksum: sha384_trunc128(&zeros),
            tag: [0; 16],
        }
    };
    for b in blocks.iter_mut() {
        if b[9] != 0 {
            continue;
        }
        let count = u16::from_le_bytes([b[10], b[11]]) as usize;
        let mut off = HDR;
        for _ in 0..count {
            let h = off + KEY_SIZE;
            if h + 3 > BLOCK_SIZE {
                break;
            }
            let len = u16::from_le_bytes([b[h + 1], b[h + 2]]) as usize;
            if h + 3 + len > BLOCK_SIZE {
                break;
            }
            if b[h] == 1 && len == BLKPTR_SIZE {
                let p = data_ptr(&b[h + 3..h + 7].to_vec());
                b[h + 3..h + 3 + len].copy_from_slice(&BlockPtr::encode(Some(&p)));
            }
            off = h + 3 + len;
        }
    }
    let mut pool = pool;
    {
        let dev = pool.device_mut().unwrap();
        for (i, b) in blocks.iter().enumerate() {
            dev.write(addr(i).0, b).unwrap();
            dev.write(addr(i).1, b).unwrap();
        }
    }
    let root = ptr(0, &blocks[0]);
    if pool.commit(Some(root)).is_err() {
        return; // t.ex. ogiltig nivå i roten: överblocket vägrar, inget att testa
    }
    let Ok((mut t, _)) = Tree::open(pool.into_device(), input.trim) else {
        return;
    };
    let _ = t.scan();
    for &(k, op) in input.ops.iter().take(64) {
        let k = k as u64;
        let _ = match op % 5 {
            0 => t.insert(k, &[op; 40]).map(|_| ()),
            4 => t.insert_data(k, &[op; 5000]).map(|_| ()),
            1 => t.remove(k).map(|_| ()),
            2 => t.get(k).map(|_| ()),
            _ => t.commit().map(|_| ()),
        };
    }
    let _ = t.commit();
});
