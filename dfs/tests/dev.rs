// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tester för blockenheterna och simuleringarna (dfs/src/dev).
//!
//! Simulatorn är grunden för alla senare strömavbrottstester, så den testas mot en egen,
//! oberoende modell: om simulatorn vore för snäll (t.ex. alltid lämnade det flushade innehållet)
//! skulle DFS tester gå igenom utan att bevisa något. Därför kontrolleras också att varje
//! tillåten version och rivna block faktiskt *förekommer*.

use std::collections::BTreeMap;

use dfs::dev::sim::{CrashDevice, DiscardMode, FaultDevice, SECTOR_SIZE, SimRng};
use dfs::dev::*;
use dfs::format::BLOCK_SIZE;
use proptest::prelude::*;

/// Ett block där varje 4-byte-ord är `tag`, så att varje skrivning känns igen.
fn tagged(tag: u32) -> Vec<u8> {
    tag.to_le_bytes()
        .iter()
        .copied()
        .cycle()
        .take(BLOCK_SIZE)
        .collect()
}

fn read_block<D: BlockDevice>(d: &mut D, b: u64) -> Vec<u8> {
    let mut buf = vec![0; BLOCK_SIZE];
    d.read(b, &mut buf).unwrap();
    buf
}

// ---------------------------------------------------------------- gemensamt kontrakt

fn contract_checks<D: BlockDevice>(d: &mut D) {
    let n = d.block_count();
    let mut buf = vec![0; BLOCK_SIZE];
    assert_eq!(
        d.read(n, &mut buf),
        Err(IoError::OutOfRange { block: n, count: 1 })
    );
    assert_eq!(
        d.write(n - 1, &[0; 2 * BLOCK_SIZE]),
        Err(IoError::OutOfRange {
            block: n - 1,
            count: 2
        })
    );
    assert_eq!(
        d.write(u64::MAX, &buf),
        Err(IoError::OutOfRange {
            block: u64::MAX,
            count: 1
        })
    );
    assert_eq!(d.read(0, &mut []), Err(IoError::BadLength { len: 0 }));
    assert_eq!(d.write(0, &[0; 100]), Err(IoError::BadLength { len: 100 }));
    assert_eq!(
        d.discard(0, 0),
        Err(IoError::OutOfRange { block: 0, count: 0 })
    );
    assert_eq!(
        d.discard(n, 1),
        Err(IoError::OutOfRange { block: n, count: 1 })
    );

    let mut two = tagged(1);
    two.extend(tagged(2));
    d.write(3, &two).unwrap();
    assert_eq!(read_block(d, 3), tagged(1));
    assert_eq!(read_block(d, 4), tagged(2));
    let mut back = vec![0; 2 * BLOCK_SIZE];
    d.read(3, &mut back).unwrap();
    assert_eq!(back, two);
    d.flush().unwrap();
    d.discard(3, 1).unwrap();
    assert_eq!(read_block(d, 4), tagged(2));
}

#[test]
fn mem_contract() {
    let mut d = MemDevice::new(16);
    contract_checks(&mut d);
    assert_eq!(read_block(&mut d, 3), vec![0; BLOCK_SIZE]); // nollor efter discard
    assert!(MemDevice::from_image(vec![0; 100]).is_err());
}

#[test]
fn crash_contract() {
    contract_checks(&mut CrashDevice::new(16));
}

#[test]
fn counting_contract_and_stats() {
    let mut d = CountingDevice::new(MemDevice::new(16));
    contract_checks(&mut d);
    // Misslyckade anrop räknas inte.
    let s = d.stats();
    assert_eq!(
        (
            s.writes,
            s.blocks_written,
            s.flushes,
            s.discards,
            s.blocks_discarded
        ),
        (1, 2, 1, 1, 1)
    );
    assert_eq!(s.reads, 4);
    assert_eq!(s.blocks_read, 5);
    assert_eq!(s.bytes_written(), 2 * BLOCK_SIZE as u64);
    // Skrivförstärkning i tusendelar.
    assert_eq!(s.write_amplification_milli(BLOCK_SIZE as u64), Some(2000));
    assert_eq!(
        s.write_amplification_milli(2 * BLOCK_SIZE as u64),
        Some(1000)
    );
    assert_eq!(
        s.write_amplification_milli(3 * BLOCK_SIZE as u64),
        Some(666)
    );
    assert_eq!(s.write_amplification_milli(0), None);
    d.reset_stats();
    assert_eq!(d.stats(), IoStats::default());
}

// ---------------------------------------------------------------- strömavbrott

#[test]
fn crash_flushed_data_survives() {
    let mut d = CrashDevice::new(8);
    d.write(1, &tagged(10)).unwrap();
    d.write(2, &tagged(20)).unwrap();
    d.flush().unwrap();
    d.write(2, &tagged(21)).unwrap();
    d.write(3, &tagged(30)).unwrap();
    assert_eq!(d.pending_blocks(), 2);
    let mut rng = SimRng::new(1);
    let (mut seen2, mut seen3) = (BTreeMap::new(), BTreeMap::new());
    for _ in 0..200 {
        let img = d.crash_image(&mut rng, false);
        assert_eq!(img.block(1), &tagged(10)[..], "flushat block ändrat");
        *seen2.entry(img.block(2).to_vec()).or_insert(0) += 1;
        *seen3.entry(img.block(3).to_vec()).or_insert(0) += 1;
    }
    // Båda versionerna förekommer, och inget annat.
    assert_eq!(seen2.keys().cloned().collect::<Vec<_>>().len(), 2);
    assert!(seen2.contains_key(&tagged(20)) && seen2.contains_key(&tagged(21)));
    assert!(seen3.contains_key(&vec![0; BLOCK_SIZE]) && seen3.contains_key(&tagged(30)));
    assert_eq!(seen3.len(), 2);
}

#[test]
fn crash_power_cut_stops_everything() {
    let mut d = CrashDevice::new(8);
    d.cut_power_after(3);
    d.write(1, &tagged(1)).unwrap(); // op 1
    d.flush().unwrap(); // op 2
    assert_eq!(d.write(2, &tagged(2)), Err(IoError::PowerLost)); // op 3: klipper
    assert!(!d.is_powered());
    let mut buf = vec![0; BLOCK_SIZE];
    assert_eq!(d.read(1, &mut buf), Err(IoError::PowerLost));
    assert_eq!(d.flush(), Err(IoError::PowerLost));
    assert_eq!(d.discard(1, 1), Err(IoError::PowerLost));
    assert_eq!(d.ops(), 3);
    // Anropet som klippte kan ha nått disken: båda utfallen förekommer.
    let mut rng = SimRng::new(7);
    let outcomes: std::collections::BTreeSet<Vec<u8>> = (0..100)
        .map(|_| d.crash_image(&mut rng, false).block(2).to_vec())
        .collect();
    assert_eq!(outcomes.len(), 2);
    assert_eq!(d.durable_image().block(1), &tagged(1)[..]);
}

#[test]
fn crash_during_flush_keeps_cache_undecided() {
    let mut d = CrashDevice::new(8);
    d.write(5, &tagged(5)).unwrap();
    d.cut_power_after(2);
    assert_eq!(d.flush(), Err(IoError::PowerLost));
    assert_eq!(d.pending_blocks(), 1);
    assert_eq!(d.durable_image().block(5), &[0; BLOCK_SIZE][..]);
}

#[test]
fn crash_torn_writes_happen() {
    let mut d = CrashDevice::new(4);
    d.write(1, &tagged(0xAAAA_AAAA)).unwrap();
    d.flush().unwrap();
    d.write(1, &tagged(0xBBBB_BBBB)).unwrap();
    let mut rng = SimRng::new(3);
    let mut torn = 0;
    for _ in 0..400 {
        let img = d.crash_image(&mut rng, true);
        let blk = img.block(1);
        let sectors: std::collections::BTreeSet<u8> =
            blk.chunks(SECTOR_SIZE).map(|s| s[0]).collect();
        for s in blk.chunks(SECTOR_SIZE) {
            assert!(s.iter().all(|&x| x == s[0]), "sektor blandad inom sig");
        }
        if sectors.len() > 1 {
            torn += 1;
        }
    }
    assert!(torn > 20, "rivna block förekom bara {torn} gånger");
}

#[test]
fn crash_discard_and_recovery_image() {
    let mut d = CrashDevice::new(8);
    d.set_discard_mode(DiscardMode::Zeroes);
    d.write(2, &tagged(2)).unwrap();
    d.flush().unwrap();
    d.discard(2, 1).unwrap();
    let versions = d.possible_versions(2);
    assert_eq!(versions, vec![tagged(2), vec![0; BLOCK_SIZE]]);
    // Avbildens innehåll kan bli en ny CrashDevice (avbrott under återhämtning).
    let mut rng = SimRng::new(9);
    let img = d.crash_image(&mut rng, false);
    let mut again = CrashDevice::from_image(img.clone());
    assert_eq!(read_block(&mut again, 2), img.block(2));
}

#[test]
fn discard_default_is_harshest() {
    assert_eq!(CrashDevice::new(1).discard_mode(), DiscardMode::Any);
}

/// DFS-002: varje läge ger det innehåll det lovar, både för läsning direkt efter discard och i
/// avbilden efter ett avbrott, och samma frö ger samma innehåll.
#[test]
fn discard_modes() {
    let run = |mode, seed| {
        let mut d = CrashDevice::new(8);
        d.set_discard_mode(mode);
        d.set_discard_seed(seed);
        d.write(2, &tagged(2)).unwrap();
        d.flush().unwrap();
        d.discard(2, 1).unwrap();
        let now = read_block(&mut d, 2);
        assert_eq!(d.possible_versions(2), vec![tagged(2), now.clone()]);
        now
    };
    assert_eq!(run(DiscardMode::Zeroes, 1), vec![0; BLOCK_SIZE]);
    assert_eq!(run(DiscardMode::Keep, 1), tagged(2));
    let r = run(DiscardMode::Random, 1);
    assert!(
        r != vec![0; BLOCK_SIZE] && r != tagged(2),
        "skräp ska varken vara nollor eller gammalt"
    );
    assert_eq!(run(DiscardMode::Random, 1), r, "samma frö, samma skräp");
    assert_ne!(run(DiscardMode::Random, 2), r, "annat frö, annat skräp");
}

/// DFS-002: läget `Any` ger alla tre utfallen, och allt efter blockets egna versioner är skräp
/// som inte går att förväxla med verklig data. Fröet skrivs ut vid fel.
#[test]
fn discard_any_mixes_outcomes() {
    for seed in 0..4u64 {
        let mut d = CrashDevice::new(64);
        d.set_discard_seed(seed);
        for b in 0..64 {
            d.write(b, &tagged(b as u32 + 1)).unwrap();
        }
        d.discard(0, 64).unwrap();
        let (mut zero, mut keep, mut junk) = (0, 0, 0);
        for b in 0..64 {
            let got = read_block(&mut d, b);
            if got == vec![0; BLOCK_SIZE] {
                zero += 1;
            } else if got == tagged(b as u32 + 1) {
                keep += 1;
            } else {
                junk += 1;
            }
        }
        assert!(
            zero > 5 && keep > 5 && junk > 5,
            "seed={seed}: {zero}/{keep}/{junk}"
        );
    }
}

#[derive(Debug, Clone)]
enum Op {
    Write(u64),
    Flush,
    Discard(u64),
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        prop_oneof![
            6 => (0..12u64).prop_map(Op::Write),
            2 => Just(Op::Flush),
            1 => (0..12u64).prop_map(Op::Discard),
        ],
        1..60,
    )
}

proptest! {
    /// Slumpade arbetslaster och avbrott vid en slumpad punkt, jämfört med en oberoende modell:
    /// varje block i avbilden måste vara det senast flushade innehållet eller en skrivning (eller
    /// discard) efter senaste lyckade flush. Med rivna skrivningar gäller det sektor för sektor.
    #[test]
    fn crash_images_match_model(
        ops in arb_ops(),
        cut in 1..70u64,
        seed in any::<u64>(),
        mode in prop_oneof![
            Just(DiscardMode::Zeroes),
            Just(DiscardMode::Keep),
            Just(DiscardMode::Random),
            Just(DiscardMode::Any),
        ],
    ) {
        const N: u64 = 12;
        let mut d = CrashDevice::new(N);
        d.set_discard_mode(mode);
        d.set_discard_seed(seed);
        d.cut_power_after(cut);
        // Block vars innehåll modellen inte kan veta (discard i läge Random/Any som klippte
        // strömmen, så att innehållet inte gick att läsa). De hoppas över.
        let mut unknown = std::collections::BTreeSet::new();
        let zero = vec![0; BLOCK_SIZE];
        let mut durable: Vec<Vec<u8>> = vec![zero.clone(); N as usize];
        let mut latest = durable.clone();
        let mut since: BTreeMap<u64, Vec<Vec<u8>>> = BTreeMap::new();
        let mut tag = 1u32;
        for op in &ops {
            let r = match *op {
                Op::Write(b) => {
                    let data = tagged(tag);
                    tag += 1;
                    let r = d.write(b, &data);
                    // Även anropet som klipper strömmen kan ha nått disken.
                    since.entry(b).or_default().push(data.clone());
                    latest[b as usize] = data;
                    r
                }
                Op::Discard(b) => {
                    let before = latest[b as usize].clone();
                    let r = d.discard(b, 1);
                    let after = match (r, mode) {
                        (Ok(()), _) => Some(read_block(&mut d, b)),
                        (_, DiscardMode::Zeroes) => Some(zero.clone()),
                        (_, DiscardMode::Keep) => Some(before.clone()),
                        _ => None,
                    };
                    match after {
                        Some(a) => {
                            // Lägena Zeroes och Keep är exakta, oavsett vad simulatorn säger.
                            match mode {
                                DiscardMode::Zeroes => prop_assert_eq!(&a, &zero),
                                DiscardMode::Keep => prop_assert_eq!(&a, &before),
                                _ => {}
                            }
                            since.entry(b).or_default().push(a.clone());
                            latest[b as usize] = a;
                        }
                        None => {
                            unknown.insert(b);
                        }
                    }
                    r
                }
                Op::Flush => {
                    let r = d.flush();
                    if r.is_ok() {
                        durable = latest.clone();
                        since.clear();
                    }
                    r
                }
            };
            if r == Err(IoError::PowerLost) {
                break;
            }
        }
        let mut rng = SimRng::new(seed);
        for torn in [false, true] {
            for _ in 0..8 {
                let img = d.crash_image(&mut rng, torn);
                for b in (0..N).filter(|b| !unknown.contains(b)) {
                    let mut allowed = vec![durable[b as usize].clone()];
                    allowed.extend(since.get(&b).cloned().unwrap_or_default());
                    let got = img.block(b);
                    if torn {
                        for (s, sector) in got.chunks(SECTOR_SIZE).enumerate() {
                            let r = s * SECTOR_SIZE..(s + 1) * SECTOR_SIZE;
                            prop_assert!(allowed.iter().any(|v| v[r.clone()] == *sector),
                                "block {} sektor {} otillåten", b, s);
                        }
                    } else {
                        prop_assert!(allowed.iter().any(|v| v == got), "block {} otillåtet", b);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- felinjektion

#[test]
fn fault_read_and_write_errors() {
    let mut d = FaultDevice::new(MemDevice::new(8));
    d.write(1, &tagged(1)).unwrap();
    d.fail_reads(2);
    let mut buf = vec![0; 3 * BLOCK_SIZE];
    assert_eq!(d.read(1, &mut buf), Err(IoError::Medium { block: 2 }));
    assert_eq!(read_block(&mut d, 1), tagged(1));

    d.fail_writes(4);
    let mut data = tagged(3);
    data.extend(tagged(4));
    assert_eq!(d.write(3, &data), Err(IoError::Medium { block: 4 }));
    assert_eq!(
        d.inner().block(3),
        &[0; BLOCK_SIZE][..],
        "inget i anropet får skrivas"
    );

    d.clear();
    d.write(3, &data).unwrap();
    assert_eq!(read_block(&mut d, 4), tagged(4));
}

/// DFS-003: delvis skrivning. Blocken före det trasiga landar, det trasiga och resten gör det
/// inte, och felet pekar ut rätt block.
#[test]
fn fault_partial_write() {
    let mut d = FaultDevice::new(MemDevice::new(8));
    let data: Vec<u8> = (1..=4).flat_map(tagged).collect();
    d.fail_writes_partial(4);
    assert_eq!(d.write(2, &data), Err(IoError::Medium { block: 4 }));
    assert_eq!(d.inner().block(2), &tagged(1)[..]);
    assert_eq!(d.inner().block(3), &tagged(2)[..]);
    assert_eq!(d.inner().block(4), &[0; BLOCK_SIZE][..]);
    assert_eq!(d.inner().block(5), &[0; BLOCK_SIZE][..]);
    // Felet först i anropet: inget landar.
    assert_eq!(
        d.write(4, &data[..BLOCK_SIZE]),
        Err(IoError::Medium { block: 4 })
    );
    assert_eq!(d.inner().block(4), &[0; BLOCK_SIZE][..]);
    // Det lägsta trasiga blocket avgör, även när ett odelbart fel finns längre fram.
    let mut m = FaultDevice::new(MemDevice::new(8));
    m.fail_writes_partial(3);
    m.fail_writes(5);
    assert_eq!(m.write(2, &data), Err(IoError::Medium { block: 3 }));
    assert_eq!(m.inner().block(2), &tagged(1)[..]);
    assert_eq!(m.inner().block(3), &[0; BLOCK_SIZE][..]);
}

/// DFS-003 över en cachad enhet: det som landade före felet är oflushat och kan försvinna eller
/// finnas kvar efter ett avbrott, precis som vanliga skrivningar.
#[test]
fn fault_partial_write_on_crash_device() {
    let mut d = FaultDevice::new(CrashDevice::new(8));
    let data: Vec<u8> = (1..=3).flat_map(tagged).collect();
    d.fail_writes_partial(3);
    assert_eq!(d.write(1, &data), Err(IoError::Medium { block: 3 }));
    assert_eq!(d.inner().pending_blocks(), 2);
    assert_eq!(d.inner().possible_versions(3), vec![vec![0; BLOCK_SIZE]]);
}

#[test]
fn fault_silent_bit_flip() {
    let mut d = FaultDevice::new(MemDevice::new(8));
    let mut data = tagged(7);
    data.extend(tagged(8));
    d.write(2, &data).unwrap();
    d.flip_on_read(3, 100, 0x04);
    let mut buf = vec![0; 2 * BLOCK_SIZE];
    d.read(2, &mut buf).unwrap();
    assert_eq!(&buf[..BLOCK_SIZE], &tagged(7)[..]);
    let mut expect = tagged(8);
    expect[100] ^= 0x04;
    assert_eq!(&buf[BLOCK_SIZE..], &expect[..]);
    // Enheten själv är oförändrad: felet sker vid läsning.
    assert_eq!(d.inner().block(3), &tagged(8)[..]);
}
