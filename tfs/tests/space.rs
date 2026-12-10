// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tester för utrymmesallokeringen (tfs/src/space.rs), mot en enkel modell med ett tillstånd per
//! block.

use proptest::prelude::*;
use tfs::format::Region;
use tfs::space::*;

const REGION: Region = Region {
    start: 49,
    len: 300,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum S {
    Free,
    Used,
    /// Frigjort i transaktionen.
    Deferred(u64),
    Trim,
}

struct Model {
    s: Vec<S>,
    committed: u64,
    trim: bool,
}

impl Model {
    fn new(trim: bool) -> Self {
        Self {
            s: vec![S::Free; REGION.len as usize],
            committed: 1,
            trim,
        }
    }
    fn idx(b: u64) -> usize {
        (b - REGION.start) as usize
    }
    fn runs(&self) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.s.len() {
            if self.s[i] == S::Free {
                let j = (i..self.s.len())
                    .find(|&j| self.s[j] != S::Free)
                    .unwrap_or(self.s.len());
                out.push((REGION.start + i as u64, (j - i) as u64));
                i = j;
            } else {
                i += 1;
            }
        }
        out
    }
    fn commit(&mut self, txg: u64) {
        self.committed = txg;
        for x in &mut self.s {
            if matches!(*x, S::Deferred(t) if t + DEFER_TXGS <= txg) {
                *x = if self.trim { S::Trim } else { S::Free };
            }
        }
    }
}

fn check(a: &Allocator, m: &Model) -> Result<(), TestCaseError> {
    let runs = m.runs();
    prop_assert_eq!(a.free_extents().collect::<Vec<_>>(), runs.clone());
    prop_assert_eq!(a.free_blocks(), runs.iter().map(|r| r.1).sum::<u64>());
    let pending =
        m.s.iter()
            .filter(|x| matches!(x, S::Deferred(_) | S::Trim))
            .count() as u64;
    prop_assert_eq!(a.pending_blocks(), pending);
    prop_assert_eq!(
        a.largest_free(),
        runs.iter().map(|r| r.1).max().unwrap_or(0)
    );
    Ok(())
}

#[derive(Debug, Clone)]
enum Op {
    Alloc(u64),
    Free(usize),
    FreeOnDisk(u64, u64),
    Commit,
    Trim,
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            5 => (1..40u64).prop_map(Op::Alloc),
            3 => any::<usize>().prop_map(Op::Free),
            1 => (REGION.start - 2..REGION.end() + 2, 1..8u64).prop_map(|(s, l)| Op::FreeOnDisk(s, l)),
            4 => Just(Op::Commit),
            1 => Just(Op::Trim),
        ],
        1..400,
    )
}

proptest! {
    /// Slumpade allokeringar, frigöringar, bekräftelser och TRIM jämförs med modellen efter
    /// varje steg: exakt samma lediga områden, aldrig överlappande allokeringar, och frigjorda
    /// block återanvänds tidigast efter DEFER_TXGS bekräftade transaktioner.
    #[test]
    fn matches_model(ops in arb_ops(), trim in any::<bool>()) {
        let mut a = Allocator::new(REGION, 1, trim);
        let mut m = Model::new(trim);
        let mut live: Vec<Extent> = Vec::new();
        for op in ops {
            let open_txg = m.committed + 1;
            match op {
                Op::Alloc(len) => match a.alloc(len) {
                    Ok(e) => {
                        for b in e.start()..e.start() + e.len() {
                            prop_assert_eq!(m.s[Model::idx(b)], S::Free, "block {} inte ledigt", b);
                            m.s[Model::idx(b)] = S::Used;
                        }
                        live.push(e);
                    }
                    Err(AllocError::NoSpace { wanted, largest }) => {
                        prop_assert_eq!(wanted, len);
                        prop_assert!(m.runs().iter().all(|r| r.1 < len));
                        prop_assert!(largest < len);
                    }
                    Err(e) => prop_assert!(false, "{:?}", e),
                },
                Op::Free(i) if !live.is_empty() => {
                    let e = live.swap_remove(i % live.len());
                    for b in e.start()..e.start() + e.len() {
                        m.s[Model::idx(b)] = S::Deferred(open_txg);
                    }
                    a.free(e, open_txg).unwrap();
                }
                Op::Free(_) => {}
                Op::FreeOnDisk(start, len) => {
                    let inside = start >= REGION.start && start + len <= REGION.end();
                    let r = a.free_on_disk(start, len, open_txg);
                    if !inside {
                        prop_assert_eq!(r, Err(AllocError::OutOfRegion { start, len }));
                        continue;
                    }
                    let blocks: Vec<S> = (start..start + len).map(|b| m.s[Model::idx(b)]).collect();
                    // Bara block som inte är lediga eller väntande får frigöras.
                    if blocks.iter().all(|&x| x == S::Used) {
                        r.unwrap();
                        for b in start..start + len {
                            m.s[Model::idx(b)] = S::Deferred(open_txg);
                        }
                        // Levande allokeringar som berörs tas bort ur listan (de är frigjorda via
                        // disken, som efter en ommontering), så att de aldrig frigörs igen. Block i
                        // en delvis berörd allokering förblir använda i modellen.
                        live.retain(|e| e.start() + e.len() <= start || e.start() >= start + len);
                    } else {
                        prop_assert_eq!(r, Err(AllocError::NotAllocated { start, len }));
                    }
                }
                Op::Commit => {
                    a.txg_committed(open_txg).unwrap();
                    m.commit(open_txg);
                }
                Op::Trim => {
                    let got = a.take_trim();
                    let mut blocks: Vec<u64> = got.iter().flat_map(|&(s, l)| s..s + l).collect();
                    blocks.sort_unstable();
                    let want: Vec<u64> = (0..m.s.len())
                        .filter(|&i| m.s[i] == S::Trim)
                        .map(|i| REGION.start + i as u64)
                        .collect();
                    prop_assert_eq!(blocks, want);
                    for x in &mut m.s {
                        if *x == S::Trim { *x = S::Free; }
                    }
                }
            }
            check(&a, &m)?;
        }
    }
}

#[test]
fn deferral_is_exactly_defer_txgs() {
    let mut a = Allocator::new(REGION, 1, false);
    let e = a.alloc(REGION.len).unwrap();
    assert_eq!(
        a.alloc(1),
        Err(AllocError::NoSpace {
            wanted: 1,
            largest: 0
        })
    );
    a.free(e, 2).unwrap();
    for txg in 2..2 + DEFER_TXGS {
        a.txg_committed(txg).unwrap();
        assert_eq!(a.free_blocks(), 0, "släppt för tidigt vid txg {txg}");
    }
    a.txg_committed(2 + DEFER_TXGS).unwrap();
    assert_eq!(a.free_blocks(), REGION.len);
    assert_eq!(DEFER_TXGS, 32, "måste täcka hela överblocksringen");
}

#[test]
fn trimmed_blocks_are_not_allocatable_until_taken() {
    let mut a = Allocator::new(REGION, 1, true);
    let e = a.alloc(REGION.len).unwrap();
    a.free(e, 2).unwrap();
    a.txg_committed(2 + DEFER_TXGS).unwrap();
    assert_eq!(a.free_blocks(), 0);
    assert!(a.alloc(1).is_err(), "block i TRIM-kön får inte allokeras");
    assert_eq!(a.take_trim(), vec![(REGION.start, REGION.len)]);
    assert_eq!(a.free_blocks(), REGION.len);
    assert!(a.take_trim().is_empty());
}

#[test]
fn sequential_allocations_are_contiguous() {
    let mut a = Allocator::new(REGION, 1, false);
    let mut next = REGION.start;
    for len in [1, 3, 8, 1, 16, 2] {
        let e = a.alloc(len).unwrap();
        assert_eq!(e.start(), next, "next-fit ska ge block i följd");
        next += len;
    }
}

#[test]
fn rejects_bad_requests() {
    let mut a = Allocator::new(REGION, 5, false);
    assert_eq!(a.alloc(0), Err(AllocError::ZeroLength));
    assert_eq!(
        a.alloc(REGION.len + 1),
        Err(AllocError::NoSpace {
            wanted: REGION.len + 1,
            largest: REGION.len
        })
    );
    let e = a.alloc(4).unwrap();
    // Frigöring i en redan bekräftad transaktion.
    assert_eq!(a.free(e, 5), Err(AllocError::TxgOrder));
    assert_eq!(a.txg_committed(4), Err(AllocError::TxgOrder));
    // Ledigt område kan inte frigöras.
    assert_eq!(
        a.free_on_disk(REGION.start + 100, 1, 6),
        Err(AllocError::NotAllocated {
            start: REGION.start + 100,
            len: 1
        })
    );
    assert_eq!(
        a.free_on_disk(0, 1, 6),
        Err(AllocError::OutOfRegion { start: 0, len: 1 })
    );
    assert_eq!(
        a.free_on_disk(u64::MAX, 2, 6),
        Err(AllocError::OutOfRegion {
            start: u64::MAX,
            len: 2
        })
    );
}

#[test]
fn double_free_on_disk_is_rejected() {
    let mut a = Allocator::new(REGION, 1, false);
    let e = a.alloc(10).unwrap();
    let (s, l) = (e.start(), e.len());
    {
        let _forgotten = e; // som om pekaren nu bara finns på disken
    }
    a.free_on_disk(s, l, 2).unwrap();
    assert_eq!(
        a.free_on_disk(s + 2, 1, 2),
        Err(AllocError::NotAllocated {
            start: s + 2,
            len: 1
        })
    );
}

#[test]
fn from_reachable_rebuilds_and_defers_old_blocks() {
    let r = |start, len, last_ref_txg| Reachable {
        start,
        len,
        last_ref_txg,
    };
    let a = Allocator::from_reachable(
        REGION,
        100,
        false,
        [r(60, 5, 100), r(49, 2, 100), r(80, 4, 90), r(90, 1, 60)],
    )
    .unwrap();
    // 60..65 och 49..51 används nu. 80..84 refererades senast av txg 90 → frigjort i 91, väntar
    // till 123. 90 refererades av txg 60 → frigjort i 61, släpps vid 93 ≤ 100: redan ledigt.
    assert_eq!(a.pending_blocks(), 4);
    assert_eq!(a.free_blocks(), REGION.len - 5 - 2 - 4);
    let mut a = a;
    a.txg_committed(91 + DEFER_TXGS - 1).unwrap();
    assert_eq!(a.pending_blocks(), 4);
    a.txg_committed(91 + DEFER_TXGS).unwrap();
    assert_eq!(a.pending_blocks(), 0);

    assert_eq!(
        Allocator::from_reachable(REGION, 10, false, [r(60, 5, 10), r(64, 2, 10)]).err(),
        Some(AllocError::Overlap { start: 64 })
    );
    assert_eq!(
        Allocator::from_reachable(REGION, 10, false, [r(REGION.end() - 1, 2, 10)]).err(),
        Some(AllocError::OutOfRegion {
            start: REGION.end() - 1,
            len: 2
        })
    );
}
