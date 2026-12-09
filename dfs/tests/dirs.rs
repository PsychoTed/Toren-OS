// SPDX-License-Identifier: MIT OR Apache-2.0
//! Kataloger (steg 7c): namn, uppslag, listning, hårda länkar, byte av namn och borttagning mot
//! en modell, manipulerade poster, strömavbrott. Se DFS_FORMAT.md "Kataloger" och TESTING.md.

use std::collections::BTreeMap;

use dfs::dev::sim::{CrashDevice, SimRng};
use dfs::dev::*;
use dfs::fs::*;
use dfs::tree::Key;
use proptest::prelude::*;

const POOL: [u8; 16] = [0x99; 16];
const DEV: [u8; 16] = [0xAA; 16];

fn new_fs() -> Fs<MemDevice> {
    Fs::create(MemDevice::new(4096), POOL, DEV, false).unwrap()
}

fn names<D: BlockDevice>(fs: &mut Fs<D>, dir: u64) -> Vec<Vec<u8>> {
    let mut v: Vec<_> = fs
        .read_dir(dir)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    v.sort();
    v
}

// ---------------------------------------------------------------- grunder

#[test]
fn root_exists_and_survives_reopen() {
    let mut fs = new_fs();
    assert_eq!(fs.resolve(b"/").unwrap(), ROOT_OBJ);
    let ino = fs.stat(ROOT_OBJ).unwrap();
    assert_eq!((ino.kind, ino.nlink), (ObjKind::Dir, 1));
    assert_eq!(fs.parent(ROOT_OBJ).unwrap(), ROOT_OBJ);
    assert_eq!(fs.read_dir(ROOT_OBJ).unwrap(), vec![]);
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.resolve(b"/..").unwrap(), ROOT_OBJ);
}

#[test]
fn mkdir_create_lookup_resolve() {
    let mut fs = new_fs();
    fs.set_time(5);
    let a = fs.mkdir(ROOT_OBJ, b"a").unwrap();
    let b = fs.mkdir(a, b"b").unwrap();
    let f = fs.create_at(b, b"fil.txt", None).unwrap();
    fs.write(f, 0, b"hej").unwrap();
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.resolve(b"/a/b/fil.txt").unwrap(), f);
    assert_eq!(fs.resolve(b"//a/./b/../b/fil.txt").unwrap(), f);
    assert_eq!(fs.resolve(b"/a/b/..").unwrap(), a);
    assert_eq!(fs.resolve(b"/a/x"), Err(FsError::NoSuchName));
    assert_eq!(fs.resolve(b"a"), Err(FsError::InvalidName));
    assert_eq!(
        fs.resolve(b"/a/b/fil.txt/x"),
        Err(FsError::NotADirectory { obj: f })
    );
    let e = fs.lookup(b, b"fil.txt").unwrap().unwrap();
    assert_eq!((e.obj, e.kind), (f, ObjKind::File));
    assert_eq!(fs.lookup(b, b"nej").unwrap(), None);
    assert_eq!(fs.parent(b).unwrap(), a);
    assert_eq!(fs.stat(f).unwrap().nlink, 1);
    assert_eq!(fs.read(f, 0, 10).unwrap(), b"hej");
    assert_eq!(fs.stat(a).unwrap().mtime_ns, 5);
    assert_eq!(names(&mut fs, ROOT_OBJ), vec![b"a".to_vec()]);
}

#[test]
fn name_rules() {
    let mut fs = new_fs();
    for bad in [
        &b""[..],
        b".",
        b"..",
        b"a/b",
        b"a\0b",
        &[b'x'; MAX_NAME + 1],
    ] {
        assert_eq!(
            fs.mkdir(ROOT_OBJ, bad),
            Err(FsError::InvalidName),
            "{bad:?}"
        );
        assert_eq!(fs.create_at(ROOT_OBJ, bad, None), Err(FsError::InvalidName));
    }
    // Godtyckliga byte utom / och NUL, upp till 255, och skiftläge spelar roll.
    let odd = [0xffu8, 0xfe, b' ', b'\n', 0x80];
    fs.mkdir(ROOT_OBJ, &odd).unwrap();
    fs.mkdir(ROOT_OBJ, &[b'x'; MAX_NAME]).unwrap();
    fs.mkdir(ROOT_OBJ, b"A").unwrap();
    fs.mkdir(ROOT_OBJ, b"a").unwrap();
    assert_eq!(fs.mkdir(ROOT_OBJ, b"a"), Err(FsError::Exists));
    assert_eq!(fs.create_at(ROOT_OBJ, b"a", None), Err(FsError::Exists));
    assert_eq!(names(&mut fs, ROOT_OBJ).len(), 4);
}

#[test]
fn hard_links_and_unlink() {
    let mut fs = new_fs();
    let d = fs.mkdir(ROOT_OBJ, b"d").unwrap();
    let f = fs.create_at(ROOT_OBJ, b"f", None).unwrap();
    fs.write(f, 0, &[7; 300_000]).unwrap();
    fs.link(d, b"g", f).unwrap();
    assert_eq!(fs.stat(f).unwrap().nlink, 2);
    assert_eq!(
        fs.link(ROOT_OBJ, b"x", d),
        Err(FsError::IsADirectory { obj: d })
    );
    assert_eq!(fs.link(ROOT_OBJ, b"d", f), Err(FsError::Exists));
    fs.unlink(ROOT_OBJ, b"f").unwrap();
    assert_eq!(fs.stat(f).unwrap().nlink, 1);
    assert_eq!(fs.read(f, 0, 3).unwrap(), vec![7; 3]);
    assert_eq!(fs.unlink(ROOT_OBJ, b"f"), Err(FsError::NoSuchName));
    assert_eq!(
        fs.unlink(ROOT_OBJ, b"d"),
        Err(FsError::IsADirectory { obj: d })
    );
    assert_eq!(fs.remove_object(f), Err(FsError::StillLinked { obj: f }));
    fs.unlink(d, b"g").unwrap();
    assert_eq!(fs.stat(f), Err(FsError::NotFound { obj: f }));
    // Innehållet är borta och utrymmet kommer tillbaka.
    let keys = fs
        .tree()
        .range_keys(Key::new(f, 0, 0), Key::new(f, u8::MAX, u64::MAX), 10)
        .unwrap();
    assert!(keys.is_empty());
}

#[test]
fn rmdir_rules() {
    let mut fs = new_fs();
    let a = fs.mkdir(ROOT_OBJ, b"a").unwrap();
    let f = fs.create_at(a, b"f", None).unwrap();
    assert_eq!(fs.rmdir(ROOT_OBJ, b"a"), Err(FsError::NotEmpty { obj: a }));
    assert_eq!(fs.rmdir(a, b"f"), Err(FsError::NotADirectory { obj: f }));
    assert_eq!(fs.rmdir(ROOT_OBJ, b"x"), Err(FsError::NoSuchName));
    fs.unlink(a, b"f").unwrap();
    fs.rmdir(ROOT_OBJ, b"a").unwrap();
    assert_eq!(fs.stat(a), Err(FsError::NotFound { obj: a }));
    assert_eq!(fs.read_dir(ROOT_OBJ).unwrap(), vec![]);
    assert_eq!(fs.mkdir(f, b"x"), Err(FsError::NotFound { obj: f }));
}

#[test]
fn rename_rules() {
    let mut fs = new_fs();
    let a = fs.mkdir(ROOT_OBJ, b"a").unwrap();
    let b = fs.mkdir(a, b"b").unwrap();
    let c = fs.mkdir(ROOT_OBJ, b"c").unwrap();
    let f = fs.create_at(ROOT_OBJ, b"f", None).unwrap();
    let g = fs.create_at(ROOT_OBJ, b"g", None).unwrap();
    fs.write(f, 0, b"F").unwrap();
    fs.write(g, 0, b"G").unwrap();
    // In i sig själv eller sitt delträd.
    assert_eq!(
        fs.rename(ROOT_OBJ, b"a", a, b"x"),
        Err(FsError::InvalidRename)
    );
    assert_eq!(
        fs.rename(ROOT_OBJ, b"a", b, b"x"),
        Err(FsError::InvalidRename)
    );
    // Fel typer och icke-tom katalog.
    assert_eq!(
        fs.rename(ROOT_OBJ, b"f", ROOT_OBJ, b"a"),
        Err(FsError::IsADirectory { obj: a })
    );
    assert_eq!(
        fs.rename(ROOT_OBJ, b"c", ROOT_OBJ, b"f"),
        Err(FsError::NotADirectory { obj: f })
    );
    assert_eq!(
        fs.rename(ROOT_OBJ, b"c", ROOT_OBJ, b"a"),
        Err(FsError::NotEmpty { obj: a })
    );
    assert_eq!(
        fs.rename(ROOT_OBJ, b"x", ROOT_OBJ, b"y"),
        Err(FsError::NoSuchName)
    );
    assert_eq!(
        fs.rename(ROOT_OBJ, b"f", ROOT_OBJ, b".."),
        Err(FsError::InvalidName)
    );
    // Inget av det ovan ändrade något.
    assert_eq!(
        names(&mut fs, ROOT_OBJ),
        vec![b"a".to_vec(), b"c".to_vec(), b"f".to_vec(), b"g".to_vec()]
    );
    // Till sig själv: ingenting.
    fs.rename(ROOT_OBJ, b"f", ROOT_OBJ, b"f").unwrap();
    // Ersätt en fil: g försvinner helt.
    fs.rename(ROOT_OBJ, b"f", ROOT_OBJ, b"g").unwrap();
    assert_eq!(fs.resolve(b"/g").unwrap(), f);
    assert_eq!(fs.stat(g), Err(FsError::NotFound { obj: g }));
    // Två namn på samma fil: ingenting händer.
    fs.link(ROOT_OBJ, b"h", f).unwrap();
    fs.rename(ROOT_OBJ, b"g", ROOT_OBJ, b"h").unwrap();
    assert_eq!(fs.stat(f).unwrap().nlink, 2);
    assert!(fs.lookup(ROOT_OBJ, b"g").unwrap().is_some());
    // Flytta en katalog: föräldern följer med.
    fs.rename(a, b"b", c, b"b2").unwrap();
    assert_eq!(fs.parent(b).unwrap(), c);
    assert_eq!(fs.resolve(b"/c/b2/..").unwrap(), c);
    // Ersätt en tom katalog.
    let e = fs.mkdir(ROOT_OBJ, b"e").unwrap();
    fs.rename(ROOT_OBJ, b"c", ROOT_OBJ, b"e").unwrap();
    assert_eq!(fs.stat(e), Err(FsError::NotFound { obj: e }));
    assert_eq!(fs.resolve(b"/e/b2").unwrap(), b);
    fs.commit().unwrap();
    let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
    assert_eq!(fs.resolve(b"/e/b2").unwrap(), b);
    assert_eq!(fs.read(f, 0, 9).unwrap(), b"F");
}

/// Hinkens byte-positioner låses mot DFS_FORMAT.md "Kataloger".
#[test]
fn dirent_layout_matches_spec() {
    let mut fs = new_fs();
    let f = fs.create_at(ROOT_OBJ, b"abc", None).unwrap();
    let h = name_hash(b"abc");
    let raw = fs
        .tree()
        .get(Key::new(ROOT_OBJ, KIND_DIRENT, h))
        .unwrap()
        .unwrap();
    let mut want = vec![3u8];
    want.extend_from_slice(b"abc");
    want.extend_from_slice(&f.to_le_bytes());
    want.push(1);
    assert_eq!(raw, want);
    let sha = dfs::format::sha384(b"abc");
    assert_eq!(h, u64::from_le_bytes(sha[..8].try_into().unwrap()));
    let p = fs
        .tree()
        .get(Key::new(ROOT_OBJ, KIND_PARENT, 0))
        .unwrap()
        .unwrap();
    assert_eq!(p, ROOT_OBJ.to_le_bytes());
}

/// Manipulerade poster (giltiga checksummor, fel innehåll) ger fel, aldrig panik eller en
/// oändlig loop.
#[test]
fn forged_entries_are_errors() {
    let mut fs = new_fs();
    let a = fs.mkdir(ROOT_OBJ, b"a").unwrap();
    let f = fs.create_at(ROOT_OBJ, b"f", None).unwrap();
    let hf = name_hash(b"f");
    let key = Key::new(ROOT_OBJ, KIND_DIRENT, hf);
    let good = fs.tree().get(key).unwrap().unwrap();
    let forge = |fs: &mut Fs<MemDevice>, v: Vec<u8>| {
        fs.tree().insert(key, &v).unwrap();
        assert_eq!(
            fs.lookup(ROOT_OBJ, b"f"),
            Err(FsError::InvalidDirent { dir: ROOT_OBJ }),
            "{v:?}"
        );
    };
    // Fel typ jämfört med inoden, ett objekt som inte finns, ogiltig typbyte.
    let mut v = good.clone();
    *v.last_mut().unwrap() = 2;
    forge(&mut fs, v);
    let mut v = good.clone();
    v[2..10].copy_from_slice(&999u64.to_le_bytes());
    forge(&mut fs, v);
    let mut v = good.clone();
    *v.last_mut().unwrap() = 3;
    forge(&mut fs, v);
    // En post som pekar på ett objekt utan namn (`nlink` 0).
    let orphan = fs.create_file(None).unwrap();
    let mut v = good.clone();
    v[2..10].copy_from_slice(&orphan.to_le_bytes());
    forge(&mut fs, v);
    // Ett namn som hör till en annan hink.
    let mut v = good.clone();
    v[1] = b'g';
    forge(&mut fs, v);
    assert!(fs.read_dir(ROOT_OBJ).is_err());
    fs.tree().insert(key, &good).unwrap();
    assert_eq!(fs.lookup(ROOT_OBJ, b"f").unwrap().unwrap().obj, f);
    // En cykel bland föräldrarna (a → a) stoppas.
    fs.tree()
        .insert(Key::new(a, KIND_PARENT, 0), &a.to_le_bytes())
        .unwrap();
    let b = fs.mkdir(a, b"b").unwrap();
    assert_eq!(
        fs.rename(ROOT_OBJ, b"f", b, b"f"),
        Ok(()),
        "en fil kontrolleras inte mot cykler"
    );
    let c = fs.mkdir(ROOT_OBJ, b"c").unwrap();
    assert_eq!(
        fs.rename(ROOT_OBJ, b"c", b, b"c"),
        Err(FsError::InvalidInode { obj: a })
    );
    assert_eq!(fs.parent(c).unwrap(), ROOT_OBJ);
}

/// Huvudpostens `name_policy` (byte 10) är 0; en okänd policy monteras inte.
#[test]
fn unknown_name_policy_is_refused() {
    let mut fs = new_fs();
    fs.commit().unwrap();
    let mut meta = fs.tree().get(Key::new(0, 0, 0)).unwrap().unwrap();
    assert_eq!(meta[10], 0);
    meta[10] = 1;
    fs.tree().insert(Key::new(0, 0, 0), &meta).unwrap();
    fs.tree().commit().unwrap();
    assert_eq!(
        Fs::open(fs.into_device(), false).err(),
        Some(FsError::InvalidMeta)
    );
}

// ---------------------------------------------------------------- modell

/// Modell: objekt → katalog (namn → objekt) eller fil (innehåll).
#[derive(Debug, Clone, PartialEq)]
enum Node {
    Dir(BTreeMap<Vec<u8>, u64>),
    File(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
struct Model {
    nodes: BTreeMap<u64, Node>,
}

impl Model {
    fn new() -> Self {
        let mut nodes = BTreeMap::new();
        nodes.insert(ROOT_OBJ, Node::Dir(BTreeMap::new()));
        Self { nodes }
    }

    fn dirs(&self) -> Vec<u64> {
        self.nodes
            .iter()
            .filter(|(_, n)| matches!(n, Node::Dir(_)))
            .map(|(o, _)| *o)
            .collect()
    }

    fn files(&self) -> Vec<u64> {
        self.nodes
            .iter()
            .filter(|(_, n)| matches!(n, Node::File(_)))
            .map(|(o, _)| *o)
            .collect()
    }

    fn entries(&self, dir: u64) -> &BTreeMap<Vec<u8>, u64> {
        match &self.nodes[&dir] {
            Node::Dir(e) => e,
            Node::File(_) => unreachable!(),
        }
    }

    fn links(&self, obj: u64) -> usize {
        self.dirs()
            .iter()
            .map(|d| self.entries(*d).values().filter(|&&o| o == obj).count())
            .sum()
    }
}

/// Jämför hela filsystemet med modellen: varje katalogs poster, typer, föräldrar, filernas
/// innehåll och `nlink`.
fn assert_same<D: BlockDevice>(fs: &mut Fs<D>, m: &Model) {
    for (&obj, node) in &m.nodes {
        match node {
            Node::Dir(want) => {
                let mut got: Vec<_> = fs
                    .read_dir(obj)
                    .unwrap()
                    .into_iter()
                    .map(|e| (e.name, e.obj))
                    .collect();
                got.sort();
                let want: Vec<_> = want.iter().map(|(n, o)| (n.clone(), *o)).collect();
                assert_eq!(got, want, "katalog {obj}");
                for (name, child) in &want {
                    let e = fs.lookup(obj, name).unwrap().unwrap();
                    assert_eq!(e.obj, *child);
                    if matches!(m.nodes[child], Node::Dir(_)) {
                        assert_eq!(fs.parent(*child).unwrap(), obj);
                    }
                }
            }
            Node::File(want) => {
                let ino = fs.stat(obj).unwrap();
                assert_eq!(ino.nlink as usize, m.links(obj), "nlink för {obj}");
                assert_eq!(&fs.read(obj, 0, want.len() + 1).unwrap(), want);
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    Mkdir(usize, u8),
    Create(usize, u8),
    Link(usize, u8, usize),
    Unlink(usize, u8),
    Rmdir(usize, u8),
    Rename(usize, u8, usize, u8),
    Write(usize, u8),
    Commit,
    Reopen,
}

/// Få namn, så att samma namn ofta redan finns (Exists, ersättning vid rename).
const NAMES: [&[u8]; 4] = [b"a", b"b", b"c", b"d"];

fn arb_ops() -> impl Strategy<Value = Vec<Op>> {
    let d = 0..16usize;
    let n = 0..4u8;
    let op = prop_oneof![
        3 => (d.clone(), n.clone()).prop_map(|(d, n)| Op::Mkdir(d, n)),
        3 => (d.clone(), n.clone()).prop_map(|(d, n)| Op::Create(d, n)),
        1 => (d.clone(), n.clone(), d.clone()).prop_map(|(d, n, f)| Op::Link(d, n, f)),
        2 => (d.clone(), n.clone()).prop_map(|(d, n)| Op::Unlink(d, n)),
        2 => (d.clone(), n.clone()).prop_map(|(d, n)| Op::Rmdir(d, n)),
        4 => (d.clone(), n.clone(), d.clone(), n.clone())
            .prop_map(|(a, b, c, e)| Op::Rename(a, b, c, e)),
        1 => (d.clone(), any::<u8>()).prop_map(|(f, x)| Op::Write(f, x)),
        1 => Just(Op::Commit),
        1 => Just(Op::Reopen),
    ];
    prop::collection::vec(op, 1..80)
}

/// Kör en operation i modellen. `None` = operationen ska misslyckas och inget ändras.
fn model_apply(m: &mut Model, op: &Op, new_obj: u64) -> Option<()> {
    let pick = |v: Vec<u64>, i: usize| v[i % v.len()];
    match *op {
        Op::Mkdir(d, n) | Op::Create(d, n) => {
            let dir = pick(m.dirs(), d);
            let name = NAMES[n as usize].to_vec();
            if m.entries(dir).contains_key(&name) {
                return None;
            }
            let node = if matches!(op, Op::Mkdir(..)) {
                Node::Dir(BTreeMap::new())
            } else {
                Node::File(Vec::new())
            };
            m.nodes.insert(new_obj, node);
            if let Node::Dir(e) = m.nodes.get_mut(&dir).unwrap() {
                e.insert(name, new_obj);
            }
        }
        Op::Link(d, n, f) => {
            let files = m.files();
            if files.is_empty() {
                return None;
            }
            let file = pick(files, f);
            let dir = pick(m.dirs(), d);
            let name = NAMES[n as usize].to_vec();
            if m.entries(dir).contains_key(&name) {
                return None;
            }
            if let Node::Dir(e) = m.nodes.get_mut(&dir).unwrap() {
                e.insert(name, file);
            }
        }
        Op::Unlink(d, n) | Op::Rmdir(d, n) => {
            let dir = pick(m.dirs(), d);
            let name = NAMES[n as usize].to_vec();
            let obj = *m.entries(dir).get(&name)?;
            let is_dir = matches!(m.nodes[&obj], Node::Dir(_));
            match op {
                Op::Unlink(..) if is_dir => return None,
                Op::Rmdir(..) if !is_dir || !m.entries(obj).is_empty() => return None,
                _ => {}
            }
            if let Node::Dir(e) = m.nodes.get_mut(&dir).unwrap() {
                e.remove(&name);
            }
            if m.links(obj) == 0 {
                m.nodes.remove(&obj);
            }
        }
        Op::Rename(fd, fnm, td, tnm) => {
            let dirs = m.dirs();
            let (from_dir, to_dir) = (pick(dirs.clone(), fd), pick(dirs, td));
            let (from, to) = (NAMES[fnm as usize].to_vec(), NAMES[tnm as usize].to_vec());
            let src = *m.entries(from_dir).get(&from)?;
            if from_dir == to_dir && from == to {
                return Some(());
            }
            let src_dir = matches!(m.nodes[&src], Node::Dir(_));
            if src_dir {
                // to_dir får inte vara src eller ligga under den.
                let mut cur = to_dir;
                loop {
                    if cur == src {
                        return None;
                    }
                    if cur == ROOT_OBJ {
                        break;
                    }
                    cur = *m
                        .dirs()
                        .iter()
                        .find(|&&d| m.entries(d).values().any(|&o| o == cur))
                        .unwrap();
                }
            }
            if let Some(&victim) = m.entries(to_dir).get(&to) {
                if victim == src {
                    return Some(());
                }
                let v_dir = matches!(m.nodes[&victim], Node::Dir(_));
                if src_dir != v_dir || (v_dir && !m.entries(victim).is_empty()) {
                    return None;
                }
                if let Node::Dir(e) = m.nodes.get_mut(&to_dir).unwrap() {
                    e.remove(&to);
                }
                if m.links(victim) == 0 {
                    m.nodes.remove(&victim);
                }
            }
            if let Node::Dir(e) = m.nodes.get_mut(&from_dir).unwrap() {
                e.remove(&from);
            }
            if let Node::Dir(e) = m.nodes.get_mut(&to_dir).unwrap() {
                e.insert(to, src);
            }
        }
        Op::Write(f, x) => {
            let files = m.files();
            if files.is_empty() {
                return None;
            }
            let file = pick(files, f);
            if let Node::File(c) = m.nodes.get_mut(&file).unwrap() {
                c.push(x);
            }
        }
        Op::Commit | Op::Reopen => {}
    }
    Some(())
}

/// Samma operation på filsystemet. Väljer objekt på samma sätt som modellen (före ändringen).
fn fs_apply<D: BlockDevice>(fs: &mut Fs<D>, m: &Model, op: &Op) -> Result<(), FsError> {
    let pick = |v: Vec<u64>, i: usize| v[i % v.len()];
    match *op {
        Op::Mkdir(d, n) => fs.mkdir(pick(m.dirs(), d), NAMES[n as usize]).map(|_| ()),
        Op::Create(d, n) => fs
            .create_at(pick(m.dirs(), d), NAMES[n as usize], Some(12))
            .map(|_| ()),
        Op::Link(d, n, f) => {
            let files = m.files();
            if files.is_empty() {
                return Err(FsError::NoSuchName);
            }
            fs.link(pick(m.dirs(), d), NAMES[n as usize], pick(files, f))
        }
        Op::Unlink(d, n) => fs.unlink(pick(m.dirs(), d), NAMES[n as usize]),
        Op::Rmdir(d, n) => fs.rmdir(pick(m.dirs(), d), NAMES[n as usize]),
        Op::Rename(fd, fnm, td, tnm) => fs.rename(
            pick(m.dirs(), fd),
            NAMES[fnm as usize],
            pick(m.dirs(), td),
            NAMES[tnm as usize],
        ),
        Op::Write(f, x) => {
            let files = m.files();
            if files.is_empty() {
                return Err(FsError::NoSuchName);
            }
            let file = pick(files, f);
            let size = fs.stat(file)?.size;
            fs.write(file, size, &[x])
        }
        Op::Commit | Op::Reopen => Ok(()),
    }
}

proptest! {
    /// Slumpade katalogoperationer mot modellen. En operation som modellen säger ska
    /// misslyckas ska ge fel och lämna allt orört; en som ska lyckas ska ge samma resultat.
    #[test]
    fn dirs_match_model(ops in arb_ops()) {
        let mut fs = Fs::create(MemDevice::new(8192), POOL, DEV, false).unwrap();
        let mut m = Model::new();
        let mut committed = m.clone();
        let mut next = FIRST_OBJ;
        for op in &ops {
            match op {
                Op::Commit => {
                    fs.commit().unwrap();
                    committed = m.clone();
                    continue;
                }
                Op::Reopen => {
                    fs = Fs::open(fs.into_device(), false).unwrap().0;
                    m = committed.clone();
                    // Objektnummer från okommitterade ändringar återanvänds.
                    // Provet förbrukar självt ett nummer.
                    let probe = fs.create_file(None).unwrap();
                    fs.remove_object(probe).unwrap();
                    next = probe + 1;
                    continue;
                }
                _ => {}
            }
            let before = m.clone();
            let want = model_apply(&mut m, op, next);
            let got = fs_apply(&mut fs, &before, op);
            prop_assert_eq!(got.is_ok(), want.is_some(), "{:?}: {:?}", op, got);
            if matches!(op, Op::Mkdir(..) | Op::Create(..)) && got.is_ok() {
                next += 1;
            }
            assert_same(&mut fs, &m);
        }
        fs.commit().unwrap();
        let (mut fs, _) = Fs::open(fs.into_device(), false).unwrap();
        assert_same(&mut fs, &m);
    }
}

// ---------------------------------------------------------------- avbrott

/// Arbetslast: bygger ett litet träd, flyttar och tar bort. Returnerar en ögonblicksbild av
/// (sökväg → innehåll eller katalog) per transaktion.
type Snap = BTreeMap<Vec<u8>, Option<Vec<u8>>>;

fn snapshot<D: BlockDevice>(fs: &mut Fs<D>) -> Snap {
    let mut out = Snap::new();
    let mut stack = vec![(b"".to_vec(), ROOT_OBJ)];
    while let Some((path, dir)) = stack.pop() {
        for e in fs.read_dir(dir).unwrap() {
            let mut p = path.clone();
            p.push(b'/');
            p.extend_from_slice(&e.name);
            match e.kind {
                ObjKind::Dir => {
                    out.insert(p.clone(), None);
                    stack.push((p, e.obj));
                }
                ObjKind::File => {
                    let size = fs.stat(e.obj).unwrap().size as usize;
                    out.insert(p, Some(fs.read(e.obj, 0, size).unwrap()));
                }
            }
        }
    }
    out
}

fn crash_workload(dev: &mut CrashDevice) -> (BTreeMap<u64, Snap>, u64, bool) {
    let mut snaps = BTreeMap::new();
    let mut fs = match Fs::create(&mut *dev, POOL, DEV, true) {
        Ok(f) => f,
        Err(_) => return (snaps, 0, false),
    };
    let mut acked = fs.tree().pool().txg();
    snaps.insert(acked, Snap::new());
    let mut rng = SimRng::new(41);
    for round in 0..24u64 {
        let r: Result<(), FsError> = (|| {
            let dirs: Vec<u64> = {
                let mut v = vec![ROOT_OBJ];
                for e in fs.read_dir(ROOT_OBJ)? {
                    if e.kind == ObjKind::Dir {
                        v.push(e.obj);
                    }
                }
                v
            };
            let d = dirs[rng.below(dirs.len() as u64) as usize];
            let name = [b'a' + rng.below(5) as u8];
            match rng.below(5) {
                0 => {
                    let _ = fs.mkdir(ROOT_OBJ, &name);
                }
                1 | 2 => {
                    if let Ok(f) = fs.create_at(d, &name, None) {
                        fs.write(f, 0, &vec![round as u8 + 1; 1 + rng.below(9000) as usize])?;
                    }
                }
                3 => {
                    let to = [b'a' + rng.below(5) as u8];
                    let t = dirs[rng.below(dirs.len() as u64) as usize];
                    let _ = fs.rename(d, &name, t, &to);
                }
                _ => {
                    if fs.unlink(d, &name).is_err() {
                        let _ = fs.rmdir(d, &name);
                    }
                }
            }
            Ok(())
        })();
        if r.is_err() {
            break;
        }
        let snap = snapshot(&mut fs);
        snaps.insert(fs.tree().pool().next_txg(), snap);
        match fs.commit() {
            Ok(t) => acked = t,
            Err(_) => break,
        }
    }
    (snaps, acked, true)
}

/// Strömavbrott vid varje anrop under en arbetslast med kataloger: efter montering är hela
/// trädet exakt den bekräftade eller den pågående transaktionens.
#[test]
fn power_cut_at_every_point_with_dirs() {
    let mut full = CrashDevice::new(1024);
    let (_, acked, _) = crash_workload(&mut full);
    assert!(acked > 20, "{acked}");
    for cut in 1..=full.ops() {
        let mut dev = CrashDevice::new(1024);
        dev.cut_power_after(cut);
        let (snaps, acked, created) = crash_workload(&mut dev);
        let mut rng = SimRng::new(cut * 5 + 3);
        let img = dev.crash_image(&mut rng, cut % 3 == 0);
        match Fs::open(img, true) {
            Ok((mut fs, _)) => {
                let txg = fs.tree().pool().txg();
                if created {
                    assert!(
                        txg == acked || txg == acked + 1,
                        "avbrott vid {cut}: txg {txg}, bekräftad {acked}"
                    );
                    assert_eq!(snapshot(&mut fs), snaps[&txg], "avbrott vid {cut}");
                } else {
                    // Avbrott i Fs::create efter att dess transaktion nått disken: ett
                    // tomt filsystem med rotkatalog, aldrig något halvt.
                    assert_eq!(snapshot(&mut fs), Snap::new(), "avbrott vid {cut}");
                }
                fs.mkdir(ROOT_OBJ, b"efter").unwrap();
                fs.commit().unwrap();
            }
            Err(e) => assert!(!created, "avbrott vid {cut}: {e}"),
        }
    }
}
