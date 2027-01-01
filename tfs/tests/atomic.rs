// SPDX-License-Identifier: MIT OR Apache-2.0
//! Findings TFS-014..016 from John's external audit (2026-12-11): a failed call never leaves
//! part of itself in a commit, an empty write changes nothing, and `.` or a trailing `/` after
//! a file is refused. See TESTING.md.

use tfs::dev::sim::FaultDevice;
use tfs::dev::*;
use tfs::fs::*;
use tfs::tree::Key;

const POOL: [u8; 16] = [0x61; 16];
const DEV: [u8; 16] = [0x62; 16];
const V: VolId = VolId(1);

/// The volume's whole tree (keys and values).
fn scan<D: BlockDevice>(fs: &mut Fs<D>) -> Vec<(Key, Vec<u8>)> {
    fs.volume_tree(V).scan().unwrap()
}

/// A committed pool: a directory with a few files, one with four 4 KiB chunks.
fn base() -> MemDevice {
    let mut fs = Fs::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    assert_eq!(fs.create_volume(b"v", [1; 16], [2; SALT_SIZE]).unwrap(), V);
    let d = fs.mkdir(V, ROOT_OBJ, b"d").unwrap();
    let f = fs.create_at(V, d, b"f", Some(12)).unwrap();
    fs.write(V, f, 0, &[0x11; 4 * 4096]).unwrap();
    let g = fs.create_at(V, ROOT_OBJ, b"g", None).unwrap();
    fs.write(V, g, 0, b"small").unwrap();
    fs.commit().unwrap();
    fs.into_device()
}

/// The operations tried under faults; each changes several keys.
fn op<D: BlockDevice>(fs: &mut Fs<D>, which: usize) -> Result<(), FsError> {
    let d = fs.resolve(V, b"/d")?;
    let f = fs.resolve(V, b"/d/f")?;
    match which {
        // Partial first and last chunk, two whole chunks between.
        0 => fs.write(V, f, 1000, &[0x22; 3 * 4096]),
        1 => fs.truncate(V, f, 5000),
        2 => fs.rename(V, d, b"f", ROOT_OBJ, b"g"),
        3 => fs.unlink(V, d, b"f"),
        4 => fs.mkdir(V, d, b"e").map(|_| ()),
        5 => fs.link(V, ROOT_OBJ, b"h", f),
        _ => fs.create_at(V, d, b"n", None).map(|_| ()),
    }
}

/// TFS-014: with read errors injected on one block, or on every block from one on, each
/// operation either succeeds or fails without a trace: a commit after a failure either
/// carries none of it or is refused (`Aborted`), and a remount always shows the state before
/// the failed call. A write never aborts: it reads everything first.
#[test]
fn a_failed_call_never_becomes_partly_durable() {
    let img = base();
    let mut fs = Fs::open(img.clone(), false).unwrap().0;
    let before = scan(&mut fs);
    let data = fs.tree().space().region();
    let mut failed = Vec::new();
    for which in 0..7 {
        let mut n_failed = 0;
        for b in data.start..data.start + data.len {
            for wide in [false, true] {
                let dev = FaultDevice::new(img.clone());
                let (mut fs, _) = Fs::open(dev, false).unwrap();
                let end = if wide { data.start + data.len } else { b + 1 };
                for x in b..end {
                    fs.tree().pool().device_mut().unwrap().fail_reads(x);
                }
                let r = op(&mut fs, which);
                fs.tree().pool().device_mut().unwrap().clear();
                let what = format!("op {which}, faults from block {b} (wide {wide}): {r:?}");
                let expect: Vec<(Key, Vec<u8>)> = match r {
                    Ok(()) => {
                        // The super entry (next object number) is written at commit.
                        fs.commit().unwrap();
                        scan(&mut fs)
                    }
                    Err(_) => {
                        n_failed += 1;
                        match fs.commit() {
                            Err(FsError::Aborted) => {
                                assert_ne!(which, 0, "a write aborted: {what}");
                                // Dropped in memory, without a mount.
                                fs.discard().unwrap();
                                assert_eq!(scan(&mut fs), before, "discard: {what}");
                                before.clone()
                            }
                            Ok(_) => {
                                assert_eq!(scan(&mut fs), before, "{what}");
                                before.clone()
                            }
                            Err(e) => panic!("commit: {e:?}, {what}"),
                        }
                    }
                };
                let _ = fs.commit();
                let dev = fs.into_device().into_inner();
                let (mut fs, _) = Fs::open(dev, false).unwrap();
                assert_eq!(scan(&mut fs), expect, "after remount: {what}");
            }
        }
        failed.push(n_failed);
    }
    // The faults really hit: every operation failed somewhere.
    assert!(failed.iter().all(|&n| n > 0), "{failed:?}");
}

/// Like the test above, but the disk starts failing in the middle of the call: after the
/// first `n` reads every read fails, for every `n` until the call succeeds. A file spanning
/// several leaves is also written across all of them. Changes that fail half-way are
/// aborted, never committed in part; a write is never aborted.
#[test]
fn a_call_failing_half_way_leaves_nothing() {
    let img = {
        let mut fs = Fs::open(base(), false).unwrap().0;
        let f = fs.create_at(V, ROOT_OBJ, b"big", Some(12)).unwrap();
        fs.write(V, f, 0, &[0x44; 96 * 4096]).unwrap();
        fs.commit().unwrap();
        fs.into_device()
    };
    let (mut fs, _) = Fs::open(img.clone(), false).unwrap();
    let before = scan(&mut fs);
    let mut aborted = 0;
    for which in 0..9 {
        for n in 0.. {
            let (mut fs, _) = Fs::open(FaultDevice::new(img.clone()), false).unwrap();
            fs.tree().pool().device_mut().unwrap().fail_reads_after(n);
            let big = |fs: &mut Fs<_>, pos, len| {
                let f = fs.resolve(V, b"/big")?;
                fs.write(V, f, pos, &vec![0x55; len])
            };
            let res = match which {
                // Across all leaves of the file.
                7 => big(&mut fs, 2048, 94 * 4096),
                // Only its last leaf, far from the leaf with its inode.
                8 => big(&mut fs, 90 * 4096 + 100, 3 * 4096),
                _ => op(&mut fs, which),
            };
            fs.tree().pool().device_mut().unwrap().clear();
            let what = format!("op {which}, reads fail after {n}: {res:?}");
            let done = res.is_ok();
            let expect = match res {
                Ok(()) => {
                    fs.commit().unwrap();
                    scan(&mut fs)
                }
                Err(_) => match fs.commit() {
                    Err(FsError::Aborted) => {
                        assert!(![0, 7, 8].contains(&which), "a write aborted: {what}");
                        aborted += 1;
                        fs.discard().unwrap();
                        assert_eq!(scan(&mut fs), before, "discard: {what}");
                        fs.commit().unwrap();
                        before.clone()
                    }
                    Ok(_) => {
                        assert_eq!(scan(&mut fs), before, "{what}");
                        before.clone()
                    }
                    Err(e) => panic!("commit: {e:?}, {what}"),
                },
            };
            let dev = fs.into_device().into_inner();
            let (mut fs, _) = Fs::open(dev, false).unwrap();
            assert_eq!(scan(&mut fs), expect, "after remount: {what}");
            if done {
                break;
            }
            assert!(n < 100_000);
        }
    }
    // Some changes did fail half-way and were aborted.
    assert!(aborted > 0);
}

/// The audit's case: a read error in the second chunk of a write used to leave the first
/// chunk changed, and the next commit made it durable.
#[test]
fn write_with_a_bad_second_chunk_changes_nothing() {
    let img = base();
    let mut found = false;
    let data = {
        let mut fs = Fs::open(img.clone(), false).unwrap().0;
        fs.tree().space().region()
    };
    for b in data.start..data.start + data.len {
        let (mut fs, _) = Fs::open(FaultDevice::new(img.clone()), false).unwrap();
        let f = fs.resolve(V, b"/d/f").unwrap();
        fs.tree().pool().device_mut().unwrap().fail_reads(b);
        // Partial first and last chunk (both read).
        if fs.write(V, f, 100, &[0x33; 4096 + 200]).is_err() {
            found = true;
            fs.tree().pool().device_mut().unwrap().clear();
            fs.commit().unwrap();
            assert_eq!(fs.read(V, f, 0, 4 * 4096).unwrap(), vec![0x11; 4 * 4096]);
        }
    }
    assert!(found, "no block made the write fail");
}

/// TFS-015: an empty write changes neither size nor times, wherever it is aimed.
#[test]
fn empty_write_changes_nothing() {
    let mut fs = Fs::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    fs.create_volume(b"v", [1; 16], [2; SALT_SIZE]).unwrap();
    fs.set_time(5);
    let f = fs.create_at(V, ROOT_OBJ, b"f", None).unwrap();
    fs.set_time(9);
    let before = fs.stat(V, f).unwrap();
    fs.write(V, f, 11, b"").unwrap();
    fs.write(V, f, 0, b"").unwrap();
    assert_eq!(fs.stat(V, f).unwrap(), before);
    // The file must still be a file, and the position valid.
    let d = fs.mkdir(V, ROOT_OBJ, b"d").unwrap();
    assert_eq!(fs.write(V, d, 0, b""), Err(FsError::WrongType { obj: d }));
    assert_eq!(
        fs.write(V, f, MAX_FILE_SIZE + 1, b""),
        Err(FsError::FileTooLarge)
    );
}

/// TFS-016: as in Unix, `.` and a trailing `/` need a directory before them.
#[test]
fn dot_and_trailing_slash_need_a_directory() {
    let mut fs = Fs::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    fs.create_volume(b"v", [1; 16], [2; SALT_SIZE]).unwrap();
    let d = fs.mkdir(V, ROOT_OBJ, b"d").unwrap();
    let f = fs.create_at(V, d, b"f", None).unwrap();
    for ok in [&b"/d/f"[..], b"/d/./f", b"//d//f", b"/d/f/../f"] {
        let r = fs.resolve(V, ok);
        if ok == b"/d/f/../f" {
            assert_eq!(r, Err(FsError::NotADirectory { obj: f }));
        } else {
            assert_eq!(r, Ok(f), "{}", String::from_utf8_lossy(ok));
        }
    }
    for bad in [&b"/d/f/"[..], b"/d/f/.", b"/d/f//", b"/d/f/./"] {
        assert_eq!(
            fs.resolve(V, bad),
            Err(FsError::NotADirectory { obj: f }),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
    assert_eq!(fs.resolve(V, b"/d/").unwrap(), d);
    assert_eq!(fs.resolve(V, b"/d/.").unwrap(), d);
    assert_eq!(fs.resolve(V, b"/").unwrap(), ROOT_OBJ);
}

/// Pool-level changes (volumes, snapshots, limits) under the same rule: with the disk failing
/// after `n` reads, for every `n` until the call succeeds, a failed call is aborted or leaves
/// nothing, and a remount shows the pool as before it.
#[test]
fn pool_level_calls_failing_half_way_leave_nothing() {
    let img = {
        let mut fs = Fs::open(base(), false).unwrap().0;
        fs.snapshot(V, b"s1").unwrap();
        let g = fs.resolve(V, b"/g").unwrap();
        fs.write(V, g, 0, b"changed").unwrap();
        fs.snapshot(V, b"s2").unwrap();
        fs.into_device()
    };
    let (mut fs, _) = Fs::open(img.clone(), false).unwrap();
    let before = all(&mut fs);
    let sids: Vec<u64> = fs.snapshots(V).unwrap().iter().map(|s| s.id).collect();
    let mut failed = Vec::new();
    for which in 0..5 {
        let mut n_failed = 0;
        for n in 0.. {
            let (mut fs, _) = Fs::open(FaultDevice::new(img.clone()), false).unwrap();
            fs.tree().pool().device_mut().unwrap().fail_reads_after(n);
            let res = match which {
                0 => fs.create_volume(b"w", [3; 16], [4; SALT_SIZE]).map(|_| ()),
                1 => fs.remove_snapshot(V, sids[0]),
                2 => fs.rollback(V),
                3 => fs.set_volume_limits(V, 10_000, 100),
                _ => fs.remove_volume(V),
            };
            fs.tree().pool().device_mut().unwrap().clear();
            let what = format!("call {which}, reads fail after {n}: {res:?}");
            let done = res.is_ok();
            let expect = match res {
                Ok(()) => {
                    fs.commit().unwrap();
                    all(&mut fs)
                }
                Err(_) => match fs.commit() {
                    Err(FsError::Aborted) => {
                        n_failed += 1;
                        fs.discard().unwrap();
                        assert_eq!(all(&mut fs), before, "discard: {what}");
                        fs.commit().unwrap();
                        before.clone()
                    }
                    Ok(_) => {
                        n_failed += 1;
                        assert_eq!(all(&mut fs), before, "{what}");
                        before.clone()
                    }
                    Err(e) => panic!("commit: {e:?}, {what}"),
                },
            };
            let dev = fs.into_device().into_inner();
            let (mut fs, _) = Fs::open(dev, false).unwrap();
            assert_eq!(all(&mut fs), expect, "after remount: {what}");
            if done {
                break;
            }
            assert!(n < 100_000);
        }
        failed.push(n_failed);
    }
    // Every call failed for some `n`. (These calls read everything they need before they
    // change anything, so none fails half-way today; the abort rule guards later changes.)
    assert!(failed.iter().all(|&f| f > 0), "{failed:?}");
}

/// The pool's tree and the volume's (if it still exists), keys and values.
fn all<D: BlockDevice>(fs: &mut Fs<D>) -> Vec<(Key, Vec<u8>)> {
    let mut out = Vec::new();
    for k in fs
        .tree()
        .range_keys(Key::MIN, Key::MAX, usize::MAX)
        .unwrap()
    {
        match fs.tree().get(k) {
            Ok(v) => out.push((k, v.unwrap())),
            // A subtree's root pointer is not a value; its keys are listed below (the
            // volume's) or shared with it (snapshots).
            Err(tfs::tree::TreeError::IsSubtree) => out.push((k, b"subtree".to_vec())),
            Err(e) => panic!("{e:?}"),
        }
    }
    match fs.volume_tree(V).scan() {
        Ok(v) => out.extend(v),
        Err(tfs::tree::TreeError::NoSubtree) => {}
        Err(e) => panic!("{e:?}"),
    }
    out
}

/// What is refused before it begins leaves nothing to drop, so the caller may keep what it knows of the files.
#[test]
fn a_refused_call_changes_nothing() {
    let mut fs = Fs::open(base(), false).unwrap().0;
    assert!(!fs.is_changed());
    let d = fs.resolve(V, b"/d").unwrap();
    fs.mkdir(V, ROOT_OBJ, b"d").unwrap_err();
    fs.create_at(V, d, b"f", None).unwrap_err();
    fs.unlink(V, d, b"none").unwrap_err();
    fs.rmdir(V, ROOT_OBJ, b"d").unwrap_err();
    assert!(!fs.is_changed());
    fs.mkdir(V, ROOT_OBJ, b"e").unwrap();
    assert!(fs.is_changed());
    // Nor does one that is refused hide the change before it.
    fs.mkdir(V, ROOT_OBJ, b"d").unwrap_err();
    assert!(fs.is_changed());
    fs.commit().unwrap();
    assert!(!fs.is_changed());
    fs.mkdir(V, ROOT_OBJ, b"h").unwrap();
    fs.discard().unwrap();
    assert!(!fs.is_changed());
}
