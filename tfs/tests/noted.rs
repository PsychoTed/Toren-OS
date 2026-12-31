// SPDX-License-Identifier: MIT OR Apache-2.0
//! `Fs::note_changes`, which tells a file service what its clients may not go on believing.

use tfs::dev::MemDevice;
use tfs::dev::sim::SimRng;
use tfs::fs::{Fs, FsError, ROOT_OBJ};

/// Everything that changes an object or the names in it is noted, and nothing else is.
#[test]
fn changes_are_noted() {
    let mut fs = Fs::create(MemDevice::new(1024), [0x77; 16], [0x88; 16], false).unwrap();
    let mut rng = SimRng::new(1);
    let mut salt = || std::array::from_fn(|_| rng.next_u64() as u8);
    let vol = fs.create_volume(b"work", [2; 16], salt()).unwrap();
    let other = fs.create_volume(b"other", [3; 16], salt()).unwrap();
    fs.mkdir(vol, ROOT_OBJ, b"before").unwrap();
    assert!(fs.take_noted().is_empty());
    fs.note_changes(vol);
    let mut noted = |change: &dyn Fn(&mut Fs<_>) -> u64| {
        let node = change(&mut fs);
        let mut noted = fs.take_noted();
        noted.sort_unstable();
        noted.dedup();
        (node, noted)
    };
    let (folder, found) = noted(&|fs| fs.mkdir(vol, ROOT_OBJ, b"folder").unwrap());
    assert_eq!(found, [ROOT_OBJ, folder]);
    let (file, found) = noted(&|fs| fs.create_at(vol, folder, b"file", None).unwrap());
    assert_eq!(found, [folder, file]);
    let change = |f: &dyn Fn(&mut Fs<_>) -> Result<(), FsError>, fs: &mut Fs<_>| {
        f(fs).unwrap();
        0
    };
    let mut check = |f: &dyn Fn(&mut Fs<_>) -> Result<(), FsError>, expected: &[u64]| {
        assert_eq!(noted(&|fs| change(f, fs)).1, expected);
    };
    check(&|fs| fs.write(vol, file, 0, b"text"), &[file]);
    check(&|fs| fs.truncate(vol, file, 1), &[file]);
    check(
        &|fs| fs.link(vol, ROOT_OBJ, b"second", file),
        &[ROOT_OBJ, file],
    );
    check(
        &|fs| fs.rename(vol, folder, b"file", ROOT_OBJ, b"third"),
        &[ROOT_OBJ, folder, file],
    );
    check(&|fs| fs.unlink(vol, ROOT_OBJ, b"second"), &[ROOT_OBJ, file]);
    check(
        &|fs| fs.rmdir(vol, ROOT_OBJ, b"folder"),
        &[ROOT_OBJ, folder],
    );
    check(&|fs| fs.stat(vol, file).map(drop), &[]);
    check(&|fs| fs.commit().map(drop), &[]);
    check(&|fs| fs.mkdir(other, ROOT_OBJ, b"x").map(drop), &[]);
}
