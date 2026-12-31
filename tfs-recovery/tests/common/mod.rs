// SPDX-License-Identifier: MIT OR Apache-2.0
//! Test images: an encrypted pool like the installer makes (a recovery slot, a password slot
//! and a `home` system volume), alone or in a GPT partition.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tfs::crypto::{Entropy, EntropyError};
use tfs::dev::MemDevice;
use tfs::dev::sim::SimRng;
use tfs::fs::{Fs, ROOT_OBJ, VolId, VolumeOptions};
use tfs::keys::{Argon2Params, Keystore, Secret};
use tfs::words;

#[path = "../../../user/gpt.rs"]
#[allow(clippy::all)]
mod gpt;

pub const RECOVERY: [u8; 32] = [7; 32];
pub const PASSWORD: &str = "correct horse battery";
/// 1 MiB of GPT and alignment before the partition, 1 MiB after it.
pub const DISK_BYTES: u64 = 34 << 20;

pub fn recovery_words() -> String {
    words::recovery_words(&RECOVERY).join(" ")
}

#[derive(Clone)]
struct TestRng(Arc<Mutex<SimRng>>);

impl Entropy for TestRng {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        let mut r = self.0.lock().unwrap();
        for b in buf.iter_mut() {
            *b = r.next_u64() as u8;
        }
        Ok(())
    }
}

/// The files every test image holds: (path, contents). Directories are made as needed.
pub fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("/a.txt", b"hello from Toren\n".to_vec()),
        ("/docs/notes.md", b"# Notes\n".to_vec()),
        (
            "/docs/deep/big.bin",
            (0..300_000u32).map(|i| (i * 7 + i / 251) as u8).collect(),
        ),
        ("/docs/empty", Vec::new()),
        // Not storable as is on every host: a newline, and a colon (Windows).
        ("/odd\nname:1.txt", b"odd\n".to_vec()),
    ]
}

/// What `/link` in every test image points at: nothing, outside the copy.
pub const LINK_TARGET: &str = "../../nowhere";

/// An encrypted pool of `blocks` 4 KiB blocks.
pub fn sealed_pool(blocks: u64) -> Vec<u8> {
    sealed_pool_then(blocks, |_, _| {})
}

/// The same after `change`, which gets the volume `home`.
pub fn sealed_pool_then(blocks: u64, change: impl FnOnce(&mut Fs<MemDevice>, VolId)) -> Vec<u8> {
    let mut rng = TestRng(Arc::new(Mutex::new(SimRng::new(5))));
    let pool = [1; 16];
    let mut ks = Keystore::create(pool, &RECOVERY, &mut rng).unwrap();
    ks.add_slot(
        Secret::Password(PASSWORD.as_bytes()),
        Some(Argon2Params::MIN),
        &mut rng,
    )
    .unwrap();
    let mut salt_rng = rng.clone();
    let mut fs = Fs::create_sealed(
        MemDevice::new(blocks),
        pool,
        [2; 16],
        false,
        ks,
        Box::new(rng),
    )
    .unwrap();
    fs.set_time(1_797_597_296_000_000_000);
    let opts = VolumeOptions {
        system: true,
        ..VolumeOptions::default()
    };
    // The name-hash salt from the seeded generator, like a real pool's from its RNG.
    let mut salt = [0u8; 32];
    salt_rng.fill(&mut salt).unwrap();
    let vol = fs.create_volume_with(b"home", [3; 16], salt, opts).unwrap();
    fs.commit().unwrap();
    for (path, data) in files() {
        let mut dir = ROOT_OBJ;
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        for d in &parts[..parts.len() - 1] {
            dir = match fs.lookup(vol, dir, d.as_bytes()).unwrap() {
                Some(e) => e.obj,
                None => fs.mkdir(vol, dir, d.as_bytes()).unwrap(),
            };
        }
        let f = fs
            .create_at(vol, dir, parts.last().unwrap().as_bytes(), None)
            .unwrap();
        if !data.is_empty() {
            fs.write(vol, f, 0, &data).unwrap();
        }
        fs.commit().unwrap();
    }
    fs.symlink(vol, ROOT_OBJ, b"link", LINK_TARGET.as_bytes())
        .unwrap();
    fs.commit().unwrap();
    change(&mut fs, vol);
    fs.commit().unwrap();
    fs.into_device().into_image()
}

struct Image(Vec<u8>);

impl gpt::Sectors for Image {
    fn sector_size(&self) -> u64 {
        512
    }
    fn sectors(&self) -> u64 {
        self.0.len() as u64 / 512
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let at = (lba * 512) as usize;
        buf.copy_from_slice(&self.0[at..at + buf.len()]);
        Ok(())
    }
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
        let at = (lba * 512) as usize;
        self.0[at..at + buf.len()].copy_from_slice(buf);
        Ok(())
    }
}

/// A disk with a GPT whose one partition (Toren TFS) holds an encrypted pool.
pub fn sealed_disk() -> Vec<u8> {
    let mut img = Image(vec![0; DISK_BYTES as usize]);
    let (first, last) = gpt::create(&mut img, [8; 16], [9; 16]).unwrap();
    let blocks = (last - first + 1) * 512 / 4096;
    let pool = sealed_pool(blocks);
    let at = (first * 512) as usize;
    img.0[at..at + pool.len()].copy_from_slice(&pool);
    img.0
}

/// Writes `bytes` to a fresh file under the target directory and returns its path.
pub fn write_temp(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let p = dir.join(format!("{name}-{}.img", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p
}
