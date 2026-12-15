// SPDX-License-Identifier: MIT OR Apache-2.0
//! Quotas, reservations and the pool reserve (step 8d). A quota counts a volume and its
//! snapshots; a reservation sets space aside for one volume; the pool reserve keeps room so
//! that a full pool can always remove files and snapshots. See TFS_FORMAT.md "Volumes" and
//! TESTING.md.

use tfs::dev::sim::SimRng;
use tfs::dev::*;
use tfs::fs::*;
use tfs::space::DEFER_TXGS;
use tfs::tree::Key;

const POOL: [u8; 16] = [0x51; 16];
const DEV: [u8; 16] = [0x52; 16];

/// A test salt drawn from a seeded generator (a real volume's salt comes from a secure
/// random source).
fn salt(i: u8) -> [u8; SALT_SIZE] {
    let mut r = SimRng::new(u64::from(i));
    core::array::from_fn(|_| r.next_u64() as u8)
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

/// Appends of `len` bytes to one file, a commit each, until refused. Every refusal must come
/// from the write (admission) before anything changes, never from the commit. Returns the
/// bytes written and the error.
fn append_until_full(blocks: u64, chunk_log2: Option<u8>, len: usize) -> (u64, FsError) {
    let mut fs = Fs::create(MemDevice::new(blocks), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    let f = fs.create_at(v, ROOT_OBJ, b"f", chunk_log2).unwrap();
    fs.commit().unwrap();
    let data = vec![0xa5; len];
    let mut pos = 0u64;
    loop {
        let before = fs.tree().changes();
        match fs.write(v, f, pos, &data) {
            Ok(()) => {}
            Err(e) => {
                // Refused before it started: nothing changed, and the pool goes on.
                assert_eq!(fs.tree().changes(), before);
                fs.commit().unwrap();
                fs.unlink(v, ROOT_OBJ, b"f").unwrap();
                fs.commit().unwrap();
                return (pos, e);
            }
        }
        let c = fs.commit();
        assert!(
            c.is_ok(),
            "commit failed after admission: {c:?} (blocks {blocks}, chunk {chunk_log2:?}, \
             len {len}, at {pos})"
        );
        pos += len as u64;
    }
}

/// Admission counts copy-on-write: an append rewrites its whole chunk, and the commit
/// rewrites the path to it in both trees. For small and large appends, chunk sizes and pool
/// sizes, a full pool refuses the write (`PoolFull`) and never fails a commit.
#[test]
fn a_full_pool_refuses_writes_before_they_start() {
    for blocks in [1024, 2048] {
        for chunk in [None, Some(12), Some(16)] {
            for len in [700, 3000, 4096, 20_000, 65_536] {
                let (n, e) = append_until_full(blocks, chunk, len);
                assert_eq!(e, FsError::PoolFull, "{blocks} {chunk:?} {len}");
                assert!(n > 0, "{blocks} {chunk:?} {len}");
            }
        }
    }
}

/// A one-byte append to a large partial chunk writes the whole chunk again: a quota that
/// has room for the byte but not for the chunk refuses it.
#[test]
fn quota_counts_the_whole_rewritten_chunk() {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    let f = fs.create_at(v, ROOT_OBJ, b"f", None).unwrap();
    fs.write(v, f, 0, &[7; 100_000]).unwrap();
    fs.commit().unwrap();
    let used = fs.volume_space(v).unwrap().used;
    // Room for one data block and its nodes, not for 25 blocks of chunk.
    fs.set_volume_limits(v, used + 12, 0).unwrap();
    fs.commit().unwrap();
    assert_eq!(
        fs.write(v, f, 100_000, b"x"),
        Err(FsError::QuotaExceeded { vol: v })
    );
    // A new small file still fits.
    let g = fs.create_at(v, ROOT_OBJ, b"g", None).unwrap();
    fs.write(v, g, 0, &[1; 2000]).unwrap();
    fs.commit().unwrap();
}

/// A committed pool: volume 1 with `big` (100,000 bytes, 128 KiB chunks) and an empty
/// `small`, and an empty volume 2 for reservations.
fn admission_base() -> MemDevice {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    fs.create_volume(b"w", [2; 16], salt(2)).unwrap();
    let f = fs.create_at(v, ROOT_OBJ, b"big", None).unwrap();
    fs.write(v, f, 0, &[7; 100_000]).unwrap();
    fs.create_at(v, ROOT_OBJ, b"small", None).unwrap();
    fs.commit().unwrap();
    fs.into_device()
}

fn write_to(
    name: &'static [u8],
    pos: u64,
    len: usize,
) -> impl Fn(&mut Fs<MemDevice>, VolId) -> Result<(), FsError> {
    move |fs, v| {
        let f = fs.resolve(v, &[b"/", name].concat())?;
        fs.write(v, f, pos, &vec![9; len])
    }
}

/// A change tried on volume 1.
type Op = dyn Fn(&mut Fs<MemDevice>, VolId) -> Result<(), FsError>;

/// The smallest quota headroom (blocks over what the volume holds) that admits `op`.
fn quota_need(op: &Op) -> u64 {
    let img = admission_base();
    for d in 0..400 {
        let mut fs = Fs::open(img.clone(), false).unwrap().0;
        let v = VolId(1);
        let used = fs.volume_space(v).unwrap().used;
        fs.set_volume_limits(v, used + d, 0).unwrap();
        fs.commit().unwrap();
        match op(&mut fs, v) {
            Ok(()) => return d,
            Err(FsError::QuotaExceeded { .. }) => {}
            Err(e) => panic!("{e:?}"),
        }
    }
    panic!("never admitted");
}

/// The largest reservation for volume 2 that still admits `op` on volume 1 (`None`: no op,
/// the largest reservation the pool accepts).
fn max_reservation(op: Option<&Op>) -> u64 {
    let img = admission_base();
    let ok = |r: u64| {
        let mut fs = Fs::open(img.clone(), false).unwrap().0;
        if fs.set_volume_limits(VolId(2), 0, r).is_err() {
            return false;
        }
        fs.commit().unwrap();
        match &op {
            None => true,
            Some(op) => match op(&mut fs, VolId(1)) {
                Ok(()) => true,
                Err(FsError::PoolFull) => false,
                Err(e) => panic!("{e:?}"),
            },
        }
    };
    let (mut lo, mut hi) = (0, 4096);
    assert!(ok(lo));
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if ok(mid) { lo = mid } else { hi = mid }
    }
    lo
}

/// What admission charges, compared between changes: a changed chunk is charged whole
/// (wherever the change lies in it), a value small enough for its leaf takes no data block,
/// nodes count for the volume, and the pool also counts the pool tree's paths.
#[test]
fn admission_charges_whole_chunks_and_nodes() {
    let inline = quota_need(&write_to(b"small", 0, 500));
    let inline_max = quota_need(&write_to(b"small", 0, 1024));
    let one_block = quota_need(&write_to(b"small", 0, 1025));
    let at_start = quota_need(&write_to(b"big", 0, 1));
    let at_end = quota_need(&write_to(b"big", 100_000, 1));
    // Nodes are charged: two copies of at least the path to one leaf.
    assert!(inline >= 2, "{inline}");
    assert_eq!(inline_max, inline);
    assert_eq!(one_block, inline + 1);
    // 100,001 bytes: 25 blocks, whether the byte is at the start or past the end.
    assert_eq!(at_start, at_end);
    assert_eq!(at_end, inline + 25);
    // The pool counts the pool tree's nodes as well.
    // (A reservation is held only beyond what volume 2 already uses.)
    let w_used = {
        let mut fs = Fs::open(admission_base(), false).unwrap().0;
        fs.volume_space(VolId(2)).unwrap().used
    };
    let room = max_reservation(None) - w_used;
    let pool = room - max_reservation(Some(&write_to(b"small", 0, 500)));
    assert!(pool > inline, "{pool} {inline}");
}

/// Tree heights: 0 for an empty tree, 1 for a root leaf, more once it splits.
#[test]
fn tree_height_counts_levels() {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    fs.commit().unwrap();
    let root = Key::new(v.0, KIND_VOL_ROOT, 0);
    assert_eq!(fs.tree().height(None).unwrap(), 1);
    assert_eq!(fs.tree().height(Some(root)).unwrap(), 1);
    for i in 0..200 {
        fs.mkdir(v, ROOT_OBJ, &name(i)).unwrap();
    }
    assert_eq!(fs.tree().height(Some(root)).unwrap(), 2);
    fs.commit().unwrap();
    assert_eq!(fs.tree().height(Some(root)).unwrap(), 2);
    let mut t = tfs::tree::Tree::create(MemDevice::new(512), POOL, DEV, false).unwrap();
    assert_eq!(t.height(None).unwrap(), 0);
}

/// Pending values count when checking for contiguous room: on a fragmented pool, one large
/// transaction of chunk-sized values is refused before its commit could run out of
/// contiguous space, and its commit succeeds.
#[test]
fn a_large_transaction_on_a_fragmented_pool_commits() {
    let mut fs = Fs::create(MemDevice::new(2048), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    fs.commit().unwrap();
    // Fragment: 3-block files, every other one removed, and the frees released.
    let mut n = 0;
    while fs.tree().space().free_blocks() > 900 {
        let f = fs.create_at(v, ROOT_OBJ, &name(n), Some(12)).unwrap();
        fs.write(v, f, 0, &[0x81; 3 * 4096 - 100]).unwrap();
        n += 1;
        if n % 16 == 0 {
            fs.commit().unwrap();
        }
    }
    for i in (0..n).step_by(2) {
        fs.unlink(v, ROOT_OBJ, &name(i)).unwrap();
    }
    for _ in 0..=DEFER_TXGS {
        fs.commit().unwrap();
    }
    let mut big = 0;
    let e = loop {
        let r = fs
            .create_at(v, ROOT_OBJ, format!("big{big}").as_bytes(), Some(17))
            .and_then(|f| fs.write(v, f, 0, &[0x82; 128 * 1024]));
        match r {
            Ok(()) => big += 1,
            Err(e) => break e,
        }
    };
    assert_eq!(e, FsError::PoolFull);
    assert!(big > 0);
    fs.commit().unwrap();
}

/// A commit that still runs out of space (here: data inserted past admission, straight into
/// the volume's tree) fails with `PoolFull`, and is dropped with `discard`.
#[test]
fn a_commit_out_of_space_reports_pool_full() {
    let mut fs = Fs::create(MemDevice::new(1024), POOL, DEV, false).unwrap();
    let v = fs.create_volume(b"v", [1; 16], salt(1)).unwrap();
    fs.commit().unwrap();
    for i in 0..300u64 {
        fs.volume_tree(v)
            .insert_data(Key::new(1000 + i, 9, 0), &[0x83; 32 * 4096])
            .unwrap();
    }
    assert_eq!(fs.commit(), Err(FsError::PoolFull));
    fs.discard().unwrap();
    fs.commit().unwrap();
}
