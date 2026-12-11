// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file system on a pool with key slots (format v0.14): each encrypted volume has its own key
//! generation, a volume with encryption off stays unencrypted across remounts, the system volume
//! is always encrypted, and the pool opens only with a slot's secret. See TESTING.md "Key slots".

use std::sync::{Arc, Mutex};

use tfs::crypto::{Entropy, EntropyError};
use tfs::dev::sim::SimRng;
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
