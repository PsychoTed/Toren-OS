// SPDX-License-Identifier: MIT OR Apache-2.0
//! Täckningsstyrd motsvarighet till modelltestet i tests/tree.rs: godtyckliga operationer mot en
//! `BTreeMap`, med bekräftelser och ommonteringar på en liten enhet så att utrymmet tar slut.
//! Krav: ingen panik, samma innehåll som modellen, och efter ett fel (t.ex. fullt) ger
//! ommontering exakt den senast bekräftade transaktionen.
#![no_main]

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use dfs::dev::MemDevice;
use dfs::tree::{MAX_VALUE, Tree};
use libfuzzer_sys::fuzz_target;

#[derive(Debug, Arbitrary)]
enum Op {
    Insert { key: u16, len: u16, fill: u8 },
    Remove { key: u16 },
    Get { key: u16 },
    Commit,
    Reopen,
}

#[derive(Debug, Arbitrary)]
struct Input {
    trim: bool,
    ops: Vec<Op>,
}

const POOL: [u8; 16] = [1; 16];
const DEV: [u8; 16] = [2; 16];
/// Liten enhet (minsta storlek + lite till) så att fullt utrymme nås.
const BLOCKS: u64 = 256;

fn value(len: u16, fill: u8, key: u16) -> Vec<u8> {
    let len = len as usize % (MAX_VALUE + 1);
    (0..len).map(|i| fill ^ (i as u8) ^ (key as u8)).collect()
}

fn same(t: &mut Tree<MemDevice>, m: &BTreeMap<u64, Vec<u8>>) {
    let got: BTreeMap<u64, Vec<u8>> = t.scan().expect("scan").into_iter().collect();
    assert!(got == *m, "trädet skiljer sig från modellen");
}

fuzz_target!(|input: Input| {
    let mut t = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, input.trim).expect("create");
    let mut model = BTreeMap::new();
    let mut committed = model.clone();
    for op in input.ops.iter().take(400) {
        match *op {
            Op::Insert { key, len, fill } => {
                let v = value(len, fill, key);
                let old = t.insert(key as u64, &v).expect("insert i minnet");
                assert_eq!(old, model.insert(key as u64, v));
            }
            Op::Remove { key } => {
                let old = t.remove(key as u64).expect("remove");
                assert_eq!(old, model.remove(&(key as u64)));
            }
            Op::Get { key } => {
                assert_eq!(
                    t.get(key as u64).expect("get"),
                    model.get(&(key as u64)).cloned()
                );
            }
            Op::Commit => match t.commit() {
                Ok(_) => committed = model.clone(),
                Err(_) => {
                    // Fullt (eller annat fel): poolen vägrar mer, ommontering ger senast
                    // bekräftade transaktion.
                    let (mut t2, _) =
                        Tree::open(t.into_device(), input.trim).expect("open efter fel");
                    same(&mut t2, &committed);
                    return;
                }
            },
            Op::Reopen => {
                let (t2, _) = Tree::open(t.into_device(), input.trim).expect("open");
                t = t2;
                model = committed.clone();
            }
        }
    }
    same(&mut t, &model);
});
