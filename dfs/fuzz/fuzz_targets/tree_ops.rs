// SPDX-License-Identifier: MIT OR Apache-2.0
//! Täckningsstyrd motsvarighet till modelltesten i tests/tree.rs och tests/data.rs: godtyckliga
//! operationer (värden i lövet och i datablock, intervallsökning) mot en `BTreeMap`, med
//! bekräftelser och ommonteringar på en liten enhet så att utrymmet tar slut.
//! Krav: ingen panik, samma innehåll som modellen, och efter ett fel (t.ex. fullt) ger
//! ommontering exakt den senast bekräftade transaktionen.
#![no_main]

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use dfs::dev::MemDevice;
use dfs::tree::{Key, MAX_VALUE, Prev, Tree};
use libfuzzer_sys::fuzz_target;

#[derive(Debug, Arbitrary)]
enum Op {
    Insert { key: u16, len: u16, fill: u8 },
    InsertData { key: u16, len: u16, fill: u8 },
    Range { lo: u16, hi: u16, limit: u8 },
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

fn value(len: usize, fill: u8, key: u16) -> Vec<u8> {
    (0..len).map(|i| fill ^ (i as u8) ^ (key as u8)).collect()
}

/// Nyckeln: objekt, sort och position ur 16 bitar, så att alla tre fälten varierar.
fn k(key: u16) -> Key {
    Key::new((key >> 9) as u64, (key >> 7) as u8 & 3, key as u64 & 0x7f)
}

/// Modell: nyckel → (värde, i datablock).
type Model = BTreeMap<Key, (Vec<u8>, bool)>;

fn prev(old: Option<(Vec<u8>, bool)>) -> Option<Prev> {
    old.map(|(v, data)| {
        if data {
            Prev::Data {
                len: v.len() as u32,
            }
        } else {
            Prev::Inline(v)
        }
    })
}

fn same(t: &mut Tree<MemDevice>, m: &Model) {
    let got = t.scan().expect("scan");
    let want: Vec<(Key, Vec<u8>)> = m.iter().map(|(k, (v, _))| (*k, v.clone())).collect();
    assert!(got == want, "trädet skiljer sig från modellen");
}

fuzz_target!(|input: Input| {
    let mut t = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, input.trim).expect("create");
    let mut model = BTreeMap::new();
    let mut committed = model.clone();
    for op in input.ops.iter().take(400) {
        match *op {
            Op::Insert { key, len, fill } => {
                let v = value(len as usize % (MAX_VALUE + 1), fill, key);
                let old = t.insert(k(key), &v).expect("insert i minnet");
                assert_eq!(old, prev(model.insert(k(key), (v, false))));
            }
            Op::InsertData { key, len, fill } => {
                // Upp till 16 KiB: fyra block, så att utrymmet tar slut ibland.
                let v = value(1 + len as usize % (16 * 1024), fill, key);
                let old = t.insert_data(k(key), &v).expect("insert_data i minnet");
                assert_eq!(old, prev(model.insert(k(key), (v, true))));
            }
            Op::Remove { key } => {
                let old = t.remove(k(key)).expect("remove");
                assert_eq!(old, prev(model.remove(&k(key))));
            }
            Op::Get { key } => {
                assert_eq!(
                    t.get(k(key)).expect("get"),
                    model.get(&k(key)).map(|e| e.0.clone())
                );
            }
            Op::Range { lo, hi, limit } => {
                let (lo, hi) = (k(lo), k(hi));
                let got = t.range(lo, hi, limit as usize).expect("range");
                let want: Vec<(Key, Vec<u8>)> = if lo <= hi {
                    model
                        .range(lo..=hi)
                        .take(limit as usize)
                        .map(|(k, (v, _))| (*k, v.clone()))
                        .collect()
                } else {
                    Vec::new()
                };
                assert!(got == want, "range {lo:?}..={hi:?}");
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
