// SPDX-License-Identifier: MIT OR Apache-2.0
//! Quotas, reservations and the pool reserve (step 8d). A quota counts a volume and its
//! snapshots; a reservation sets space aside for one volume; the pool reserve keeps room so
//! that a full pool can always remove files and snapshots. See TFS_FORMAT.md "Volumes" and
//! TESTING.md.

use tfs::dev::*;
use tfs::fs::*;
use tfs::space::DEFER_TXGS;
use tfs::tree::Key;

const POOL: [u8; 16] = [0x51; 16];
const DEV: [u8; 16] = [0x52; 16];

fn salt(i: u8) -> [u8; SALT_SIZE] {
    [i; SALT_SIZE]
}

fn name(i: u32) -> Vec<u8> {
    format!("f{i}").into_bytes()
}

/// Writes 64 KiB files (one per commit) until the pool or the quota refuses. Returns the
/// number written and the error that stopped it. Any other error fails the test.
fn fill<D: BlockDevice>(fs: &mut Fs<D>, v: VolId, from: u32) -> (u32, FsError) {
    let mut n = from;
    loop {
        let r = (|| {
            let f = fs.create_at(v, ROOT_OBJ, &name(n), Some(12))?;
            // Never all zeros: a zero chunk is a hole and takes no block.
            fs.write(v, f, 0, &[n as u8 | 0x80; 65_536])?;
            fs.commit().map(|_| ())
        })();
        match r {
            Ok(()) => n += 1,
            Err(e @ (FsError::PoolFull | FsError::QuotaExceeded { .. })) => {
                // The refused change may have left a name behind; drop it so the volume
                // matches what was written.
                if fs.lookup(v, ROOT_OBJ, &name(n)).unwrap().is_some() {
                    fs.unlink(v, ROOT_OBJ, &name(n)).unwrap();
                }
                fs.commit().unwrap();
                return (n - from, e);
            }
            Err(e) => panic!("file {n}: {e:?}"),
        }
        assert!(n < 10_000, "never refused");
    }
}

fn settle<D: BlockDevice>(fs: &mut Fs<D>) {
    for _ in 0..=DEFER_TXGS {
        fs.commit().unwrap();
    }
}

/// A pool filled to its reserve can still remove everything, one file per commit, and its
/// snapshot; the reserve covers the nodes the removals write while freed blocks wait out the
/// free delay. Afterwards every block comes back.
#[test]
fn full_pool_can_still_delete_one_by_one() {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, true).unwrap();
    settle(&mut fs);
    let empty = fs.tree().space().free_blocks();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    let (half, _) = fill(&mut fs, v, 0);
    assert!(half > 0);
    // Remove half, snapshot, refill: the pool is full of data that partly only the snapshot
    // holds.
    for i in 0..half / 2 {
        fs.unlink(v, ROOT_OBJ, &name(i)).unwrap();
    }
    settle(&mut fs);
    let s = fs.snapshot(v, b"s").unwrap();
    for i in half / 2..half {
        fs.unlink(v, ROOT_OBJ, &name(i)).unwrap();
    }
    settle(&mut fs);
    let (more, e) = fill(&mut fs, v, half);
    assert_eq!(e, FsError::PoolFull);
    assert!(more > 0);
    assert!(fs.tree().space().free_blocks() >= fs.pool_reserve() / 2);
    // Every removal commits, one at a time.
    fs.remove_snapshot(v, s).unwrap();
    fs.commit().unwrap();
    for i in half..half + more {
        fs.unlink(v, ROOT_OBJ, &name(i)).unwrap();
        fs.commit()
            .unwrap_or_else(|e| panic!("removing file {i}: {e:?}"));
    }
    settle(&mut fs);
    let left = fs.count_volume_space(v).unwrap();
    fs.remove_volume(v).unwrap();
    settle(&mut fs);
    assert_eq!(
        fs.tree().space().free_blocks(),
        empty,
        "{left} blocks were in use"
    );
}

/// The same, removing everything in one commit.
#[test]
fn full_pool_can_still_delete_at_once() {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, true).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    let (n, e) = fill(&mut fs, v, 0);
    assert_eq!(e, FsError::PoolFull);
    let s = fs.snapshot(v, b"s").unwrap();
    for i in 0..n {
        fs.unlink(v, ROOT_OBJ, &name(i)).unwrap();
    }
    fs.remove_snapshot(v, s).unwrap();
    fs.commit().unwrap();
    settle(&mut fs);
    // Room again.
    let (again, _) = fill(&mut fs, v, n);
    assert!(again + 2 >= n, "{again} < {n}");
}

/// A quota counts the volume and its snapshots. Changes that add data stop at it (over by at
/// most one change's metadata); removals are always allowed and give the room back.
#[test]
fn quota_counts_volume_and_snapshots() {
    let mut fs = Fs::create(MemDevice::new(8192), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    let w = fs.create_volume(b"w", [2; 16], salt(2)).unwrap();
    fs.set_volume_limits(v, 400, 0).unwrap();
    fs.commit().unwrap();
    let (n, e) = fill(&mut fs, v, 0);
    assert_eq!(e, FsError::QuotaExceeded { vol: v });
    let used = fs.volume_space(v).unwrap().used;
    assert!(used <= 400 + 16, "{used}");
    assert!(used + 2 * 17 > 400, "{used}: stopped early");
    // Another volume is not limited by it: it fills the pool.
    let (m, e) = fill(&mut fs, w, 0);
    assert_eq!(e, FsError::PoolFull);
    for i in 0..m {
        fs.unlink(w, ROOT_OBJ, &name(i)).unwrap();
    }
    fs.commit().unwrap();
    // Over quota: removals still work, and give room back.
    fs.set_volume_limits(v, 100, 0).unwrap();
    assert_eq!(
        fs.create_at(v, ROOT_OBJ, b"x", None),
        Err(FsError::QuotaExceeded { vol: v })
    );
    fs.set_volume_limits(v, 400, 0).unwrap();
    // A snapshot keeps the data: rewriting the files counts again.
    let s = fs.snapshot(v, b"s").unwrap();
    fs.unlink(v, ROOT_OBJ, &name(0)).unwrap();
    fs.commit().unwrap();
    let f1 = fs.lookup(v, ROOT_OBJ, &name(1)).unwrap().unwrap().obj;
    assert_eq!(
        fs.write(v, f1, 0, &[9; 65_536]),
        Err(FsError::QuotaExceeded { vol: v })
    );
    // Removing the snapshot gives f0's 16 data blocks back; removing one more file then
    // makes room for a new one.
    let before = fs.volume_space(v).unwrap().used;
    fs.remove_snapshot(v, s).unwrap();
    fs.commit().unwrap();
    let after = fs.volume_space(v).unwrap().used;
    assert!(after + 16 <= before, "{before} -> {after}");
    fs.unlink(v, ROOT_OBJ, &name(2)).unwrap();
    fs.commit().unwrap();
    assert!(fill(&mut fs, v, n).0 >= 1);
    // Limits survive a remount, and setting them (with changes pending) kept the count exact.
    fs.write(v, f1, 0, b"pending").unwrap();
    fs.set_volume_limits(v, 450, 0).unwrap();
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    let sp = fs.volume_space(v).unwrap();
    assert_eq!((sp.quota, sp.reservation), (450, 0));
    assert_eq!(sp.used, fs.count_volume_space(v).unwrap());
}

/// A reservation is space only its volume may take: another volume stops short of it, and
/// the volume can still write it.
#[test]
fn reservation_is_kept_for_its_volume() {
    let mut fs = Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap();
    let a = fs.create_volume(b"a", [1; 16], salt(1)).unwrap();
    let b = fs.create_volume(b"b", [2; 16], salt(2)).unwrap();
    assert_eq!(
        fs.set_volume_limits(a, 100, 200),
        Err(FsError::InvalidLimits)
    );
    assert_eq!(fs.set_volume_limits(a, 0, 1 << 40), Err(FsError::PoolFull));
    fs.set_volume_limits(a, 0, 600).unwrap();
    fs.commit().unwrap();
    assert_eq!(fill(&mut fs, b, 0).1, FsError::PoolFull);
    // b stopped before a's reservation: a can still write most of it (16 blocks per file plus
    // its nodes).
    let (n, _) = fill(&mut fs, a, 0);
    assert!(n * 17 >= 500, "a wrote only {n} files");
    // Byte layout of the limits.
    let raw = fs
        .tree()
        .get(Key::new(a.0, KIND_VOL_SPACE, 0))
        .unwrap()
        .unwrap();
    assert_eq!(u64::from_le_bytes(raw[16..24].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(raw[24..32].try_into().unwrap()), 600);
    // The allocator never ran dry: every refusal came from the limits.
    assert!(fs.tree().space().free_blocks() > 0);
}

/// Writes that are not committed yet count: one large transaction stops at the reserve too,
/// so its commit and a later removal both succeed.
#[test]
fn one_large_transaction_stops_at_the_reserve() {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    fs.commit().unwrap();
    let mut n = 0;
    let e = loop {
        let r = fs
            .create_at(v, ROOT_OBJ, &name(n), Some(12))
            .and_then(|f| fs.write(v, f, 0, &[0x80; 65_536]));
        match r {
            Ok(()) => n += 1,
            Err(e) => break e,
        }
        assert!(n < 1000);
    };
    assert_eq!(e, FsError::PoolFull);
    assert!(n > 10, "{n}");
    fs.commit().unwrap();
    for i in 0..=n {
        let _ = fs.unlink(v, ROOT_OBJ, &name(i));
    }
    fs.commit().unwrap();
}
