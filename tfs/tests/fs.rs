// SPDX-License-Identifier: MIT OR Apache-2.0
//! Filer (steg 7b): läsa, skriva och korta av mot en modell, glesa filer, styckstorlekar,
//! strömavbrott och skrivförstärkning. Se TFS_FORMAT.md "Filer" och TESTING.md.

use std::collections::BTreeMap;

use proptest::prelude::*;
use tfs::dev::sim::{CrashDevice, SimRng};
use tfs::dev::*;
use tfs::fs::*;
use tfs::tree::{Key, MAX_VALUE};

const POOL: [u8; 16] = [0x77; 16];
const DEV: [u8; 16] = [0x88; 16];

/// The volume every test uses: the first one created in the pool.
const V: VolId = VolId(1);
/// The volume's name-hash salt (tests only; a real one is random).
const SALT: [u8; SALT_SIZE] = [0x5a; SALT_SIZE];

/// A pool with one volume (number 1), committed.
fn mkfs<D: BlockDevice>(dev: D, trim: bool) -> Result<Fs<D>, FsError> {
    let mut fs = Fs::create(dev, POOL, DEV, trim)?;
    assert_eq!(fs.create_volume(b"vol", [9; 16], SALT)?, V);
    fs.commit()?;
    Ok(fs)
}

/// Modell: objekt → innehåll.
type Model = BTreeMap<u64, Vec<u8>>;

fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut r = SimRng::new(seed);
    (0..len).map(|_| r.next_u64() as u8).collect()
}

fn model_write(f: &mut Vec<u8>, pos: usize, data: &[u8]) {
    // An empty write changes nothing, also past the end (TFS-015).
    if data.is_empty() {
        return;
    }
    if f.len() < pos + data.len() {
        f.resize(pos + data.len(), 0);
    }
    f[pos..pos + data.len()].copy_from_slice(data);
}

fn assert_file<D: BlockDevice>(fs: &mut Fs<D>, obj: u64, want: &[u8]) {
    assert_eq!(
        fs.stat(V, obj).unwrap().size,
        want.len() as u64,
        "obj {obj}"
    );
    let got = fs.read(V, obj, 0, want.len() + 10).unwrap();
    assert!(got == want, "obj {obj}: innehållet skiljer sig");
}

fn assert_same<D: BlockDevice>(fs: &mut Fs<D>, m: &Model) {
    for (obj, want) in m {
        assert_file(fs, *obj, want);
    }
}

/// Lagrade stycken för ett objekt: (position, längd).
fn chunks<D: BlockDevice>(fs: &mut Fs<D>, obj: u64) -> Vec<(u64, usize)> {
    fs.volume_tree(V)
        .range(
            Key::new(obj, KIND_DATA, 0),
            Key::new(obj, KIND_DATA, u64::MAX),
            usize::MAX,
        )
        .unwrap()
        .into_iter()
        .map(|(k, v)| (k.off, v.len()))
        .collect()
}

// ---------------------------------------------------------------- grunder

#[test]
fn create_write_read_reopen() {
    let mut fs = mkfs(MemDevice::new(4096), false).unwrap();
    fs.set_time(1_000);
    let a = fs.create_file(V, None).unwrap();
    let b = fs.create_file(V, Some(12)).unwrap();
    assert_eq!((a, b), (FIRST_OBJ, FIRST_OBJ + 1));
    let da = bytes(1, 300_000);
    let db = bytes(2, 9_000);
    fs.set_time(2_000);
    fs.write(V, a, 0, &da).unwrap();
    fs.write(V, b, 0, &db).unwrap();
    assert_file(&mut fs, a, &da);
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_file(&mut fs, a, &da);
    assert_file(&mut fs, b, &db);
    let ino = fs.stat(V, a).unwrap();
    assert_eq!(
        (
            ino.kind,
            ino.chunk_log2,
            ino.nlink,
            ino.btime_ns,
            ino.mtime_ns
        ),
        (ObjKind::File, DEFAULT_CHUNK_LOG2, 0, 1_000, 2_000)
    );
    // Objektnumren fortsätter efter ommonteringen.
    assert_eq!(fs.create_file(V, None).unwrap(), FIRST_OBJ + 2);
}

#[test]
fn reads_past_end_and_partial() {
    let mut fs = mkfs(MemDevice::new(1024), false).unwrap();
    let f = fs.create_file(V, Some(12)).unwrap();
    let d = bytes(3, 10_000);
    fs.write(V, f, 0, &d).unwrap();
    assert_eq!(fs.read(V, f, 10_000, 5).unwrap(), Vec::<u8>::new());
    assert_eq!(fs.read(V, f, u64::MAX, 5).unwrap(), Vec::<u8>::new());
    assert_eq!(fs.read(V, f, 9_998, 100).unwrap(), d[9_998..]);
    assert_eq!(fs.read(V, f, 4_090, 20).unwrap(), d[4_090..4_110]);
    assert_eq!(fs.read(V, f, 0, 0).unwrap(), Vec::<u8>::new());
}

/// TFS-017: reads into the caller's buffer across holes, partial chunks, unstored trailing zeros
/// and the end of the file, and leaves the rest of the buffer alone.
#[test]
fn read_into_callers_buffer() {
    let mut fs = mkfs(MemDevice::new(1024), false).unwrap();
    let f = fs.create_file(V, Some(12)).unwrap();
    let d = bytes(4, 5_000);
    // Chunk 0 is a hole, chunk 1 holds data then (unstored) zeros, chunk 2 holds the tail.
    fs.write(V, f, 4_096 + 100, &d[..1_000]).unwrap();
    fs.write(V, f, 8_192 + 10, &d[1_000..1_100]).unwrap();
    let size = 8_192 + 110;
    let mut want = vec![0u8; size];
    want[4_196..5_196].copy_from_slice(&d[..1_000]);
    want[8_202..8_302].copy_from_slice(&d[1_000..1_100]);

    let mut buf = vec![0xaa; size + 50];
    assert_eq!(fs.read_into(V, f, 0, &mut buf).unwrap(), size);
    assert_eq!(buf[..size], want[..]);
    assert!(
        buf[size..].iter().all(|&b| b == 0xaa),
        "past the count is untouched"
    );

    for (pos, len) in [
        (0, 10),
        (4_090, 20),
        (4_190, 10),
        (5_190, 3_100),
        (8_300, 64),
        (8_301, 1),
    ] {
        let mut buf = vec![0xaa; len];
        let n = fs.read_into(V, f, pos as u64, &mut buf).unwrap();
        let e = (pos + len).min(size);
        assert_eq!(n, e - pos, "pos {pos} len {len}");
        assert_eq!(buf[..n], want[pos..e], "pos {pos} len {len}");
        assert_eq!(fs.read(V, f, pos as u64, len).unwrap(), want[pos..e]);
    }
    let mut buf = [0xaa; 8];
    assert_eq!(fs.read_into(V, f, size as u64, &mut buf).unwrap(), 0);
    assert_eq!(fs.read_into(V, f, u64::MAX, &mut buf).unwrap(), 0);
    assert_eq!(fs.read_into(V, f, 0, &mut []).unwrap(), 0);
    assert_eq!(buf, [0xaa; 8]);
    assert_eq!(
        fs.read_into(V, 99, 0, &mut buf),
        Err(FsError::NotFound { obj: 99 })
    );
    // Holes are skipped by range, so a chunk key that is not chunk-aligned is now seen: an error.
    fs.volume_tree(V)
        .insert(Key::new(f, KIND_DATA, 100), &[1])
        .unwrap();
    assert_eq!(
        fs.read_into(V, f, 0, &mut [0; 200]),
        Err(FsError::InvalidChunk { obj: f, pos: 100 })
    );
}

#[test]
fn errors() {
    let mut fs = mkfs(MemDevice::new(1024), false).unwrap();
    assert_eq!(fs.stat(V, 99), Err(FsError::NotFound { obj: 99 }));
    assert_eq!(fs.create_file(V, Some(11)), Err(FsError::InvalidChunkSize));
    assert_eq!(fs.create_file(V, Some(18)), Err(FsError::InvalidChunkSize));
    let f = fs.create_file(V, None).unwrap();
    assert_eq!(
        fs.write(V, f, MAX_FILE_SIZE - 1, &[1, 2]),
        Err(FsError::FileTooLarge)
    );
    assert_eq!(fs.write(V, f, u64::MAX, &[1]), Err(FsError::FileTooLarge));
    for pos in [u64::MAX - 1, u64::MAX - 5000, MAX_FILE_SIZE] {
        assert_eq!(fs.write(V, f, pos, &[1]), Err(FsError::FileTooLarge));
    }
    assert_eq!(
        fs.truncate(V, f, MAX_FILE_SIZE + 1),
        Err(FsError::FileTooLarge)
    );
    // Precis vid gränsen går det.
    fs.write(V, f, MAX_FILE_SIZE - 1, &[7]).unwrap();
    assert_eq!(fs.stat(V, f).unwrap().size, MAX_FILE_SIZE);
    assert_eq!(fs.read(V, f, MAX_FILE_SIZE - 1, 10).unwrap(), vec![7]);
}

/// En skrivning långt bort ger ett hål: bara det skrivna stycket lagras, resten läses som nollor.
/// Ett stycke som blir bara nollor tas bort, och avslutande nollor lagras inte.
#[test]
fn sparse_files_and_zero_chunks() {
    let mut fs = mkfs(MemDevice::new(1024), false).unwrap();
    let f = fs.create_file(V, None).unwrap();
    let far = 1u64 << 40;
    fs.write(V, f, far, b"hej").unwrap();
    assert_eq!(fs.stat(V, f).unwrap().size, far + 3);
    assert_eq!(chunks(&mut fs, f), vec![(far, 3)]);
    assert_eq!(fs.read(V, f, far - 2, 10).unwrap(), b"\0\0hej");
    assert_eq!(fs.read(V, f, 12345, 4).unwrap(), vec![0; 4]);
    // Nollor efter data lagras inte.
    fs.write(V, f, 0, &[5, 0, 0, 0]).unwrap();
    assert_eq!(chunks(&mut fs, f)[0], (0, 1));
    // Ett stycke som skrivs över med nollor försvinner.
    fs.write(V, f, far, &[0, 0, 0]).unwrap();
    assert_eq!(chunks(&mut fs, f), vec![(0, 1)]);
    assert_eq!(fs.stat(V, f).unwrap().size, far + 3);
}

/// Små stycken ligger i lövet, stora i datablock, och båda läses likadant.
#[test]
fn small_chunks_inline_large_in_data_blocks() {
    let mut fs = mkfs(MemDevice::new(1024), false).unwrap();
    let f = fs.create_file(V, None).unwrap();
    fs.write(V, f, 0, &bytes(4, MAX_VALUE)).unwrap();
    fs.commit().unwrap();
    let before = fs.tree().stats().data_written;
    assert_eq!(before, 0, "ett litet stycke ska ligga i lövet");
    fs.write(V, f, MAX_VALUE as u64, &[1]).unwrap();
    fs.commit().unwrap();
    assert_eq!(fs.tree().stats().data_written, 1);
    let mut want = bytes(4, MAX_VALUE);
    want.push(1);
    assert_file(&mut fs, f, &want);
}

#[test]
fn truncate_shrink_then_grow_gives_zeros() {
    let mut fs = mkfs(MemDevice::new(2048), false).unwrap();
    for log2 in [12u8, 14, 17] {
        let f = fs.create_file(V, Some(log2)).unwrap();
        let d = bytes(log2 as u64, 400_000);
        fs.write(V, f, 0, &d).unwrap();
        fs.truncate(V, f, 150_001).unwrap();
        let mut want = d[..150_001].to_vec();
        assert_file(&mut fs, f, &want);
        // Inga stycken efter den nya storleken.
        let cs = 1u64 << log2;
        for (pos, len) in chunks(&mut fs, f) {
            assert!(pos + len as u64 <= 150_001, "log2 {log2}: stycke vid {pos}");
            assert_eq!(pos % cs, 0);
        }
        fs.truncate(V, f, 300_000).unwrap();
        want.resize(300_000, 0);
        assert_file(&mut fs, f, &want);
        fs.truncate(V, f, 0).unwrap();
        assert_eq!(chunks(&mut fs, f), vec![]);
        assert_file(&mut fs, f, &[]);
    }
}

/// TFS-029: in steps a file gets as small as at once, and each step takes no more than it may.
#[test]
fn truncate_in_steps() {
    let mut fs = mkfs(MemDevice::new(4096), false).unwrap();
    for log2 in [12u8, 14, 17] {
        let cs = 1u64 << log2;
        for size in [0, 1, cs, 150_001, 399_999, 400_000, 500_000] {
            for max in [0, cs, 100_000, 1 << 20] {
                let f = fs.create_file(V, Some(log2)).unwrap();
                let mut want = bytes(log2 as u64, 400_000);
                fs.write(V, f, 0, &want).unwrap();
                let mut steps = 0;
                loop {
                    let before = fs.stat(V, f).unwrap().size;
                    let done = fs.truncate_step(V, f, size, max).unwrap();
                    let now = fs.stat(V, f).unwrap().size;
                    assert!(before.saturating_sub(now) <= max.max(cs));
                    assert_eq!(done, now == size);
                    steps += 1;
                    if done {
                        break;
                    }
                    assert!(now < before && now > size);
                    want.truncate(now as usize);
                    assert_file(&mut fs, f, &want);
                }
                let taken = 400_000u64.saturating_sub(size);
                assert!(steps <= taken.div_ceil(max.max(cs)) + 1);
                want.resize(size as usize, 0);
                assert_file(&mut fs, f, &want);
                for (pos, len) in chunks(&mut fs, f) {
                    assert!(pos + len as u64 <= size);
                }
                fs.remove_object(V, f).unwrap();
                for _ in 0..40 {
                    fs.commit().unwrap();
                }
            }
        }
    }
}

/// Holes are not counted: a file that says it is huge takes a step for each piece it has.
#[test]
fn steps_skip_holes() {
    let mut fs = mkfs(MemDevice::new(2048), false).unwrap();
    let f = fs.create_file(V, Some(12)).unwrap();
    for at in [0, 1 << 30, 1 << 50, (1 << 61) + 5] {
        fs.write(V, f, at, b"x").unwrap();
    }
    fs.truncate(V, f, 1 << 62).unwrap();
    let mut steps = 1;
    while !fs.truncate_step(V, f, 0, 1 << 20).unwrap() {
        steps += 1;
    }
    assert!(steps <= 5, "{steps} steps");
    assert_eq!(chunks(&mut fs, f), vec![]);
    // Nothing but a hole.
    fs.truncate(V, f, 1 << 62).unwrap();
    assert_eq!(fs.truncate_step(V, f, 7, 1), Ok(true));
}

#[test]
fn content_is_removed_from_the_start() {
    let mut fs = mkfs(MemDevice::new(2048), false).unwrap();
    let f = fs.create_file(V, Some(12)).unwrap();
    let data = bytes(1, 700 * 4096);
    fs.write(V, f, 0, &data).unwrap();
    fs.commit().unwrap();
    // Rounded up to whole chunks, and at least one.
    for (max, taken) in [(0, 1), (4097, 2), (300 * 4096, 300)] {
        assert_eq!(fs.remove_content(V, f, max), Ok(taken * 4096));
    }
    assert_eq!(chunks(&mut fs, f)[0].0, 303 * 4096);
    assert_eq!(chunks(&mut fs, f).len(), 397);
    assert_eq!(fs.stat(V, f).unwrap().size, data.len() as u64);
    assert_eq!(fs.remove_content(V, f, u64::MAX), Ok(397 * 4096));
    assert_eq!(fs.remove_content(V, f, u64::MAX), Ok(0));
    assert_eq!(chunks(&mut fs, f), vec![]);
}

/// Att ta bort ett objekt tar bort inod och innehåll och lämnar tillbaka allt utrymme efter
/// fördröjningen, utan att datablocken läses.
#[test]
fn remove_object_frees_everything() {
    let dev = CountingDevice::new(MemDevice::new(4096));
    let mut fs = mkfs(dev, false).unwrap();
    let empty = fs.tree().space().free_blocks() + fs.tree().space().pending_blocks();
    let f = fs.create_file(V, None).unwrap();
    fs.write(V, f, 0, &bytes(5, 2_000_000)).unwrap();
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    fs.tree().pool().device_mut().unwrap().reset_stats();
    fs.remove_object(V, f).unwrap();
    let read = fs.tree().pool().device_ref().stats().blocks_read;
    assert!(
        read < 40,
        "borttagningen läste {read} block (datat är 489 block)"
    );
    assert_eq!(fs.stat(V, f), Err(FsError::NotFound { obj: f }));
    assert_eq!(chunks(&mut fs, f), vec![]);
    for _ in 0..=tfs::space::DEFER_TXGS {
        fs.commit().unwrap();
    }
    let now = fs.tree().space().free_blocks() + fs.tree().space().pending_blocks();
    // Det tomma filsystemet hade en tom rot; huvudposten ligger kvar i samma löv.
    assert!(now + 4 >= empty && now <= empty, "{now} mot {empty}");
}

/// En manipulerad inod (giltig checksumma, fel innehåll) ger fel, aldrig panik.
#[test]
fn invalid_inode_and_chunk_are_errors() {
    let mut fs = mkfs(MemDevice::new(1024), false).unwrap();
    let f = fs.create_file(V, Some(12)).unwrap();
    let good = fs.stat(V, f).unwrap().encode();
    let mut bad = Vec::new();
    for (i, v) in [(0, 9u8), (1, 7), (2, 11), (2, 18), (3, 2), (40, 1), (63, 1)] {
        let mut b = good;
        b[i] = v;
        bad.push(b.to_vec());
    }
    let mut big = good;
    big[8..16].copy_from_slice(&(MAX_FILE_SIZE + 1).to_le_bytes());
    bad.push(big.to_vec());
    bad.push(good[..63].to_vec());
    for b in bad {
        fs.volume_tree(V)
            .insert(Key::new(f, KIND_INODE, 0), &b)
            .unwrap();
        assert_eq!(
            fs.stat(V, f),
            Err(FsError::InvalidInode { obj: f }),
            "{b:?}"
        );
        assert_eq!(fs.read(V, f, 0, 1), Err(FsError::InvalidInode { obj: f }));
    }
    fs.volume_tree(V)
        .insert(Key::new(f, KIND_INODE, 0), &good)
        .unwrap();
    fs.truncate(V, f, 10_000).unwrap();
    // Ett stycke längre än styckstorleken (4 KiB).
    fs.volume_tree(V)
        .insert_data(Key::new(f, KIND_DATA, 0), &[1; 5000])
        .unwrap();
    assert_eq!(
        fs.read(V, f, 0, 10),
        Err(FsError::InvalidChunk { obj: f, pos: 0 })
    );
    // Trasig huvudpost: monteringen vägrar.
    fs.commit().unwrap();
    fs.volume_tree(V)
        .insert(Key::new(META_OBJ, KIND_META, 0), b"nej")
        .unwrap();
    fs.tree().commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.stat(V, ROOT_OBJ), Err(FsError::InvalidVolume { vol: V }));
}

/// Inodens byte-positioner låses mot TFS_FORMAT.md "Filer".
#[test]
fn inode_layout_matches_spec() {
    let ino = Inode {
        kind: ObjKind::File,
        chunk_log2: 14,
        nlink: 0x0102_0304,
        size: 0x1122_3344_5566,
        mtime_ns: 7,
        ctime_ns: 8,
        btime_ns: 9,
        permissions: None,
    };
    let b = ino.encode();
    assert_eq!(&b[0..4], &[1, 1, 14, 0]);
    assert_eq!(&b[4..8], &0x0102_0304u32.to_le_bytes());
    assert_eq!(&b[8..16], &0x1122_3344_5566u64.to_le_bytes());
    assert_eq!(&b[16..24], &7u64.to_le_bytes());
    assert_eq!(&b[24..32], &8u64.to_le_bytes());
    assert_eq!(&b[32..40], &9u64.to_le_bytes());
    assert!(b[40..].iter().all(|&x| x == 0));
    assert_eq!(Inode::decode(&b), Some(ino));
}

// ---------------------------------------------------------------- modell

#[derive(Debug, Clone)]
enum Op {
    Create {
        log2: u8,
    },
    Write {
        file: usize,
        pos: u32,
        len: u32,
        seed: u64,
    },
    Truncate {
        file: usize,
        size: u32,
    },
    Read {
        file: usize,
        pos: u32,
        len: u32,
    },
    Remove {
        file: usize,
    },
    Commit,
    Reopen,
}

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    // Positioner upp till ~600 KiB: flera stycken även med 128 KiB, och stycke- och
    // blockgränser träffas ofta med små stycken.
    let op = prop_oneof![
        1 => (12u8..=17).prop_map(|log2| Op::Create { log2 }),
        6 => (0..4usize, 0..600_000u32, 0..70_000u32, any::<u64>())
            .prop_map(|(file, pos, len, seed)| Op::Write { file, pos, len, seed }),
        2 => (0..4usize, 0..650_000u32).prop_map(|(file, size)| Op::Truncate { file, size }),
        2 => (0..4usize, 0..650_000u32, 0..200_000u32)
            .prop_map(|(file, pos, len)| Op::Read { file, pos, len }),
        1 => (0..4usize).prop_map(|file| Op::Remove { file }),
        1 => Just(Op::Commit),
        1 => Just(Op::Reopen),
    ];
    prop::collection::vec(op, 1..60)
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: ProptestConfig::default().cases.min(64),
        ..ProptestConfig::default()
    })]

    /// Filer med olika styckstorlekar mot en modell, med bekräftelser och ommonteringar.
    #[test]
    fn files_match_model(ops in arb_ops(), trim in any::<bool>()) {
        let mut fs = mkfs(MemDevice::new(16_384), trim).unwrap();
        let mut m = Model::new();
        let mut committed = Model::new();
        let pick = |m: &Model, i: usize| m.keys().nth(i % m.len().max(1)).copied();
        for op in ops {
            match op {
                Op::Create { log2 } => {
                    let f = fs.create_file(V, Some(log2)).unwrap();
                    m.insert(f, Vec::new());
                }
                Op::Write { file, pos, len, seed } => {
                    let Some(f) = pick(&m, file) else { continue };
                    let d = bytes(seed, len as usize);
                    fs.write(V, f, pos as u64, &d).unwrap();
                    model_write(m.get_mut(&f).unwrap(), pos as usize, &d);
                }
                Op::Truncate { file, size } => {
                    let Some(f) = pick(&m, file) else { continue };
                    fs.truncate(V, f, size as u64).unwrap();
                    m.get_mut(&f).unwrap().resize(size as usize, 0);
                }
                Op::Read { file, pos, len } => {
                    let Some(f) = pick(&m, file) else { continue };
                    let got = fs.read(V, f, pos as u64, len as usize).unwrap();
                    let c = &m[&f];
                    let s = (pos as usize).min(c.len());
                    let e = (pos as usize + len as usize).min(c.len());
                    prop_assert!(got == c[s..e]);
                    let mut buf = vec![0xaa; len as usize];
                    let n = fs.read_into(V, f, pos as u64, &mut buf).unwrap();
                    prop_assert_eq!(n, e - s);
                    prop_assert!(buf[..n] == c[s..e]);
                }
                Op::Remove { file } => {
                    let Some(f) = pick(&m, file) else { continue };
                    fs.remove_object(V, f).unwrap();
                    m.remove(&f);
                    prop_assert_eq!(fs.stat(V, f), Err(FsError::NotFound { obj: f }));
                }
                Op::Commit => {
                    fs.commit().unwrap();
                    committed = m.clone();
                }
                Op::Reopen => {
                    fs = Fs::open(fs.into_device(), trim).unwrap().0;
                    m = committed.clone();
                }
            }
        }
        assert_same(&mut fs, &m);
        fs.commit().unwrap();
        let (mut fs, _) = Fs::open(fs.into_device(), trim).unwrap();
        assert_same(&mut fs, &m);
    }
}

// ---------------------------------------------------------------- avbrott

fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Model>, u64, bool) {
    let mut snaps = BTreeMap::new();
    let mut fs = match mkfs(&mut *dev, true) {
        Ok(f) => f,
        Err(_) => return (snaps, 0, false),
    };
    let mut m = Model::new();
    snaps.insert(fs.tree().pool().txg(), m.clone());
    let mut acked = fs.tree().pool().txg();
    let mut rng = SimRng::new(23);
    'outer: for round in 0..30u64 {
        for _ in 0..3 {
            let r = match rng.below(6) {
                0 if m.len() < 4 => fs.create_file(V, Some(12 + rng.below(6) as u8)).map(|f| {
                    m.insert(f, Vec::new());
                }),
                1 if !m.is_empty() => {
                    let f = *m.keys().nth(rng.below(m.len() as u64) as usize).unwrap();
                    let size = rng.below(200_000) as usize;
                    m.get_mut(&f).unwrap().resize(size, 0);
                    fs.truncate(V, f, size as u64)
                }
                2 if m.len() > 2 => {
                    let f = *m.keys().next().unwrap();
                    m.remove(&f);
                    fs.remove_object(V, f)
                }
                _ if !m.is_empty() => {
                    let f = *m.keys().nth(rng.below(m.len() as u64) as usize).unwrap();
                    let pos = rng.below(150_000) as usize;
                    let d = bytes(round * 31 + rng.below(1000), rng.below(40_000) as usize);
                    model_write(m.get_mut(&f).unwrap(), pos, &d);
                    fs.write(V, f, pos as u64, &d)
                }
                _ => Ok(()),
            };
            if r.is_err() {
                break 'outer;
            }
        }
        snaps.insert(fs.tree().pool().next_txg(), m.clone());
        match fs.commit() {
            Ok(txg) => acked = txg,
            Err(_) => break,
        }
    }
    (snaps, acked, true)
}

/// Strömavbrott vid varje anrop under en arbetslast med filer (skrivningar, avkortning,
/// borttagning) och TRIM: efter montering är filsystemet exakt den bekräftade eller den
/// pågående transaktionen, och det går att fortsätta.
#[test]
fn power_cut_at_every_point_with_files() {
    let mut full = CrashDevice::new(2048);
    let (_, acked, _) = crash_workload(&mut full);
    assert!(acked > 25, "arbetslasten ska gå klart: {acked}");
    let total = full.ops();
    for cut in 1..=total {
        let mut dev = CrashDevice::new(2048);
        dev.cut_power_after(cut);
        let (snaps, acked, created) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 3 + 11);
        let img = dev.crash_image(&mut rng, cut % 2 == 0);
        match Fs::open(img, true) {
            Ok((mut fs, _)) => {
                if !created {
                    // Cut while the pool and its volume were being created: either no volume
                    // yet, or an empty one.
                    if !fs.volumes().unwrap().is_empty() {
                        assert_same(&mut fs, &Model::new());
                    }
                    continue;
                }
                let txg = fs.tree().pool().txg();
                assert!(
                    txg == acked || txg == acked + 1,
                    "avbrott vid {cut}: txg {txg}, bekräftad {acked}"
                );
                let want = snaps[&txg].clone();
                assert_same(&mut fs, &want);
                let f = fs.create_file(V, None).unwrap();
                fs.write(V, f, 0, b"efter").unwrap();
                fs.commit().unwrap();
                let (mut fs, _) = Fs::open(fs.into_device(), true).unwrap();
                assert_same(&mut fs, &want);
                assert_file(&mut fs, f, b"efter");
            }
            Err(e) => assert!(
                !created,
                "avbrott vid {cut}: bekräftat filsystem gick inte att montera: {e}"
            ),
        }
    }
}

/// Like [`crash_workload`], but each commit goes on while files are read and changed.
fn workload_behind(dev: &mut CrashDevice, seed: u64) -> (BTreeMap<u64, Model>, u64, bool) {
    let mut snaps = BTreeMap::new();
    let mut fs = match mkfs(&mut *dev, true) {
        Ok(f) => f,
        Err(_) => return (snaps, 0, false),
    };
    let mut m = Model::new();
    // What the last commit that was started has.
    let mut last = m.clone();
    snaps.insert(fs.tree().pool().txg(), m.clone());
    let mut rng = SimRng::new(seed);
    let result = (|| {
        for round in 0..140u64 {
            match rng.below(12) {
                0 if m.len() < 4 => {
                    let f = fs.create_file(V, Some(12 + rng.below(4) as u8))?;
                    m.insert(f, Vec::new());
                }
                1 if m.len() > 2 => {
                    let f = *m.keys().next().unwrap();
                    fs.remove_object(V, f)?;
                    m.remove(&f);
                }
                2..=5 if !m.is_empty() => {
                    let f = *m.keys().nth(rng.below(m.len() as u64) as usize).unwrap();
                    let pos = rng.below(60_000) as usize;
                    let d = bytes(round * 31 + rng.below(1000), rng.below(40_000) as usize);
                    fs.write(V, f, pos as u64, &d)?;
                    model_write(m.get_mut(&f).unwrap(), pos, &d);
                }
                6..=7 => {
                    // It waits for the one before it.
                    fs.finish_commit()?;
                    snaps.insert(fs.tree().pool().next_txg(), m.clone());
                    fs.start_commit()?;
                    last = m.clone();
                }
                8 => {
                    fs.finish_commit()?;
                    snaps.insert(fs.tree().pool().next_txg(), m.clone());
                    fs.commit()?;
                    last = m.clone();
                }
                9 => {
                    fs.discard()?;
                    assert!(!fs.is_committing());
                    m = last.clone();
                }
                _ => {
                    fs.continue_commit()?;
                }
            }
            if round % 8 == 0 && fs.tree().pool().device_ref().is_powered() {
                assert_same(&mut fs, &m);
            }
        }
        Ok::<(), FsError>(())
    })();
    let acked = fs.tree().pool().txg();
    // The workload itself has room for everything.
    assert!(
        result.is_ok() || !fs.tree().pool().device_ref().is_powered(),
        "{result:?}"
    );
    // Forgotten, not unmounted: what goes on is as it is when the power goes.
    core::mem::forget(fs);
    (snaps, acked, true)
}

/// The power goes at every request while commits go on behind other changes: the transaction that was on its way is there
/// as a whole or not at all, and nothing of the one after it.
#[test]
fn power_cut_at_every_point_while_a_commit_goes_on() {
    for (seed, polls) in [(5, 3), (6, 0), (7, 9)] {
        let new = || {
            let mut dev = CrashDevice::new(700);
            dev.slow_flushes(polls);
            dev
        };
        let mut full = new();
        let (_, acked, _) = workload_behind(&mut full, seed);
        assert!(acked > 15, "{acked}");
        for cut in 1..=full.ops() {
            let mut dev = new();
            dev.cut_power_after(cut);
            let (snaps, acked, created) = workload_behind(&mut dev, seed);
            let mut rng = SimRng::new(cut * 3 + seed);
            let img = dev.crash_image(&mut rng, cut % 2 == 0);
            if !created {
                continue;
            }
            let (mut fs, _) = Fs::open(img, true).unwrap();
            let txg = fs.tree().pool().txg();
            assert!(
                txg == acked || txg == acked + 1,
                "cut at {cut}: {txg}, durable {acked}"
            );
            let want = snaps[&txg].clone();
            assert_same(&mut fs, &want);
            let f = fs.create_file(V, None).unwrap();
            fs.write(V, f, 0, b"after").unwrap();
            fs.start_commit().unwrap();
            let (mut fs, _) = Fs::open(fs.into_device(), true).unwrap();
            assert_same(&mut fs, &want);
            assert_file(&mut fs, f, b"after");
        }
    }
}

// ---------------------------------------------------------------- skrivförstärkning

/// Skrivförstärkning för en fil på 16 MiB: sekventiell skrivning, och slumpade skrivningar om
/// 4 KiB med 128 KiB stycken (standard) och med 4 KiB stycken. Visar avvägningen i
/// styckstorleken. Budgeten är en snubbeltråd, se TESTING.md.
#[test]
fn write_amplification_for_files() {
    let mut results = Vec::new();
    for (name, log2, random) in [
        ("sekventiellt, 128 KiB-stycken", 17u8, false),
        ("slumpat 4 KiB, 128 KiB-stycken", 17, true),
        ("slumpat 4 KiB, 4 KiB-stycken", 12, true),
    ] {
        let dev = CountingDevice::new(MemDevice::new(65_536));
        let mut fs = mkfs(dev, true).unwrap();
        let f = fs.create_file(V, Some(log2)).unwrap();
        let size = 16u64 << 20;
        for (i, pos) in (0..size).step_by(1 << 20).enumerate() {
            fs.write(V, f, pos, &bytes(i as u64, 1 << 20)).unwrap();
            fs.commit().unwrap();
        }
        fs.tree().pool().device_mut().unwrap().reset_stats();
        let mut rng = SimRng::new(log2 as u64);
        let mut user = 0u64;
        if random {
            // 64 transaktioner med 16 slumpade skrivningar om 4 KiB.
            for t in 0..64u64 {
                for i in 0..16u64 {
                    let pos = rng.below(size / 4096) * 4096;
                    fs.write(V, f, pos, &bytes(t * 100 + i, 4096)).unwrap();
                    user += 4096;
                }
                fs.commit().unwrap();
            }
        } else {
            for (i, pos) in (0..size).step_by(1 << 20).enumerate() {
                fs.write(V, f, pos, &bytes(1000 + i as u64, 1 << 20))
                    .unwrap();
                user += 1 << 20;
                fs.commit().unwrap();
            }
        }
        let wa = fs
            .tree()
            .pool()
            .device_ref()
            .stats()
            .write_amplification_milli(user)
            .unwrap();
        println!(
            "skrivförstärkning, fil: {name} → {:.2}x",
            wa as f64 / 1000.0
        );
        results.push(wa);
    }
    for (wa, max) in results.iter().zip(FILE_BUDGET) {
        assert!(*wa <= max, "{wa} > budget {max}");
    }
    // Avvägningen ska synas: små stycken ger mycket mindre förstärkning vid slumpade skrivningar.
    assert!(results[2] * 4 < results[1]);
}

/// Blocks written per small change in a volume of 3 000 files, when each change is a transaction of its own and when 8 or 64
/// share one. This is what decides the cost of ordinary use, and not the 2 blocks of TFS-013 (TFS.md).
#[test]
fn blocks_written_per_small_change() {
    let mut fs = mkfs(CountingDevice::new(MemDevice::new(65_536)), true).unwrap();
    let mut dir = 0;
    let mut files = Vec::new();
    for i in 0..3000u64 {
        if i % 100 == 0 {
            dir = fs.mkdir(V, ROOT_OBJ, format!("d{i}").as_bytes()).unwrap();
        }
        let name = format!("file{i}");
        let file = fs.create_at(V, dir, name.as_bytes(), Some(14)).unwrap();
        fs.write(V, file, 0, &bytes(i, 2000)).unwrap();
        files.push(file);
        if i % 200 == 199 {
            fs.commit().unwrap();
        }
    }
    let mut rng = SimRng::new(5);
    for (kind, budget) in [
        ("overwrite a file of 2 KB", [12, 7, 4]),
        ("append 100 bytes", [13, 2, 1]),
        ("new file of 2 KB", [21, 6, 2]),
    ] {
        for (per_txg, max) in [1u64, 8, 64].into_iter().zip(budget) {
            fs.tree().pool().device_mut().unwrap().reset_stats();
            for i in 0..256u64 {
                if kind.starts_with("overwrite") {
                    let file = files[rng.below(files.len() as u64) as usize];
                    fs.write(V, file, 0, &bytes(i, 2000)).unwrap();
                } else if kind.starts_with("append") {
                    let end = fs.stat(V, files[1]).unwrap().size;
                    fs.write(V, files[1], end, &bytes(i, 100)).unwrap();
                } else {
                    let name = format!("new{per_txg}-{i}");
                    let file = fs.create_at(V, dir, name.as_bytes(), Some(14)).unwrap();
                    fs.write(V, file, 0, &bytes(i, 2000)).unwrap();
                }
                if (i + 1) % per_txg == 0 {
                    fs.commit().unwrap();
                }
            }
            let written = fs.tree().pool().device_ref().stats().blocks_written;
            println!(
                "{kind}, {per_txg} per transaction: {:.1} blocks each",
                written as f64 / 256.0
            );
            assert!(written <= max * 256, "{kind}, {per_txg}: {written}");
        }
    }
}

/// Budget i tusendelar (uppmätt december 2026, avrundat uppåt). Raised in step 8b (John's
/// decision, 2026-12-10) from 1 040 / 31 200 / 4 800: with volumes every commit also rewrites the
/// pool tree's leaf that holds the volume's subtree pointer (two copies, 8 KiB per transaction).
/// Measured 1 041 / 31 283 / 4 896. Removing that cost is open as TFS-013 (TFS.md).
const FILE_BUDGET: [u64; 3] = [1_050, 31_400, 5_000];
