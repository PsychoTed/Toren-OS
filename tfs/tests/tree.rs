// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tester för CoW-B-trädet (tfs/src/tree.rs): mot en modell (BTreeMap), strömavbrott vid varje
//! anrop, korruption av kopior och skrivförstärkning.

use std::collections::BTreeMap;

use proptest::prelude::*;
use tfs::dev::sim::{CrashDevice, FaultDevice, SimRng};
use tfs::dev::*;
use tfs::format::*;
use tfs::pool::{Pool, PoolError};
use tfs::tree::*;

const POOL: Uuid = [0x33; 16];
const DEV: Uuid = [0x44; 16];

type Model = BTreeMap<u64, Vec<u8>>;

fn value(k: u64, generation: u64, len: usize) -> Vec<u8> {
    let seed = k.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ generation;
    (0..len)
        .map(|i| (seed >> (i % 8 * 8)) as u8 ^ i as u8)
        .collect()
}

/// Trädets innehåll som modell. Testerna här använder bara `u64`-nycklar (objekt 0, sort 0).
fn to_model(entries: Vec<(Key, Vec<u8>)>) -> Model {
    entries
        .into_iter()
        .map(|(k, v)| {
            assert_eq!((k.obj, k.kind), (0, 0), "oväntad nyckel {k:?}");
            (k.off, v)
        })
        .collect()
}

/// Det gamla värdet, som bara får ligga i lövet i de här testerna.
fn inl(p: Option<Prev>) -> Option<Vec<u8>> {
    p.map(|p| p.into_inline().expect("värde i lövet"))
}

fn assert_same<D: BlockDevice>(t: &mut Tree<D>, m: &Model) {
    let got = to_model(t.scan().unwrap());
    assert_eq!(got.len(), m.len());
    assert!(got == *m, "trädet skiljer sig från modellen");
}

#[derive(Debug, Clone)]
enum Op {
    Insert(u64, usize),
    Remove(u64),
    Get(u64),
    Commit,
    Reopen,
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            8 => (0..400u64, 0..300usize).prop_map(|(k, l)| Op::Insert(k, l)),
            3 => (0..400u64).prop_map(Op::Remove),
            2 => (0..400u64).prop_map(Op::Get),
            2 => Just(Op::Commit),
            1 => Just(Op::Reopen),
        ],
        1..300,
    )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: ProptestConfig::default().cases.min(64), ..ProptestConfig::default() })]

    /// Slumpade operationer mot en modell. Ommontering utan bekräftelse tappar ändringarna,
    /// precis som modellen.
    #[test]
    fn matches_model(ops in arb_ops(), trim in any::<bool>()) {
        let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, trim).unwrap();
        let mut m = Model::new();
        let mut committed = Model::new();
        for (generation, op) in ops.into_iter().enumerate() {
            match op {
                Op::Insert(k, l) => {
                    let v = value(k, generation as u64, l);
                    prop_assert_eq!(inl(t.insert(k, &v).unwrap()), m.insert(k, v));
                }
                Op::Remove(k) => prop_assert_eq!(inl(t.remove(k).unwrap()), m.remove(&k)),
                Op::Get(k) => prop_assert_eq!(t.get(k).unwrap(), m.get(&k).cloned()),
                Op::Commit => {
                    t.commit().unwrap();
                    committed = m.clone();
                }
                Op::Reopen => {
                    let (t2, report) = Tree::open(t.into_device(), trim).unwrap();
                    prop_assert_eq!(report.rewound, 0);
                    t = t2;
                    m = committed.clone();
                    assert_same(&mut t, &m);
                }
            }
        }
        t.commit().unwrap();
        let (mut t, _) = Tree::open(t.into_device(), trim).unwrap();
        assert_same(&mut t, &m);
    }
}

#[test]
fn many_keys_deep_tree() {
    let mut t = Tree::create(MemDevice::new(8192), POOL, DEV, true).unwrap();
    let mut m = Model::new();
    let mut rng = SimRng::new(1);
    for round in 0..40u64 {
        for _ in 0..150 {
            let k = rng.below(100_000);
            let v = value(k, round, 40 + rng.below(80) as usize);
            t.insert(k, &v).unwrap();
            m.insert(k, v);
        }
        for _ in 0..30 {
            let k = rng.below(100_000);
            assert_eq!(inl(t.remove(k).unwrap()), m.remove(&k));
        }
        t.commit().unwrap();
    }
    assert!(m.len() > 4000);
    assert_same(&mut t, &m);
    let (mut t, r) = Tree::open(t.into_device(), true).unwrap();
    assert_eq!(r.rewound, 0);
    assert_same(&mut t, &m);
    // Ta bort allt: trädet blir tomt och utrymmet kommer tillbaka efter fördröjningen.
    for k in m.keys().copied().collect::<Vec<_>>() {
        t.remove(k).unwrap();
    }
    t.commit().unwrap();
    assert!(t.scan().unwrap().is_empty());
    for _ in 0..33 {
        t.commit().unwrap();
    }
    let total = t.pool().label().geometry.data.len;
    assert_eq!(
        t.space().free_blocks(),
        total,
        "allt utrymme ska vara tillbaka"
    );
}

#[test]
fn value_too_large() {
    let mut t = Tree::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    assert_eq!(
        t.insert(1, &[0; MAX_VALUE + 1]),
        Err(TreeError::ValueTooLarge)
    );
    t.insert(1, &[7; MAX_VALUE]).unwrap();
    assert_eq!(t.get(1).unwrap(), Some(vec![7; MAX_VALUE]));
}

/// Arbetslast för avbrottstestet: 20 transaktioner med blandade ändringar. Returnerar modellen
/// efter varje bekräftad transaktion (index = txg).
fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Model>, u64, bool, u64) {
    let mut snaps = BTreeMap::new();
    let mut t = match Tree::create(&mut *dev, POOL, DEV, true) {
        Ok(t) => t,
        Err(_) => return (snaps, 0, false, 0),
    };
    let mut m = Model::new();
    snaps.insert(1, m.clone());
    let mut acked = 1;
    let mut rng = SimRng::new(99);
    'outer: for round in 2..46u64 {
        for _ in 0..12 {
            let k = rng.below(300);
            if rng.below(4) == 0 {
                if t.remove(k).is_err() {
                    break 'outer;
                }
                m.remove(&k);
            } else {
                let v = value(k, round, 20 + rng.below(200) as usize);
                if t.insert(k, &v).is_err() {
                    break 'outer;
                }
                m.insert(k, v);
            }
        }
        // Spara modellen för txg innan bekräftelsen: den kan bli beständig även om anropet felar.
        snaps.insert(round, m.clone());
        match t.commit() {
            Ok(txg) => {
                assert_eq!(txg, round);
                acked = txg;
            }
            Err(_) => break,
        }
    }
    let trimmed = t.stats().trimmed_blocks;
    (snaps, acked, true, trimmed)
}

/// Strömavbrott vid varje anrop, med TRIM påslaget: efter montering finns exakt den bekräftade
/// eller den pågående transaktionens innehåll, aldrig något annat, och trädet går att fortsätta.
#[test]
fn power_cut_at_every_point() {
    let mut full = CrashDevice::new(1024);
    let (_, acked, _, trimmed) = crash_workload(&mut full);
    assert_eq!(acked, 45);
    assert!(trimmed > 0, "arbetslasten måste nå TRIM för att testa det");
    let total = full.ops();
    let mut checked = 0;
    for cut in 1..=total {
        let mut dev = CrashDevice::new(1024);
        dev.cut_power_after(cut);
        let (snaps, acked, created, _) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 7 + 1);
        for torn in [false, true, true] {
            let img = dev.crash_image(&mut rng, torn);
            match Tree::open(img, true) {
                Ok((mut t, _)) => {
                    let txg = t.pool().txg();
                    assert!(created || txg == 1);
                    assert!(
                        txg == acked || txg == acked + 1,
                        "avbrott vid {cut}: txg {txg}, bekräftad {acked}"
                    );
                    let want = snaps.get(&txg).cloned().unwrap_or_default();
                    assert_same(&mut t, &want);
                    t.insert(1_000_000, b"efter avbrottet").unwrap();
                    t.commit().unwrap();
                    let (mut t2, _) = Tree::open(t.into_device(), true).unwrap();
                    assert_eq!(
                        t2.get(1_000_000).unwrap().as_deref(),
                        Some(&b"efter avbrottet"[..])
                    );
                }
                Err(e) => assert!(
                    !created,
                    "avbrott vid {cut}: bekräftad pool gick inte att montera: {e}"
                ),
            }
            checked += 1;
        }
    }
    assert!(checked > 1000, "för få fall: {checked} ({total} anrop)");
}

/// En trasig kopia lagas vid läsning. Båda kopiorna av den nyaste roten trasiga: monteringen går
/// tillbaka till förra transaktionen, och nästa bekräftelse får ett högre nummer än den trasiga.
#[test]
fn repair_and_rewind() {
    let mut t = Tree::create(MemDevice::new(1024), POOL, DEV, false).unwrap();
    let mut m = Model::new();
    for round in 0..3u64 {
        for k in 0..200 {
            let v = value(k, round, 50);
            t.insert(k, &v).unwrap();
            m.insert(k, v);
        }
        t.commit().unwrap();
    }
    let before = m.clone();
    t.insert(5, b"ny").unwrap();
    m.insert(5, b"ny".to_vec());
    let last = t.commit().unwrap();
    let root = t.pool().root().unwrap();
    let dev = t.into_device();

    // En kopia trasig: lagas.
    let mut f = FaultDevice::new(dev);
    f.flip_on_read(root.addr0.block, 100, 0x10);
    let (mut t, r) = Tree::open(f, false).unwrap();
    assert_eq!(r.rewound, 0);
    assert!(t.stats().repaired >= 1);
    assert_same(&mut t, &m);
    let mut f = t.into_device();
    f.clear();
    let dev = f.into_inner();

    // Båda kopiorna trasiga på disken.
    let mut img = dev.into_image();
    for a in [root.addr0.block, root.addr1.block] {
        img[a as usize * BLOCK_SIZE + 200] ^= 0xFF;
    }
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!(r.rewound, 1);
    assert_eq!(t.pool().txg(), last - 1);
    assert_same(&mut t, &before);
    t.insert(9, b"efter").unwrap();
    assert_eq!(
        t.commit().unwrap(),
        last + 1,
        "nytt nummer högre än det trasiga"
    );
    let (mut t, r) = Tree::open(t.into_device(), false).unwrap();
    assert_eq!(r.rewound, 0);
    assert_eq!(t.get(9).unwrap().as_deref(), Some(&b"efter"[..]));
}

/// Skrivförstärkning med budget. Användardata = nyckel + värde. Mätningen är deterministisk.
/// Budgeten fångar regressioner (t.ex. om noder skrevs en gång per ändring i stället för en gång
/// per transaktion). Den får aldrig motivera att kopior eller checksummor tas bort.
#[test]
fn write_amplification_budget() {
    let mut t = Tree::create(CountingDevice::new(MemDevice::new(16384)), POOL, DEV, true).unwrap();
    let mut rng = SimRng::new(7);
    // Fyll med 5 000 nycklar först (räknas inte).
    for k in 0..5000u64 {
        t.insert(k * 16, &value(k, 0, 64)).unwrap();
        if k % 500 == 499 {
            t.commit().unwrap();
        }
    }
    t.commit().unwrap();
    let mut results = Vec::new();
    for per_txg in [1u64, 10, 100, 1000] {
        t.pool().device_mut().unwrap().reset_stats();
        let txgs = 2000 / per_txg;
        let mut user = 0u64;
        for _ in 0..txgs {
            for _ in 0..per_txg {
                let k = rng.below(5000) * 16;
                let v = value(k, rng.next_u64(), 64);
                user += 8 + v.len() as u64;
                t.insert(k, &v).unwrap();
            }
            t.commit().unwrap();
        }
        let wa = t
            .pool()
            .device_ref()
            .stats()
            .write_amplification_milli(user)
            .unwrap();
        println!(
            "skrivförstärkning: {per_txg:>4} ändringar/txg → {:.1}x",
            wa as f64 / 1000.0
        );
        results.push((per_txg, wa));
    }
    // Budget i tusendelar (uppmätt 2026-12-09 och avrundat uppåt, se TESTING.md).
    let budget = [
        (1u64, BUDGET_1),
        (10, BUDGET_10),
        (100, BUDGET_100),
        (1000, BUDGET_1000),
    ];
    for ((per, wa), (_, max)) in results.iter().zip(budget) {
        assert!(*wa <= max, "{per} ändringar/txg: {wa} > budget {max}");
    }
    // Det viktigaste: att samla ändringar i transaktioner ska ge stor skillnad.
    assert!(results[3].1 * 10 < results[0].1);
}

const BUDGET_1: u64 = 480_000;
const BUDGET_10: u64 = 222_000;
// Höjda i steg 7a (Johns beslut 2026-12-09): nyckeln växte från 8 till 17 byte, så varje post i
// testet tar 84 byte i lövet i stället för 74 och fler löv skrivs. Uppmätt 107,6x och 24,6x
// (tidigare 102x och 22x). BUDGET_1 och BUDGET_10 räcker fortfarande.
const BUDGET_100: u64 = 108_000;
const BUDGET_1000: u64 = 25_000;

/// Fördröjd återanvändning och TRIM mot rewind: efter 45 transaktioner med TRIM (och discard som
/// lämnar nollor, gammalt innehåll eller skräp, DFS-002) ska **varje** transaktion som ringen
/// fortfarande har gå att montera och ge exakt sin modell. Testet tar bort de `k` nyaste
/// överblocken ur båda ringarna. Fångar en för kort fördröjning (t.ex. `DEFER_TXGS = 2`), som
/// avbrottstestet ensamt inte ser eftersom ett avbrott bara kräver den senaste eller pågående
/// transaktionen.
#[test]
fn every_ring_txg_survives_trim() {
    for seed in [1u64, 2, 3] {
        let mut dev = CrashDevice::new(1024);
        dev.set_discard_seed(seed);
        let (snaps, acked, _, trimmed) = crash_workload(&mut dev);
        assert_eq!(acked, 45);
        assert!(trimmed > 0);
        let base = dev.durable_image();
        let g = Tree::open(base.clone(), true)
            .unwrap()
            .0
            .pool()
            .label()
            .geometry;
        let oldest = acked - (RING_SLOTS as u64 - 1);
        for keep in oldest..=acked {
            let mut img = base.clone().into_image();
            for txg in keep + 1..=acked {
                let slot = Uberblock::slot_for(txg) as u64;
                for ring in [g.ring_a.start, g.ring_b.start] {
                    let off = (ring + slot) as usize * BLOCK_SIZE;
                    img[off..off + BLOCK_SIZE].fill(0);
                }
            }
            let (mut t, _) = Tree::open(MemDevice::from_image(img).unwrap(), true)
                .unwrap_or_else(|e| panic!("seed={seed} txg {keep}: {e}"));
            assert_eq!(t.pool().txg(), keep, "seed={seed}");
            let got = to_model(
                t.scan()
                    .unwrap_or_else(|e| panic!("seed={seed} txg {keep}: {e}")),
            );
            assert!(got == snaps[&keep], "seed={seed} txg {keep}: fel innehåll");
        }
    }
}

/// DFS-003: skrivfel mitt i en bekräftelse, på varje block i enheten i tur och ordning, i
/// läget där delen före felet landar. Efter ommontering (felen borta) finns den förra eller den
/// nya transaktionen, hel, aldrig något annat. Noder och överblock är enstaka block, så delvis
/// och odelbart fel ger här samma utfall; testet låser fast det om noder någon gång skrivs i
/// följder.
#[test]
fn write_error_during_commit_keeps_old_or_new() {
    let mut t = Tree::create(MemDevice::new(512), POOL, DEV, true).unwrap();
    let mut old = Model::new();
    for k in 0..150u64 {
        let v = value(k, 1, 40);
        t.insert(k, &v).unwrap();
        old.insert(k, v);
    }
    let old_txg = t.commit().unwrap();
    let base = t.into_device().into_image();
    let mut failed = 0;
    for bad in 0..512u64 {
        let dev = MemDevice::from_image(base.clone()).unwrap();
        let (mut t, _) = Tree::open(FaultDevice::new(dev), true).unwrap();
        let mut new = old.clone();
        for k in (0..150u64).step_by(7) {
            let v = value(k, 2, 60);
            t.insert(k, &v).unwrap();
            new.insert(k, v);
        }
        t.pool().device_mut().unwrap().fail_writes_partial(bad);
        let r = t.commit();
        if r.is_err() {
            failed += 1;
        }
        let mut f = t.into_device();
        f.clear();
        let (mut t, _) = Tree::open(f, true).unwrap_or_else(|e| panic!("block {bad}: {e}"));
        let txg = t.pool().txg();
        let want = match txg {
            t if t == old_txg => &old,
            t if t == old_txg + 1 => &new,
            t => panic!("block {bad}: txg {t}"),
        };
        if r.is_ok() {
            assert_eq!(txg, old_txg + 1, "block {bad}: bekräftad men borta");
        }
        assert_same(&mut t, want);
    }
    // Bekräftelsen skriver noderna (två kopior var) och två överblock: varje sådant block ska
    // ha prövats.
    assert!(failed >= 6, "felen träffade för sällan: {failed}");
}

// ---------------------------------------------------------------- DFS-004 och DFS-006

/// Ett träd med några transaktioner på en räknande enhet. Returnerar avbilden, modellen och
/// rotpekaren för senaste transaktionen.
fn small_tree() -> (MemDevice, Model, u64, BlockPtr) {
    let mut t = Tree::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    let mut m = Model::new();
    for round in 0..3u64 {
        for k in 0..120 {
            let v = value(k, round, 40);
            t.insert(k, &v).unwrap();
            m.insert(k, v);
        }
        t.commit().unwrap();
    }
    let txg = t.pool().txg();
    let root = t.pool().root().unwrap();
    (t.into_device(), m, txg, root)
}

/// Lägger ett överblock för `txg` med okänd ro_compat (nyare kod) i båda ringarna.
fn put_ro_ub(dev: &mut MemDevice, txg: u64, root: Option<BlockPtr>) {
    let g = Pool::open(MemDevice::from_image(dev.image().to_vec()).unwrap())
        .unwrap()
        .0
        .label()
        .geometry;
    let ub = Uberblock {
        pool_uuid: POOL,
        txg,
        features: Features {
            ro_compat: 1 << 40,
            ..Features::default()
        },
        root,
        mac_alg: MacAlg::None,
    };
    let b = ub.encode().unwrap();
    let slot = Uberblock::slot_for(txg) as u64;
    dev.write(g.ring_a.start + slot, &b).unwrap();
    dev.write(g.ring_b.start + slot, &b).unwrap();
}

/// DFS-006: en skrivskyddad pool får inga skrivningar alls, varken från `commit` (som tidigare
/// skrev noderna innan poolen sa nej) eller från lagning av en trasig kopia vid läsning.
#[test]
fn read_only_tree_never_writes() {
    let (mut dev, m, txg, root) = small_tree();
    put_ro_ub(&mut dev, txg + 1, Some(root));
    let mut img = dev.into_image();
    img[root.addr0.block as usize * BLOCK_SIZE + 300] ^= 0x40; // en trasig kopia av roten
    let dev = CountingDevice::new(MemDevice::from_image(img).unwrap());
    let (mut t, _) = Tree::open(dev, false).unwrap();
    assert_eq!(t.pool().mode(), MountMode::ReadOnly);
    assert_same(&mut t, &m);
    t.insert(5, b"ny").unwrap();
    assert!(matches!(
        t.commit(),
        Err(TreeError::Pool(PoolError::ReadOnly))
    ));
    let s = t.pool().device_ref().stats();
    assert_eq!((s.writes, s.flushes, s.discards), (0, 0, 0), "{s:?}");
    assert_eq!(t.stats().repaired, 0, "lagning på skrivskyddad pool");
    assert!(t.pool().device_mut().is_err());
}

/// DFS-004 + DFS-006: nyaste trädet trasigt och nyaste överblocket skrivskyddat. Monteringen
/// går tillbaka till ett skrivbart överblock, men poolen förblir skrivskyddad och skrivs inte.
#[test]
fn rewind_from_read_only_newest_stays_read_only() {
    let (mut dev, m, txg, root) = small_tree();
    let mut bad = root;
    bad.cksum[0] ^= 1; // pekar på roten men med fel checksumma: trädet är trasigt
    put_ro_ub(&mut dev, txg + 1, Some(bad));
    let dev = CountingDevice::new(dev);
    let (mut t, r) = Tree::open(dev, false).unwrap();
    assert_eq!(r.rewound, 1);
    assert_eq!(t.pool().txg(), txg);
    assert_eq!(t.pool().mode(), MountMode::ReadOnly);
    assert_same(&mut t, &m);
    assert!(t.commit().is_err());
    assert_eq!(t.pool().device_ref().stats().writes, 0);
}

/// DFS-006: ett skrivfel mitt i trädets bekräftelse (innan poolen ens nåtts) gör poolen trasig.
/// Nästa försök skriver ingenting, och ommontering ger förra transaktionen.
#[test]
fn node_write_error_fails_pool() {
    let (dev, m, txg, _) = small_tree();
    let (mut t, _) = Tree::open(FaultDevice::new(CountingDevice::new(dev)), false).unwrap();
    t.insert(7, b"ny").unwrap();
    // Alla block i dataområdet ger skrivfel: första nodskrivningen misslyckas.
    let data = t.pool().label().geometry.data;
    for b in data.start..data.start + data.len {
        t.pool().device_mut().unwrap().fail_writes(b);
    }
    assert!(matches!(t.commit(), Err(TreeError::Io(_))));
    let before = t.pool().device_ref().inner().stats();
    assert!(matches!(
        t.commit(),
        Err(TreeError::Pool(PoolError::Failed))
    ));
    assert!(t.pool().device_mut().is_err());
    let after = t.pool().device_ref().inner().stats();
    assert_eq!(
        (after.writes, after.flushes),
        (before.writes, before.flushes)
    );
    let mut f = t.into_device();
    f.clear();
    let (mut t, _) = Tree::open(f, false).unwrap();
    assert_eq!(t.pool().txg(), txg);
    assert_same(&mut t, &m);
}

// ---------------------------------------------------------------- DFS-007 (hittat av fuzzning)

/// DFS-007: en barnpekare med nivå 255 i en inre nod (giltig checksumma, alltså en avsiktligt
/// skriven eller manipulerad disk) gav `attempt to add with overflow` i nodavkodaren. Nu är
/// noden ogiltig, monteringen går tillbaka till förra transaktionen och ingen panik uppstår.
#[test]
fn child_pointer_level_255_is_corrupt_not_panic() {
    let (dev, m, txg, root) = small_tree();
    assert!(root.level > 0, "testet kräver en inre rot");
    let mut img = dev.into_image();
    let off = root.addr0.block as usize * BLOCK_SIZE;
    let mut node = img[off..off + BLOCK_SIZE].to_vec();
    node[16 + KEY_SIZE + 56] = 255; // första postens barnpekare: fältet `level`
    // Skriv den ändrade noden på två nya platser (sista blocken i dataområdet) och en ny rot.
    let g = Pool::open(MemDevice::from_image(img.clone()).unwrap())
        .unwrap()
        .0
        .label()
        .geometry;
    let (a0, a1) = (g.data.start + g.data.len - 1, g.data.start + g.data.len - 3);
    for a in [a0, a1] {
        img[a as usize * BLOCK_SIZE..(a as usize + 1) * BLOCK_SIZE].copy_from_slice(&node);
    }
    let mut forged = root;
    forged.addr0.block = a0;
    forged.addr1.block = a1;
    forged.birth_txg = txg + 1;
    forged.cksum = sha384_trunc128(&node);
    let ub = Uberblock {
        pool_uuid: POOL,
        txg: txg + 1,
        features: Features::default(),
        root: Some(forged),
        mac_alg: MacAlg::None,
    };
    let b = ub.encode().unwrap();
    let slot = Uberblock::slot_for(txg + 1) as usize;
    for ring in [g.ring_a.start, g.ring_b.start] {
        let o = (ring as usize + slot) * BLOCK_SIZE;
        img[o..o + BLOCK_SIZE].copy_from_slice(&b);
    }
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!(r.rewound, 1);
    assert_eq!(t.pool().txg(), txg);
    assert_same(&mut t, &m);
}

// ---------------------------------------------------------------- DFS-008 och DFS-009

/// Barnpekarna i en inre nod, lästa direkt ur avbilden (format i TFS_FORMAT.md "Trädnod").
fn children(img: &[u8], p: &BlockPtr) -> Vec<BlockPtr> {
    let b = &img[p.addr0.block as usize * BLOCK_SIZE..][..BLOCK_SIZE];
    assert_eq!(b[9], 1, "inte en inre nod");
    let n = u16::from_le_bytes([b[10], b[11]]) as usize;
    (0..n)
        .map(|i| {
            let off = 16 + i * (KEY_SIZE + BLKPTR_SIZE) + KEY_SIZE;
            BlockPtr::decode(b[off..off + BLKPTR_SIZE].try_into().unwrap())
                .unwrap()
                .unwrap()
        })
        .collect()
}

/// Lägger ett vanligt (skrivbart) överblock för `txg` med roten `root` i båda ringarna.
fn put_ub_raw(img: &mut [u8], g: &Geometry, txg: u64, root: BlockPtr) {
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
        let o = (ring as usize + slot) * BLOCK_SIZE;
        img[o..o + BLOCK_SIZE].copy_from_slice(&b);
    }
}

/// DFS-008: två transaktioner delar en inre nod vars barn är trasigt (båda kopiorna). Det
/// nyaste trädet är trasigt, och det äldre också, eftersom det delar samma delträd. Tidigare
/// räknades det äldre som helt (noden var redan "besökt"), monteringen valde det och läsningen
/// misslyckades sedan. Nu går monteringen tillbaka till transaktionen före båda.
#[test]
fn shared_damaged_subtree_is_damaged_in_every_tree() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    // Stora värden ger tre nivåer med få nycklar.
    for k in 0..200u64 {
        t.insert(k, &value(k, 1, 900)).unwrap();
    }
    t.commit().unwrap();
    let first = t.pool().txg();
    // Nästa två transaktioner ändrar bara nyckel 0: resten av trädet delas.
    t.insert(0, b"a").unwrap();
    let shared_txg = t.commit().unwrap();
    t.insert(0, b"b").unwrap();
    let newest = t.commit().unwrap();
    let root = t.pool().root().unwrap();
    assert_eq!(root.level, 2, "testet kräver tre nivåer");
    let mut img = t.into_device().into_image();
    // Sista inre noden (inte på nyckel 0:s väg) och dess första barn.
    let inner = *children(&img, &root).last().unwrap();
    assert!(
        inner.birth_txg <= first,
        "noden ska delas av alla tre träden"
    );
    let leaf = children(&img, &inner)[0];
    for a in [leaf.addr0.block, leaf.addr1.block] {
        img[a as usize * BLOCK_SIZE + 100] ^= 0xFF;
    }
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    // Alla tre träden delar det trasiga lövet: inget av dem är helt. Kvar finns txg 1 (tom).
    assert!(
        t.pool().txg() < first,
        "valde txg {} (nyast {newest}, delad {shared_txg})",
        t.pool().txg()
    );
    assert_eq!(r.rewound, 3);
    assert_same(&mut t, &Model::new());
}

/// DFS-009: en rotpekare med `psize` större än ett block (godkänd av blockpekarens allmänna
/// regler, upp till 1 MiB) gav panik vid checksummeberäkningen. Nu avvisas den före läsning,
/// trädet räknas som trasigt och monteringen går tillbaka.
#[test]
fn oversized_root_pointer_is_rejected_before_read() {
    let (dev, m, txg, root) = small_tree();
    let g = Pool::open(MemDevice::from_image(dev.image().to_vec()).unwrap())
        .unwrap()
        .0
        .label()
        .geometry;
    let mut img = dev.into_image();
    let mut bad = root;
    bad.lsize = 2 * BLOCK_SIZE as u32;
    bad.psize = bad.lsize;
    bad.addr1.block = bad.addr0.block + 2; // får inte överlappa (DFS-001)
    bad.birth_txg = txg + 1;
    put_ub_raw(&mut img, &g, txg + 1, bad);
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (1, txg));
    assert_same(&mut t, &m);
}

/// DFS-009: en rotpekare vars första kopia pekar in i överblocksringen och andra kopia på den
/// riktiga roten. Tidigare lästes kopia 1 (fel checksumma), kopia 2 godtogs, och lagningen skrev
/// trädnoden över en plats i ringen. Nu avvisas pekaren innan något läses: ingen skrivning alls
/// under monteringen, och ringen är orörd.
#[test]
fn node_pointer_outside_data_region_is_never_repaired() {
    let (dev, m, txg, root) = small_tree();
    let g = Pool::open(MemDevice::from_image(dev.image().to_vec()).unwrap())
        .unwrap()
        .0
        .label()
        .geometry;
    let mut img = dev.into_image();
    let target = g.ring_a.start + Uberblock::slot_for(txg - 1) as u64;
    let mut bad = root;
    bad.addr1 = root.addr0;
    bad.addr0.block = target;
    bad.birth_txg = txg + 1;
    put_ub_raw(&mut img, &g, txg + 1, bad);
    let ring_before = img[target as usize * BLOCK_SIZE..][..BLOCK_SIZE].to_vec();
    let dev = CountingDevice::new(MemDevice::from_image(img).unwrap());
    let (mut t, r) = Tree::open(dev, false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (1, txg));
    assert_eq!(t.pool().device_ref().stats().writes, 0, "monteringen skrev");
    assert_eq!(t.stats().repaired, 0);
    assert_same(&mut t, &m);
    let img = t.into_device().into_inner().into_image();
    assert_eq!(
        &img[target as usize * BLOCK_SIZE..][..BLOCK_SIZE],
        &ring_before[..]
    );
}

// ---------------------------------------------------------------- DFS-010

/// DFS-010 (Johns variant av lagningstestet): bara den andra kopian av en nod är trasig.
/// Monteringen och vanliga läsningar läser bara tills en kopia stämmer och märker inget. Det är
/// avsiktligt (det dubblar inte varje läsning); skrubbningen läser båda, hittar felet och lagar.
#[test]
fn scrub_finds_and_repairs_bad_second_copy() {
    let (dev, m, _, root) = small_tree();
    let mut img = dev.into_image();
    let leaf = children(&img, &root)[1];
    let a1 = leaf.addr1.block as usize * BLOCK_SIZE;
    img[a1 + 200] ^= 0x01;
    let (mut t, _) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_same(&mut t, &m);
    assert_eq!(
        t.stats().repaired,
        0,
        "vanlig läsning ska inte läsa reservkopian"
    );
    let r = t.scrub().unwrap();
    assert_eq!((r.bad_copies, r.repaired, r.unreadable), (1, 1, 0), "{r:?}");
    assert!(r.nodes > 2);
    // Kopian är lagad på disken, och en ny skrubbning hittar inget.
    let r2 = t.scrub().unwrap();
    assert_eq!((r2.bad_copies, r2.repaired), (0, 0), "{r2:?}");
    let img = t.into_device().into_image();
    let a0 = leaf.addr0.block as usize * BLOCK_SIZE;
    assert_eq!(img[a0..a0 + BLOCK_SIZE], img[a1..a1 + BLOCK_SIZE]);
}

/// DFS-010 på en skrivskyddad pool: felet rapporteras men lagas inte, och inget skrivs.
#[test]
fn scrub_on_read_only_pool_reports_without_writing() {
    let (mut dev, _, txg, root) = small_tree();
    put_ro_ub(&mut dev, txg + 1, Some(root));
    let mut img = dev.into_image();
    img[root.addr1.block as usize * BLOCK_SIZE + 50] ^= 0x80;
    let dev = CountingDevice::new(MemDevice::from_image(img).unwrap());
    let (mut t, _) = Tree::open(dev, false).unwrap();
    let r = t.scrub().unwrap();
    assert_eq!((r.bad_copies, r.repaired), (1, 0), "{r:?}");
    assert_eq!(t.pool().device_ref().stats().writes, 0);
}

/// DFS-010: en nod där båda kopiorna är trasiga stoppar inte skrubbningen av resten av trädet.
/// Skadan görs efter monteringen (annars skulle monteringen gå tillbaka till ett äldre träd).
#[test]
fn scrub_counts_unreadable_nodes_and_continues() {
    let (dev, _, _, root) = small_tree();
    let kids = children(dev.image(), &root);
    let (dead, other) = (kids[0], kids[1]);
    let (mut t, _) = Tree::open(dev, false).unwrap();
    let dev = t.pool().device_mut().unwrap();
    for a in [dead.addr0.block, dead.addr1.block, other.addr1.block] {
        let mut b = vec![0u8; BLOCK_SIZE];
        dev.read(a, &mut b).unwrap();
        b[10] ^= 0x01;
        dev.write(a, &b).unwrap();
    }
    let r = t.scrub().unwrap();
    assert_eq!((r.unreadable, r.bad_copies, r.repaired), (1, 3, 1), "{r:?}");
    assert!(r.nodes > kids.len() as u64);
}

// ---------------------------------------------------------------- DFS-011 och DFS-012

/// DFS-011: samma ogiltiga rotpekare (in i överblocksringen) i två överblock. Första gången
/// avvisas den, men andra gången (cacheträff) lades dess block tidigare ändå in bland de nåbara
/// blocken. Blocket ligger utanför dataområdet, så allokatorn stoppade monteringen trots att ett
/// äldre helt träd fanns. Nu monteras det äldre trädet.
#[test]
fn repeated_invalid_pointer_does_not_block_mount() {
    let (dev, m, txg, root) = small_tree();
    let g = Pool::open(MemDevice::from_image(dev.image().to_vec()).unwrap())
        .unwrap()
        .0
        .label()
        .geometry;
    let mut img = dev.into_image();
    let mut bad = root;
    bad.addr1 = root.addr0;
    bad.addr0.block = g.ring_a.start + Uberblock::slot_for(txg - 1) as u64;
    bad.birth_txg = txg + 1;
    for t in [txg + 1, txg + 2] {
        put_ub_raw(&mut img, &g, t, bad);
    }
    let dev = CountingDevice::new(MemDevice::from_image(img).unwrap());
    let (mut t, r) = Tree::open(dev, false).expect("ett äldre helt träd finns");
    assert_eq!((r.rewound, t.pool().txg()), (2, txg));
    assert_eq!(t.pool().device_ref().stats().writes, 0, "monteringen skrev");
    assert_same(&mut t, &m);
}

/// Bygger `small_tree`, gör den andra kopian av ett löv trasig och monterar på en
/// strömavbrottsenhet. Returnerar trädet, modellen och lövets pekare.
fn crash_tree_with_bad_copy() -> (Tree<CrashDevice>, Model, BlockPtr) {
    let (dev, m, _, root) = small_tree();
    let mut img = dev.into_image();
    let leaf = children(&img, &root)[1];
    img[leaf.addr1.block as usize * BLOCK_SIZE + 300] ^= 0x04;
    let dev = CrashDevice::from_image(MemDevice::from_image(img).unwrap());
    let (t, _) = Tree::open(dev, false).unwrap();
    (t, m, leaf)
}

/// DFS-012 (Johns strömavbrottstest): skrubbningen rapporterade en kopia som lagad när
/// skrivningen lyckats, men utan flush. Ett avbrott direkt efter rapporten kunde lämna
/// reservkopian trasig. Nu flushas lagningen innan den rapporteras: i det som garanterat finns
/// kvar efter ett avbrott (bara flushat innehåll) är kopian hel.
#[test]
fn scrub_repair_is_durable_when_reported() {
    let (mut t, m, leaf) = crash_tree_with_bad_copy();
    let r = t.scrub().unwrap();
    assert_eq!((r.bad_copies, r.repaired), (1, 1), "{r:?}");
    assert_eq!(t.stats().repaired, 1);
    let dev = t.into_device();
    assert_eq!(dev.pending_blocks(), 0, "lagningen är inte flushad");
    let durable = dev.durable_image();
    let img = durable.image();
    let (a0, a1) = (
        leaf.addr0.block as usize * BLOCK_SIZE,
        leaf.addr1.block as usize * BLOCK_SIZE,
    );
    assert_eq!(img[a0..a0 + BLOCK_SIZE], img[a1..a1 + BLOCK_SIZE]);
    let (mut t, _) = Tree::open(durable, false).unwrap();
    assert_same(&mut t, &m);
    let r = t.scrub().unwrap();
    assert_eq!((r.bad_copies, r.repaired), (0, 0), "{r:?}");
}

/// DFS-012: misslyckas flushen efter lagningen ger skrubbningen fel, och inget räknas som lagat.
#[test]
fn scrub_reports_nothing_repaired_when_flush_fails() {
    let (mut t, _, _) = crash_tree_with_bad_copy();
    let dev = t.pool().device_mut().unwrap();
    // Nästa anrop är lagningens skrivning, det efter är flushen: strömmen går vid flushen.
    let ops = dev.ops();
    dev.cut_power_after(ops + 2);
    assert_eq!(t.scrub(), Err(TreeError::Io(IoError::PowerLost)));
    assert_eq!(t.stats().repaired, 0);
    assert_eq!(t.pool().device_ref().ops(), ops + 2, "skrivning + flush");
}

/// Format v0.11: blocks are written with BLAKE3, and a pointer that says SHA-384 (written by
/// earlier code) is still verified with SHA-384. The root of a real pool is re-pointed with a
/// SHA-384 checksum through a newer superblock; the mount must use it, not rewind.
#[test]
fn sha384_pointers_stay_readable() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    t.insert(1, b"one").unwrap();
    t.commit().unwrap();
    let mut root = t.pool().root().unwrap();
    assert_eq!(root.cksum_alg, ChecksumAlg::Blake3);
    let (txg, g) = (t.pool().txg(), t.pool().label().geometry);
    let mut node = vec![0u8; BLOCK_SIZE];
    t.pool().read(root.addr0.block, &mut node).unwrap();
    // An unencrypted block carries all 256 bits: the second half in `tag`.
    let full = blake3_256(&node);
    assert_eq!((&full[..16], &full[16..]), (&root.cksum[..], &root.tag[..]));
    let mut dev = t.into_device();
    root.cksum_alg = ChecksumAlg::Sha384Trunc128;
    root.cksum = sha384_trunc128(&node);
    root.tag = [0; 16];
    let u = Uberblock {
        pool_uuid: POOL,
        txg: txg + 1,
        features: Features::default(),
        root: Some(root),
        mac_alg: MacAlg::None,
    };
    let b = u.encode().unwrap();
    let slot = Uberblock::slot_for(txg + 1) as u64;
    dev.write(g.ring_a.start + slot, &b).unwrap();
    dev.write(g.ring_b.start + slot, &b).unwrap();
    let (mut t, report) = Tree::open(dev, false).unwrap();
    assert_eq!((report.rewound, t.pool().txg()), (0, txg + 1));
    assert_eq!(t.get(1).unwrap(), Some(b"one".to_vec()));
    assert_eq!(t.stats().bad_copies, 0);
}

/// Reads check all 256 bits of an unencrypted BLAKE3 checksum, not only the first 128 in
/// `cksum`: a pointer whose second half (in `tag`) is wrong does not verify the block, and the
/// mount falls back to the previous transaction.
#[test]
fn the_second_half_of_a_plain_checksum_is_checked() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    t.insert(1, b"one").unwrap();
    t.commit().unwrap();
    let mut root = t.pool().root().unwrap();
    let (txg, g) = (t.pool().txg(), t.pool().label().geometry);
    let mut dev = t.into_device();
    root.tag[15] ^= 1;
    let u = Uberblock {
        pool_uuid: POOL,
        txg: txg + 1,
        features: Features::default(),
        root: Some(root),
        mac_alg: MacAlg::None,
    };
    let b = u.encode().unwrap();
    let slot = Uberblock::slot_for(txg + 1) as u64;
    dev.write(g.ring_a.start + slot, &b).unwrap();
    dev.write(g.ring_b.start + slot, &b).unwrap();
    let (mut t, report) = Tree::open(dev, false).unwrap();
    assert_eq!((report.rewound, t.pool().txg()), (1, txg));
    assert_eq!(t.get(1).unwrap(), Some(b"one".to_vec()));
}

/// A pool without keys never reads a block whose pointer says it is encrypted: a newer
/// superblock pointing at the genuine root, marked as sealed, is not used.
#[test]
fn a_pool_without_keys_never_reads_sealed_pointers() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    t.insert(1, b"one").unwrap();
    t.commit().unwrap();
    let mut root = t.pool().root().unwrap();
    let (txg, g) = (t.pool().txg(), t.pool().label().geometry);
    let mut dev = t.into_device();
    root.enc = EncryptionAlg::Aes256GcmSiv;
    root.key_gen = 1;
    let u = Uberblock {
        pool_uuid: POOL,
        txg: txg + 1,
        features: Features::default(),
        root: Some(root),
        mac_alg: MacAlg::None,
    };
    let b = u.encode().unwrap();
    let slot = Uberblock::slot_for(txg + 1) as u64;
    dev.write(g.ring_a.start + slot, &b).unwrap();
    dev.write(g.ring_b.start + slot, &b).unwrap();
    let (mut t, report) = Tree::open(dev, false).unwrap();
    assert_eq!((report.rewound, t.pool().txg()), (1, txg));
    assert_eq!(t.get(1).unwrap(), Some(b"one".to_vec()));
}
