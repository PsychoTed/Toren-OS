// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file system on a pool with key slots (format v0.14): each encrypted volume has its own key
//! generation, a volume with encryption off stays unencrypted across remounts, the system volume
//! is always encrypted, and the pool opens only with a slot's secret. See TESTING.md "Key slots".

use std::sync::{Arc, Mutex};

use tfs::crypto::{Entropy, EntropyError};
use tfs::dev::sim::{CrashDevice, SimRng};
use tfs::dev::*;
use tfs::fs::*;
use tfs::keys::*;
use tfs::tree::TreeError;

const POOL: [u8; 16] = [0x51; 16];
const DEV: [u8; 16] = [0x52; 16];
const BLOCKS: u64 = 4096;
const RECOVERY: [u8; 32] = [0x53; 32];
const MARKER: &[u8] = b"TOREN-SEALED-FS-MARKER";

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

fn marked(tag: u8) -> Vec<u8> {
    let mut v: Vec<u8> = MARKER.iter().copied().cycle().take(6000).collect();
    v[0] = tag;
    v
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn sealed_fs(seed: u64) -> Fs<MemDevice> {
    let rng = TestRng::new(seed);
    let ks = Keystore::create(POOL, &RECOVERY, &mut rng.clone()).unwrap();
    Fs::create_sealed(MemDevice::new(BLOCKS), POOL, DEV, false, ks, rng.boxed()).unwrap()
}

fn open(img: Vec<u8>, secret: Secret<'_>) -> Result<Fs<MemDevice>, FsError> {
    let dev = MemDevice::from_image(img).unwrap();
    Fs::open_sealed(dev, false, secret, TestRng::new(91).boxed()).map(|(f, _)| f)
}

fn put(fs: &mut Fs<MemDevice>, v: VolId, name: &[u8], data: &[u8]) {
    let f = fs.create_at(v, ROOT_OBJ, name, None).unwrap();
    fs.write(v, f, 0, data).unwrap();
}

fn get(fs: &mut Fs<MemDevice>, v: VolId, name: &[u8]) -> Vec<u8> {
    let f = fs.lookup(v, ROOT_OBJ, name).unwrap().unwrap().obj;
    let n = fs.stat(v, f).unwrap().size as usize;
    fs.read(v, f, 0, n).unwrap()
}

fn opts(system: bool, encryption_off: bool) -> VolumeOptions {
    VolumeOptions {
        system,
        encryption_off,
    }
}

#[test]
fn volumes_get_their_own_keys_and_encryption_off_stays_off() {
    let mut fs = sealed_fs(1);
    let sys = fs
        .create_volume_with(b"system", [1; 16], [1; 32], opts(true, false))
        .unwrap();
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    let cache = fs
        .create_volume_with(b"cache", [3; 16], [3; 32], opts(false, true))
        .unwrap();
    put(&mut fs, sys, b"kernel", &marked(b'S'));
    put(&mut fs, home, b"diary", &marked(b'H'));
    put(&mut fs, cache, b"scratch", &marked(b'C'));
    fs.commit().unwrap();
    let gens: Vec<u32> = [sys, home]
        .iter()
        .map(|v| fs.tree().keys_mut().unwrap().write_gen(Some(v.0)).unwrap())
        .collect();
    let pool_gen = fs.tree().keys_mut().unwrap().write_gen(None).unwrap();
    assert!(
        gens[0] != gens[1] && !gens.contains(&pool_gen),
        "{gens:?} {pool_gen}"
    );
    assert_eq!(
        fs.tree().keys_mut().unwrap().write_gen(Some(cache.0)),
        Ok(0)
    );

    let img = fs.into_device().into_image();
    // Only the volume with encryption off is readable on the disk (the first byte tells the
    // files apart).
    assert!(contains(&img, &marked(b'C')[..40]));
    assert!(!contains(&img, &marked(b'S')[..40]));
    assert!(!contains(&img, &marked(b'H')[..40]));

    let mut fs = open(img, Secret::Recovery(&RECOVERY)).unwrap();
    assert_eq!(get(&mut fs, sys, b"kernel"), marked(b'S'));
    assert_eq!(get(&mut fs, home, b"diary"), marked(b'H'));
    assert_eq!(get(&mut fs, cache, b"scratch"), marked(b'C'));
    let info: Vec<(bool, bool)> = fs
        .volumes()
        .unwrap()
        .iter()
        .map(|v| (v.system, v.encryption_off))
        .collect();
    assert_eq!(info, [(true, false), (false, false), (false, true)]);
    // After the remount each volume writes as before: its own generation, or unencrypted.
    for (v, g) in [(sys, gens[0]), (home, gens[1]), (cache, 0)] {
        assert_eq!(fs.tree().keys_mut().unwrap().write_gen(Some(v.0)), Ok(g));
    }
    put(&mut fs, cache, b"more", &marked(b'D'));
    put(&mut fs, home, b"more", &marked(b'E'));
    // A snapshot of each kind of volume reads back after a remount.
    let s_cache = fs.snapshot(cache, b"before").unwrap();
    let s_home = fs.snapshot(home, b"before").unwrap();
    fs.commit().unwrap();
    let img = fs.into_device().into_image();
    assert!(contains(&img, &marked(b'D')[..40]));
    assert!(!contains(&img, &marked(b'E')[..40]));
    let mut fs = open(img, Secret::Recovery(&RECOVERY)).unwrap();
    for (v, s, name, tag) in [
        (cache, s_cache, b"more", b'D'),
        (home, s_home, b"more", b'E'),
    ] {
        let h = fs.open_snapshot(v, s).unwrap();
        assert_eq!(get(&mut fs, h, name), marked(tag));
    }
    // Scrubbing reads every copy of every volume.
    let r = fs.tree().scrub().unwrap();
    assert_eq!((r.bad_copies, r.unreadable), (0, 0));
}

#[test]
fn the_system_volume_is_always_encrypted() {
    let mut fs = sealed_fs(2);
    assert_eq!(
        fs.create_volume_with(b"system", [1; 16], [1; 32], opts(true, true)),
        Err(FsError::SystemVolumeUnencrypted)
    );
    assert_eq!(fs.volumes().unwrap(), vec![]);
    // Nothing was half-made: the name and the number are still free.
    let v = fs
        .create_volume_with(b"system", [1; 16], [1; 32], opts(true, false))
        .unwrap();
    assert_eq!(v, VolId(1));

    // Encryption off needs an encrypted pool.
    let mut plain = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, false).unwrap();
    assert_eq!(
        plain.create_volume_with(b"cache", [3; 16], [3; 32], opts(false, true)),
        Err(FsError::PoolNotEncrypted)
    );
    let s = plain
        .create_volume_with(b"system", [1; 16], [1; 32], opts(true, false))
        .unwrap();
    assert!(plain.volumes().unwrap()[0].system);
    assert_eq!(s, VolId(1));
}

#[test]
fn the_pool_opens_only_with_a_slot_secret() {
    let mut fs = sealed_fs(3);
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    put(&mut fs, home, b"diary", &marked(b'H'));
    fs.commit().unwrap();
    let pw: &[u8] = b"four random words here";
    fs.tree()
        .add_slot(Secret::Password(pw), Some(Argon2Params::MIN))
        .unwrap();
    let img = fs.into_device().into_image();
    let dev = MemDevice::from_image(img.clone()).unwrap();
    assert_eq!(
        Fs::open(dev, false).err(),
        Some(FsError::Tree(TreeError::Locked))
    );
    assert_eq!(
        open(img.clone(), Secret::Password(b"four random words her")).err(),
        Some(FsError::Tree(TreeError::Keys(KeysError::WrongSecret)))
    );
    let mut fs = open(img, Secret::Password(pw)).unwrap();
    assert_eq!(get(&mut fs, home, b"diary"), marked(b'H'));
}

/// A new master key keeps each volume's choice: encrypted volumes get new generations, a
/// volume with encryption off keeps writing unencrypted.
#[test]
fn rotation_keeps_encryption_off_volumes_plain() {
    let mut fs = sealed_fs(4);
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    let cache = fs
        .create_volume_with(b"cache", [3; 16], [3; 32], opts(false, true))
        .unwrap();
    fs.commit().unwrap();
    let old = fs
        .tree()
        .keys_mut()
        .unwrap()
        .write_gen(Some(home.0))
        .unwrap();
    let rec = [0x61u8; 32];
    fs.tree().rotate_master(&rec).unwrap();
    let new = fs
        .tree()
        .keys_mut()
        .unwrap()
        .write_gen(Some(home.0))
        .unwrap();
    assert!(new > old);
    assert_eq!(
        fs.tree().keys_mut().unwrap().write_gen(Some(cache.0)),
        Ok(0)
    );
    put(&mut fs, home, b"diary", &marked(b'H'));
    put(&mut fs, cache, b"scratch", &marked(b'C'));
    fs.commit().unwrap();
    let img = fs.into_device().into_image();
    assert!(contains(&img, &marked(b'C')[..40]));
    assert!(!contains(&img, &marked(b'H')[..40]));
    let mut fs = open(img, Secret::Recovery(&rec)).unwrap();
    assert_eq!(get(&mut fs, home, b"diary"), marked(b'H'));
    assert_eq!(get(&mut fs, cache, b"scratch"), marked(b'C'));
}

fn gens(fs: &mut Fs<MemDevice>) -> Vec<u32> {
    fs.tree().keystore().unwrap().key_gens()
}

/// After a new master key, re-encryption rewrites every live block with the new generations and
/// the old ones leave the key table: an old key area can then open nothing. Space accounting
/// stays exact, and the pool reads back after a remount.
#[test]
fn reencryption_retires_the_old_keys() {
    let mut fs = sealed_fs(5);
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    let cache = fs
        .create_volume_with(b"cache", [3; 16], [3; 32], opts(false, true))
        .unwrap();
    for i in 0..6u8 {
        put(&mut fs, home, &[b'f', b'0' + i], &marked(i));
    }
    put(&mut fs, cache, b"scratch", &marked(b'C'));
    fs.commit().unwrap();
    let before = fs
        .tree()
        .keys_mut()
        .unwrap()
        .write_gen(Some(home.0))
        .unwrap();
    let old_img = {
        let mut f = fs;
        f.commit().unwrap();
        f.into_device().into_image()
    };
    let mut fs = open(old_img.clone(), Secret::Recovery(&RECOVERY)).unwrap();
    let rec = [0x62u8; 32];
    fs.tree().rotate_master(&rec).unwrap();
    assert_eq!(
        gens(&mut fs).len(),
        4,
        "old pool + old home + new pool + new home"
    );
    // The smallest budget: one value per step, each committed, so the cursor is exercised.
    assert_eq!(fs.reencrypt(1), Ok(2));
    let now = gens(&mut fs);
    assert_eq!(now.len(), 2);
    assert!(!now.contains(&before));
    assert_eq!(fs.reencrypt(16 * 1024), Ok(0), "nothing left to retire");
    assert_eq!(
        fs.count_volume_space(home).unwrap(),
        fs.volume_space(home).unwrap().used
    );
    let new_img = fs.into_device().into_image();
    let mut fs = open(new_img.clone(), Secret::Recovery(&rec)).unwrap();
    for i in 0..6u8 {
        assert_eq!(get(&mut fs, home, &[b'f', b'0' + i]), marked(i));
    }
    assert_eq!(get(&mut fs, cache, b"scratch"), marked(b'C'));
    let r = fs.tree().scrub().unwrap();
    assert_eq!((r.bad_copies, r.unreadable), (0, 0));
    // The old key area in the new image: none of its generations is used any more.
    let g = tfs::format::Geometry::new(BLOCKS).unwrap();
    let mut mixed = new_img;
    for r in [g.keyslots_a, g.keyslots_b] {
        let (a, b) = (
            r.start as usize * tfs::format::BLOCK_SIZE,
            r.end() as usize * tfs::format::BLOCK_SIZE,
        );
        mixed[a..b].copy_from_slice(&old_img[a..b]);
    }
    let e = open(mixed, Secret::Recovery(&RECOVERY)).err().unwrap();
    assert!(
        matches!(
            e,
            FsError::Tree(TreeError::Crypt(tfs::crypto::CryptError::MissingKey { .. }))
        ),
        "{e:?}"
    );
}

/// A snapshot keeps its blocks, and with them its old generation, until it is removed; the
/// next re-encryption then retires it.
#[test]
fn snapshots_keep_their_generation_until_removed() {
    let mut fs = sealed_fs(6);
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    put(&mut fs, home, b"diary", &marked(b'H'));
    let sid = fs.snapshot(home, b"old").unwrap();
    fs.commit().unwrap();
    let old_home = fs
        .tree()
        .keys_mut()
        .unwrap()
        .write_gen(Some(home.0))
        .unwrap();
    fs.tree().rotate_master(&[0x63; 32]).unwrap();
    assert_eq!(fs.reencrypt(1 << 20), Ok(1), "only the old pool key");
    assert!(gens(&mut fs).contains(&old_home));
    let h = fs.open_snapshot(home, sid).unwrap();
    assert_eq!(get(&mut fs, h, b"diary"), marked(b'H'));
    fs.close_snapshot(h).unwrap();
    fs.remove_snapshot(home, sid).unwrap();
    assert_eq!(fs.reencrypt(1 << 20), Ok(1));
    assert!(!gens(&mut fs).contains(&old_home));
    assert_eq!(get(&mut fs, home, b"diary"), marked(b'H'));
}

#[test]
fn reseal_needs_an_encrypted_pool_and_retiring_a_committed_tree() {
    let mut plain = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, false).unwrap();
    assert_eq!(
        plain.tree().reseal(None, tfs::tree::Key::new(0, 0, 0), 1),
        Err(TreeError::NotEncrypted)
    );
    let mut fs = sealed_fs(7);
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    put(&mut fs, home, b"x", b"y");
    assert_eq!(fs.tree().retire_key_gens(), Err(TreeError::Uncommitted));
}

/// Retiring keeps every generation a live block still uses: data blocks written before a new
/// master key (their leaf already rewritten), nodes of volumes not touched since, and each
/// owner's newest generation even while nothing uses it yet. Re-encryption then rewrites exactly
/// the encrypted data (plain volumes are left alone) and the pool's own tree, and retires the
/// rest.
#[test]
fn retiring_keeps_every_generation_still_in_use() {
    let mut fs = sealed_fs(9);
    // docs first: its new generation is then neither used nor the newest in the pool.
    let docs = fs.create_volume(b"docs", [4; 16], [4; 32]).unwrap();
    let home = fs.create_volume(b"home", [2; 16], [2; 32]).unwrap();
    let cache = fs
        .create_volume_with(b"cache", [3; 16], [3; 32], opts(false, true))
        .unwrap();
    // Enough plain volumes that some leaves of the pool's own tree hold only their entries:
    // re-encrypting the volumes does not rewrite those leaves, only the pool tree's own step.
    let fillers: Vec<VolId> = (0..24u8)
        .map(|i| {
            fs.create_volume_with(&[b'v', b'a' + i], [5; 16], [5; 32], opts(false, true))
                .unwrap()
        })
        .collect();
    fs.commit().unwrap();
    let data = |fs: &mut Fs<MemDevice>| fs.tree().stats().data_written;
    let d0 = data(&mut fs);
    for i in 0..3u8 {
        put(&mut fs, home, &[b'f', b'0' + i], &marked(i));
    }
    fs.commit().unwrap();
    let home_data = data(&mut fs) - d0;
    put(&mut fs, docs, b"note", b"inline only");
    let d1 = data(&mut fs);
    put(&mut fs, cache, b"scratch", &marked(b'C'));
    fs.commit().unwrap();
    assert!(
        home_data > 0 && data(&mut fs) > d1,
        "both wrote data blocks"
    );
    let img = fs.into_device().into_image();
    let mut fs = open(img, Secret::Recovery(&RECOVERY)).unwrap();
    let rec = [0x63u8; 32];
    fs.tree().rotate_master(&rec).unwrap();
    // Rewrites home's leaf with the new generation; the old data blocks keep the old one.
    put(&mut fs, home, b"new", b"after the new master key");
    for _ in 0..tfs::format::RING_SLOTS {
        fs.commit().unwrap();
    }
    assert_eq!(
        fs.tree().retire_key_gens(),
        Ok(0),
        "every old generation still in use"
    );
    let all = gens(&mut fs);
    assert_eq!(fs.tree().keys_mut().unwrap().key_gens(), all);
    put(&mut fs, docs, b"later", b"written with the new key");
    fs.commit().unwrap();
    let img = fs.into_device().into_image();
    let mut fs = open(img, Secret::Recovery(&rec)).unwrap();
    for i in 0..3u8 {
        assert_eq!(get(&mut fs, home, &[b'f', b'0' + i]), marked(i));
    }
    assert_eq!(get(&mut fs, docs, b"note"), b"inline only");

    let d2 = data(&mut fs);
    // Old pool, home and docs.
    assert_eq!(fs.reencrypt(1 << 20), Ok(3));
    assert_eq!(
        data(&mut fs) - d2,
        home_data,
        "home's data blocks, not cache's"
    );
    let left = gens(&mut fs);
    assert_eq!(left.len(), 3, "one per encrypted owner and the pool");
    assert_eq!(fs.tree().keys_mut().unwrap().key_gens(), left);
    let img = fs.into_device().into_image();
    let mut fs = open(img, Secret::Recovery(&rec)).unwrap();
    assert_eq!(get(&mut fs, cache, b"scratch"), marked(b'C'));
    assert_eq!(get(&mut fs, docs, b"later"), b"written with the new key");
    assert!(fs.volumes().unwrap().len() == 3 + fillers.len());
    assert_eq!(fs.tree().scrub().unwrap().bad_copies, 0);
}

#[test]
fn abandoned_volume_transaction_leaves_key_area_unchanged() {
    let rng = TestRng::new(21);
    let ks = Keystore::create(POOL, &RECOVERY, &mut rng.clone()).unwrap();
    let mut fs = Fs::create_sealed(MemDevice::new(162), POOL, DEV, false, ks, rng.boxed()).unwrap();
    let before = gens(&mut fs);

    let mut salt = [0; SALT_SIZE];
    rng.clone().fill(&mut salt).unwrap();
    let home = fs.create_volume(b"home", [2; 16], salt).unwrap();
    let file = fs.create_at(home, ROOT_OBJ, b"large", None).unwrap();
    assert_eq!(
        fs.write(home, file, 0, &vec![0x42; 1024 * 1024]),
        Err(FsError::PoolFull)
    );
    let image = fs.into_device().into_image();
    let mut reopened = open(image, Secret::Recovery(&RECOVERY)).unwrap();
    assert!(reopened.volumes().unwrap().is_empty());
    assert_eq!(gens(&mut reopened), before);
}

#[test]
fn volume_creation_rolls_back_if_key_generation_fails() {
    struct FailOnce {
        rng: TestRng,
        fail: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Entropy for FailOnce {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            if self.fail.swap(false, std::sync::atomic::Ordering::Relaxed) {
                return Err(EntropyError);
            }
            self.rng.fill(buf)
        }
    }

    let rng = TestRng::new(22);
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ks = Keystore::create(POOL, &RECOVERY, &mut rng.clone()).unwrap();
    let entropy = Box::new(FailOnce {
        rng: rng.clone(),
        fail: fail.clone(),
    });
    let mut fs = Fs::create_sealed(MemDevice::new(162), POOL, DEV, false, ks, entropy).unwrap();
    let before = fs.tree().scan().unwrap();
    let mut salt = [0; SALT_SIZE];
    rng.clone().fill(&mut salt).unwrap();
    fail.store(true, std::sync::atomic::Ordering::Relaxed);

    assert!(matches!(
        fs.create_volume(b"home", [2; 16], salt),
        Err(FsError::Tree(TreeError::Keys(_)))
    ));
    fs.tree().commit().unwrap();
    let mut reopened = open(fs.into_device().into_image(), Secret::Recovery(&RECOVERY)).unwrap();
    assert_eq!(reopened.tree().scan().unwrap(), before);
    assert!(reopened.volumes().unwrap().is_empty());
    assert_eq!(reopened.create_volume(b"home", [2; 16], salt), Ok(VolId(1)));
}

#[test]
fn crash_after_volume_key_area_before_superblock() {
    fn attempt(img: &MemDevice, cut: Option<u64>) -> (CrashDevice, u32) {
        let rng = TestRng::new(23);
        let (mut fs, _) = Fs::open_sealed(
            CrashDevice::from_image(img.clone()),
            false,
            Secret::Recovery(&RECOVERY),
            rng.boxed(),
        )
        .unwrap();
        let mut salt = [0; SALT_SIZE];
        rng.clone().fill(&mut salt).unwrap();
        let vol = fs.create_volume(b"pending", [3; 16], salt).unwrap();
        let generation = fs
            .tree()
            .keys_mut()
            .unwrap()
            .write_gen(Some(vol.0))
            .unwrap();
        if let Some(cut) = cut {
            fs.tree().pool().device_mut().unwrap().cut_power_after(cut);
        }
        assert_eq!(fs.commit().is_ok(), cut.is_none());
        (fs.into_device(), generation)
    }

    let mut fs = sealed_fs(23);
    let mut salt = [0; SALT_SIZE];
    TestRng::new(24).fill(&mut salt).unwrap();
    let before = fs.create_volume(b"existing", [1; 16], salt).unwrap();
    put(&mut fs, before, b"proof", b"existing data");
    let txg = fs.commit().unwrap();
    let image = fs.into_device();
    let (complete, generation) = attempt(&image, None);
    // Pool commit ends with: flush, superblock A, superblock B, flush.
    // Cut at the first superblock write. The key copies have been flushed.
    let cut = complete.ops() - 2;
    let (interrupted, _) = attempt(&image, Some(cut));
    assert!(!interrupted.is_powered());
    assert_eq!(interrupted.ops(), cut);
    let mut remounted = open(
        interrupted.durable_image().into_image(),
        Secret::Recovery(&RECOVERY),
    )
    .unwrap();
    assert_eq!(remounted.tree().pool().txg(), txg);
    assert_eq!(remounted.volumes().unwrap().len(), 1);
    assert_eq!(get(&mut remounted, before, b"proof"), b"existing data");
    assert!(gens(&mut remounted).contains(&generation));

    let mut complete = open(
        complete.durable_image().into_image(),
        Secret::Recovery(&RECOVERY),
    )
    .unwrap();
    assert_eq!(complete.volumes().unwrap().len(), 2);
}

fn salt(seed: u64) -> [u8; SALT_SIZE] {
    let mut salt = [0; SALT_SIZE];
    TestRng::new(seed).fill(&mut salt).unwrap();
    salt
}

/// Like `put`, over a file that may be there.
fn set(fs: &mut Fs<MemDevice>, v: VolId, name: &[u8], data: &[u8]) {
    match fs.lookup(v, ROOT_OBJ, name).unwrap() {
        Some(f) => {
            fs.write(v, f.obj, 0, data).unwrap();
        }
        None => put(fs, v, name, data),
    }
}

fn on_crash_device(img: &MemDevice, seed: u64) -> Fs<CrashDevice> {
    Fs::open_sealed(
        CrashDevice::from_image(img.clone()),
        false,
        Secret::Recovery(&RECOVERY),
        TestRng::new(seed).boxed(),
    )
    .unwrap()
    .0
}

/// Two volumes, one with a snapshot, every kind of block, and a third volume that is gone.
fn lived_in(seed: u64) -> (MemDevice, VolId, VolId) {
    let mut fs = sealed_fs(seed);
    let home = fs.create_volume(b"home", [1; 16], salt(31)).unwrap();
    let docs = fs.create_volume(b"docs", [2; 16], salt(32)).unwrap();
    put(&mut fs, home, b"a", &marked(b'a'));
    put(&mut fs, docs, b"b", b"small");
    fs.snapshot(home, b"before").unwrap();
    set(&mut fs, home, b"a", &marked(b'c'));
    let gone = fs.create_volume(b"gone", [3; 16], salt(33)).unwrap();
    put(&mut fs, gone, b"x", &marked(b'x'));
    fs.commit().unwrap();
    fs.remove_volume(gone).unwrap();
    fs.commit().unwrap();
    (fs.into_device(), home, docs)
}

/// Everything `lived_in` left is there, and both volumes and the pool can still be written.
fn check_lived_in(img: Vec<u8>, home: VolId, docs: VolId) -> Fs<MemDevice> {
    let mut fs = open(img, Secret::Recovery(&RECOVERY)).unwrap();
    assert_eq!(get(&mut fs, home, b"a"), marked(b'c'));
    assert_eq!(get(&mut fs, docs, b"b"), b"small");
    let sid = fs.snapshots(home).unwrap()[0].id;
    let old = fs.open_snapshot(home, sid).unwrap();
    assert_eq!(get(&mut fs, old, b"a"), marked(b'a'));
    set(&mut fs, home, b"new", &marked(b'n'));
    set(&mut fs, docs, b"new", b"n");
    fs.commit().unwrap();
    assert_eq!(get(&mut fs, home, b"new"), marked(b'n'));
    fs
}

/// TFS-024: the power goes at every write of a commit that makes a volume, with any part of the
/// unflushed writes on the disk. Whatever key that leaves, removing the unused ones never takes
/// one that a volume or a snapshot needs, and in the end none is left over.
#[test]
fn a_key_without_a_volume_goes_after_a_crash_and_no_other() {
    let (image, home, docs) = lived_in(41);
    let make = |cut: Option<u64>| {
        let mut fs = on_crash_device(&image, 42);
        fs.create_volume(b"pending", [4; 16], salt(34)).unwrap();
        let start = fs.tree().pool().device_mut().unwrap().ops();
        if let Some(cut) = cut {
            fs.tree().pool().device_mut().unwrap().cut_power_after(cut);
        }
        assert_eq!(fs.commit().is_ok(), cut.is_none());
        (fs.into_device(), start)
    };
    let (complete, start) = make(None);
    let mut rng = SimRng::new(43);
    let mut leftovers = 0;
    for cut in start..complete.ops() {
        let (dev, _) = make(Some(cut));
        for torn in [false, true] {
            let img = dev.crash_image(&mut rng, torn).into_image();
            let mut fs = check_lived_in(img, home, docs);
            let volumes = fs.volumes().unwrap().len();
            leftovers += usize::from(volumes == 2 && gens(&mut fs).len() == 5);
            for _ in 0..tfs::format::RING_SLOTS {
                fs.commit().unwrap();
            }
            fs.tree().retire_key_gens().unwrap();
            assert_eq!(gens(&mut fs).len(), 1 + volumes, "cut {cut}, torn {torn}");
            check_lived_in(fs.into_device().into_image(), home, docs);
        }
    }
    assert!(leftovers > 0, "no cut left a key without a volume");
}

/// The power goes at every write while the unused keys are removed.
#[test]
fn a_crash_while_keys_are_removed_loses_nothing() {
    let (image, home, docs) = lived_in(44);
    let mut fs = on_crash_device(&image, 45);
    for _ in 0..tfs::format::RING_SLOTS {
        fs.commit().unwrap();
    }
    let image = fs.into_device().durable_image();
    let retire = |cut: Option<u64>| {
        let mut fs = on_crash_device(&image, 46);
        let start = fs.tree().pool().device_mut().unwrap().ops();
        if let Some(cut) = cut {
            fs.tree().pool().device_mut().unwrap().cut_power_after(cut);
        }
        let removed = fs.tree().retire_key_gens();
        assert_eq!(removed.is_ok(), cut.is_none());
        assert!(cut.is_some() || removed == Ok(1));
        (fs.into_device(), start)
    };
    let (complete, start) = retire(None);
    assert!(complete.ops() > start);
    let mut rng = SimRng::new(47);
    for cut in start..complete.ops() {
        let (dev, _) = retire(Some(cut));
        for torn in [false, true, true, true] {
            let img = dev.crash_image(&mut rng, torn).into_image();
            check_lived_in(img, home, docs);
        }
    }
    check_lived_in(complete.durable_image().into_image(), home, docs);
}

/// A removed volume's key stays while a transaction that has the volume can still be mounted,
/// and while a superblock copy is damaged, which may hide one.
#[test]
fn an_unused_key_stays_while_there_is_doubt() {
    let (image, home, docs) = lived_in(48);
    let mut fs = check_lived_in(image.into_image(), home, docs);
    assert_eq!(fs.tree().retire_key_gens(), Ok(0), "still in the ring");
    for _ in 0..tfs::format::RING_SLOTS {
        fs.commit().unwrap();
    }
    let geometry = fs.tree().pool().label().geometry;
    let slot = tfs::format::Uberblock::slot_for(fs.tree().pool().txg());
    let mut img = fs.into_device().into_image();
    img[(geometry.ring_b.start as usize + slot as usize) * tfs::format::BLOCK_SIZE + 100] ^= 1;
    let mut fs = check_lived_in(img, home, docs);
    assert_eq!(gens(&mut fs).len(), 4);
    assert_eq!(fs.tree().retire_key_gens(), Ok(0), "a damaged superblock");
    for _ in 0..tfs::format::RING_SLOTS {
        fs.commit().unwrap();
    }
    assert_eq!(fs.tree().retire_key_gens(), Ok(1));
    check_lived_in(fs.into_device().into_image(), home, docs);
}

/// Volumes can come and go for ever: when the key table is full, the keys of removed ones make
/// room.
#[test]
fn a_full_key_table_makes_room() {
    let (image, home, docs) = lived_in(49);
    let mut fs = check_lived_in(image.into_image(), home, docs);
    for i in 0..MAX_ENTRIES as u64 + 40 {
        let vol = fs
            .create_volume(b"passing", [5; 16], salt(1000 + i))
            .unwrap_or_else(|e| panic!("volume {i}: {e:?}"));
        fs.commit().unwrap();
        fs.remove_volume(vol).unwrap();
        fs.commit().unwrap();
    }
    assert!(gens(&mut fs).len() <= MAX_ENTRIES);
    check_lived_in(fs.into_device().into_image(), home, docs);
}

/// `try_unlock` gives the device back after a wrong secret, unchanged, so a disk behind a
/// one-client driver can be tried again; the right secret then mounts it.
#[test]
fn try_unlock_returns_the_device_after_a_wrong_secret() {
    let mut fs = sealed_fs(31);
    let mut r = SimRng::new(31);
    let salt: [u8; 32] = core::array::from_fn(|_| r.next_u64() as u8);
    let home = fs.create_volume(b"home", [2; 16], salt).unwrap();
    put(&mut fs, home, b"diary", &marked(b'T'));
    fs.commit().unwrap();
    let image = fs.into_device().into_image();
    let limits = UnlockLimits::default();
    let mut dev = MemDevice::from_image(image.clone()).unwrap();
    for wrong in [Secret::Recovery(&[0x54; 32]), Secret::KeyFile(&RECOVERY)] {
        let Err((e, back)) = Fs::try_unlock(dev, false, wrong, limits, TestRng::new(32).boxed())
        else {
            panic!("a wrong secret mounted the pool");
        };
        assert_eq!(e, FsError::Tree(TreeError::Keys(KeysError::WrongSecret)));
        dev = back.expect("the device comes back after a key area error");
        assert!(
            dev.image() == &image[..],
            "a failed unlock wrote to the device"
        );
    }
    let (mut fs, _) = Fs::try_unlock(
        dev,
        false,
        Secret::Recovery(&RECOVERY),
        limits,
        TestRng::new(33).boxed(),
    )
    .unwrap();
    let home = fs.volume_by_name(b"home").unwrap().unwrap();
    assert_eq!(get(&mut fs, home, b"diary"), marked(b'T'));
    // `Pool::has_key_area` tells the two kinds apart without consuming the device.
    let mut dev = MemDevice::from_image(image.clone()).unwrap();
    assert!(
        tfs::pool::Pool::open(&mut dev)
            .unwrap()
            .0
            .has_key_area()
            .unwrap()
    );
    assert!(dev.image() == &image[..]);
    let mut plain = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, false)
        .unwrap()
        .into_device();
    assert!(
        !tfs::pool::Pool::open(&mut plain)
            .unwrap()
            .0
            .has_key_area()
            .unwrap()
    );
    // An unencrypted pool has no key area: a key area error, so the device comes back (the
    // caller then mounts it with `Fs::open`).
    let plain = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, false).unwrap();
    let r = Fs::try_unlock(
        plain.into_device(),
        false,
        Secret::Recovery(&RECOVERY),
        limits,
        TestRng::new(34).boxed(),
    );
    assert!(matches!(
        r,
        Err((
            FsError::Tree(TreeError::Keys(KeysError::NoKeyArea)),
            Some(_)
        ))
    ));
}

/// Reinstalling unencrypted over an encrypted pool (the Surface reinstall, 2026-12-19): the
/// new pool must not inherit the old key area, or it reads as encrypted and refuses to mount.
#[test]
fn unencrypted_pool_over_an_encrypted_one_mounts_and_leaves_no_key_area() {
    let mut fs = sealed_fs(7);
    fs.commit().unwrap();
    let img = fs.into_device().into_image();
    assert!(has_key_area(&img));

    let dev = MemDevice::from_image(img).unwrap();
    let mut fs = Fs::create(dev, [0x61; 16], [0x62; 16], false).unwrap();
    let mut r = SimRng::new(8);
    let salt: [u8; 32] = core::array::from_fn(|_| r.next_u64() as u8);
    let home = fs.create_volume(b"home", [4; 16], salt).unwrap();
    put(&mut fs, home, b"note", &marked(b'P'));
    fs.commit().unwrap();
    let img = fs.into_device().into_image();
    assert!(!has_key_area(&img), "old key area survived the format");

    let (mut fs, _) = Fs::open(MemDevice::from_image(img).unwrap(), false).unwrap();
    assert_eq!(get(&mut fs, home, b"note"), marked(b'P'));
}

fn has_key_area(img: &[u8]) -> bool {
    let (mut pool, _) =
        tfs::pool::Pool::open(MemDevice::from_image(img.to_vec()).unwrap()).unwrap();
    pool.has_key_area().unwrap()
}
