// SPDX-License-Identifier: MIT OR Apache-2.0
//! Block encryption (format v0.10): AES-256-GCM-SIV with a fresh salt per commit. Round trips,
//! no plain text on disk, keys at mount, the nonce rule across a restored image, a failing
//! entropy source, forged and downgraded transactions, and repair of sealed blocks. See TFS.md
//! "The nonce rule" and TESTING.md "Encryption".

use std::sync::{Arc, Mutex};

use tfs::crypto::{BlockKey, CryptError, Entropy, EntropyError, KeyRing};
use tfs::dev::sim::SimRng;
use tfs::dev::*;
use tfs::format::*;
use tfs::pool::Pool;
use tfs::tree::*;

const POOL: Uuid = [0x6e; 16];
const DEV: Uuid = [0x6f; 16];
const BLOCKS: u64 = 4096;
/// A pattern that must never show up on the disk of an encrypted pool.
const MARKER: &[u8] = b"TOREN-PLAINTEXT-MARKER";
/// Owner of the test subtree, and its key generation.
const OWNER: u64 = 5;
const OWNER_GEN: u32 = 2;

fn key(obj: u64, kind: u8, off: u64) -> Key {
    Key::new(obj, kind, off)
}

fn bk(b: u8) -> BlockKey {
    BlockKey::from_bytes([b; 32])
}

/// Pool key generation 1 and the subtree owner's key generation 2.
fn ring() -> KeyRing {
    let mut r = KeyRing::new(1, bk(0xa1)).unwrap();
    r.insert(OWNER_GEN, bk(0xb2)).unwrap();
    r.assign(OWNER, OWNER_GEN).unwrap();
    r
}

/// A deterministic test entropy source that logs every salt it hands out and can be told to
/// fail. The seed is printed so a failure can be replayed.
#[derive(Clone)]
struct TestRng {
    rng: Arc<Mutex<SimRng>>,
    log: Arc<Mutex<Vec<Vec<u8>>>>,
    fail: Arc<Mutex<bool>>,
}

impl TestRng {
    fn new(seed: u64) -> Self {
        println!("entropy seed {seed}");
        Self {
            rng: Arc::new(Mutex::new(SimRng::new(seed))),
            log: Arc::default(),
            fail: Arc::default(),
        }
    }
    fn boxed(&self) -> Box<dyn Entropy + Send> {
        Box::new(self.clone())
    }
    fn salts(&self) -> Vec<Vec<u8>> {
        self.log.lock().unwrap().clone()
    }
}

impl Entropy for TestRng {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        if *self.fail.lock().unwrap() {
            return Err(EntropyError);
        }
        let mut r = self.rng.lock().unwrap();
        for b in buf.iter_mut() {
            *b = r.next_u64() as u8;
        }
        self.log.lock().unwrap().push(buf.to_vec());
        Ok(())
    }
}

fn marked(n: usize) -> Vec<u8> {
    MARKER.iter().copied().cycle().take(n).collect()
}

/// Fills a tree with inline values, data-block values and a subtree, all carrying the marker.
fn fill<D: BlockDevice>(t: &mut Tree<D>) {
    t.insert(key(1, 1, 0), &marked(100)).unwrap();
    t.insert_data(key(1, 2, 0), &marked(20_000)).unwrap();
    t.create_subtree(key(OWNER, 2, 0)).unwrap();
    for i in 0..300 {
        t.sub(key(OWNER, 2, 0))
            .insert(key(9, 1, i), &marked(40))
            .unwrap();
    }
    t.sub(key(OWNER, 2, 0))
        .insert_data(key(9, 2, 0), &marked(9_000))
        .unwrap();
}

fn assert_filled<D: BlockDevice>(t: &mut Tree<D>) {
    assert_eq!(t.get(key(1, 1, 0)).unwrap(), Some(marked(100)));
    assert_eq!(t.get(key(1, 2, 0)).unwrap(), Some(marked(20_000)));
    for i in 0..300 {
        assert_eq!(
            t.sub(key(OWNER, 2, 0)).get(key(9, 1, i)).unwrap(),
            Some(marked(40))
        );
    }
    assert_eq!(
        t.sub(key(OWNER, 2, 0)).get(key(9, 2, 0)).unwrap(),
        Some(marked(9_000))
    );
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn encrypted_pool(rng: &TestRng) -> Tree<MemDevice> {
    let mut t = Tree::create_encrypted(
        MemDevice::new(BLOCKS),
        POOL,
        DEV,
        false,
        ring(),
        rng.boxed(),
    )
    .unwrap();
    fill(&mut t);
    t.commit().unwrap();
    t
}

fn open_enc(dev: MemDevice, keys: KeyRing) -> Result<(Tree<MemDevice>, TreeOpenReport), TreeError> {
    Tree::open_encrypted(dev, false, keys, TestRng::new(99).boxed())
}

#[test]
fn round_trip_through_a_remount() {
    let rng = TestRng::new(1);
    let mut t = encrypted_pool(&rng);
    let root = t.pool().root().unwrap();
    assert_eq!(root.enc, EncryptionAlg::Aes256GcmSiv);
    assert_eq!(root.key_gen, 1);
    let (mut t, report) = open_enc(t.into_device(), ring()).unwrap();
    assert_eq!(report.rewound, 0);
    assert!(t.is_encrypted());
    assert_filled(&mut t);
    // Scrubbing reads every copy and verifies checksums over the sealed bytes.
    let s = t.scrub().unwrap();
    assert!(s.nodes > 2 && s.data == 2, "{s:?}");
    assert_eq!((s.bad_copies, s.unreadable), (0, 0));
    // Changes after the remount are sealed too.
    t.insert(key(1, 1, 1), &marked(50)).unwrap();
    t.commit().unwrap();
    let (mut t, _) = open_enc(t.into_device(), ring()).unwrap();
    assert_eq!(t.get(key(1, 1, 1)).unwrap(), Some(marked(50)));
    assert_filled(&mut t);
}

/// The control half proves the marker would be found if it were stored in plain text.
#[test]
fn no_plain_text_reaches_the_disk() {
    let mut plain = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, false).unwrap();
    fill(&mut plain);
    plain.commit().unwrap();
    assert!(contains(plain.into_device().image(), MARKER));

    let t = encrypted_pool(&TestRng::new(2));
    let img = t.into_device().into_image();
    assert!(!contains(&img, MARKER));
    // Not even a short piece of it.
    assert!(!contains(&img, &MARKER[..8]));
}

#[test]
fn mounting_needs_the_right_keys() {
    let t = encrypted_pool(&TestRng::new(3));
    let img = t.into_device().into_image();
    let dev = || MemDevice::from_image(img.clone()).unwrap();

    assert_eq!(Tree::open(dev(), false).err(), Some(TreeError::Locked));
    // A wrong pool key fails authentication. The mount stops: it must not fall back to the
    // first (empty) transaction, which would make every newer block look free.
    let wrong = KeyRing::new(1, bk(0xee)).unwrap();
    assert_eq!(
        open_enc(dev(), wrong).err(),
        Some(TreeError::Crypt(CryptError::Auth))
    );
    // The pool key alone is not enough: the subtree's key is missing.
    let partial = KeyRing::new(1, bk(0xa1)).unwrap();
    assert_eq!(
        open_enc(dev(), partial).err(),
        Some(TreeError::Crypt(CryptError::MissingKey {
            key_gen: OWNER_GEN
        }))
    );
    // So does a wrong subtree key.
    let mut bad_sub = KeyRing::new(1, bk(0xa1)).unwrap();
    bad_sub.insert(OWNER_GEN, bk(0x00)).unwrap();
    assert_eq!(
        open_enc(dev(), bad_sub).err(),
        Some(TreeError::Crypt(CryptError::Auth))
    );
    // An unencrypted pool is not opened as an encrypted one.
    let plain = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, false).unwrap();
    assert_eq!(
        open_enc(plain.into_device(), ring()).err(),
        Some(TreeError::NotEncrypted)
    );
}

#[test]
fn a_subtree_owner_needs_a_key_first() {
    let mut t = Tree::create_encrypted(
        MemDevice::new(BLOCKS),
        POOL,
        DEV,
        false,
        KeyRing::new(1, bk(1)).unwrap(),
        TestRng::new(4).boxed(),
    )
    .unwrap();
    assert_eq!(
        t.create_subtree(key(7, 2, 0)),
        Err(TreeError::Crypt(CryptError::NoOwnerKey { owner: 7 }))
    );
    assert_eq!(t.changes(), 0);
    let keys = t.keys_mut().unwrap();
    keys.insert(3, bk(3)).unwrap();
    // Generations are unique: an existing one is never replaced, and 0 means "unencrypted".
    assert_eq!(
        keys.insert(3, bk(4)),
        Err(CryptError::InvalidKeyGen { key_gen: 3 })
    );
    assert_eq!(
        keys.insert(0, bk(4)),
        Err(CryptError::InvalidKeyGen { key_gen: 0 })
    );
    assert_eq!(
        keys.assign(7, 9),
        Err(CryptError::MissingKey { key_gen: 9 })
    );
    keys.assign(7, 3).unwrap();
    t.create_subtree(key(7, 2, 0)).unwrap();
    t.sub(key(7, 2, 0)).insert(key(1, 1, 0), b"x").unwrap();
    t.commit().unwrap();
    let mut r = KeyRing::new(1, bk(1)).unwrap();
    r.insert(3, bk(3)).unwrap();
    let (mut t, _) = open_enc(t.into_device(), r).unwrap();
    assert_eq!(
        t.sub(key(7, 2, 0)).get(key(1, 1, 0)).unwrap(),
        Some(b"x".to_vec())
    );
}

/// Key rotation: new blocks get the new generation, old ones keep theirs, and a mount needs
/// both until the old blocks are rewritten.
#[test]
fn rotated_owner_key_applies_to_new_blocks_only() {
    let rng = TestRng::new(5);
    let mut t = encrypted_pool(&rng);
    let keys = t.keys_mut().unwrap();
    keys.insert(7, bk(0x77)).unwrap();
    keys.assign(OWNER, 7).unwrap();
    t.sub(key(OWNER, 2, 0))
        .insert_data(key(9, 2, 1), &marked(5_000))
        .unwrap();
    t.commit().unwrap();
    let img = t.into_device().into_image();

    let mut both = ring();
    both.insert(7, bk(0x77)).unwrap();
    let (mut t, _) = open_enc(MemDevice::from_image(img.clone()).unwrap(), both).unwrap();
    assert_filled(&mut t);
    assert_eq!(
        t.sub(key(OWNER, 2, 0)).get(key(9, 2, 1)).unwrap(),
        Some(marked(5_000))
    );
    // Without the new generation the rewritten subtree nodes cannot be read.
    assert_eq!(
        open_enc(MemDevice::from_image(img).unwrap(), ring()).err(),
        Some(TreeError::Crypt(CryptError::MissingKey { key_gen: 7 }))
    );
}

/// The nonce rule: every commit draws a new salt, the root carries the salt of its own commit,
/// and a disk image restored to an earlier state (like a rolled-back snapshot or VM) gets a
/// fresh salt for everything written afterwards, never the one used before the restore.
#[test]
fn every_commit_draws_a_fresh_salt_also_after_a_restore() {
    let rng = TestRng::new(6);
    let mut t = encrypted_pool(&rng);
    let saved = t.pool().device_ref().image().to_vec();
    for i in 0..3 {
        t.insert(key(2, 1, i), b"before restore").unwrap();
        t.commit().unwrap();
        let salts = rng.salts();
        assert_eq!(salts.len() as u64, 2 + i, "one salt per commit");
        assert_eq!(
            t.pool().root().unwrap().salt.to_vec(),
            *salts.last().unwrap()
        );
    }
    let before: Vec<_> = rng.salts();

    // Restore the old image and write something else in the "same" transactions. The new
    // entropy source starts from the same seed as the old one would after a VM restore: the
    // test then shows that the pool itself never derives a salt from the disk, and that a
    // fresh source gives fresh salts.
    let rng2 = TestRng::new(7);
    let (mut t, _) = Tree::open_encrypted(
        MemDevice::from_image(saved).unwrap(),
        false,
        ring(),
        rng2.boxed(),
    )
    .unwrap();
    for i in 0..3 {
        t.insert(key(2, 1, i), b"after restore, other bytes")
            .unwrap();
        t.commit().unwrap();
        assert_eq!(
            t.pool().root().unwrap().salt.to_vec(),
            *rng2.salts().last().unwrap()
        );
    }
    for s in rng2.salts() {
        assert!(!before.contains(&s));
    }
}

#[test]
fn failing_entropy_writes_nothing() {
    let rng = TestRng::new(8);
    let mut t = encrypted_pool(&rng);
    let before = t.pool().device_ref().image().to_vec();
    t.insert(key(3, 1, 0), &marked(64)).unwrap();
    *rng.fail.lock().unwrap() = true;
    assert_eq!(t.commit(), Err(TreeError::Crypt(CryptError::NoEntropy)));
    assert_eq!(t.pool().device_ref().image(), &before[..]);
}

/// Damage one copy of the newest root: the checksum over the sealed bytes finds it, the other
/// copy is used and the damaged one repaired, all without decrypting anything first.
#[test]
fn sealed_blocks_are_repaired_from_the_other_copy() {
    let mut t = encrypted_pool(&TestRng::new(9));
    let root = t.pool().root().unwrap();
    let mut dev = t.into_device();
    let mut b = vec![0u8; BLOCK_SIZE];
    dev.read(root.addr0.block, &mut b).unwrap();
    b[100] ^= 0x40;
    dev.write(root.addr0.block, &b).unwrap();
    let (mut t, report) = open_enc(dev, ring()).unwrap();
    assert_eq!(report.rewound, 0);
    assert_filled(&mut t);
    assert!(t.stats().repaired >= 1, "{:?}", t.stats());
    // The repair wrote the sealed bytes, not the opened ones: both copies are equal again.
    let mut c0 = vec![0u8; BLOCK_SIZE];
    let mut c1 = vec![0u8; BLOCK_SIZE];
    t.pool().read(root.addr0.block, &mut c0).unwrap();
    t.pool().read(root.addr1.block, &mut c1).unwrap();
    assert_eq!(c0, c1);
    assert_eq!(t.scrub().unwrap().bad_copies, 0);
}

/// Replaces the newest transaction with a forged one: an uberblock with a higher txg whose root
/// is `root`, written to both rings. Only someone without the keys would do this.
fn forge(
    img: &[u8],
    features: Features,
    root: Option<BlockPtr>,
    extra: &[(u64, Vec<u8>)],
) -> MemDevice {
    let mut dev = MemDevice::from_image(img.to_vec()).unwrap();
    let (txg, g) = {
        let (p, _) = Pool::open(MemDevice::from_image(img.to_vec()).unwrap()).unwrap();
        (p.txg(), p.label().geometry)
    };
    for (block, bytes) in extra {
        dev.write(*block, bytes).unwrap();
    }
    let u = Uberblock {
        pool_uuid: POOL,
        txg: txg + 1,
        features,
        root,
        mac_alg: MacAlg::None,
    };
    let b = u.encode().unwrap();
    let slot = Uberblock::slot_for(txg + 1) as u64;
    dev.write(g.ring_a.start + slot, &b).unwrap();
    dev.write(g.ring_b.start + slot, &b).unwrap();
    dev.flush().unwrap();
    dev
}

/// An attacker without the keys can write a valid unencrypted tree and a newer uberblock
/// pointing at it, with or without the encryption feature. A mount with keys never uses it: it
/// falls back to the newest genuine transaction.
#[test]
fn forged_plain_transactions_are_never_used() {
    let t = encrypted_pool(&TestRng::new(10));
    let img = t.into_device().into_image();

    // The forger's plain tree, built in a pool of the same shape, then moved to free blocks.
    let mut plain = Tree::create(MemDevice::new(BLOCKS), POOL, DEV, false).unwrap();
    plain.insert(key(1, 1, 0), b"forged").unwrap();
    plain.commit().unwrap();
    let mut root = plain.pool().root().unwrap();
    let mut node = vec![0u8; BLOCK_SIZE];
    plain.pool().read(root.addr0.block, &mut node).unwrap();
    root.addr0.block = 3000;
    root.addr1.block = 3500;
    let extra = [(3000, node.clone()), (3500, node)];

    for incompat in [0, INCOMPAT_ENCRYPTION] {
        let f = Features {
            incompat,
            ..Features::default()
        };
        let dev = forge(&img, f, Some(root), &extra);
        let (mut t, report) = open_enc(dev, ring()).unwrap();
        assert_eq!(report.rewound, 1, "incompat {incompat:#x}");
        assert_filled(&mut t);
    }
    // An empty unencrypted transaction needs no forged blocks at all; it must not wipe the
    // pool either.
    let dev = forge(&img, Features::default(), None, &[]);
    let (mut t, report) = open_enc(dev, ring()).unwrap();
    assert_eq!(report.rewound, 1);
    assert_filled(&mut t);
}

/// A forger can compute checksums but not tags: a sealed-looking root whose checksum is right
/// fails authentication, and the mount stops instead of quietly rewinding.
#[test]
fn a_forged_sealed_root_stops_the_mount() {
    let mut t = encrypted_pool(&TestRng::new(11));
    let mut root = t.pool().root().unwrap();
    let mut node = vec![0u8; BLOCK_SIZE];
    t.pool().read(root.addr0.block, &mut node).unwrap();
    let img = t.into_device().into_image();
    node[200] ^= 1;
    root.cksum = root.cksum_alg.digest(&node);
    root.addr0.block = 3000;
    root.addr1.block = 3500;
    let f = Features {
        incompat: INCOMPAT_ENCRYPTION,
        ..Features::default()
    };
    let dev = forge(&img, f, Some(root), &[(3000, node.clone()), (3500, node)]);
    assert_eq!(
        open_enc(dev, ring()).err(),
        Some(TreeError::Crypt(CryptError::Auth))
    );
}

/// A pool is created with its features from the first transaction; unknown ones are refused
/// before anything is written.
#[test]
fn pools_are_created_with_known_features_only() {
    let unknown = Features {
        incompat: 1 << 1,
        ..Features::default()
    };
    assert!(Pool::create_with(MemDevice::new(BLOCKS), POOL, DEV, unknown).is_err());
    let ro = Features {
        ro_compat: 1,
        ..Features::default()
    };
    assert!(Pool::create_with(MemDevice::new(BLOCKS), POOL, DEV, ro).is_err());
    let enc = Features {
        incompat: INCOMPAT_ENCRYPTION,
        ..Features::default()
    };
    let p = Pool::create_with(MemDevice::new(BLOCKS), POOL, DEV, enc).unwrap();
    let (p, _) = Pool::open(p.into_device()).unwrap();
    assert_eq!(p.ring()[0].features, enc);
}

/// Format v0.12: a volume with encryption off. Its subtree is written in plain text inside an
/// encrypted pool; everything else stays sealed. Its blocks still hang off the authenticated
/// pool tree by full BLAKE3 checksums, so a change made offline is found, never returned.
#[test]
fn a_plain_owner_is_readable_on_disk_but_not_changeable() {
    const PLAIN: u64 = 6;
    const OPEN_MARKER: &[u8] = b"VISIBLE-ON-PURPOSE-123";
    let open = |n: usize| -> Vec<u8> { OPEN_MARKER.iter().copied().cycle().take(n).collect() };
    let mut r = ring();
    r.assign_plain(PLAIN);
    assert_eq!(r.write_gen(Some(PLAIN)), Ok(0));
    let mut t = Tree::create_encrypted(
        MemDevice::new(BLOCKS),
        POOL,
        DEV,
        false,
        r,
        TestRng::new(12).boxed(),
    )
    .unwrap();
    fill(&mut t);
    t.create_subtree(key(PLAIN, 2, 0)).unwrap();
    t.sub(key(PLAIN, 2, 0))
        .insert(key(1, 1, 0), &open(60))
        .unwrap();
    t.sub(key(PLAIN, 2, 0))
        .insert_data(key(1, 2, 0), &open(6_000))
        .unwrap();
    t.commit().unwrap();
    let mut img = t.into_device().into_image();
    assert!(
        contains(&img, OPEN_MARKER),
        "the plain volume is plain on disk"
    );
    assert!(!contains(&img, MARKER), "the rest stays sealed");

    // Reading needs no policy: the pointers say what is sealed.
    let (mut t, _) = open_enc(MemDevice::from_image(img.clone()).unwrap(), ring()).unwrap();
    assert_filled(&mut t);
    assert_eq!(
        t.sub(key(PLAIN, 2, 0)).get(key(1, 2, 0)).unwrap(),
        Some(open(6_000))
    );
    assert_eq!(t.scrub().unwrap().bad_copies, 0);

    // Change the plain data block offline: the read fails, it never returns other bytes.
    let data_block = (0..img.len() / BLOCK_SIZE)
        .find(|&b| {
            contains(
                &img[b * BLOCK_SIZE..(b + 1) * BLOCK_SIZE],
                &open(4096)[..512],
            )
        })
        .unwrap();
    img[data_block * BLOCK_SIZE + 10] ^= 0x01;
    let (mut t, _) = open_enc(MemDevice::from_image(img).unwrap(), ring()).unwrap();
    assert!(matches!(
        t.sub(key(PLAIN, 2, 0)).get(key(1, 2, 0)),
        Err(TreeError::Corrupt { .. })
    ));
    assert_filled(&mut t);
}
