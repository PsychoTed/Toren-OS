// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tester för diskformat v0 (docs/TFS_FORMAT.md).
//!
//! Tre sorters tester:
//! 1. Fältpositioner: kodade byte jämförs med positionerna i specifikationen, skrivna här som
//!    siffror (inte modulens konstanter), så att kod och dokument inte kan glida isär tyst.
//! 2. Korruption: varje enskild bitflipp i etikett och överblock upptäcks.
//! 3. Slumpade indata: avkodning får aldrig panik, och det som godtas är kanoniskt (kodas om till
//!    exakt samma byte). Slumpade ändringar görs också *bakom* en korrekt checksumma, annars når
//!    de aldrig fältvalideringen.

use proptest::prelude::*;
use tfs::format::*;

const POOL: Uuid = [0x11; 16];
const DEV: Uuid = [0x22; 16];

fn fix_checksum(b: &mut Block) {
    let sum = sha384(&b[..CHECKSUM_OFFSET]);
    b[CHECKSUM_OFFSET..].copy_from_slice(&sum);
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(b[off..off + 2].try_into().unwrap())
}

fn sample_ptr(obj_type: ObjectType) -> BlockPtr {
    BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: 100,
        },
        addr1: BlockAddr {
            device: 0,
            block: 200,
        },
        lsize: 8192,
        psize: 8192,
        birth_txg: 7,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::Sha384Trunc128,
        obj_type,
        level: if obj_type == ObjectType::TreeNode {
            1
        } else {
            0
        },
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [0xAB; 16],
        tag: [0; 16],
    }
}

fn sample_uber(txg: u64) -> Uberblock {
    Uberblock {
        pool_uuid: POOL,
        txg,
        features: Features::default(),
        root: Some(BlockPtr {
            birth_txg: txg,
            ..sample_ptr(ObjectType::TreeNode)
        }),
        mac_alg: MacAlg::None,
    }
}

// ---------------------------------------------------------------- geometri

#[test]
fn geometry_minimum() {
    let min = Geometry::MIN_DEVICE_BLOCKS;
    assert_eq!(min, 2 * (1 + 16 + 32) + 64);
    assert!(Geometry::new(min).is_ok());
    assert_eq!(
        Geometry::new(min - 1),
        Err(FormatError::DeviceTooSmall {
            blocks: min - 1,
            min
        })
    );
    assert!(Geometry::new(0).is_err());
}

proptest! {
    /// Områdena ligger i ordning, utan glapp eller överlapp, och täcker hela enheten.
    #[test]
    fn geometry_covers_device(n in Geometry::MIN_DEVICE_BLOCKS..u64::MAX) {
        let g = Geometry::new(n).unwrap();
        let mut next = 0;
        for r in g.regions() {
            prop_assert_eq!(r.start, next);
            prop_assert!(r.len > 0);
            next = r.end();
        }
        prop_assert_eq!(next, n);
        prop_assert_eq!(g.label_a.start, 0);
        prop_assert_eq!(g.label_b.start, n - 1);
        prop_assert_eq!(g.data.len, n - 98);
        prop_assert!(!g.data.contains(0));
    }
}

// ---------------------------------------------------------------- etikett

#[test]
fn label_field_offsets() {
    let l = Label::new(POOL, DEV, 1000).unwrap();
    let b = l.encode(LabelCopy::B);
    assert_eq!(&b[0..8], b"TFS-LABL");
    assert_eq!(u16_at(&b, 8), 0); // major
    assert_eq!(u16_at(&b, 10), FORMAT_MINOR); // minor
    assert_eq!(b[12], 12); // block_size_log2
    assert_eq!(b[13], 1); // copy = B
    assert_eq!(&b[16..32], &POOL);
    assert_eq!(&b[32..48], &DEV);
    assert_eq!(u64_at(&b, 48), 1000); // device_blocks
    assert_eq!(u64_at(&b, 56), 1); // keyslots_a
    assert_eq!(u64_at(&b, 64), 17); // ring_a
    assert_eq!(u64_at(&b, 72), 49); // data_start
    assert_eq!(u64_at(&b, 80), 1000 - 98); // data_blocks
    assert_eq!(u64_at(&b, 88), 1000 - 49); // ring_b
    assert_eq!(u64_at(&b, 96), 1000 - 17); // keyslots_b
    assert_eq!(u32_at(&b, 104), 16); // keyslot_blocks
    assert_eq!(u32_at(&b, 108), 32); // ring_slots
    assert!(b[112..4048].iter().all(|&x| x == 0));
    assert_eq!(&b[4048..], &sha384(&b[..4048]));
}

#[test]
fn label_roundtrip_and_copy_check() {
    let l = Label::new(POOL, DEV, 123_456).unwrap();
    for copy in [LabelCopy::A, LabelCopy::B] {
        assert_eq!(Label::decode(&l.encode(copy), copy), Ok(l));
    }
    // En kopia på fel plats godtas inte.
    assert_eq!(
        Label::decode(&l.encode(LabelCopy::A), LabelCopy::B),
        Err(FormatError::InvalidField { field: "copy" })
    );
}

/// Format v0 får inte ändras av misstag: summan över en etikett med fasta värden är låst.
/// Ändras formatet avsiktligt ska FORMAT_MINOR ökas, specifikationen uppdateras och den här
/// summan bytas i samma commit.
#[test]
fn label_golden() {
    let b = Label::new(POOL, DEV, 1000).unwrap().encode(LabelCopy::A);
    assert_eq!(hex(&sha384(&b)[..16]), GOLDEN_LABEL);
}

const GOLDEN_LABEL: &str = "78d6c30d25d2ba05534320e2fe3f8a86";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn label_every_bit_flip_detected() {
    let good = Label::new(POOL, DEV, 5000).unwrap().encode(LabelCopy::A);
    for bit in 0..BLOCK_SIZE * 8 {
        let mut b = good;
        b[bit / 8] ^= 1 << (bit % 8);
        assert!(
            Label::decode(&b, LabelCopy::A).is_err(),
            "bitflipp {bit} upptäcktes inte"
        );
    }
}

#[test]
fn label_reserved_must_be_zero() {
    let good = Label::new(POOL, DEV, 5000).unwrap().encode(LabelCopy::A);
    for off in (14..16).chain(112..CHECKSUM_OFFSET) {
        let mut b = good;
        b[off] = 0x80;
        fix_checksum(&mut b);
        assert_eq!(
            Label::decode(&b, LabelCopy::A),
            Err(FormatError::ReservedNotZero { offset: off })
        );
    }
}

#[test]
fn label_rejects_wrong_version_and_geometry() {
    let good = Label::new(POOL, DEV, 5000).unwrap().encode(LabelCopy::A);

    // Både en äldre och en nyare underversion avvisas (huvudversion 0: bara exakt den egna).
    for minor in [FORMAT_MINOR as u8 - 1, FORMAT_MINOR as u8 + 1] {
        let mut b = good;
        b[10] = minor;
        fix_checksum(&mut b);
        assert_eq!(
            Label::decode(&b, LabelCopy::A),
            Err(FormatError::UnsupportedVersion {
                major: 0,
                minor: minor as u16
            })
        );
    }

    let mut b = good;
    b[64] += 1; // ring_a
    fix_checksum(&mut b);
    assert_eq!(
        Label::decode(&b, LabelCopy::A),
        Err(FormatError::GeometryMismatch { field: "ring_a" })
    );

    let mut b = good;
    b[48..56].copy_from_slice(&10u64.to_le_bytes()); // device_blocks för litet
    fix_checksum(&mut b);
    assert!(matches!(
        Label::decode(&b, LabelCopy::A),
        Err(FormatError::DeviceTooSmall { .. })
    ));

    let mut b = good;
    b[12] = 13; // block_size_log2
    fix_checksum(&mut b);
    assert_eq!(
        Label::decode(&b, LabelCopy::A),
        Err(FormatError::InvalidField {
            field: "block_size_log2"
        })
    );

    assert_eq!(
        Label::decode(&[0; BLOCK_SIZE], LabelCopy::A),
        Err(FormatError::BadMagic)
    );
}

// ---------------------------------------------------------------- blockpekare

#[test]
fn blkptr_field_offsets() {
    let mut p = sample_ptr(ObjectType::TreeNode);
    p.addr0 = BlockAddr {
        device: 3,
        block: 0x0102_0304_0506_0708,
    };
    let b = BlockPtr::encode(Some(&p));
    assert_eq!(u32_at(&b, 0), 3);
    assert_eq!(u32_at(&b, 4), 0);
    assert_eq!(u64_at(&b, 8), 0x0102_0304_0506_0708);
    assert_eq!(u64_at(&b, 24), 200); // addr1.block
    assert_eq!(u32_at(&b, 32), 8192); // lsize
    assert_eq!(u32_at(&b, 36), 8192); // psize
    assert_eq!(u64_at(&b, 40), 7); // birth_txg
    assert_eq!(u32_at(&b, 48), 0); // key_gen
    assert_eq!(b[52], 0); // enc_alg
    assert_eq!(b[53], 0); // comp_alg
    assert_eq!(b[54], 1); // cksum_alg
    assert_eq!(b[55], 1); // type
    assert_eq!(b[56], 1); // level
    assert_eq!(&b[96..112], &[0xAB; 16]); // cksum
}

#[test]
fn blkptr_null_roundtrip() {
    assert_eq!(BlockPtr::encode(None), [0; BLKPTR_SIZE]);
    assert_eq!(BlockPtr::decode(&[0; BLKPTR_SIZE]), Ok(None));
}

#[test]
fn blkptr_rules() {
    let invalid = |field| Err(FormatError::InvalidField { field });
    let check = |p: BlockPtr| BlockPtr::decode(&BlockPtr::encode(Some(&p))).map(|_| ());

    assert_eq!(check(sample_ptr(ObjectType::TreeNode)), Ok(()));
    assert_eq!(check(sample_ptr(ObjectType::Data)), Ok(()));

    // Metadata måste ha två kopior (TFS.md, Redundans). Data får ha en.
    let mut p = sample_ptr(ObjectType::TreeNode);
    p.addr1 = BlockAddr::default();
    assert_eq!(check(p), invalid("addr1"));
    let mut p = sample_ptr(ObjectType::Data);
    p.addr1 = BlockAddr::default();
    assert_eq!(check(p), Ok(()));

    // Två kopior på samma plats är ingen redundans.
    let mut p = sample_ptr(ObjectType::TreeNode);
    p.addr1 = p.addr0;
    assert_eq!(check(p), invalid("addr1"));

    let mut p = sample_ptr(ObjectType::Data);
    p.addr0 = BlockAddr::default();
    assert_eq!(check(p), invalid("addr0"));

    // DFS-001: kopiornas hela intervall får inte överlappa på samma enhet. Exemplet ur
    // granskningen: fyra block, A på 100–103 och B på 102–105.
    let four = |a0: u64, d1: u32, a1: u64| BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: a0,
        },
        addr1: BlockAddr {
            device: d1,
            block: a1,
        },
        lsize: 4 * BLOCK_SIZE as u32,
        psize: 4 * BLOCK_SIZE as u32,
        ..sample_ptr(ObjectType::TreeNode)
    };
    assert_eq!(
        check(four(100, 0, 100)),
        invalid("addr1"),
        "helt överlappande"
    );
    assert_eq!(check(four(100, 0, 102)), invalid("addr1"));
    assert_eq!(check(four(102, 0, 100)), invalid("addr1"));
    assert_eq!(check(four(100, 0, 103)), invalid("addr1"));
    assert_eq!(check(four(100, 0, 97)), invalid("addr1"));
    assert_eq!(check(four(100, 0, 104)), Ok(()), "angränsande är tillåtet");
    assert_eq!(check(four(100, 0, 96)), Ok(()), "angränsande är tillåtet");
    assert_eq!(
        check(four(100, 1, 101)),
        Ok(()),
        "annan enhet får ha samma blocknummer"
    );
    // Ett block som delvis ligger på samma plats (psize ej jämnt delbart med blockstorleken).
    let mut p = four(100, 0, 103);
    p.psize = 3 * BLOCK_SIZE as u32 + 1;
    p.lsize = p.psize;
    assert_eq!(check(p), invalid("addr1"));
    p.addr1.block = 104;
    assert_eq!(
        check(p),
        Ok(()),
        "angränsande med ofullständigt sista block"
    );
    // Uttömmande mot en oberoende modell (mängdsnitt av blocknummer): alla storlekar 1–5 block,
    // alla startpar i ett fönster, båda ordningarna.
    for n in 1..=5u32 {
        for a0 in 90..110u64 {
            for a1 in 90..110u64 {
                let mut p = four(a0, 0, a1);
                p.lsize = n * BLOCK_SIZE as u32;
                p.psize = p.lsize;
                let set0: std::collections::BTreeSet<u64> = (a0..a0 + n as u64).collect();
                let overlaps = (a1..a1 + n as u64).any(|b| set0.contains(&b));
                let want = if overlaps { invalid("addr1") } else { Ok(()) };
                assert_eq!(check(p), want, "n={n} a0={a0} a1={a1}");
            }
        }
    }
    // Kontrollerad aritmetik: intervallet får inte slå runt.
    assert_eq!(check(four(u64::MAX - 2, 0, 50)), invalid("addr0"));
    assert_eq!(check(four(50, 0, u64::MAX - 1)), invalid("addr1"));
    assert_eq!(
        check(four(u64::MAX - 4, 0, 50)),
        Ok(()),
        "slutar exakt vid u64::MAX"
    );

    let mut p = sample_ptr(ObjectType::Data);
    p.lsize = MAX_LSIZE + 1;
    p.psize = MAX_LSIZE + 1;
    assert_eq!(check(p), invalid("lsize"));

    let mut p = sample_ptr(ObjectType::Data);
    p.psize = 4096; // utan komprimering måste psize == lsize
    assert_eq!(check(p), invalid("psize"));

    let mut p = sample_ptr(ObjectType::Data);
    p.birth_txg = 0;
    assert_eq!(check(p), invalid("birth_txg"));

    let mut p = sample_ptr(ObjectType::Data);
    p.level = 1;
    assert_eq!(check(p), invalid("level"));

    // Okrypterat: alla kryptofält måste vara noll.
    let mut p = sample_ptr(ObjectType::Data);
    p.key_gen = 1;
    assert_eq!(check(p), invalid("key_gen"));
    let mut p = sample_ptr(ObjectType::Data);
    p.salt[23] = 1;
    assert_eq!(check(p), invalid("salt"));
    let mut p = sample_ptr(ObjectType::Data);
    p.nonce[0] = 1;
    assert_eq!(check(p), invalid("nonce"));
    let mut p = sample_ptr(ObjectType::Data);
    p.tag[5] = 1;
    assert_eq!(check(p), invalid("tag"));
    // ...except for an unencrypted BLAKE3 block, whose tag holds bits 128-255 of the checksum.
    let mut p = sample_ptr(ObjectType::Data);
    p.cksum_alg = ChecksumAlg::Blake3;
    p.tag[5] = 1;
    assert_eq!(check(p), Ok(()));
    let data = [0x42u8; 100];
    p.set_checksum(&data);
    assert_eq!(&p.tag[..], &blake3_256(&data)[16..]);
    assert!(p.checksum_matches(&data));
    p.tag[15] ^= 1; // the second half counts too
    assert!(!p.checksum_matches(&data));

    // Encrypted (format v0.10): the key generation is never 0; salt, nonce and tag are free.
    let mut p = sample_ptr(ObjectType::Data);
    p.enc = EncryptionAlg::Aes256GcmSiv;
    assert_eq!(check(p), invalid("key_gen"));
    p.key_gen = 1;
    p.salt[23] = 1;
    p.nonce[0] = 1;
    p.tag[5] = 1;
    assert_eq!(check(p), Ok(()));
    let b = BlockPtr::encode(Some(&p));
    assert_eq!(b[52], 1);
    assert_eq!(BlockPtr::decode(&b), Ok(Some(p)));
}

#[test]
fn blkptr_rejects_unknown_algorithms_and_reserved() {
    let good = BlockPtr::encode(Some(&sample_ptr(ObjectType::Data)));
    let cases: [(usize, u8, FormatError); 7] = [
        // 1 is AES-256-GCM-SIV (format v0.10); 2 and 3 are still reserved.
        (
            52,
            2,
            FormatError::UnknownAlgorithm {
                field: "enc_alg",
                value: 2,
            },
        ),
        (
            53,
            1,
            FormatError::UnknownAlgorithm {
                field: "comp_alg",
                value: 1,
            },
        ),
        (
            54,
            0,
            FormatError::UnknownAlgorithm {
                field: "cksum_alg",
                value: 0,
            },
        ),
        // 1 = SHA-384 (read only), 2 = BLAKE3 (format v0.11); 3 is unknown.
        (
            54,
            3,
            FormatError::UnknownAlgorithm {
                field: "cksum_alg",
                value: 3,
            },
        ),
        (55, 0, FormatError::InvalidField { field: "type" }),
        (55, 4, FormatError::InvalidField { field: "type" }),
        (57, 1, FormatError::ReservedNotZero { offset: 57 }),
    ];
    for (off, val, err) in cases {
        let mut b = good;
        b[off] = val;
        assert_eq!(BlockPtr::decode(&b), Err(err), "position {off}");
    }
    for off in [4, 5, 6, 7, 20, 23, 58, 59] {
        let mut b = good;
        b[off] = 1;
        assert_eq!(
            BlockPtr::decode(&b),
            Err(FormatError::ReservedNotZero { offset: off })
        );
    }
    // Tom adress med enhet satt.
    let mut b = good;
    b[16..32].fill(0);
    b[16] = 1;
    assert_eq!(
        BlockPtr::decode(&b),
        Err(FormatError::InvalidField { field: "addr1" })
    );
}

fn arb_ptr() -> impl Strategy<Value = BlockPtr> {
    (
        any::<u32>(),
        1..u64::MAX,
        any::<bool>(),
        1..=MAX_LSIZE,
        1..u64::MAX,
        any::<bool>(),
        any::<u8>(),
        any::<[u8; 16]>(),
    )
        .prop_map(|(dev, blk, two, size, birth, meta, level, cksum)| {
            let obj_type = if meta {
                ObjectType::TreeNode
            } else {
                ObjectType::Data
            };
            let addr1 = if two || meta {
                BlockAddr {
                    device: dev.wrapping_add(1),
                    block: blk,
                }
            } else {
                BlockAddr::default()
            };
            BlockPtr {
                addr0: BlockAddr {
                    device: dev,
                    block: blk,
                },
                addr1,
                lsize: size,
                psize: size,
                birth_txg: birth,
                level: if meta { level } else { 0 },
                obj_type,
                cksum,
                ..sample_ptr(ObjectType::Data)
            }
        })
}

proptest! {
    #[test]
    fn blkptr_roundtrip(p in arb_ptr()) {
        prop_assert_eq!(BlockPtr::decode(&BlockPtr::encode(Some(&p))), Ok(Some(p)));
    }

    /// Slumpade 128 byte: aldrig panik, och det som godtas kodas om till exakt samma byte.
    #[test]
    fn blkptr_random_bytes(raw in prop::collection::vec(any::<u8>(), BLKPTR_SIZE)) {
        let b: [u8; BLKPTR_SIZE] = raw.try_into().unwrap();
        if let Ok(p) = BlockPtr::decode(&b) {
            prop_assert_eq!(BlockPtr::encode(p.as_ref()), b);
        }
    }

    /// Slumpade ändringar i en giltig pekare.
    #[test]
    fn blkptr_mutated(p in arb_ptr(), edits in prop::collection::vec((0..BLKPTR_SIZE, any::<u8>()), 1..8)) {
        let mut b = BlockPtr::encode(Some(&p));
        for (i, v) in edits { b[i] = v; }
        if let Ok(q) = BlockPtr::decode(&b) {
            prop_assert_eq!(BlockPtr::encode(q.as_ref()), b);
        }
    }
}

// ---------------------------------------------------------------- överblock

#[test]
fn uberblock_field_offsets() {
    let mut u = sample_uber(70);
    u.features = Features {
        compat: 1 << 60,
        ro_compat: 0,
        incompat: 0,
    };
    let b = u.encode().unwrap();
    assert_eq!(&b[0..8], b"TFS-UBER");
    assert_eq!(u16_at(&b, 8), 0);
    assert_eq!(u16_at(&b, 10), FORMAT_MINOR); // minor
    assert_eq!(&b[16..32], &POOL);
    assert_eq!(u64_at(&b, 32), 70);
    assert_eq!(u64_at(&b, 40), 1 << 60);
    assert_eq!(&b[64..192], &BlockPtr::encode(u.root.as_ref()));
    assert_eq!(b[192], 0); // mac_alg
    assert!(b[193..4048].iter().all(|&x| x == 0));
    assert_eq!(&b[4048..], &sha384(&b[..4048]));
}

#[test]
fn uberblock_roundtrip_and_slots() {
    for txg in [1, 31, 32, 33, 1_000_000, u64::MAX] {
        let u = sample_uber(txg);
        let slot = Uberblock::slot_for(txg);
        assert_eq!(slot as u64, txg % 32);
        assert_eq!(
            Uberblock::decode(&u.encode().unwrap(), slot),
            Ok(SlotContent::Valid(u))
        );
        let wrong = (slot + 1) % RING_SLOTS;
        assert_eq!(
            Uberblock::decode(&u.encode().unwrap(), wrong),
            Err(FormatError::WrongSlot { slot: wrong, txg })
        );
    }
    let empty = Uberblock {
        root: None,
        ..sample_uber(5)
    };
    assert_eq!(
        Uberblock::decode(&empty.encode().unwrap(), 5),
        Ok(SlotContent::Valid(empty))
    );
    assert_eq!(
        Uberblock::decode(&[0; BLOCK_SIZE], 0),
        Ok(SlotContent::Empty)
    );
}

#[test]
fn uberblock_every_bit_flip_detected() {
    let good = sample_uber(40).encode().unwrap();
    for bit in 0..BLOCK_SIZE * 8 {
        let mut b = good;
        b[bit / 8] ^= 1 << (bit % 8);
        let r = Uberblock::decode(&b, 8);
        assert!(r.is_err(), "bitflipp {bit} upptäcktes inte: {r:?}");
    }
}

#[test]
fn uberblock_field_rules() {
    let good = sample_uber(40).encode().unwrap();
    let with = |f: &dyn Fn(&mut Block)| {
        let mut b = good;
        f(&mut b);
        fix_checksum(&mut b);
        Uberblock::decode(&b, 8)
    };
    assert_eq!(
        with(&|b| b[32..40].copy_from_slice(&0u64.to_le_bytes())),
        Err(FormatError::InvalidField { field: "txg" })
    );
    // Okänd incompat: giltigt i övrigt, men får inte användas (DFS-004). Bit 0 is
    // INCOMPAT_ENCRYPTION and bit 1 INCOMPAT_FILE_ATTRS, so bit 2 is the first unknown one.
    match with(&|b| b[56] = 4) {
        Ok(SlotContent::Unsupported(u)) => assert_eq!(
            u.features.mount_mode(),
            Err(FormatError::UnsupportedFeatures { incompat: 4 })
        ),
        other => panic!("{other:?}"),
    }
    match with(&|b| b[56] = INCOMPAT_ENCRYPTION as u8) {
        Ok(SlotContent::Valid(u)) => assert_eq!(u.features.mount_mode(), Ok(MountMode::ReadWrite)),
        other => panic!("{other:?}"),
    }
    // Okänd incompat gör inte ett annars ogiltigt överblock till `Unsupported`.
    assert_eq!(
        with(&|b| {
            b[56] = 4;
            b[32..40].copy_from_slice(&0u64.to_le_bytes());
        }),
        Err(FormatError::InvalidField { field: "txg" })
    );
    // Okänd ro_compat: godtas, men bara för läsning.
    match with(&|b| b[48] = 1) {
        Ok(SlotContent::Valid(u)) => assert_eq!(u.features.mount_mode(), Ok(MountMode::ReadOnly)),
        other => panic!("{other:?}"),
    }
    // Okänd compat: godtas.
    match with(&|b| b[40] = 1) {
        Ok(SlotContent::Valid(u)) => assert_eq!(u.features.mount_mode(), Ok(MountMode::ReadWrite)),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        with(&|b| b[192] = 1),
        Err(FormatError::UnknownAlgorithm {
            field: "mac_alg",
            value: 1
        })
    );
    // Rotens birth_txg får inte ligga efter överblockets txg.
    assert_eq!(
        with(&|b| b[64 + 40..64 + 48].copy_from_slice(&41u64.to_le_bytes())),
        Err(FormatError::InvalidField {
            field: "root.birth_txg"
        })
    );
    // Reserverade fält, även inne i rotpekaren (positionen räknas från överblockets början).
    for off in (12..16)
        .chain(64 + 58..64 + 60)
        .chain(193..196)
        .chain(196..4048)
    {
        assert_eq!(
            with(&|b| b[off] = 1),
            Err(FormatError::ReservedNotZero { offset: off })
        );
    }
}

/// TFS-030: what newer code writes in places that this code keeps empty does not make the
/// superblock a damaged one, as long as a feature bit says that something may be there.
#[test]
fn uberblock_of_newer_code_is_not_damaged() {
    let u = sample_uber(40);
    let with = |bit: Option<usize>, edits: &[(usize, u8)]| {
        let mut b = u.encode().unwrap();
        if let Some(bit) = bit {
            b[bit / 8] |= 1 << (bit % 8);
        }
        for &(at, value) in edits {
            b[at] = value;
        }
        fix_checksum(&mut b);
        Uberblock::decode(&b, 8)
    };
    let (compat, ro_compat, incompat) = (40 * 8, 48 * 8, 56 * 8);
    let end = [(248, 1), (4047, 0xff)];
    let damaged = |offset| Err(FormatError::ReservedNotZero { offset });
    assert_eq!(with(None, &end), damaged(248));
    // The features this code knows say nothing about those bytes.
    assert_eq!(with(Some(incompat), &end), damaged(248));
    assert_eq!(with(Some(incompat + 1), &end), damaged(248));

    // The map of free space, and bits without a meaning so far.
    for (bit, mode) in [
        (compat, MountMode::ReadWrite),
        (compat + 1, MountMode::ReadWrite),
        (compat + 63, MountMode::ReadWrite),
        (ro_compat, MountMode::ReadOnly),
        (ro_compat + 63, MountMode::ReadOnly),
    ] {
        match with(Some(bit), &end) {
            Ok(SlotContent::Valid(found)) => {
                assert_eq!(found.features.mount_mode(), Ok(mode), "bit {bit}");
                assert_eq!((found.txg, found.root), (u.txg, u.root));
            }
            other => panic!("bit {bit}: {other:?}"),
        }
        // Everything before the end keeps its meaning.
        for at in [12, 64 + 58, 193, 196, 200] {
            assert_eq!(with(Some(bit), &[(at, 1)]), damaged(at));
        }
    }

    // After an unknown incompat bit no more than the pool, the number and the features count.
    for bit in [incompat + 2, incompat + 63] {
        for at in [12, 64 + 58, 192, 193, 196, 200, 248, 4047] {
            match with(Some(bit), &[(at, 1)]) {
                Ok(SlotContent::Unsupported(found)) => {
                    assert_eq!((found.pool_uuid, found.txg), (u.pool_uuid, u.txg));
                }
                other => panic!("bit {bit}, byte {at}: {other:?}"),
            }
        }
        assert!(matches!(
            with(Some(bit), &[(32, 41)]),
            Err(FormatError::WrongSlot { .. })
        ));
    }
}

/// Kodaren vägrar skriva ett överblock som avkodaren skulle avvisa.
#[test]
fn uberblock_encode_refuses_invalid() {
    assert_eq!(
        Uberblock {
            txg: 0,
            ..sample_uber(1)
        }
        .encode(),
        Err(FormatError::InvalidField { field: "txg" })
    );
    let mut u = sample_uber(10);
    u.root.as_mut().unwrap().birth_txg = 11;
    assert_eq!(
        u.encode(),
        Err(FormatError::InvalidField {
            field: "root.birth_txg"
        })
    );
    let mut u = sample_uber(10);
    u.root.as_mut().unwrap().addr1 = BlockAddr::default();
    assert_eq!(
        u.encode(),
        Err(FormatError::InvalidField { field: "addr1" })
    );
    let mut u = sample_uber(10);
    u.features.incompat = 1 << 63;
    assert_eq!(
        u.encode(),
        Err(FormatError::UnsupportedFeatures { incompat: 1 << 63 })
    );
}

proptest! {
    /// Slumpade block: aldrig panik.
    #[test]
    fn random_blocks_never_panic(raw in prop::collection::vec(any::<u8>(), BLOCK_SIZE), slot in 0..RING_SLOTS) {
        let b: Block = raw.try_into().unwrap();
        let _ = Uberblock::decode(&b, slot);
        let _ = Label::decode(&b, LabelCopy::A);
    }

    /// Slumpade ändringar bakom en korrekt checksumma: aldrig panik, och det som godtas är
    /// kanoniskt.
    #[test]
    fn uberblock_mutated(txg in 1..u64::MAX, edits in prop::collection::vec((0..CHECKSUM_OFFSET, any::<u8>()), 1..6)) {
        let mut b = sample_uber(txg).encode().unwrap();
        for (i, v) in edits { b[i] = v; }
        fix_checksum(&mut b);
        if let Ok(SlotContent::Valid(u)) = Uberblock::decode(&b, Uberblock::slot_for(txg)) {
            // Only a feature bit allows something at the end, which this code does not write back.
            if u.features.uses_superblock_end() {
                b[248..CHECKSUM_OFFSET].fill(0);
                fix_checksum(&mut b);
            }
            prop_assert_eq!(u.encode().unwrap(), b);
        }
    }

    #[test]
    fn label_mutated(n in Geometry::MIN_DEVICE_BLOCKS..u64::MAX, edits in prop::collection::vec((0..CHECKSUM_OFFSET, any::<u8>()), 1..6)) {
        let l = Label::new(POOL, DEV, n).unwrap();
        let mut b = l.encode(LabelCopy::A);
        for (i, v) in edits { b[i] = v; }
        fix_checksum(&mut b);
        if let Ok(m) = Label::decode(&b, LabelCopy::A) {
            prop_assert_eq!(m.encode(LabelCopy::A), b);
        }
    }
}

/// Format v0.11: new blocks get BLAKE3; SHA-384 pointers stay readable. Known vectors pin both
/// (BLAKE3 of "abc", and SHA-384 of "abc" from FIPS 180-2), first 128 bits.
#[test]
fn block_checksum_algorithms() {
    assert_eq!(ChecksumAlg::WRITE, ChecksumAlg::Blake3);
    assert_eq!(
        hex(&ChecksumAlg::Blake3.digest(b"abc")),
        "6437b3ac38465133ffb63b75273a8db5"
    );
    assert_eq!(
        hex(&ChecksumAlg::Sha384Trunc128.digest(b"abc")),
        "cb00753f45a35e8bb5a03d699ac65007"
    );
    for (v, alg) in [(1, ChecksumAlg::Sha384Trunc128), (2, ChecksumAlg::Blake3)] {
        let mut p = sample_ptr(ObjectType::Data);
        p.cksum_alg = alg;
        let b = BlockPtr::encode(Some(&p));
        assert_eq!(b[54], v);
        assert_eq!(BlockPtr::decode(&b), Ok(Some(p)));
    }
}
