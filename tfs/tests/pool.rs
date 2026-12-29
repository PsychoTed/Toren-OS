// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tester för poolen: skapa, montera, bekräfta, och framför allt strömavbrott.
//!
//! Huvudtestet kör en arbetslast (skapa poolen och 40 transaktioner, så att ringen slår runt),
//! klipper strömmen vid **varje** möjligt anrop, och monterar sedan avbilder där oflushade
//! skrivningar fått komma i valfri ordning och bli halvskrivna. Kravet: monteringen lyckas och
//! ger exakt den senast bekräftade transaktionen eller den som pågick, och roten pekar på data
//! som stämmer med sin checksumma.

use tfs::dev::sim::{CrashDevice, FaultDevice, SimRng};
use tfs::dev::*;
use tfs::format::*;
use tfs::pool::*;

const POOL: Uuid = [0x5A; 16];
const DEV: Uuid = [0xA5; 16];
const BLOCKS: u64 = 256;

fn data_block(txg: u64) -> Vec<u8> {
    txg.to_le_bytes()
        .iter()
        .copied()
        .cycle()
        .take(BLOCK_SIZE)
        .collect()
}

/// Skriver transaktionens datablock på en egen plats (ingen återanvändning: allokering kommer i
/// ett senare steg) och returnerar pekaren.
fn write_data<D: BlockDevice>(pool: &mut Pool<D>, txg: u64) -> Result<BlockPtr, PoolError> {
    let start = pool.label().geometry.data.start;
    let data = data_block(txg);
    pool.device_mut()?.write(start + txg, &data)?;
    Ok(BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: start + txg,
        },
        addr1: BlockAddr::default(),
        lsize: BLOCK_SIZE as u32,
        psize: BLOCK_SIZE as u32,
        birth_txg: txg,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::Sha384Trunc128,
        obj_type: ObjectType::Data,
        level: 0,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: sha384_trunc128(&data),
        tag: [0; 16],
    })
}

/// Kontrollerar att roten pekar på ett block som stämmer med sin checksumma och sin txg.
fn verify_root<D: BlockDevice>(pool: &mut Pool<D>) {
    let txg = pool.txg();
    let Some(root) = pool.root() else {
        assert_eq!(txg, 1, "bara txg 1 har tom rot");
        return;
    };
    assert_eq!(root.birth_txg, txg);
    let mut buf = vec![0; BLOCK_SIZE];
    pool.read(root.addr0.block, &mut buf).unwrap();
    assert_eq!(
        sha384_trunc128(&buf),
        root.cksum,
        "roten pekar på skadad data (txg {txg})"
    );
    assert_eq!(buf, data_block(txg));
}

/// Resultatet av en arbetslast som kanske avbröts.
struct Outcome {
    created: bool,
    /// Senaste transaktion vars `commit` returnerade `Ok`.
    acked: u64,
}

const COMMITS: u64 = 40;

/// Kör arbetslasten på `dev` tills den är klar eller strömmen går. Enheten lånas ut, så att
/// den finns kvar efter ett fel.
fn workload_on(mut dev: CrashDevice) -> (Outcome, CrashDevice) {
    let outcome = match Pool::create(&mut dev, POOL, DEV) {
        Err(_) => Outcome {
            created: false,
            acked: 0,
        },
        Ok(mut pool) => {
            let mut acked = pool.txg();
            for _ in 0..COMMITS {
                let txg = pool.txg() + 1;
                match write_data(&mut pool, txg).and_then(|ptr| pool.commit(Some(ptr))) {
                    Ok(t) => acked = t,
                    Err(_) => break,
                }
            }
            Outcome {
                created: true,
                acked,
            }
        }
    };
    (outcome, dev)
}

fn total_ops() -> u64 {
    let (o, d) = workload_on(CrashDevice::new(BLOCKS));
    assert!(o.created && o.acked == COMMITS + 1);
    d.ops()
}

#[test]
fn create_open_commit() {
    let mut pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    assert_eq!(pool.txg(), 1);
    assert_eq!(pool.root(), None);
    for txg in 2..=40 {
        let ptr = write_data(&mut pool, txg).unwrap();
        assert_eq!(pool.commit(Some(ptr)), Ok(txg));
    }
    let (mut pool, report) = Pool::open(pool.into_device()).unwrap();
    assert_eq!(report, OpenReport::default());
    assert_eq!(pool.txg(), 40);
    verify_root(&mut pool);
    assert_eq!(pool.label().pool_uuid, POOL);
}

#[test]
fn commit_costs_two_blocks_and_two_flushes() {
    let pool = Pool::create(CountingDevice::new(MemDevice::new(BLOCKS)), POOL, DEV).unwrap();
    let (mut pool, _) = Pool::open(pool.into_device()).unwrap();
    pool.device_mut().unwrap().reset_stats();
    pool.commit(None).unwrap();
    let s = pool.device_ref().stats();
    assert_eq!((s.writes, s.blocks_written, s.flushes), (2, 2, 2));
}

/// Huvudtestet: strömavbrott vid varje anrop, med valfri ordning och rivna block.
#[test]
fn power_cut_at_every_point() {
    let total = total_ops();
    let mut checked = 0;
    for cut in 1..=total {
        let mut dev = CrashDevice::new(BLOCKS);
        dev.cut_power_after(cut);
        let (outcome, dev) = workload_on(dev);
        let mut rng = SimRng::new(cut);
        for (i, torn) in [false, false, true, true, true].into_iter().enumerate() {
            let img = dev.crash_image(&mut rng, torn);
            match Pool::open(img) {
                Ok((mut pool, _)) => {
                    let txg = pool.txg();
                    if outcome.created {
                        assert!(
                            txg == outcome.acked || txg == outcome.acked + 1,
                            "avbrott vid {cut} (bild {i}): txg {txg}, bekräftad {}",
                            outcome.acked
                        );
                    } else {
                        assert_eq!(txg, 1, "pool som aldrig bekräftats får bara ha txg 1");
                    }
                    verify_root(&mut pool);
                    // Poolen ska gå att fortsätta skriva i efter avbrottet.
                    let next = txg + 1;
                    let ptr = write_data(&mut pool, next).unwrap();
                    assert_eq!(pool.commit(Some(ptr)), Ok(next));
                    let (mut again, _) = Pool::open(pool.into_device()).unwrap();
                    assert_eq!(again.txg(), next);
                    verify_root(&mut again);
                }
                Err(e) => assert!(
                    !outcome.created,
                    "avbrott vid {cut} (bild {i}): bekräftad pool gick inte att montera: {e}"
                ),
            }
            checked += 1;
        }
    }
    assert!(checked > 500, "för få fall: {checked}");
}

/// Avbrott under återhämtningen efter ett avbrott.
#[test]
fn power_cut_during_recovery() {
    let total = total_ops();
    let mut rng = SimRng::new(42);
    for cut in (5..total).step_by(7) {
        let mut dev = CrashDevice::new(BLOCKS);
        dev.cut_power_after(cut);
        let (outcome, dev) = workload_on(dev);
        if !outcome.created {
            continue;
        }
        let img = dev.crash_image(&mut rng, true);
        let first = Pool::open(img.clone()).unwrap().0.txg();
        for cut2 in 1..=4 {
            let mut dev2 = CrashDevice::from_image(img.clone());
            dev2.cut_power_after(cut2);
            let (mut pool, _) = Pool::open(dev2).unwrap();
            let next = first + 1;
            let _ = write_data(&mut pool, next).and_then(|p| pool.commit(Some(p)));
            let img2 = pool.into_device().crash_image(&mut rng, true);
            let (mut pool2, _) = Pool::open(img2).unwrap();
            assert!(pool2.txg() == first || pool2.txg() == next);
            verify_root(&mut pool2);
        }
    }
}

#[test]
fn survives_lost_ring_and_label() {
    let mut pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    for txg in 2..=5 {
        let p = write_data(&mut pool, txg).unwrap();
        pool.commit(Some(p)).unwrap();
    }
    let g = pool.label().geometry;
    let mut dev = FaultDevice::new(pool.into_device());
    for b in g.ring_a.start..g.ring_a.end() {
        dev.fail_reads(b);
    }
    dev.fail_reads(0); // etikett A
    let (mut pool, report) = Pool::open(dev).unwrap();
    assert_eq!(pool.txg(), 5);
    assert_eq!(report.bad_labels, 1);
    assert_eq!(report.bad_slots, RING_SLOTS);
    assert!(report.single_copy);
    verify_root(&mut pool);

    // Tyst korruption i ring B:s kopia av txg 5: kopian i A används.
    let mut dev = pool.into_device();
    dev.clear();
    dev.flip_on_read(g.ring_b.start + 5, 40, 0x01);
    let (pool, report) = Pool::open(dev).unwrap();
    assert_eq!(pool.txg(), 5);
    assert_eq!(report.bad_slots, 1);
    assert!(report.single_copy);

    // Båda etiketterna borta: ingen pool.
    let mut dev = pool.into_device();
    dev.clear();
    dev.fail_reads(0);
    dev.flip_on_read(BLOCKS - 1, 100, 0x80);
    assert!(matches!(Pool::open(dev), Err(PoolError::NoLabel { .. })));
}

#[test]
fn ignores_foreign_uberblocks() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = pool.into_device();
    let foreign = Uberblock {
        pool_uuid: [9; 16],
        txg: 1000,
        features: Features::default(),
        root: None,
        mac_alg: MacAlg::None,
    };
    dev.write(
        g.ring_a.start + Uberblock::slot_for(1000) as u64,
        &foreign.encode().unwrap(),
    )
    .unwrap();
    let (pool, report) = Pool::open(dev).unwrap();
    assert_eq!(pool.txg(), 1);
    assert_eq!(report.foreign_slots, 1);
}

#[test]
fn write_error_fails_pool_until_reopen() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = FaultDevice::new(pool.into_device());
    dev.fail_writes(g.ring_b.start + 2);
    let (mut pool, _) = Pool::open(dev).unwrap();
    assert_eq!(
        pool.commit(None),
        Err(PoolError::Io(IoError::Medium {
            block: g.ring_b.start + 2
        }))
    );
    assert_eq!(pool.commit(None), Err(PoolError::Failed));
    let mut dev = pool.into_device();
    dev.clear();
    // Kopian i ring A hann skrivas: txg 2 finns, i en kopia.
    let (mut pool, report) = Pool::open(dev).unwrap();
    assert_eq!(pool.txg(), 2);
    assert!(report.single_copy);
    assert_eq!(pool.commit(None), Ok(3));
}

#[test]
fn unknown_ro_compat_is_read_only() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = pool.into_device();
    let ub = Uberblock {
        pool_uuid: POOL,
        txg: 2,
        features: Features {
            ro_compat: 1 << 40,
            ..Features::default()
        },
        root: None,
        mac_alg: MacAlg::None,
    };
    dev.write(g.ring_a.start + 2, &ub.encode().unwrap())
        .unwrap();
    let (mut pool, _) = Pool::open(dev).unwrap();
    assert_eq!(pool.mode(), MountMode::ReadOnly);
    assert_eq!(pool.commit(None), Err(PoolError::ReadOnly));
}

#[test]
fn wrong_device_size_and_empty_device() {
    assert!(matches!(
        Pool::open(MemDevice::new(BLOCKS)),
        Err(PoolError::NoLabel { .. })
    ));
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let mut img = pool.into_device().into_image();
    img.extend(vec![0; 8 * BLOCK_SIZE]);
    assert_eq!(
        Pool::open(MemDevice::from_image(img).unwrap()).err(),
        Some(PoolError::DeviceSizeMismatch {
            label: BLOCKS,
            device: BLOCKS + 8
        })
    );
    assert!(matches!(
        Pool::create(MemDevice::new(10), POOL, DEV),
        Err(PoolError::Format(FormatError::DeviceTooSmall { .. }))
    ));
}

/// `create` över en gammal pool med samma UUID (värsta fallet: UUID-kontrollen hjälper inte).
/// Ett avbrott under `create` får aldrig ge en pool som visar den gamla poolens överblock.
#[test]
fn power_cut_during_create_over_old_pool() {
    let (o, old) = workload_on(CrashDevice::new(BLOCKS));
    assert_eq!(o.acked, COMMITS + 1);
    let old_image = old.durable_image();
    let mut rng = SimRng::new(5);
    for cut in 1..=10 {
        let mut dev = CrashDevice::from_image(old_image.clone());
        dev.cut_power_after(cut);
        let created = Pool::create(&mut dev, POOL, DEV).is_ok();
        for torn in [false, true, true] {
            match Pool::open(dev.crash_image(&mut rng, torn)) {
                // Etiketterna är desamma som förut, så den gamla poolen får finnas kvar orörd
                // om inget av create nådde disken, men aldrig en blandning: antingen nya poolens
                // txg 1, eller den gamla poolen helt (txg 41 med giltig rot).
                Ok((mut pool, _)) => {
                    assert!(
                        pool.txg() == 1 || (!created && pool.txg() == COMMITS + 1),
                        "avbrott vid {cut}: txg {}",
                        pool.txg()
                    );
                    verify_root(&mut pool);
                }
                Err(e) => assert!(!created, "avbrott vid {cut}: {e}"),
            }
        }
    }
}

/// DFS-003: `create` över en gammal pool där en flerblocksskrivning (nollning av en ring) eller
/// en etikettskrivning delvis landar och sedan ger `IoError::Medium`. För varje block i
/// etiketter och ringar: `create` ska misslyckas, och varken den flushade avbilden eller någon
/// avbild efter avbrott får visa en blandning. Den gamla poolen får bara finnas kvar, och då hel,
/// om felet kom innan etiketterna nollats och flushats. Fröet skrivs ut vid fel.
#[test]
fn partial_write_failure_during_create_over_old_pool() {
    let (o, old) = workload_on(CrashDevice::new(BLOCKS));
    assert_eq!(o.acked, COMMITS + 1);
    let old_image = old.durable_image();
    let g = Pool::open(old_image.clone()).unwrap().0.label().geometry;
    let targets = [g.label_a.start, g.label_b.start]
        .into_iter()
        .chain(g.ring_a.start..g.ring_a.start + RING_SLOTS as u64)
        .chain(g.ring_b.start..g.ring_b.start + RING_SLOTS as u64);
    for (i, bad) in targets.enumerate() {
        let seed = 0xDF5_0003 + i as u64;
        let mut rng = SimRng::new(seed);
        let mut dev = FaultDevice::new(CrashDevice::from_image(old_image.clone()));
        dev.fail_writes_partial(bad);
        let r = Pool::create(&mut dev, POOL, DEV);
        assert!(
            matches!(r, Err(PoolError::Io(IoError::Medium { block })) if block == bad),
            "seed={seed} block {bad}: create gav {:?}",
            r.as_ref().err()
        );
        let crash = dev.into_inner();
        let images = [crash.durable_image()]
            .into_iter()
            .chain((0..4).map(|k| crash.crash_image(&mut rng, k % 2 == 1)));
        for img in images {
            match Pool::open(img) {
                // Felet kom innan något av create var flushat: den gamla poolen får finnas kvar,
                // men bara hel (senaste txg och giltig rot), aldrig en blandning.
                Ok((mut pool, _)) => {
                    assert_eq!(pool.txg(), COMMITS + 1, "seed={seed} block {bad}");
                    assert!(
                        bad == g.label_a.start || bad == g.label_b.start,
                        "seed={seed} block {bad}: gamla poolen efter nollade etiketter"
                    );
                    verify_root(&mut pool);
                }
                Err(PoolError::NoLabel { .. }) | Err(PoolError::NoUberblock) => {}
                Err(e) => panic!("seed={seed} block {bad}: oväntat fel {e}"),
            }
        }
    }
}

// ---------------------------------------------------------------- DFS-004 och DFS-005

/// Skriver ett överblock till båda ringarna (eller bara den ena).
fn put_ub(dev: &mut impl BlockDevice, g: &Geometry, ub: &Uberblock, rings: (bool, bool)) {
    let slot = Uberblock::slot_for(ub.txg) as u64;
    let b = ub.encode().unwrap();
    if rings.0 {
        dev.write(g.ring_a.start + slot, &b).unwrap();
    }
    if rings.1 {
        dev.write(g.ring_b.start + slot, &b).unwrap();
    }
}

fn ub(txg: u64, ro_compat: u64, incompat: u64, compat: u64) -> Uberblock {
    Uberblock {
        pool_uuid: POOL,
        txg,
        features: Features {
            compat,
            ro_compat,
            incompat,
        },
        root: None,
        mac_alg: MacAlg::None,
    }
}

const UNKNOWN_RO: u64 = 1 << 40;
const UNKNOWN_INCOMPAT: u64 = 1 << 41;

/// Pool med txg 1 (från create) och de givna överblocken i båda ringarna.
fn pool_with(ubs: &[Uberblock]) -> MemDevice {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = pool.into_device();
    for u in ubs {
        put_ub(&mut dev, &g, u, (true, true));
    }
    dev
}

/// DFS-004: återgång till ett överblock med okänd ro_compat gör poolen skrivskyddad.
#[test]
fn rewind_to_read_only_txg_is_read_only() {
    let dev = pool_with(&[ub(2, UNKNOWN_RO, 0, 0), ub(3, 0, 0, 0)]);
    let (mut pool, _) = Pool::open(dev).unwrap();
    assert_eq!(pool.mode(), MountMode::ReadWrite);
    pool.rewind(2).unwrap();
    assert_eq!(pool.txg(), 2);
    assert_eq!(pool.mode(), MountMode::ReadOnly);
    assert_eq!(pool.check_writable(), Err(PoolError::ReadOnly));
    assert_eq!(pool.commit(None), Err(PoolError::ReadOnly));
    assert!(pool.device_mut().is_err());
}

/// DFS-004: är det nyaste överblocket skrivskyddat (nyare kod har skrivit poolen) blir poolen
/// inte skrivbar av att gå tillbaka till ett äldre, skrivbart överblock.
#[test]
fn rewind_never_gains_write_access() {
    let dev = pool_with(&[ub(2, 0, 0, 0), ub(3, UNKNOWN_RO, 0, 0)]);
    let (mut pool, _) = Pool::open(dev).unwrap();
    assert_eq!(pool.mode(), MountMode::ReadOnly);
    pool.rewind(2).unwrap();
    assert_eq!(pool.mode(), MountMode::ReadOnly);
    assert_eq!(pool.commit(None), Err(PoolError::ReadOnly));
}

/// Ett överblock med okänd incompat-funktion (bara nyare kod kan skriva det). `encode` vägrar,
/// så bitarna sätts i den kodade formen och checksumman räknas om.
fn put_unsupported_ub(dev: &mut impl BlockDevice, g: &Geometry, txg: u64) {
    let mut b = ub(txg, 0, 0, 0).encode().unwrap();
    b[56..64].copy_from_slice(&UNKNOWN_INCOMPAT.to_le_bytes());
    // Newer code may also use what this code keeps empty (TFS-030).
    b[248] = 1;
    let sum = sha384(&b[..CHECKSUM_OFFSET]);
    b[CHECKSUM_OFFSET..].copy_from_slice(&sum);
    let slot = Uberblock::slot_for(txg) as u64;
    dev.write(g.ring_a.start + slot, &b).unwrap();
    dev.write(g.ring_b.start + slot, &b).unwrap();
}

/// DFS-004: är det nyaste överblocket skrivet med okända incompat-funktioner monteras poolen
/// inte alls. Tidigare räknades det som skadat, och monteringen valde ett äldre och kunde sedan
/// skriva över den nyare kodens transaktion med samma nummer.
#[test]
fn newest_unsupported_uberblock_refuses_mount() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = pool.into_device();
    put_ub(&mut dev, &g, &ub(2, 0, 0, 0), (true, true));
    put_unsupported_ub(&mut dev, &g, 3);
    assert!(matches!(
        Pool::open(dev),
        Err(PoolError::Format(FormatError::UnsupportedFeatures { .. }))
    ));
}

/// TFS-030: the newest superblock has a part of the map of free space at its end. It is the one
/// that is mounted, for writing; the next transactions have the feature bit and an empty end.
#[test]
fn a_map_of_free_space_in_the_superblock_is_ignored() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = pool.into_device();
    let u = ub(2, 0, 0, COMPAT_SPACE_MAP);
    let mut b = u.encode().unwrap();
    b[248..CHECKSUM_OFFSET].fill(0xEE);
    let sum = sha384(&b[..CHECKSUM_OFFSET]);
    b[CHECKSUM_OFFSET..].copy_from_slice(&sum);
    for ring in [g.ring_a, g.ring_b] {
        dev.write(ring.start + 2, &b).unwrap();
    }
    let (mut pool, report) = Pool::open(dev).unwrap();
    assert_eq!((pool.txg(), pool.mode()), (2, MountMode::ReadWrite));
    assert_eq!((report.bad_slots, report.single_copy), (0, false));
    assert_eq!(pool.commit(None), Ok(3));
    let mut dev = pool.into_device();
    for ring in [g.ring_a, g.ring_b] {
        dev.read(ring.start + 3, &mut b).unwrap();
        assert_eq!(b[40], COMPAT_SPACE_MAP as u8);
        assert!(b[248..CHECKSUM_OFFSET].iter().all(|&x| x == 0));
    }
    let (pool, report) = Pool::open(dev).unwrap();
    assert_eq!((pool.txg(), report.bad_slots), (3, 0));
}

/// DFS-004: ett äldre sådant överblock går inte att följa, så det går inte att veta vilka block
/// det använder: bara läsning, och det är aldrig ett mål för återgång.
#[test]
fn older_unsupported_uberblock_makes_pool_read_only() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let mut dev = pool.into_device();
    put_unsupported_ub(&mut dev, &g, 2);
    put_ub(&mut dev, &g, &ub(3, 0, 0, 0), (true, true));
    let (mut pool, report) = Pool::open(dev).unwrap();
    assert_eq!(pool.txg(), 3);
    assert_eq!(report.unsupported_txgs, 1);
    assert_eq!(pool.mode(), MountMode::ReadOnly);
    assert!(pool.ring().iter().all(|u| u.txg != 2));
    assert_eq!(pool.rewind(2), Err(PoolError::BadRewind));
    assert_eq!(pool.commit(None), Err(PoolError::ReadOnly));
}

/// DFS-005: två giltiga, olika överblock för samma txg. Ingetdera väljs, oavsett ordning, och
/// numret återanvänds inte.
#[test]
fn conflicting_uberblocks_are_never_chosen() {
    for swap in [false, true] {
        let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
        let g = pool.label().geometry;
        let mut dev = pool.into_device();
        put_ub(&mut dev, &g, &ub(2, 0, 0, 0), (true, true));
        let (x, y) = (ub(3, 0, 0, 0), ub(3, 0, 0, 1)); // skiljer sig bara i compat
        let (a, b) = if swap { (y, x) } else { (x, y) };
        put_ub(&mut dev, &g, &a, (true, false));
        put_ub(&mut dev, &g, &b, (false, true));
        let (mut pool, report) = Pool::open(dev).unwrap();
        assert_eq!(pool.txg(), 2, "swap={swap}");
        assert_eq!(report.conflicting_txgs, 1);
        assert!(pool.ring().iter().all(|u| u.txg != 3));
        assert_eq!(pool.next_txg(), 4);
        assert_eq!(pool.commit(None), Ok(4));
        let (pool, report) = Pool::open(pool.into_device()).unwrap();
        assert_eq!((pool.txg(), report.conflicting_txgs), (4, 1));
    }
}

/// DFS-005 hela vägen, utan handskrivna överblock: txg 3 går inte att läsa vid en montering
/// (tillfälligt läsfel i båda ringarna), så nästa bekräftelse får också nummer 3. Den skrivs
/// till ring A men skrivningen till ring B misslyckas. Efter ommontering finns två giltiga,
/// olika överblock för txg 3: det gamla bekräftade i ring B och det nya obekräftade i ring A.
/// Tidigare valdes det som lästes först (ring A). Nu väljs ingetdera.
#[test]
fn conflict_from_transient_read_error_and_failed_commit() {
    let pool = Pool::create(MemDevice::new(BLOCKS), POOL, DEV).unwrap();
    let g = pool.label().geometry;
    let (mut pool, _) = Pool::open(FaultDevice::new(pool.into_device())).unwrap();
    pool.commit(None).unwrap(); // 2
    pool.commit(None).unwrap(); // 3
    let mut dev = pool.into_device();
    dev.fail_reads(g.ring_a.start + 3);
    dev.fail_reads(g.ring_b.start + 3);
    dev.fail_writes(g.ring_b.start + 3);
    let (mut pool, _) = Pool::open(dev).unwrap();
    assert_eq!(pool.txg(), 2);
    let ptr = write_data(&mut pool, 3).unwrap();
    assert!(matches!(pool.commit(Some(ptr)), Err(PoolError::Io(_))));
    let mut dev = pool.into_device();
    dev.clear();
    let (pool, report) = Pool::open(dev).unwrap();
    assert_eq!(report.conflicting_txgs, 1);
    assert_eq!(pool.txg(), 2, "varken den gamla eller den nya txg 3");
    assert_eq!(pool.next_txg(), 4);
}
