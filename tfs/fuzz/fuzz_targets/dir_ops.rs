// SPDX-License-Identifier: MIT OR Apache-2.0
//! Täckningsstyrda katalogoperationer (steg 7c) med godtyckliga namn (även ogiltiga, långa och
//! med `/` eller NUL) och sökvägar, på en liten enhet så att utrymmet tar slut.
//! Krav efter varje operation: ingen panik; trädet från roten är konsistent (varje katalog nås
//! exakt en gång, föräldraposten stämmer, filers `nlink` = antal namn, `lookup` hittar varje
//! listad post); en operation som ger ett fel (utom slut på utrymme) ändrar ingenting; efter
//! slut på utrymme ger ommontering exakt den senast bekräftade transaktionen.
#![no_main]

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use tfs::dev::MemDevice;
use tfs::fs::{Fs, FsError, ObjKind, ROOT_OBJ};

#[derive(Debug, Arbitrary)]
enum Name {
    /// Ett av fyra korta namn, så att samma namn ofta redan finns.
    Short(u8),
    Raw(Vec<u8>),
}

impl Name {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Name::Short(i) => vec![b'a' + i % 4],
            Name::Raw(v) => v.clone(),
        }
    }
}

#[derive(Debug, Arbitrary)]
enum Op {
    Mkdir(u8, Name),
    Create(u8, Name),
    Link(u8, Name, u8),
    Unlink(u8, Name),
    Rmdir(u8, Name),
    Rename(u8, Name, u8, Name),
    Write(u8, u16),
    Resolve(Vec<u8>),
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
const BLOCKS: u64 = 384;

/// Sökväg → (objekt, katalog?, nlink, storlek).
type Snap = BTreeMap<Vec<u8>, (u64, bool, u32, u64)>;

/// Går igenom trädet från roten, kontrollerar invarianterna och returnerar en ögonblicksbild.
fn walk(fs: &mut Fs<MemDevice>) -> Snap {
    let mut snap = Snap::new();
    let mut links: BTreeMap<u64, u32> = BTreeMap::new();
    let mut seen_dirs = vec![ROOT_OBJ];
    assert_eq!(fs.parent(ROOT_OBJ).expect("parent"), ROOT_OBJ);
    let mut stack = vec![(Vec::new(), ROOT_OBJ)];
    while let Some((path, dir)) = stack.pop() {
        let entries = fs.read_dir(dir).expect("read_dir");
        for e in entries {
            let found = fs
                .lookup(dir, &e.name)
                .expect("lookup")
                .expect("listad post saknas");
            assert_eq!((found.obj, found.kind), (e.obj, e.kind));
            let ino = fs.stat(e.obj).expect("stat");
            assert_eq!(ino.kind, e.kind);
            let mut p = path.clone();
            p.push(b'/');
            p.extend_from_slice(&e.name);
            match e.kind {
                ObjKind::Dir => {
                    assert!(
                        !seen_dirs.contains(&e.obj),
                        "katalog {} nås två gånger",
                        e.obj
                    );
                    seen_dirs.push(e.obj);
                    assert_eq!(ino.nlink, 1);
                    assert_eq!(fs.parent(e.obj).expect("parent"), dir);
                    stack.push((p.clone(), e.obj));
                }
                ObjKind::File => *links.entry(e.obj).or_default() += 1,
            }
            snap.insert(p, (e.obj, e.kind == ObjKind::Dir, ino.nlink, ino.size));
        }
    }
    for (f, n) in links {
        assert_eq!(fs.stat(f).expect("stat").nlink, n, "nlink för {f}");
    }
    snap
}

fn pick(v: &[u64], i: u8) -> u64 {
    v[i as usize % v.len()]
}

fuzz_target!(|input: Input| {
    let mut fs = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, input.trim).expect("create");
    let mut committed = walk(&mut fs);
    let mut snap = committed.clone();
    for op in input.ops.iter().take(150) {
        let dirs: Vec<u64> = core::iter::once(ROOT_OBJ)
            .chain(snap.values().filter(|v| v.1).map(|v| v.0))
            .collect();
        let files: Vec<u64> = snap.values().filter(|v| !v.1).map(|v| v.0).collect();
        let r: Result<(), FsError> = match op {
            Op::Mkdir(d, n) => fs.mkdir(pick(&dirs, *d), &n.bytes()).map(|_| ()),
            Op::Create(d, n) => fs.create_at(pick(&dirs, *d), &n.bytes(), None).map(|_| ()),
            Op::Link(d, n, f) => {
                if files.is_empty() {
                    continue;
                }
                fs.link(pick(&dirs, *d), &n.bytes(), pick(&files, *f))
            }
            Op::Unlink(d, n) => fs.unlink(pick(&dirs, *d), &n.bytes()),
            Op::Rmdir(d, n) => fs.rmdir(pick(&dirs, *d), &n.bytes()),
            Op::Rename(a, b, c, e) => {
                fs.rename(pick(&dirs, *a), &b.bytes(), pick(&dirs, *c), &e.bytes())
            }
            Op::Write(f, len) => {
                if files.is_empty() {
                    continue;
                }
                let f = pick(&files, *f);
                let size = fs.stat(f).expect("stat").size;
                fs.write(f, size, &vec![0x5a; *len as usize % 9000 + 1])
            }
            Op::Resolve(path) => {
                let r = fs.resolve(path);
                if let Ok(obj) = r {
                    fs.stat(obj).expect("resolve gav ett objekt utan inod");
                }
                continue;
            }
            Op::Commit => fs.commit().map(|_| ()),
            Op::Reopen => {
                fs = Fs::open(fs.into_device(), input.trim).expect("open").0;
                snap = walk(&mut fs);
                assert!(
                    snap == committed,
                    "ommontering gav inte bekräftat tillstånd"
                );
                continue;
            }
        };
        match r {
            Ok(()) => {
                snap = walk(&mut fs);
                if matches!(op, Op::Commit) {
                    committed = snap.clone();
                }
            }
            Err(FsError::Tree(_)) => {
                // Slut på utrymme: ommontering ger senast bekräftade transaktion.
                let (mut fs2, _) = Fs::open(fs.into_device(), input.trim).expect("open efter fel");
                assert!(
                    walk(&mut fs2) == committed,
                    "fel tillstånd efter ommontering"
                );
                return;
            }
            Err(e) => {
                // Avvisad operation: ingenting får ha ändrats.
                assert!(walk(&mut fs) == snap, "{op:?} gav {e} men ändrade trädet");
            }
        }
    }
});
