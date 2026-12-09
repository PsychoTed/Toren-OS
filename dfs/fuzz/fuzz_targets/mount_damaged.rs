// SPDX-License-Identifier: MIT OR Apache-2.0
//! Montering av en skadad avbild. En riktig pool (flera transaktioner, TRIM) skadas med
//! godtyckliga bitflippar eller överskrivna block, och sedan monteras den och används.
//! Krav: ingen panik och ingen oändlig loop, oavsett vad som står på disken. Fel är tillåtna.
//!
//! Utöver det: om skadan bara träffade block som ingen giltig struktur använder (eller lagades
//! från den andra kopian) ska innehållet vara en av de bekräftade transaktionerna.
#![no_main]

use std::collections::BTreeMap;
use std::sync::OnceLock;

use arbitrary::Arbitrary;
use dfs::dev::{BlockDevice, MemDevice};
use dfs::format::BLOCK_SIZE;
use dfs::tree::Tree;
use libfuzzer_sys::fuzz_target;

const POOL: [u8; 16] = [3; 16];
const DEV: [u8; 16] = [4; 16];
const BLOCKS: u64 = 256;

type Model = BTreeMap<u64, Vec<u8>>;

#[derive(Debug, Arbitrary)]
enum Damage {
    /// XOR en byte.
    Flip { block: u8, offset: u16, mask: u8 },
    /// Skriv över början av ett block med indata (resten orört).
    Overwrite { block: u8, bytes: Vec<u8> },
    /// Kopiera ett block till ett annat (gamla eller flyttade strukturer).
    Copy { from: u8, to: u8 },
}

#[derive(Debug, Arbitrary)]
struct Input {
    damage: Vec<Damage>,
    trim: bool,
    keys: Vec<u16>,
}

/// Avbilden och modellen efter varje bekräftad transaktion. Byggs en gång.
fn base() -> &'static (Vec<u8>, Vec<Model>) {
    static BASE: OnceLock<(Vec<u8>, Vec<Model>)> = OnceLock::new();
    BASE.get_or_init(|| {
        let mut t = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, true).unwrap();
        let mut m = Model::new();
        let mut snaps = vec![m.clone()];
        for round in 0..12u64 {
            for i in 0..40u64 {
                let k = (i * 7 + round * 13) % 200;
                if (i + round) % 5 == 0 {
                    t.remove(k).unwrap();
                    m.remove(&k);
                } else {
                    let v = vec![(k ^ round) as u8; 30 + (k as usize % 90)];
                    t.insert(k, &v).unwrap();
                    m.insert(k, v);
                }
            }
            t.commit().unwrap();
            snaps.push(m.clone());
        }
        (t.into_device().into_image(), snaps)
    })
}

fuzz_target!(|input: Input| {
    let (image, snaps) = base();
    let mut img = image.clone();
    for d in input.damage.iter().take(16) {
        match d {
            Damage::Flip {
                block,
                offset,
                mask,
            } => {
                let off = *block as usize * BLOCK_SIZE + *offset as usize % BLOCK_SIZE;
                img[off] ^= mask;
            }
            Damage::Overwrite { block, bytes } => {
                let off = *block as usize * BLOCK_SIZE;
                let n = bytes.len().min(BLOCK_SIZE);
                img[off..off + n].copy_from_slice(&bytes[..n]);
            }
            Damage::Copy { from, to } => {
                let (f, t) = (*from as usize * BLOCK_SIZE, *to as usize * BLOCK_SIZE);
                let src = img[f..f + BLOCK_SIZE].to_vec();
                img[t..t + BLOCK_SIZE].copy_from_slice(&src);
            }
        }
    }
    let dev = MemDevice::from_image(img).unwrap();
    let Ok((mut t, _)) = Tree::open(dev, input.trim) else {
        return;
    };
    // Monteringen verifierade hela trädet: innehållet måste vara en bekräftad transaktion.
    let txg = t.pool().txg();
    let got: Model = t
        .scan()
        .expect("verifierat träd gick inte att läsa")
        .into_iter()
        .collect();
    assert!(
        snaps.get(txg as usize - 1) == Some(&got),
        "txg {txg}: innehållet är inte den bekräftade transaktionen"
    );
    // Och det går att fortsätta (fel tillåtna, t.ex. fullt, men ingen panik).
    for &k in input.keys.iter().take(64) {
        let _ = t.insert(k as u64, &[k as u8; 50]);
        if k % 3 == 0 {
            let _ = t.remove(k as u64 / 2);
        }
    }
    let _ = t.commit();
    let _ = t.pool().device_ref().block_count();
});
