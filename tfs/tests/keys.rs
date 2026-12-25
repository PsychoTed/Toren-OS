// SPDX-License-Identifier: MIT OR Apache-2.0
//! Key slots and the key area (format v0.13): every slot kind opens the pool, wrong secrets and
//! forged areas do not, the recovery slot always stays, the copies survive damage and torn
//! writes, and key generations persist. See TFS_FORMAT.md "Key area" and TESTING.md "Key slots".

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use tfs::crypto::{Entropy, EntropyError};
use tfs::dev::sim::SimRng;
use tfs::dev::*;
use tfs::format::*;
use tfs::keys::*;
use tfs::tree::*;

const POOL: Uuid = [0x4b; 16];
const DEV: Uuid = [0x4c; 16];
const BLOCKS: u64 = 1024;
const RECOVERY: [u8; 32] = [0x52; 32];
const KEY_FILE: [u8; 32] = [0x4b; 32];
const PASSWORD: &[u8] = b"correct horse battery staple";
const OWNER: u64 = 7;

#[derive(Clone)]
struct TestRng(Arc<Mutex<SimRng>>);

impl TestRng {
    fn new(seed: u64) -> Self {
        println!("entropy seed {seed}");
        Self(Arc::new(Mutex::new(SimRng::new(seed))))
    }
    fn boxed(&self) -> Box<dyn Entropy + Send> {
        Box::new(self.clone())
    }
}

impl Entropy for TestRng {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        let mut r = self.0.lock().unwrap();
        for b in buf.iter_mut() {
            *b = r.next_u64() as u8;
        }
        Ok(())
    }
}

/// An entropy source that always fails.
struct NoEntropy;
impl Entropy for NoEntropy {
    fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
        Err(EntropyError)
    }
}

fn key(obj: u64, kind: u8, off: u64) -> Key {
    Key::new(obj, kind, off)
}

fn geometry() -> Geometry {
    Geometry::new(BLOCKS).unwrap()
}

/// Byte offset of key area copy `copy` (0 = A, 1 = B) in the image.
fn area_off(copy: u8) -> usize {
    let g = geometry();
    let r = if copy == 0 {
        g.keyslots_a
    } else {
        g.keyslots_b
    };
    r.start as usize * BLOCK_SIZE
}

/// A sealed pool with the recovery slot, a value in the pool tree and a value in a subtree with
/// its own key generation.
fn sealed_pool(seed: u64) -> Tree<MemDevice> {
    let rng = TestRng::new(seed);
    let ks = Keystore::create(POOL, &RECOVERY, &mut rng.clone()).unwrap();
    let mut t =
        Tree::create_sealed(MemDevice::new(BLOCKS), POOL, DEV, false, ks, rng.boxed()).unwrap();
    t.insert(key(1, 1, 0), b"pool value").unwrap();
    t.create_subtree(key(OWNER, 2, 0)).ok();
    t
}

fn with_owner(mut t: Tree<MemDevice>) -> Tree<MemDevice> {
    let g = t.new_key_gen(OWNER).unwrap();
    assert!(g >= 2, "generation {g}");
    t.create_subtree(key(OWNER, 2, 0)).unwrap();
    t.sub(key(OWNER, 2, 0))
        .insert(key(9, 1, 0), b"volume value")
        .unwrap();
    t.commit().unwrap();
    t
}

fn image(t: Tree<MemDevice>) -> Vec<u8> {
    t.into_device().into_image()
}

fn open(img: &[u8], secret: Secret<'_>) -> Result<Tree<MemDevice>, TreeError> {
    let dev = MemDevice::from_image(img.to_vec()).unwrap();
    Tree::open_sealed(dev, false, secret, TestRng::new(77).boxed()).map(|(t, _)| t)
}

fn assert_readable(t: &mut Tree<MemDevice>) {
    assert_eq!(
        t.get(key(1, 1, 0)).unwrap().as_deref(),
        Some(&b"pool value"[..])
    );
    assert_eq!(
        t.sub(key(OWNER, 2, 0))
            .get(key(9, 1, 0))
            .unwrap()
            .as_deref(),
        Some(&b"volume value"[..])
    );
}

/// Rewrites copy `copy`'s checksum after a change, as a forger would.
fn fix_checksum(img: &mut [u8], copy: u8) {
    let o = area_off(copy);
    let len = KEYSLOT_BLOCKS as usize * BLOCK_SIZE;
    let sum = sha384(&img[o..o + len - 48]);
    img[o + len - 48..o + len].copy_from_slice(&sum);
}

fn wrong(r: Result<Tree<MemDevice>, TreeError>) -> TreeError {
    match r {
        Ok(_) => panic!("must not open"),
        Err(e) => e,
    }
}

#[test]
fn every_slot_kind_opens_and_wrong_secrets_do_not() {
    let mut t = with_owner(sealed_pool(1));
    assert_eq!(
        t.add_slot(Secret::Password(PASSWORD), Some(Argon2Params::MIN)),
        Ok(1)
    );
    assert_eq!(t.add_slot(Secret::KeyFile(&KEY_FILE), None), Ok(2));
    let kinds: Vec<_> = t.keystore().unwrap().slots().map(|s| s.1).collect();
    assert_eq!(
        kinds,
        [SlotKind::Recovery, SlotKind::Password, SlotKind::KeyFile]
    );
    let img = image(t);
    for s in [
        Secret::Recovery(&RECOVERY),
        Secret::Password(PASSWORD),
        Secret::KeyFile(&KEY_FILE),
    ] {
        assert_readable(&mut open(&img, s).unwrap());
    }
    let other = [0x99u8; 32];
    for s in [
        Secret::Recovery(&other),
        Secret::Password(b"Tr0ub4dor&3"),
        Secret::KeyFile(&other),
        // A secret only opens slots of its own kind.
        Secret::KeyFile(&RECOVERY),
        Secret::Recovery(&KEY_FILE),
    ] {
        assert_eq!(
            wrong(open(&img, s)),
            TreeError::Keys(KeysError::WrongSecret)
        );
    }
    // Without a secret the pool stays locked.
    let dev = MemDevice::from_image(img).unwrap();
    assert_eq!(Tree::open(dev, false).err(), Some(TreeError::Locked));
}

/// The key area is the anchor: a pool with one is locked even if every superblock is rewritten
/// without the encryption feature bit (the superblocks carry no MAC yet).
#[test]
fn a_pool_with_key_slots_is_locked_whatever_the_superblocks_say() {
    let mut img = image(sealed_pool(2));
    let g = geometry();
    let mut forged = 0;
    for r in [g.ring_a, g.ring_b] {
        for (i, b) in (r.start..r.end()).enumerate() {
            let o = b as usize * BLOCK_SIZE;
            let blk: Block = img[o..o + BLOCK_SIZE].try_into().unwrap();
            if let Ok(SlotContent::Valid(mut u)) = Uberblock::decode(&blk, i as u32) {
                u.features.incompat &= !INCOMPAT_ENCRYPTION;
                img[o..o + BLOCK_SIZE].copy_from_slice(&u.encode().unwrap());
                forged += 1;
            }
        }
    }
    assert!(forged > 0);
    let dev = MemDevice::from_image(img).unwrap();
    assert_eq!(Tree::open(dev, false).err(), Some(TreeError::Locked));
}

#[test]
fn a_removed_slot_stops_opening_but_an_old_image_still_opens() {
    let mut t = with_owner(sealed_pool(3));
    t.add_slot(Secret::KeyFile(&KEY_FILE), None).unwrap();
    let dev = t.into_device();
    let before = dev.image().to_vec();
    let (mut t, _) = Tree::open_sealed(
        dev,
        false,
        Secret::Recovery(&RECOVERY),
        TestRng::new(4).boxed(),
    )
    .unwrap();
    t.remove_slot(1).unwrap();
    assert_eq!(
        t.remove_slot(1),
        Err(TreeError::Keys(KeysError::NoSuchSlot))
    );
    let after = image(t);
    assert_eq!(
        wrong(open(&after, Secret::KeyFile(&KEY_FILE))),
        TreeError::Keys(KeysError::WrongSecret)
    );
    // The documented limit: removing a slot cannot reach copies made before (TFS.md).
    assert_readable(&mut open(&before, Secret::KeyFile(&KEY_FILE)).unwrap());
}

#[test]
fn the_last_recovery_slot_stays_and_slots_run_out() {
    let rng = TestRng::new(5);
    let mut e = rng.clone();
    let mut ks = Keystore::create(POOL, &RECOVERY, &mut e).unwrap();
    assert_eq!(ks.remove_slot(0), Err(KeysError::LastRecovery));
    assert_eq!(ks.remove_slot(SLOTS), Err(KeysError::NoSuchSlot));
    assert_eq!(ks.add_slot(Secret::Recovery(&[1; 32]), None, &mut e), Ok(1));
    assert_eq!(ks.remove_slot(0), Ok(()));
    assert_eq!(ks.remove_slot(1), Err(KeysError::LastRecovery));
    for i in [0, 2, 3, 4, 5, 6, 7] {
        assert_eq!(
            ks.add_slot(Secret::KeyFile(&[i as u8; 32]), None, &mut e),
            Ok(i)
        );
    }
    assert_eq!(
        ks.add_slot(Secret::KeyFile(&[9; 32]), None, &mut e),
        Err(KeysError::SlotsFull)
    );
    // A full store round-trips, and the reused slot 0 opens with its new key.
    let mut dev = MemDevice::new(BLOCKS);
    write_area(&mut dev, &geometry(), &mut ks, &mut e).unwrap();
    let area = read_area(&mut dev, &geometry(), &POOL).unwrap();
    assert_eq!(
        area.unlock(Secret::KeyFile(&[0; 32]))
            .unwrap()
            .slots()
            .count(),
        SLOTS
    );
    assert!(area.unlock(Secret::Recovery(&[1; 32])).is_ok());
    assert_eq!(
        area.unlock(Secret::Recovery(&RECOVERY)).err(),
        Some(KeysError::WrongSecret)
    );
}

#[test]
fn argon2_parameters_have_a_floor_and_a_ceiling() {
    let mut e = TestRng::new(6);
    let mut ks = Keystore::create(POOL, &RECOVERY, &mut e).unwrap();
    let min = Argon2Params::MIN;
    let max = Argon2Params::MAX;
    for p in [
        Argon2Params {
            m_kib: min.m_kib - 1,
            ..min
        },
        Argon2Params {
            t: min.t - 1,
            ..min
        },
        Argon2Params { p: 0, ..min },
        Argon2Params {
            m_kib: max.m_kib + 1,
            ..min
        },
        Argon2Params {
            t: max.t + 1,
            ..min
        },
        Argon2Params {
            p: max.p + 1,
            ..min
        },
    ] {
        assert_eq!(
            ks.add_slot(Secret::Password(PASSWORD), Some(p), &mut e),
            Err(KeysError::BadParams),
            "{p:?}"
        );
    }
    assert_eq!(
        ks.add_slot(Secret::Password(PASSWORD), None, &mut e),
        Err(KeysError::BadParams)
    );
    assert_eq!(
        ks.add_slot(Secret::KeyFile(&KEY_FILE), Some(min), &mut e),
        Err(KeysError::BadParams)
    );
    assert_eq!(ks.slots().count(), 1);
    // A failing entropy source writes nothing.
    assert_eq!(
        ks.add_slot(Secret::KeyFile(&KEY_FILE), None, &mut NoEntropy),
        Err(KeysError::NoEntropy)
    );
    assert_eq!(ks.new_key(None, &mut NoEntropy), Err(KeysError::NoEntropy));
    assert_eq!(
        ks.rotate_master(&[3; 32], &mut NoEntropy),
        Err(KeysError::NoEntropy)
    );
    // Failing half way (after the new keys were drawn, at the new slot's salt) also changes
    // nothing: the old recovery key still opens the store.
    struct FailAfter(u32, TestRng);
    impl Entropy for FailAfter {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            if self.0 == 0 {
                return Err(EntropyError);
            }
            self.0 -= 1;
            self.1.fill(buf)
        }
    }
    let mut half = FailAfter(2, TestRng::new(17));
    assert_eq!(
        ks.rotate_master(&[3; 32], &mut half),
        Err(KeysError::NoEntropy)
    );
    assert_eq!(ks.slots().count(), 1);
    let ring = ks.key_ring().unwrap();
    assert_eq!(ring.write_gen(None), Ok(1));
    let mut dev = MemDevice::new(BLOCKS);
    write_area(&mut dev, &geometry(), &mut ks, &mut e).unwrap();
    let area = read_area(&mut dev, &geometry(), &POOL).unwrap();
    assert!(area.unlock(Secret::Recovery(&RECOVERY)).is_ok());
    assert_eq!(
        Keystore::create(POOL, &RECOVERY, &mut NoEntropy).err(),
        Some(KeysError::NoEntropy)
    );
}

/// Every stored field of a slot is bound: kind, parameters, salt, nonce, wrapped key, tag and
/// the slot's index. A forger who fixes the checksum still gets a failed unlock.
#[test]
fn every_slot_field_is_authenticated() {
    let mut t = with_owner(sealed_pool(7));
    t.add_slot(Secret::Password(PASSWORD), Some(Argon2Params::MIN))
        .unwrap();
    let img = image(t);
    let a = area_off(0);
    let slot = |i: usize| a + BLOCK_SIZE + i * 2048;
    // (offset, xor, secret that opened the slot)
    let rec = Secret::Recovery(&RECOVERY);
    let cases: [(usize, u8, Secret<'_>); 6] = [
        (slot(0) + 16, 1, rec),                       // salt
        (slot(0) + 48, 1, rec),                       // nonce
        (slot(0) + 64, 1, rec),                       // wrapped key
        (slot(0) + 100, 1, rec),                      // tag
        (slot(1) + 4, 4, Secret::Password(PASSWORD)), // memory (still within bounds)
        (slot(1) + 8, 4, Secret::Password(PASSWORD)), // passes (3 -> 7)
    ];
    for (off, x, s) in cases {
        let mut f = img.clone();
        f[off] ^= x;
        fix_checksum(&mut f, 0);
        // This fixture checks authentication independently of the default pass budget.
        let dev = MemDevice::from_image(f).unwrap();
        let limits = UnlockLimits {
            max_passes: 7,
            ..UnlockLimits::default()
        };
        let e = wrong(
            Tree::open_sealed_with_limits(dev, false, s, limits, TestRng::new(77).boxed())
                .map(|(tree, _)| tree),
        );
        assert!(
            matches!(
                e,
                TreeError::Keys(KeysError::WrongSecret | KeysError::Corrupt { .. })
            ),
            "offset {off}: {e:?}"
        );
    }
    // Relabelling the key file slot as a recovery slot: the kind is bound, so the key file's
    // key does not open it as a recovery key.
    let mut t = open(&img, Secret::Recovery(&RECOVERY)).unwrap();
    t.add_slot(Secret::KeyFile(&KEY_FILE), None).unwrap();
    let mut f = image(t);
    f[slot(2)] = SlotKind::Recovery as u8;
    fix_checksum(&mut f, 0);
    f[area_off(1)] ^= 1;
    assert_eq!(
        wrong(open(&f, Secret::Recovery(&KEY_FILE))),
        TreeError::Keys(KeysError::WrongSecret)
    );
    assert!(open(&f, Secret::Recovery(&RECOVERY)).is_ok());
    // Moving a slot to another index: the index is bound too. Slot 0 moves to slot 2, and copy
    // B is broken so that the forged copy A is the only one.
    let mut f = img.clone();
    let s0 = f[slot(0)..slot(0) + 2048].to_vec();
    f[slot(2)..slot(2) + 2048].copy_from_slice(&s0);
    f[slot(0)..slot(0) + 2048].fill(0);
    fix_checksum(&mut f, 0);
    f[area_off(1)] ^= 1;
    assert_eq!(
        wrong(open(&f, Secret::Recovery(&RECOVERY))),
        TreeError::Keys(KeysError::WrongSecret)
    );
}

/// The header fields the table binds (sequence, count, next generation) and the table itself.
#[test]
fn the_table_is_bound_to_its_header() {
    let img = image(with_owner(sealed_pool(8)));
    let a = area_off(0);
    let table = a + BLOCK_SIZE + 8 * 2048;
    // Sequence 2 -> 3 (copy A then wins), next generation 3 -> 7, table nonce, table bytes.
    for (off, x) in [
        (a + 32, 1u8),
        (a + 44, 4),
        (a + 48, 1),
        (table, 1),
        (table + 47, 0x80),
    ] {
        let mut f = img.clone();
        f[off] ^= x;
        fix_checksum(&mut f, 0);
        assert_eq!(
            wrong(open(&f, Secret::Recovery(&RECOVERY))),
            TreeError::Keys(KeysError::TableAuth),
            "offset {off}"
        );
    }
}

/// A change to an image.
type Forge = Box<dyn Fn(&mut [u8])>;

/// Fields checked without a key: each forged copy A is rejected and copy B is used instead.
#[test]
fn invalid_fields_are_rejected_before_any_key_is_tried() {
    let img = image(with_owner(sealed_pool(9)));
    let a = area_off(0);
    let le32 = |v: u32| v.to_le_bytes();
    let table = a + BLOCK_SIZE + 8 * 2048;
    let cases: Vec<(&str, Forge)> = vec![
        ("version", Box::new(move |f| f[a + 8] = 2)),
        ("copy", Box::new(move |f| f[a + 10] = 1)),
        ("reserved", Box::new(move |f| f[a + 11] = 1)),
        ("reserved", Box::new(move |f| f[a + 60] = 1)),
        ("reserved", Box::new(move |f| f[a + 4095] = 1)),
        ("pool_uuid", Box::new(move |f| f[a + 16] ^= 1)),
        ("entries", Box::new(move |f| f[a + 32..a + 40].fill(0))),
        ("entries", Box::new(move |f| f[a + 40..a + 44].fill(0))),
        (
            "entries",
            Box::new(move |f| f[a + 40..a + 44].copy_from_slice(&le32(MAX_ENTRIES as u32 + 1))),
        ),
        (
            "next_gen",
            Box::new(move |f| f[a + 44..a + 48].copy_from_slice(&le32(2))),
        ),
        (
            "table_reserved",
            Box::new(move |f| f[table + 2 * 48 + 16] = 1),
        ),
        (
            "table_reserved",
            Box::new(move |f| f[a + 16 * BLOCK_SIZE - 49] = 1),
        ),
        (
            "slot_reserved",
            Box::new(move |f| f[a + BLOCK_SIZE + 1] = 1),
        ),
        (
            "slot_reserved",
            Box::new(move |f| f[a + BLOCK_SIZE + 60] = 1),
        ),
        (
            "slot_reserved",
            Box::new(move |f| f[a + BLOCK_SIZE + 2047] = 1),
        ),
        ("slot_kind", Box::new(move |f| f[a + BLOCK_SIZE] = 4)),
        ("slot_params", Box::new(move |f| f[a + BLOCK_SIZE + 4] = 1)),
        (
            "empty_slot",
            Box::new(move |f| f[a + BLOCK_SIZE + 2048 + 20] = 1),
        ),
        // Recovery becomes a key file slot: no recovery slot left.
        ("no_recovery_slot", Box::new(move |f| f[a + BLOCK_SIZE] = 3)),
    ];
    let g = geometry();
    for (field, change) in &cases {
        let mut f = img.clone();
        change(&mut f);
        fix_checksum(&mut f, 0);
        let mut dev = MemDevice::from_image(f.clone()).unwrap();
        let mut buf = vec![0u8; KEYSLOT_BLOCKS as usize * BLOCK_SIZE];
        dev.read(g.keyslots_a.start, &mut buf).unwrap();
        assert_eq!(
            KeyArea::decode(&buf, 0, &POOL).err(),
            Some(KeysError::Corrupt { field }),
            "{field}"
        );
        // Copy B is intact, so the pool still opens.
        assert_readable(&mut open(&f, Secret::Recovery(&RECOVERY)).unwrap());
    }
    // A password slot with parameters below the floor is refused at decode.
    let mut t = with_owner(sealed_pool(10));
    t.add_slot(Secret::Password(PASSWORD), Some(Argon2Params::MIN))
        .unwrap();
    let mut f = image(t);
    f[a + BLOCK_SIZE + 2048 + 8] = 2;
    fix_checksum(&mut f, 0);
    let mut dev = MemDevice::from_image(f).unwrap();
    let mut buf = vec![0u8; KEYSLOT_BLOCKS as usize * BLOCK_SIZE];
    dev.read(g.keyslots_a.start, &mut buf).unwrap();
    assert_eq!(
        KeyArea::decode(&buf, 0, &POOL).err(),
        Some(KeysError::Corrupt {
            field: "argon2_params"
        })
    );
    // Writes so far: create (1), new generation (2), the slot (3). Copy B is the one read.
    assert_eq!(read_area(&mut dev, &g, &POOL).map(|a| a.seq()), Ok(3));
}

#[test]
fn damaged_copies_and_torn_writes() {
    let old = image(with_owner(sealed_pool(11)));
    let mut t = open(&old, Secret::Recovery(&RECOVERY)).unwrap();
    t.add_slot(Secret::KeyFile(&KEY_FILE), None).unwrap();
    let new = image(t);
    let (a, b) = (area_off(0), area_off(1));
    let len = KEYSLOT_BLOCKS as usize * BLOCK_SIZE;
    // Torn write: the new copy A with the old copy B, and the other way round. The newer copy
    // (higher sequence number) wins either way.
    for (from_old, to) in [(b, b), (a, a)] {
        let mut f = new.clone();
        f[to..to + len].copy_from_slice(&old[from_old..from_old + len]);
        assert_readable(&mut open(&f, Secret::KeyFile(&KEY_FILE)).unwrap());
    }
    // A damaged copy (no checksum fix): the other is used.
    for c in [a, b] {
        let mut f = new.clone();
        f[c + 5000] ^= 1;
        assert_readable(&mut open(&f, Secret::KeyFile(&KEY_FILE)).unwrap());
    }
    // Both damaged: corrupt. Both gone: no key area, and the pool cannot be opened either way.
    let mut f = new.clone();
    f[a + 5000] ^= 1;
    f[b + 5000] ^= 1;
    assert_eq!(
        wrong(open(&f, Secret::Recovery(&RECOVERY))),
        TreeError::Keys(KeysError::Corrupt { field: "checksum" })
    );
    let mut f = new.clone();
    f[a..a + len].fill(0);
    f[b..b + len].fill(0);
    assert_eq!(
        wrong(open(&f, Secret::Recovery(&RECOVERY))),
        TreeError::Keys(KeysError::NoKeyArea)
    );
    let dev = MemDevice::from_image(f).unwrap();
    assert!(Tree::open(dev, false).is_err());
}

#[test]
fn key_generations_persist_and_the_table_fills_up() {
    let t = with_owner(sealed_pool(12));
    let seq = t.keystore().unwrap().seq();
    let img = image(t);
    let mut t = open(&img, Secret::Recovery(&RECOVERY)).unwrap();
    assert_readable(&mut t);
    assert_eq!(t.keystore().unwrap().seq(), seq);
    // A second generation for the owner: new blocks use it, old ones keep theirs.
    let g2 = t.new_key_gen(OWNER).unwrap();
    t.sub(key(OWNER, 2, 0))
        .insert(key(9, 1, 1), b"second generation")
        .unwrap();
    t.commit().unwrap();
    assert_eq!(t.keys_mut().unwrap().write_gen(Some(OWNER)), Ok(g2));
    let img = image(t);
    let mut t = open(&img, Secret::Recovery(&RECOVERY)).unwrap();
    assert_readable(&mut t);
    assert_eq!(t.keys_mut().unwrap().write_gen(Some(OWNER)), Ok(g2));
    assert_eq!(
        t.sub(key(OWNER, 2, 0))
            .get(key(9, 1, 1))
            .unwrap()
            .as_deref(),
        Some(&b"second generation"[..])
    );

    let mut e = TestRng::new(13);
    let mut ks = Keystore::create(POOL, &RECOVERY, &mut e).unwrap();
    for i in 1..MAX_ENTRIES {
        ks.new_key(Some(i as u64), &mut e).unwrap();
    }
    assert_eq!(ks.new_key(None, &mut e), Err(KeysError::TableFull));
    let mut dev = MemDevice::new(BLOCKS);
    write_area(&mut dev, &geometry(), &mut ks, &mut e).unwrap();
    let ks = read_area(&mut dev, &geometry(), &POOL)
        .unwrap()
        .unlock(Secret::Recovery(&RECOVERY))
        .unwrap();
    let ring = ks.key_ring().unwrap();
    assert_eq!(ring.write_gen(Some(1)), Ok(2));
    assert_eq!(
        ring.write_gen(Some(MAX_ENTRIES as u64 - 1)),
        Ok(MAX_ENTRIES as u32)
    );
    assert_eq!(ring.write_gen(None), Ok(1));
}

proptest! {
    /// A forged copy A (any byte changed, checksum fixed) never yields different keys: either
    /// the copy is rejected (and B, untouched, opens the pool) or the unlock fails.
    #[test]
    fn a_forged_copy_never_opens(off in 0usize..(KEYSLOT_BLOCKS as usize * BLOCK_SIZE - 48),
                                 x in 1u8..=255) {
        let img = forged_base();
        let a = area_off(0);
        let mut f = img.clone();
        f[a + off] ^= x;
        fix_checksum(&mut f, 0);
        match open(&f, Secret::Recovery(&RECOVERY)) {
            Ok(mut t) => {
                // Only copy B can have opened it.
                prop_assert_eq!(t.keystore().unwrap().seq(), 2);
                assert_readable(&mut t);
            }
            Err(e) => prop_assert!(matches!(
                e,
                TreeError::Keys(KeysError::WrongSecret | KeysError::TableAuth)
            ), "offset {}: {:?}", off, e),
        }
    }
}

/// The pool for the property test: copy A has a higher sequence number than copy B would on a
/// forgery-free reread, so a forged A that decodes is always preferred.
fn forged_base() -> Vec<u8> {
    static IMG: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    IMG.get_or_init(|| image(with_owner(sealed_pool(14))))
        .clone()
}

/// The key area layout must not change by accident: with a fixed entropy source the bytes of
/// copy A are locked. A deliberate change bumps FORMAT_MINOR and this sum in the same commit.
#[test]
fn key_area_golden() {
    struct Fixed(u8);
    impl Entropy for Fixed {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            for b in buf.iter_mut() {
                self.0 = self.0.wrapping_mul(31).wrapping_add(7);
                *b = self.0;
            }
            Ok(())
        }
    }
    let mut e = Fixed(1);
    let mut ks = Keystore::create(POOL, &RECOVERY, &mut e).unwrap();
    ks.add_slot(Secret::KeyFile(&KEY_FILE), None, &mut e)
        .unwrap();
    ks.new_key(Some(OWNER), &mut e).unwrap();
    let mut dev = MemDevice::new(BLOCKS);
    write_area(&mut dev, &geometry(), &mut ks, &mut e).unwrap();
    let a = area_off(0);
    let img = dev.into_image();
    let sum = sha384(&img[a..a + KEYSLOT_BLOCKS as usize * BLOCK_SIZE]);
    let hex: String = sum[..16].iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, "8ea485ad59d21a82681bc3f6ff3cca3b");
}

#[test]
fn a_password_change_replaces_the_slot_in_place() {
    let mut t = with_owner(sealed_pool(15));
    let i = t
        .add_slot(Secret::Password(PASSWORD), Some(Argon2Params::MIN))
        .unwrap();
    let new_pw: &[u8] = b"new four word phrase";
    t.replace_slot(i, Secret::Password(new_pw), Some(Argon2Params::MIN))
        .unwrap();
    let slots: Vec<_> = t.keystore().unwrap().slots().map(|s| (s.0, s.1)).collect();
    assert_eq!(slots, [(0, SlotKind::Recovery), (i, SlotKind::Password)]);
    // Refused changes leave everything as it was.
    assert_eq!(
        t.replace_slot(0, Secret::KeyFile(&KEY_FILE), None),
        Err(TreeError::Keys(KeysError::LastRecovery))
    );
    assert_eq!(
        t.replace_slot(5, Secret::KeyFile(&KEY_FILE), None),
        Err(TreeError::Keys(KeysError::NoSuchSlot))
    );
    assert_eq!(
        t.replace_slot(i, Secret::Password(PASSWORD), None),
        Err(TreeError::Keys(KeysError::BadParams))
    );
    // The recovery slot can take a new recovery key.
    let new_rec = [0x77u8; 32];
    t.replace_slot(0, Secret::Recovery(&new_rec), None).unwrap();
    let img = image(t);
    for s in [Secret::Password(PASSWORD), Secret::Recovery(&RECOVERY)] {
        assert_eq!(
            wrong(open(&img, s)),
            TreeError::Keys(KeysError::WrongSecret)
        );
    }
    assert_readable(&mut open(&img, Secret::Password(new_pw)).unwrap());
    assert_readable(&mut open(&img, Secret::Recovery(&new_rec)).unwrap());
}

/// A new master key: only the new recovery slot opens the pool, old data stays readable, and
/// every new block is sealed with a generation the old master key never wrapped. An image taken
/// before still opens with the old secret, and only its own (old) data.
#[test]
fn rotating_the_master_key() {
    let mut t = with_owner(sealed_pool(16));
    t.add_slot(Secret::KeyFile(&KEY_FILE), None).unwrap();
    let old_owner = t.keys_mut().unwrap().write_gen(Some(OWNER)).unwrap();
    let before = image(t);
    let mut t = open(&before, Secret::KeyFile(&KEY_FILE)).unwrap();
    let new_rec = [0x99u8; 32];
    t.rotate_master(&new_rec).unwrap();
    assert_eq!(t.keystore().unwrap().slots().count(), 1);
    let new_pool = t.keys_mut().unwrap().write_gen(None).unwrap();
    let new_owner = t.keys_mut().unwrap().write_gen(Some(OWNER)).unwrap();
    assert!(new_pool > old_owner && new_owner > old_owner && new_pool != new_owner);
    t.insert(key(1, 1, 1), b"after rotation").unwrap();
    t.sub(key(OWNER, 2, 0))
        .insert(key(9, 1, 1), b"after rotation")
        .unwrap();
    t.commit().unwrap();
    let after = image(t);
    for s in [Secret::Recovery(&RECOVERY), Secret::KeyFile(&KEY_FILE)] {
        assert_eq!(
            wrong(open(&after, s)),
            TreeError::Keys(KeysError::WrongSecret)
        );
    }
    let mut t = open(&after, Secret::Recovery(&new_rec)).unwrap();
    assert_readable(&mut t);
    assert_eq!(t.keys_mut().unwrap().write_gen(None), Ok(new_pool));
    assert_eq!(t.keys_mut().unwrap().write_gen(Some(OWNER)), Ok(new_owner));
    // The old key area (from the earlier image) knows nothing of the new generations: swapping
    // it into the new image cannot open the new blocks.
    let g = geometry();
    let mut mixed = after.clone();
    for r in [g.keyslots_a, g.keyslots_b] {
        let (a, b) = (r.start as usize * BLOCK_SIZE, r.end() as usize * BLOCK_SIZE);
        mixed[a..b].copy_from_slice(&before[a..b]);
    }
    let e = wrong(open(&mixed, Secret::Recovery(&RECOVERY)));
    assert!(
        matches!(
            e,
            TreeError::Crypt(tfs::crypto::CryptError::MissingKey { .. })
        ),
        "{e:?}"
    );
    // An old slot (it wraps the old master key) planted in the new area cannot open the new
    // table: the master key really changed.
    let mut planted = after.clone();
    for c in [0u8, 1] {
        let s = area_off(c) + BLOCK_SIZE;
        planted[s..s + 2048].copy_from_slice(&before[s..s + 2048]);
        fix_checksum(&mut planted, c);
    }
    assert_eq!(
        wrong(open(&planted, Secret::Recovery(&RECOVERY))),
        TreeError::Keys(KeysError::TableAuth)
    );
    // The documented limit: the image taken before still opens with the old secret.
    assert_readable(&mut open(&before, Secret::Recovery(&RECOVERY)).unwrap());
}

/// Re-encryption steps with the smallest budget take one value each, resume at strictly
/// increasing keys and rewrite only the path to that value's leaf: no node before the cursor is
/// written again. Afterwards no live block uses the old generations and they are retired.
#[test]
fn reseal_walks_the_tree_once_one_value_per_step() {
    let mut t = with_owner(sealed_pool(31));
    let sub = key(OWNER, 2, 0);
    let n = 200u64;
    for i in 1..n {
        t.sub(sub).insert(key(9, 1, i), &[i as u8; 60]).unwrap();
    }
    t.sub(sub).insert_data(key(9, 2, 0), &[7; 5000]).unwrap();
    t.commit().unwrap();
    t.rotate_master(&[0x77; 32]).unwrap();
    let mut from = Some(key(0, 0, 0));
    let (mut steps, mut last, mut per_step) = (0u64, None, Vec::new());
    while let Some(k) = from {
        let before = t.stats().nodes_written;
        from = t.reseal(Some(sub), k, 1).unwrap();
        t.commit().unwrap();
        per_step.push(t.stats().nodes_written - before);
        if let Some(next) = from {
            assert!(last < Some(next) && k < next, "cursor {k:?} -> {next:?}");
            last = Some(next);
        }
        steps += 1;
    }
    // n values in the subtree (key (9,1,0) from with_owner, 1..n inline, one data value).
    assert_eq!(steps, n + 1);
    let first = per_step[0];
    assert!(
        per_step.iter().all(|&w| w == first),
        "nodes written per step: {per_step:?}"
    );
    assert!(t.reseal(None, key(0, 0, 0), u64::MAX).unwrap().is_none());
    for _ in 0..RING_SLOTS {
        t.commit().unwrap();
    }
    assert_eq!(
        t.retire_key_gens(),
        Ok(2),
        "old pool and old owner generation"
    );
    let img = image(t);
    let mut t = open(&img, Secret::Recovery(&[0x77; 32])).unwrap();
    assert_eq!(t.sub(sub).get(key(9, 1, 5)).unwrap(), Some(vec![5; 60]));
    assert_eq!(t.sub(sub).get(key(9, 2, 0)).unwrap(), Some(vec![7; 5000]));
}

#[test]
fn default_unlock_rejects_slots_above_its_pass_budget() {
    let mut t = sealed_pool(90);
    t.add_slot(
        Secret::Password(PASSWORD),
        Some(Argon2Params {
            t: Argon2Params::DEFAULT.t + 1,
            ..Argon2Params::MIN
        }),
    )
    .unwrap();
    t.commit().unwrap();
    let img = image(t);
    assert_eq!(
        open(&img, Secret::Password(PASSWORD)).err(),
        Some(TreeError::Keys(KeysError::UnlockCostExceeded))
    );

    let open_with_limits = |secret, limits| {
        Tree::open_sealed_with_limits(
            MemDevice::from_image(img.clone()).unwrap(),
            false,
            secret,
            limits,
            TestRng::new(77).boxed(),
        )
    };
    let allowed = UnlockLimits {
        max_memory_kib: Argon2Params::MIN.m_kib,
        max_passes: Argon2Params::DEFAULT.t + 1,
    };
    let memory_limited = UnlockLimits {
        max_memory_kib: allowed.max_memory_kib - 1,
        ..allowed
    };
    assert_eq!(
        open_with_limits(Secret::Password(PASSWORD), memory_limited).err(),
        Some(TreeError::Keys(KeysError::UnlockCostExceeded))
    );
    assert!(open_with_limits(Secret::Password(PASSWORD), allowed).is_ok());
    let no_password_work = UnlockLimits {
        max_memory_kib: 0,
        max_passes: 0,
    };
    assert!(open_with_limits(Secret::Recovery(&RECOVERY), no_password_work).is_ok());
}

/// A check of a secret for a pool that is open agrees with what would open it, and stays with the slots
/// that there were.
#[test]
fn a_secret_is_checked_without_the_pool() {
    let mut rng = TestRng::new(51);
    let mut ks = Keystore::create(POOL, &RECOVERY, &mut rng).unwrap();
    let none = ks.secret_check();
    ks.add_slot(
        Secret::Password(b"right"),
        Some(Argon2Params::MIN),
        &mut rng,
    )
    .unwrap();
    let check = ks.secret_check();
    drop(ks);
    let limits = UnlockLimits::default();
    assert_eq!(check.check(Secret::Password(b"right"), limits), Ok(()));
    assert_eq!(check.check(Secret::Recovery(&RECOVERY), limits), Ok(()));
    for wrong in [Secret::Password(b"Right"), Secret::Recovery(&[0; 32])] {
        assert_eq!(check.check(wrong, limits), Err(KeysError::WrongSecret));
    }
    let little = UnlockLimits {
        max_memory_kib: Argon2Params::MIN.m_kib - 1,
        ..limits
    };
    assert_eq!(
        check.check(Secret::Password(b"right"), little),
        Err(KeysError::UnlockCostExceeded)
    );
    assert_eq!(
        none.check(Secret::Password(b"right"), limits),
        Err(KeysError::WrongSecret)
    );
}
