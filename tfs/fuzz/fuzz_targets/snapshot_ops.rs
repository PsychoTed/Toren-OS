// SPDX-License-Identifier: MIT OR Apache-2.0
//! Coverage-guided counterpart of the model test in tests/snapshots.rs: arbitrary writes,
//! snapshots, snapshot removal and rollbacks against a model, with commits and remounts on a
//! small device so that space runs out. Requirements: no panic; the volume and every snapshot
//! match the model; after an error a remount gives exactly the last committed transaction; and
//! when the run ends without error, removing the volume gives back every block.
#![no_main]

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use tfs::dev::MemDevice;
use tfs::fs::{Fs, FsError, ROOT_OBJ, SALT_SIZE, VolId};
use tfs::space::DEFER_TXGS;

#[derive(Debug, Arbitrary)]
enum Op {
    Write { file: u8, len: u16, fill: u8 },
    Remove { file: u8 },
    Snapshot,
    RemoveSnapshot { which: u8 },
    Rollback,
    Commit,
    Reopen,
}

#[derive(Debug, Arbitrary)]
struct Input {
    trim: bool,
    ops: Vec<Op>,
}

const POOL: [u8; 16] = [7; 16];
const DEV: [u8; 16] = [8; 16];
const SALT: [u8; SALT_SIZE] = [0x5a; SALT_SIZE];
const BLOCKS: u64 = 512;

type Files = BTreeMap<u8, Vec<u8>>;

#[derive(Debug, Clone, Default)]
struct Model {
    live: Files,
    snaps: BTreeMap<u64, Files>,
}

fn name(f: u8) -> [u8; 2] {
    [b'f', b'0' + f % 4]
}

fn files_match(fs: &mut Fs<MemDevice>, v: VolId, want: &Files) {
    let entries = fs.read_dir(v, ROOT_OBJ).expect("read_dir");
    assert_eq!(entries.len(), want.len());
    for (f, data) in want {
        let obj = fs
            .lookup(v, ROOT_OBJ, &name(*f))
            .expect("lookup")
            .expect("name")
            .obj;
        let got = fs.read(v, obj, 0, data.len() + 1).expect("read");
        assert!(got == *data, "file {f} differs from the model");
    }
}

fn same(fs: &mut Fs<MemDevice>, v: VolId, m: &Model) {
    files_match(fs, v, &m.live);
    let ids: Vec<u64> = fs
        .snapshots(v)
        .expect("snapshots")
        .iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, m.snaps.keys().copied().collect::<Vec<_>>());
    for (&sid, files) in &m.snaps {
        let h = fs.open_snapshot(v, sid).expect("open_snapshot");
        files_match(fs, h, files);
        fs.close_snapshot(h).expect("close");
    }
}

fn put(fs: &mut Fs<MemDevice>, v: VolId, f: u8, data: &[u8]) -> Result<(), FsError> {
    let obj = match fs.lookup(v, ROOT_OBJ, &name(f))? {
        Some(e) => e.obj,
        None => fs.create_at(v, ROOT_OBJ, &name(f), Some(12))?,
    };
    fs.truncate(v, obj, 0)?;
    fs.write(v, obj, 0, data)
}

fuzz_target!(|input: Input| {
    let mut fs = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, input.trim).expect("create");
    for _ in 0..=DEFER_TXGS {
        fs.commit().expect("commit");
    }
    let empty = fs.tree().space().free_blocks();
    let v = fs.create_volume(b"vol", [9; 16], SALT).expect("volume");
    fs.commit().expect("commit");
    let mut m = Model::default();
    let mut committed = m.clone();
    let mut n = 0u32;
    for op in input.ops.iter().take(120) {
        let r: Result<(), FsError> = match *op {
            Op::Write { file, len, fill } => {
                let d = vec![fill; len as usize % 20_000];
                m.live.insert(file % 4, d.clone());
                put(&mut fs, v, file % 4, &d)
            }
            Op::Remove { file } => {
                let r = fs.unlink(v, ROOT_OBJ, &name(file));
                if m.live.remove(&(file % 4)).is_none() {
                    assert_eq!(r, Err(FsError::NoSuchName));
                    Ok(())
                } else {
                    r
                }
            }
            Op::Snapshot => {
                n += 1;
                let sid = fs.tree().pool().next_txg();
                m.snaps.insert(sid, m.live.clone());
                fs.snapshot(v, format!("s{n}").as_bytes()).map(|got| {
                    assert_eq!(got, sid);
                    committed = m.clone();
                })
            }
            Op::RemoveSnapshot { which } => {
                let Some(&sid) = m.snaps.keys().nth(which as usize % m.snaps.len().max(1)) else {
                    continue;
                };
                m.snaps.remove(&sid);
                fs.remove_snapshot(v, sid)
            }
            Op::Rollback => match m.snaps.values().next_back() {
                Some(files) => {
                    m.live = files.clone();
                    fs.rollback(v)
                }
                None => {
                    assert_eq!(fs.rollback(v), Err(FsError::NoSuchSnapshot));
                    Ok(())
                }
            },
            Op::Commit => fs.commit().map(|_| committed = m.clone()),
            Op::Reopen => {
                fs = Fs::open(fs.into_device(), input.trim).expect("open").0;
                m = committed.clone();
                Ok(())
            }
        };
        if r.is_err() {
            // Full (or another error): a remount gives the last committed transaction.
            let (mut fs2, _) = Fs::open(fs.into_device(), input.trim).expect("open after error");
            same(&mut fs2, v, &committed);
            return;
        }
    }
    same(&mut fs, v, &m);
    fs.commit().expect("commit");
    let counted = fs.count_volume_space(v).expect("count");
    assert_eq!(
        fs.volume_space(v).expect("space").used,
        counted,
        "space counter"
    );
    fs.remove_volume(v).expect("remove_volume");
    for _ in 0..=DEFER_TXGS {
        fs.commit().expect("commit");
    }
    assert_eq!(fs.tree().space().free_blocks(), empty, "blocks lost");
});
