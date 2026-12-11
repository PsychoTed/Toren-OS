// SPDX-License-Identifier: MIT OR Apache-2.0
//! Coverage-guided counterpart of the model test in tests/subtree.rs: arbitrary operations on
//! the pool's tree and up to four subtrees (create, remove, insert inline and in data blocks,
//! remove, range) against a model, with commits and remounts on a small device so that space
//! runs out. Requirements: no panic, the same contents as the model, refused operations change
//! nothing, and after a failed commit remounting gives exactly the last committed transaction.
#![no_main]

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use tfs::dev::MemDevice;
use tfs::tree::{Key, MAX_VALUE, Tree, TreeError};

#[derive(Debug, Arbitrary)]
enum Op {
    CreateSub {
        s: u8,
    },
    RemoveSub {
        s: u8,
    },
    Insert {
        target: Option<u8>,
        key: u8,
        len: u16,
        fill: u8,
        data: bool,
    },
    Remove {
        target: Option<u8>,
        key: u8,
    },
    Range {
        target: Option<u8>,
        lo: u8,
        hi: u8,
    },
    Commit,
    Reopen,
}

#[derive(Debug, Arbitrary)]
struct Input {
    trim: bool,
    ops: Vec<Op>,
}

const POOL: [u8; 16] = [3; 16];
const DEV: [u8; 16] = [4; 16];
const BLOCKS: u64 = 320;

#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Val(Vec<u8>),
    Sub(BTreeMap<Key, Vec<u8>>),
}

type Model = BTreeMap<Key, Entry>;

/// Subtree keys (object 1000 + s) never collide with plain keys (objects below 64).
fn sk(s: u8) -> Key {
    Key::new(1000 + u64::from(s % 4), 0, 0)
}

fn k(key: u8) -> Key {
    Key::new(u64::from(key >> 2), key & 3, 0)
}

fn same(t: &mut Tree<MemDevice>, m: &Model) {
    let keys = t.range_keys(Key::MIN, Key::MAX, usize::MAX).expect("keys");
    assert!(keys.iter().eq(m.keys()), "keys differ from the model");
    for (key, e) in m {
        match e {
            Entry::Val(v) => assert!(t.get(*key).expect("get").as_ref() == Some(v)),
            Entry::Sub(sm) => {
                let got = t.sub(*key).scan().expect("scan");
                let want: Vec<_> = sm.iter().map(|(k, v)| (*k, v.clone())).collect();
                assert!(got == want, "subtree {key:?} differs from the model");
            }
        }
    }
}

fuzz_target!(|input: Input| {
    let mut t = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, input.trim).expect("create");
    let mut m = Model::new();
    let mut committed = m.clone();
    for op in input.ops.iter().take(300) {
        let ok = match op {
            Op::CreateSub { s } => {
                let r = t.create_subtree(sk(*s));
                if m.contains_key(&sk(*s)) {
                    assert_eq!(r, Err(TreeError::KeyExists));
                    false
                } else {
                    r.expect("create_subtree");
                    m.insert(sk(*s), Entry::Sub(BTreeMap::new()));
                    true
                }
            }
            Op::RemoveSub { s } => {
                let r = t.remove_subtree(sk(*s));
                if m.remove(&sk(*s)).is_some() {
                    r.expect("remove_subtree");
                } else {
                    assert_eq!(r, Err(TreeError::NoSubtree));
                }
                true
            }
            Op::Insert {
                target,
                key,
                len,
                fill,
                data,
            } => {
                let n = if *data {
                    1 + *len as usize % (16 * 1024)
                } else {
                    *len as usize % (MAX_VALUE + 1)
                };
                let v: Vec<u8> = (0..n).map(|i| fill ^ i as u8).collect();
                match target {
                    None => {
                        let r = if *data {
                            t.insert_data(k(*key), &v)
                        } else {
                            t.insert(k(*key), &v)
                        };
                        r.expect("insert");
                        m.insert(k(*key), Entry::Val(v));
                    }
                    Some(s) => {
                        let mut sub = t.sub(sk(*s));
                        let r = if *data {
                            sub.insert_data(k(*key), &v)
                        } else {
                            sub.insert(k(*key), &v)
                        };
                        match m.get_mut(&sk(*s)) {
                            Some(Entry::Sub(sm)) => {
                                r.expect("insert in subtree");
                                sm.insert(k(*key), v);
                            }
                            _ => assert_eq!(r, Err(TreeError::NoSubtree)),
                        }
                    }
                }
                true
            }
            Op::Remove { target, key } => {
                match target {
                    None => {
                        t.remove(k(*key)).expect("remove");
                        m.remove(&k(*key));
                    }
                    Some(s) => {
                        let r = t.sub(sk(*s)).remove(k(*key));
                        match m.get_mut(&sk(*s)) {
                            Some(Entry::Sub(sm)) => {
                                r.expect("remove in subtree");
                                sm.remove(&k(*key));
                            }
                            _ => assert_eq!(r, Err(TreeError::NoSubtree)),
                        }
                    }
                }
                true
            }
            Op::Range { target, lo, hi } => {
                let (lo, hi) = (k(*lo), k(*hi));
                if let Some(s) = target
                    && let Some(Entry::Sub(sm)) = m.get(&sk(*s))
                {
                    let got = t.sub(sk(*s)).range(lo, hi, 8).expect("range");
                    let want: Vec<_> = if lo <= hi {
                        sm.range(lo..=hi)
                            .take(8)
                            .map(|(k, v)| (*k, v.clone()))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    assert!(got == want, "range {lo:?}..={hi:?}");
                }
                false
            }
            Op::Commit => match t.commit() {
                Ok(_) => {
                    committed = m.clone();
                    false
                }
                Err(_) => {
                    // Full (or another error): remounting gives the last committed transaction.
                    let (mut t2, _) =
                        Tree::open(t.into_device(), input.trim).expect("open after error");
                    same(&mut t2, &committed);
                    return;
                }
            },
            Op::Reopen => {
                t = Tree::open(t.into_device(), input.trim).expect("open").0;
                m = committed.clone();
                true
            }
        };
        if ok {
            same(&mut t, &m);
        }
    }
    same(&mut t, &m);
});
