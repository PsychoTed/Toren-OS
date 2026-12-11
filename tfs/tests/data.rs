// SPDX-License-Identifier: MIT OR Apache-2.0
//! Datavärden i B-trädet (steg 7a): värden i egna datablock, nycklar med objekt/sort/position
//! och intervallsökning. Se TFS_FORMAT.md "Trädnod" och TESTING.md.

use std::collections::BTreeMap;

use proptest::prelude::*;
use tfs::dev::sim::{CrashDevice, SimRng};
use tfs::dev::*;
use tfs::format::*;
use tfs::pool::Pool;
use tfs::space::DEFER_TXGS;
use tfs::tree::*;

const POOL: Uuid = [0x55; 16];
const DEV: Uuid = [0x66; 16];

/// Modell: nyckel → (värde, ligger i datablock).
type Model = BTreeMap<Key, (Vec<u8>, bool)>;

fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut r = SimRng::new(seed);
    (0..len).map(|_| r.next_u64() as u8).collect()
}

fn put<D: BlockDevice>(t: &mut Tree<D>, m: &mut Model, k: Key, v: Vec<u8>, data: bool) {
    let old = if data {
        t.insert_data(k, &v).unwrap()
    } else {
        t.insert(k, &v).unwrap()
    };
    let want = m.insert(k, (v.clone(), data)).map(|(v, d)| {
        if d {
            Prev::Data {
                len: v.len() as u32,
            }
        } else {
            Prev::Inline(v)
        }
    });
    assert_eq!(old, want);
}

fn assert_same<D: BlockDevice>(t: &mut Tree<D>, m: &Model) {
    let got = t.scan().unwrap();
    let want: Vec<(Key, Vec<u8>)> = m.iter().map(|(k, (v, _))| (*k, v.clone())).collect();
    assert_eq!(got.len(), want.len());
    assert!(got == want, "trädet skiljer sig från modellen");
}

fn key(obj: u64, kind: u8, off: u64) -> Key {
    Key::new(obj, kind, off)
}

// ---------------------------------------------------------------- grunder

/// Storlekar runt blockgränserna, före och efter bekräftelse och efter ommontering.
#[test]
fn data_values_roundtrip() {
    let mut t = Tree::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let sizes = [1usize, 100, 4095, 4096, 4097, 8192, 65_537, MAX_DATA];
    for (i, &n) in sizes.iter().enumerate() {
        t.insert_data(key(1, 2, i as u64), &bytes(i as u64, n))
            .unwrap();
    }
    let check = |t: &mut Tree<MemDevice>| {
        for (i, &n) in sizes.iter().enumerate() {
            let got = t.get(key(1, 2, i as u64)).unwrap().unwrap();
            assert_eq!(got, bytes(i as u64, n), "storlek {n}");
        }
    };
    check(&mut t);
    t.commit().unwrap();
    check(&mut t);
    let (mut t, _) = Tree::open(t.into_device(), false).unwrap();
    check(&mut t);
}

#[test]
fn data_value_limits() {
    let mut t = Tree::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    assert_eq!(t.insert_data(1, &[]), Err(TreeError::ValueTooLarge));
    assert_eq!(
        t.insert_data(1, &vec![0; MAX_DATA + 1]),
        Err(TreeError::ValueTooLarge)
    );
}

/// Ett datavärde som ändras många gånger i samma transaktion skrivs en gång.
#[test]
fn data_written_once_per_txg() {
    let dev = CountingDevice::new(MemDevice::new(1024));
    let mut t = Tree::create(dev, POOL, DEV, false).unwrap();
    t.commit().unwrap();
    t.pool().device_mut().unwrap().reset_stats();
    for g in 0..10 {
        t.insert_data(7, &bytes(g, 3 * BLOCK_SIZE)).unwrap();
    }
    t.commit().unwrap();
    assert_eq!(t.stats().data_written, 1);
    // 3 datablock + 1 löv i två kopior + 2 överblock (två ringar).
    let s = t.pool().device_ref().stats();
    assert_eq!(s.blocks_written, 3 + 2 + 2, "{s:?}");
    assert_eq!(t.get(7).unwrap().unwrap(), bytes(9, 3 * BLOCK_SIZE));
}

/// Ersatta och borttagna datablock frigörs (efter fördröjningen), och allokatorn som byggs vid
/// montering räknar samma block som använda som den levande.
#[test]
fn replaced_data_blocks_are_freed_and_mount_agrees() {
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    t.commit().unwrap();
    let empty = t.space().free_blocks() + t.space().pending_blocks();
    for round in 0..50u64 {
        for k in 0..6u64 {
            t.insert_data(k, &bytes(round * 10 + k, 5000 + k as usize * 3000))
                .unwrap();
        }
        if round % 7 == 3 {
            t.remove(2u64).unwrap();
        }
        t.commit().unwrap();
        let live = t.space().free_blocks() + t.space().pending_blocks();
        let dev = MemDevice::from_image(t.pool().device_ref().image().to_vec()).unwrap();
        let (m, _) = Tree::open(dev, false).unwrap();
        assert_eq!(
            m.space().free_blocks() + m.space().pending_blocks(),
            live,
            "runda {round}"
        );
    }
    for k in 0..6u64 {
        t.remove(k).unwrap();
    }
    for _ in 0..=DEFER_TXGS {
        t.commit().unwrap();
    }
    assert_eq!(t.space().free_blocks(), empty, "allt ska vara tillbaka");
    assert_eq!(t.space().pending_blocks(), 0);
}

/// Lövets byte-positioner låses mot TFS_FORMAT.md "Trädnod": nyckel (objekt 8 LE, sort 1,
/// position 8 LE), värdets sort (0 = i lövet, 1 = datapekare), längd (2 LE), värde.
#[test]
fn leaf_layout_matches_spec() {
    let mut t = Tree::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    t.insert(key(0x0102, 3, 0x0405), b"abc").unwrap();
    t.insert_data(key(0x0102, 4, 0), &[9; 5000]).unwrap();
    t.commit().unwrap();
    let img = t.into_device().into_image();
    let (root, _, txg) = root_of(&img);
    let b = &img[root.addr0.block as usize * BLOCK_SIZE..][..BLOCK_SIZE];
    assert_eq!(&b[0..8], b"TFS-NODE");
    assert_eq!((b[8], b[9], u16::from_le_bytes([b[10], b[11]])), (0, 0, 2));
    // Post 1: nyckel, sort 0, längd 3, "abc".
    assert_eq!(&b[16..24], &0x0102u64.to_le_bytes());
    assert_eq!(b[24], 3);
    assert_eq!(&b[25..33], &0x0405u64.to_le_bytes());
    assert_eq!((b[33], u16::from_le_bytes([b[34], b[35]])), (0, 3));
    assert_eq!(&b[36..39], b"abc");
    // Post 2: sort 1, längd 128, en blockpekare till ett datablock med en kopia.
    let e = 39;
    assert_eq!(b[e + 8], 4); // sort
    assert_eq!(
        (b[e + KEY_SIZE], u16::from_le_bytes([b[e + 18], b[e + 19]])),
        (1, 128)
    );
    let p = BlockPtr::decode(b[e + 20..e + 20 + BLKPTR_SIZE].try_into().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        (p.obj_type, p.level, p.lsize, p.psize, p.birth_txg),
        (ObjectType::Data, 0, 5000, 5000, txg)
    );
    assert!(p.addr1.is_none(), "data har en kopia");
    let d = &img[p.addr0.block as usize * BLOCK_SIZE..][..2 * BLOCK_SIZE];
    assert_eq!(p.cksum_alg, ChecksumAlg::Blake3);
    let full = blake3_256(&d[..5000]);
    assert_eq!((&full[..16], &full[16..]), (&p.cksum[..], &p.tag[..]));
    assert!(d[5000..].iter().all(|&x| x == 0), "utfyllnaden är nollor");
    assert!(b[e + 20 + BLKPTR_SIZE..].iter().all(|&x| x == 0));
}

// ---------------------------------------------------------------- nycklar och intervall

#[test]
fn keys_order_by_object_kind_offset() {
    let mut t = Tree::create(MemDevice::new(1024), POOL, DEV, false).unwrap();
    let keys = [
        key(2, 0, 0),
        key(1, 9, 0),
        key(1, 1, u64::MAX),
        key(1, 1, 5),
        key(0, 255, 1),
        Key::MAX,
        Key::MIN,
    ];
    for (i, k) in keys.iter().enumerate() {
        t.insert(*k, &[i as u8]).unwrap();
    }
    let mut sorted = keys.to_vec();
    sorted.sort();
    let got: Vec<Key> = t.scan().unwrap().into_iter().map(|e| e.0).collect();
    assert_eq!(got, sorted);
    assert_eq!(
        (key(1, 1, 5).obj, key(1, 1, 5).kind, key(1, 1, 5).off),
        (1, 1, 5)
    );
    assert_eq!(Key::from(9u64), key(0, 0, 9));
}

/// Intervallsökning mot modellen, i ett träd med flera nivåer, med och utan gräns.
#[test]
fn range_matches_model() {
    let mut t = Tree::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let mut m = Model::new();
    let mut rng = SimRng::new(5);
    for i in 0..3000u64 {
        let k = key(rng.below(20), rng.below(3) as u8, rng.below(500));
        let data = i % 5 == 0;
        let n = if data {
            1 + rng.below(9000)
        } else {
            rng.below(200)
        };
        put(&mut t, &mut m, k, bytes(i, n as usize), data);
        if i % 400 == 399 {
            t.commit().unwrap();
        }
    }
    let check = |t: &mut Tree<MemDevice>, lo: Key, hi: Key, limit: usize| {
        let got = t.range(lo, hi, limit).unwrap();
        let want: Vec<(Key, Vec<u8>)> = if lo <= hi {
            m.range(lo..=hi)
                .take(limit)
                .map(|(k, (v, _))| (*k, v.clone()))
                .collect()
        } else {
            Vec::new()
        };
        assert!(got == want, "{lo:?}..={hi:?} gräns {limit}");
    };
    for _ in 0..300 {
        let obj = rng.below(21);
        let kind = rng.below(3) as u8;
        let a = key(obj, kind, rng.below(520));
        let b = key(obj + rng.below(2), kind, rng.below(520));
        let limit = [1usize, 3, 50, usize::MAX][rng.below(4) as usize];
        check(&mut t, a, b, limit);
    }
    // Hela objekt (alla sorter), som filsystemet kommer att läsa dem.
    for obj in 0..21 {
        check(
            &mut t,
            key(obj, 0, 0),
            key(obj, u8::MAX, u64::MAX),
            usize::MAX,
        );
    }
    check(&mut t, Key::MAX, Key::MIN, usize::MAX);
}

// ---------------------------------------------------------------- skador

/// Bygger ett träd med datavärden, bekräftar och returnerar enheten, modellen och pekarna till
/// datablocken (lästa ur lövet).
fn data_tree() -> (MemDevice, Model) {
    let mut t = Tree::create(MemDevice::new(1024), POOL, DEV, false).unwrap();
    let mut m = Model::new();
    for k in 0..4u64 {
        put(&mut t, &mut m, key(k, 0, 0), bytes(k, 6000), true);
        put(&mut t, &mut m, key(k, 1, 0), bytes(k + 50, 30), false);
    }
    t.commit().unwrap();
    (t.into_device(), m)
}

/// Rotlövets datapekare, lästa direkt ur avbilden (format i TFS_FORMAT.md "Trädnod").
fn data_ptrs(img: &[u8], root: &BlockPtr) -> Vec<(usize, BlockPtr)> {
    assert_eq!(root.level, 0, "testet kräver att roten är ett löv");
    let b = &img[root.addr0.block as usize * BLOCK_SIZE..][..BLOCK_SIZE];
    let n = u16::from_le_bytes([b[10], b[11]]) as usize;
    let mut off = 16;
    let mut out = Vec::new();
    for _ in 0..n {
        let h = off + KEY_SIZE;
        let len = u16::from_le_bytes([b[h + 1], b[h + 2]]) as usize;
        if b[h] == 1 {
            let p = BlockPtr::decode(b[h + 3..h + 3 + len].try_into().unwrap())
                .unwrap()
                .unwrap();
            out.push((h + 3, p));
        }
        off = h + 3 + len;
    }
    out
}

fn root_of(img: &[u8]) -> (BlockPtr, Geometry, u64) {
    let (p, _) = Pool::open(MemDevice::from_image(img.to_vec()).unwrap()).unwrap();
    (p.root().unwrap(), p.label().geometry, p.txg())
}

/// Ett trasigt datablock märks inte vid monteringen (data läses inte där), men läsningen ger
/// fel och skrubbningen räknar det som oläsbart. Övriga värden går att läsa.
#[test]
fn corrupt_data_block_is_detected_on_read_and_scrub() {
    let (dev, m) = data_tree();
    let mut img = dev.into_image();
    let (root, _, _) = root_of(&img);
    let ptrs = data_ptrs(&img, &root);
    assert_eq!(ptrs.len(), 4);
    let victim = ptrs[1].1;
    img[victim.addr0.block as usize * BLOCK_SIZE + 4000] ^= 0x10;
    let (mut t, r) = Tree::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!(r.rewound, 0, "monteringen läser inte data");
    assert_eq!(
        t.get(key(1, 0, 0)),
        Err(TreeError::Corrupt {
            block: victim.addr0.block
        })
    );
    for (k, (v, _)) in &m {
        if *k != key(1, 0, 0) {
            assert_eq!(t.get(*k).unwrap().as_ref(), Some(v));
        }
    }
    let s = t.scrub().unwrap();
    assert_eq!((s.data, s.unreadable, s.repaired), (4, 1, 0), "{s:?}");
}

/// Ett löv med giltig checksumma men en datapekare in i överblocksringen (manipulerad disk) är en
/// trasig nod: monteringen går tillbaka till förra transaktionen, och ringen rörs inte.
#[test]
fn data_pointer_outside_data_region_makes_leaf_corrupt() {
    let (dev, _) = data_tree();
    let mut t = Tree::open(dev, false).unwrap().0;
    let mut m = Model::new();
    for (k, v) in t.scan().unwrap() {
        m.insert(k, (v, false));
    }
    t.insert(key(9, 0, 0), b"ny").unwrap();
    t.commit().unwrap();
    let mut img = t.into_device().into_image();
    let (root, g, txg) = root_of(&img);
    let (at, mut p) = data_ptrs(&img, &root)[0];
    p.addr0.block = g.ring_a.start;
    let mut leaf = img[root.addr0.block as usize * BLOCK_SIZE..][..BLOCK_SIZE].to_vec();
    leaf[at..at + BLKPTR_SIZE].copy_from_slice(&BlockPtr::encode(Some(&p)));
    let mut forged = root;
    forged.cksum = sha384_trunc128(&leaf);
    for a in [root.addr0.block, root.addr1.block] {
        img[a as usize * BLOCK_SIZE..][..BLOCK_SIZE].copy_from_slice(&leaf);
    }
    let ub = Uberblock {
        pool_uuid: POOL,
        txg,
        features: Features::default(),
        root: Some(forged),
        mac_alg: MacAlg::None,
    };
    let b = ub.encode().unwrap();
    let slot = Uberblock::slot_for(txg) as usize;
    for ring in [g.ring_a.start, g.ring_b.start] {
        img[(ring as usize + slot) * BLOCK_SIZE..][..BLOCK_SIZE].copy_from_slice(&b);
    }
    let ring_before = img[g.ring_a.start as usize * BLOCK_SIZE..][..BLOCK_SIZE].to_vec();
    let dev = CountingDevice::new(MemDevice::from_image(img).unwrap());
    let (mut t, r) = Tree::open(dev, false).unwrap();
    assert_eq!((r.rewound, t.pool().txg()), (1, txg - 1));
    assert_eq!(t.pool().device_ref().stats().writes, 0);
    assert_same(&mut t, &m);
    let img = t.into_device().into_inner().into_image();
    assert_eq!(
        &img[g.ring_a.start as usize * BLOCK_SIZE..][..BLOCK_SIZE],
        &ring_before[..]
    );
}

// ---------------------------------------------------------------- modell och avbrott

#[derive(Debug, Clone)]
enum Op {
    Put {
        obj: u64,
        off: u64,
        len: usize,
        data: bool,
    },
    Remove {
        obj: u64,
        off: u64,
    },
    Range {
        obj: u64,
    },
    Commit,
    Reopen,
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        6 => (0..6u64, 0..40u64, 1..20_000usize, any::<bool>()).prop_map(|(obj, off, len, data)| {
            Op::Put { obj, off, len: if data { len } else { len % (MAX_VALUE + 1) }, data }
        }),
        2 => (0..6u64, 0..40u64).prop_map(|(obj, off)| Op::Remove { obj, off }),
        1 => (0..6u64).prop_map(|obj| Op::Range { obj }),
        1 => Just(Op::Commit),
        1 => Just(Op::Reopen),
    ];
    prop::collection::vec(op, 1..120)
}

proptest! {
    /// Blandade värden (i lövet och i datablock) mot en modell, med bekräftelser och
    /// ommonteringar. Efter varje ommontering ska allokatorn räkna samma block som använda.
    #[test]
    fn data_matches_model(ops in arb_ops(), trim in any::<bool>()) {
        let mut t = Tree::create(MemDevice::new(8192), POOL, DEV, trim).unwrap();
        let mut m = Model::new();
        let mut committed = Model::new();
        for (i, op) in ops.into_iter().enumerate() {
            match op {
                Op::Put { obj, off, len, data } => {
                    let v = bytes(i as u64, len);
                    if !data && v.is_empty() {
                        t.insert(key(obj, 0, off), &v).unwrap();
                        m.insert(key(obj, 0, off), (v, false));
                    } else {
                        put(&mut t, &mut m, key(obj, 0, off), v, data);
                    }
                }
                Op::Remove { obj, off } => {
                    let old = t.remove(key(obj, 0, off)).unwrap();
                    prop_assert_eq!(old.is_some(), m.remove(&key(obj, 0, off)).is_some());
                }
                Op::Range { obj } => {
                    let got = t.range(key(obj, 0, 0), key(obj, 0, u64::MAX), usize::MAX).unwrap();
                    let want: Vec<_> = m
                        .range(key(obj, 0, 0)..=key(obj, 0, u64::MAX))
                        .map(|(k, (v, _))| (*k, v.clone()))
                        .collect();
                    prop_assert!(got == want);
                }
                Op::Commit => {
                    t.commit().unwrap();
                    committed = m.clone();
                }
                Op::Reopen => {
                    let live = t.space().free_blocks() + t.space().pending_blocks();
                    let uncommitted = m != committed;
                    let (t2, _) = Tree::open(t.into_device(), trim).unwrap();
                    t = t2;
                    m = committed.clone();
                    if !uncommitted {
                        prop_assert_eq!(
                            t.space().free_blocks() + t.space().pending_blocks(),
                            live
                        );
                    }
                }
            }
        }
        assert_same(&mut t, &m);
        t.commit().unwrap();
        let (mut t, _) = Tree::open(t.into_device(), trim).unwrap();
        assert_same(&mut t, &m);
    }
}

/// Arbetslast med datavärden för avbrottstestet. Returnerar modellen efter varje transaktion.
fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Model>, u64, bool) {
    let mut snaps = BTreeMap::new();
    let mut t = match Tree::create(&mut *dev, POOL, DEV, true) {
        Ok(t) => t,
        Err(_) => return (snaps, 0, false),
    };
    let mut m = Model::new();
    snaps.insert(1, m.clone());
    let mut acked = 1;
    let mut rng = SimRng::new(17);
    'outer: for round in 2..40u64 {
        for _ in 0..5 {
            let k = key(rng.below(8), 0, rng.below(4));
            let r = if rng.below(4) == 0 {
                m.remove(&k);
                t.remove(k).map(|_| ())
            } else {
                let v = bytes(round * 100 + rng.below(100), 1 + rng.below(12_000) as usize);
                m.insert(k, (v.clone(), true));
                t.insert_data(k, &v).map(|_| ())
            };
            if r.is_err() {
                break 'outer;
            }
        }
        snaps.insert(round, m.clone());
        match t.commit() {
            Ok(txg) => acked = txg,
            Err(_) => break,
        }
    }
    (snaps, acked, true)
}

/// Strömavbrott vid varje anrop med datavärden och TRIM: efter montering finns exakt den
/// bekräftade eller den pågående transaktionens innehåll, all data går att läsa (checksummorna
/// stämmer), och nya skrivningar skriver aldrig över data som fortfarande används.
#[test]
fn power_cut_at_every_point_with_data() {
    let mut full = CrashDevice::new(1024);
    let (_, acked, _) = crash_workload(&mut full);
    assert_eq!(acked, 39);
    let total = full.ops();
    for cut in 1..=total {
        let mut dev = CrashDevice::new(1024);
        dev.cut_power_after(cut);
        let (snaps, acked, created) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 13 + 5);
        for torn in [false, true] {
            let img = dev.crash_image(&mut rng, torn);
            match Tree::open(img, true) {
                Ok((mut t, _)) => {
                    let txg = t.pool().txg();
                    assert!(
                        txg == acked || txg == acked + 1,
                        "avbrott vid {cut}: txg {txg}, bekräftad {acked}"
                    );
                    let want = snaps.get(&txg).cloned().unwrap_or_default();
                    assert_same(&mut t, &want);
                    // Skriv nytt och kontrollera att det gamla finns kvar.
                    for i in 0..4u64 {
                        t.insert_data(key(100, 0, i), &bytes(i, 9000)).unwrap();
                    }
                    t.commit().unwrap();
                    let (mut t2, _) = Tree::open(t.into_device(), true).unwrap();
                    let mut want = want;
                    for i in 0..4u64 {
                        want.insert(key(100, 0, i), (bytes(i, 9000), true));
                    }
                    assert_same(&mut t2, &want);
                }
                Err(e) => assert!(
                    !created,
                    "avbrott vid {cut}: bekräftad pool gick inte att montera: {e}"
                ),
            }
        }
    }
}

// ---------------------------------------------------------------- skrivförstärkning

/// Skrivförstärkning för stora datavärden (som fildata i block om 128 KiB): i stort sett bara
/// datat självt, plus löv i två kopior och överblock. Budgeten är en snubbeltråd, se TESTING.md.
#[test]
fn write_amplification_for_data() {
    let dev = CountingDevice::new(MemDevice::new(65_536));
    let mut t = Tree::create(dev, POOL, DEV, true).unwrap();
    t.commit().unwrap();
    let mut results = Vec::new();
    for per_txg in [1u64, 8, 64] {
        t.pool().device_mut().unwrap().reset_stats();
        let mut user = 0u64;
        for txg in 0..(256 / per_txg) {
            for i in 0..per_txg {
                // Samma 64 "filblock" skrivs om, som en fil på 8 MiB som ändras.
                let off = (txg * per_txg + i) % 64;
                let v = bytes(txg * 1000 + i, MAX_DATA);
                user += v.len() as u64;
                t.insert_data(key(1, 0, off), &v).unwrap();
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
            "skrivförstärkning, data: {per_txg:>2} block à 128 KiB/txg → {:.3}x",
            wa as f64 / 1000.0
        );
        results.push(wa);
    }
    for (wa, max) in results.iter().zip(DATA_BUDGET) {
        assert!(*wa <= max, "{wa} > budget {max}");
    }
}

/// Budget i tusendelar för 1, 8 och 64 block per transaktion (uppmätt december 2026, avrundat
/// uppåt).
const DATA_BUDGET: [u64; 3] = [1_190, 1_030, 1_010];
