// SPDX-License-Identifier: MIT OR Apache-2.0
//! What Linux programs store besides content: symbolic links, permission bits and changed times
//! (feature `INCOMPAT_FILE_ATTRS`). See TFS_FORMAT.md "Files" and "Feature flags".

use tfs::dev::*;
use tfs::format::{Features, INCOMPAT_FILE_ATTRS};
use tfs::fs::*;
use tfs::tree::Key;

const V: VolId = VolId(1);
const SALT: [u8; SALT_SIZE] = [0x5a; SALT_SIZE];

fn new_fs() -> Fs<MemDevice> {
    let mut fs = Fs::create(MemDevice::new(4096), [1; 16], [2; 16], false).unwrap();
    assert_eq!(fs.create_volume(b"vol", [9; 16], SALT).unwrap(), V);
    fs.commit().unwrap();
    fs
}

fn reopen(fs: Fs<MemDevice>) -> Fs<MemDevice> {
    Fs::open(fs.into_device(), false).unwrap().0
}

/// The features of the newest transaction on the disk.
fn features(fs: &mut Fs<MemDevice>) -> Features {
    fs.tree().pool().on_disk()[0].features
}

#[test]
fn links_keep_their_target_and_are_never_followed() {
    let mut fs = new_fs();
    fs.set_time(5);
    let d = fs.mkdir(V, ROOT_OBJ, b"d").unwrap();
    // In the leaf, just past what a leaf value holds, and the longest.
    let targets = [
        b"d".to_vec(),
        b"../no/such \xff thing".to_vec(),
        vec![b'x'; 1025],
        vec![b'y'; MAX_LINK_TARGET],
    ];
    for (i, target) in targets.iter().enumerate() {
        fs.symlink(V, ROOT_OBJ, &[b'0' + i as u8], target).unwrap();
    }
    fs.commit().unwrap();
    let mut fs = reopen(fs);
    for (i, target) in targets.iter().enumerate() {
        let name = [b'0' + i as u8];
        let e = fs.lookup(V, ROOT_OBJ, &name).unwrap().unwrap();
        assert_eq!(e.kind, ObjKind::Symlink);
        let ino = fs.stat(V, e.obj).unwrap();
        assert_eq!((ino.kind, ino.nlink), (ObjKind::Symlink, 1));
        assert_eq!((ino.size, ino.mtime_ns), (target.len() as u64, 5));
        assert_eq!(&fs.read_link(V, e.obj).unwrap(), target);
    }
    // `0` points at the directory `d`, but the path ends at the link.
    let l = fs.resolve(V, b"/0").unwrap();
    assert_ne!(l, d);
    assert_eq!(
        fs.resolve(V, b"/0/x"),
        Err(FsError::NotADirectory { obj: l })
    );
    // It is no file and no directory.
    assert_eq!(fs.read(V, l, 0, 1), Err(FsError::WrongType { obj: l }));
    assert_eq!(fs.write(V, l, 0, b"x"), Err(FsError::WrongType { obj: l }));
    assert_eq!(fs.truncate(V, l, 0), Err(FsError::WrongType { obj: l }));
    assert_eq!(
        fs.read_dir(V, l).unwrap_err(),
        FsError::NotADirectory { obj: l }
    );
    assert_eq!(
        fs.rmdir(V, ROOT_OBJ, b"0"),
        Err(FsError::NotADirectory { obj: l })
    );
    assert_eq!(fs.read_link(V, d), Err(FsError::WrongType { obj: d }));
}

#[test]
fn link_rules() {
    let mut fs = new_fs();
    for bad in [&b""[..], b"a\0b", &[b'x'; MAX_LINK_TARGET + 1]] {
        assert_eq!(
            fs.symlink(V, ROOT_OBJ, b"l", bad),
            Err(FsError::InvalidLinkTarget)
        );
    }
    let l = fs.symlink(V, ROOT_OBJ, b"l", b"t").unwrap();
    assert_eq!(
        fs.symlink(V, ROOT_OBJ, b"l", b"other"),
        Err(FsError::Exists)
    );
    assert_eq!(
        fs.symlink(V, ROOT_OBJ, b"a/b", b"t"),
        Err(FsError::InvalidName)
    );
    // One more name, and a name less.
    fs.link(V, ROOT_OBJ, b"m", l).unwrap();
    let e = fs.lookup(V, ROOT_OBJ, b"m").unwrap().unwrap();
    assert_eq!((e.obj, e.kind), (l, ObjKind::Symlink));
    fs.unlink(V, ROOT_OBJ, b"l").unwrap();
    assert_eq!(fs.stat(V, l).unwrap().nlink, 1);
    // As rename(2): a link and a file replace each other, a directory and a link do not.
    let f = fs.create_at(V, ROOT_OBJ, b"f", None).unwrap();
    let d = fs.mkdir(V, ROOT_OBJ, b"d").unwrap();
    assert_eq!(
        fs.rename(V, ROOT_OBJ, b"m", ROOT_OBJ, b"d"),
        Err(FsError::IsADirectory { obj: d })
    );
    assert_eq!(
        fs.rename(V, ROOT_OBJ, b"d", ROOT_OBJ, b"m"),
        Err(FsError::NotADirectory { obj: l })
    );
    fs.rename(V, ROOT_OBJ, b"m", ROOT_OBJ, b"f").unwrap();
    assert_eq!(fs.stat(V, f), Err(FsError::NotFound { obj: f }));
    fs.create_at(V, ROOT_OBJ, b"g", None).unwrap();
    fs.rename(V, ROOT_OBJ, b"g", ROOT_OBJ, b"f").unwrap();
    assert_eq!(fs.stat(V, l), Err(FsError::NotFound { obj: l }));
    // Nothing of a removed link is left, also when its target was a data block.
    fs.commit().unwrap();
    let before = fs.count_volume_space(V).unwrap();
    fs.symlink(V, ROOT_OBJ, b"long", &[b'x'; 4000]).unwrap();
    fs.commit().unwrap();
    assert!(fs.count_volume_space(V).unwrap() > before);
    fs.unlink(V, ROOT_OBJ, b"long").unwrap();
    fs.commit().unwrap();
    assert_eq!(fs.count_volume_space(V).unwrap(), before);
}

#[test]
fn permissions_and_times() {
    let mut fs = new_fs();
    fs.set_time(5);
    let f = fs.create_at(V, ROOT_OBJ, b"f", None).unwrap();
    let l = fs.symlink(V, ROOT_OBJ, b"l", b"f").unwrap();
    assert_eq!(fs.stat(V, f).unwrap().permissions, None);
    fs.set_time(6);
    fs.set_permissions(V, f, 0o4755).unwrap();
    fs.set_permissions(V, ROOT_OBJ, 0).unwrap();
    let ino = fs.stat(V, f).unwrap();
    assert_eq!((ino.permissions, ino.mtime_ns), (Some(0o4755), 5));
    assert_eq!(ino.ctime_ns, 6);
    assert_eq!(
        fs.set_permissions(V, f, 0o10000),
        Err(FsError::InvalidPermissions)
    );
    assert_eq!(
        fs.set_permissions(V, l, 0o777),
        Err(FsError::WrongType { obj: l })
    );
    // Other changes keep them.
    fs.write(V, f, 0, b"content").unwrap();
    fs.rename(V, ROOT_OBJ, b"f", ROOT_OBJ, b"g").unwrap();
    fs.set_mtime(V, f, 1).unwrap();
    fs.set_mtime(V, l, 2).unwrap();
    fs.commit().unwrap();
    let mut fs = reopen(fs);
    let ino = fs.stat(V, f).unwrap();
    assert_eq!(
        (ino.permissions, ino.mtime_ns, ino.size),
        (Some(0o4755), 1, 7)
    );
    assert_eq!(fs.stat(V, l).unwrap().mtime_ns, 2);
    // "None of them" is not "never set".
    assert_eq!(fs.stat(V, ROOT_OBJ).unwrap().permissions, Some(0));
}

/// Older code must refuse a pool with the new inodes, and only such a pool.
#[test]
fn the_feature_comes_with_the_first_use() {
    let mut fs = new_fs();
    let f = fs.create_at(V, ROOT_OBJ, b"f", None).unwrap();
    fs.set_mtime(V, f, 9).unwrap();
    fs.commit().unwrap();
    assert_eq!(features(&mut fs), Features::default());
    // Refused calls and a dropped transaction do not count.
    fs.symlink(V, ROOT_OBJ, b"f", b"t").unwrap_err();
    fs.commit().unwrap();
    assert_eq!(features(&mut fs), Features::default());
    fs.symlink(V, ROOT_OBJ, b"l", b"t").unwrap();
    fs.discard().unwrap();
    fs.create_at(V, ROOT_OBJ, b"g", None).unwrap();
    fs.commit().unwrap();
    assert_eq!(features(&mut fs), Features::default());

    fs.set_permissions(V, f, 0o600).unwrap();
    fs.commit().unwrap();
    let with = Features {
        incompat: INCOMPAT_FILE_ATTRS,
        ..Features::default()
    };
    assert_eq!(features(&mut fs), with);
    // Every later transaction has it, also after a mount and when nothing uses it any more:
    // an older transaction or a snapshot can.
    let mut fs = reopen(fs);
    fs.unlink(V, ROOT_OBJ, b"f").unwrap();
    fs.commit().unwrap();
    assert_eq!(features(&mut fs), with);

    let mut fs = new_fs();
    fs.symlink(V, ROOT_OBJ, b"l", b"t").unwrap();
    fs.commit().unwrap();
    assert_eq!(features(&mut fs), with);
}

/// The byte positions, against TFS_FORMAT.md, and what a reader refuses.
#[test]
fn layout_matches_spec() {
    let ino = Inode {
        kind: ObjKind::Dir,
        chunk_log2: 17,
        nlink: 1,
        size: 0,
        mtime_ns: 7,
        ctime_ns: 8,
        btime_ns: 9,
        permissions: Some(0o7654),
    };
    let b = ino.encode();
    assert_eq!(&b[0..4], &[1, 2, 17, 1]);
    assert_eq!(&b[40..42], &0o7654u16.to_le_bytes());
    assert!(b[42..].iter().all(|&x| x == 0));
    assert_eq!(Inode::decode(&b), Some(ino));
    let with = |edit: &dyn Fn(&mut [u8; INODE_SIZE])| {
        let mut c = b;
        edit(&mut c);
        Inode::decode(&c)
    };
    assert_eq!(with(&|b| b[3] = 0), None, "bits without the flag");
    assert_eq!(with(&|b| b[3] = 2), None, "an unknown flag");
    assert_eq!(with(&|b| b[41] |= 0x10), None, "bits past 0o7777");
    assert_eq!(with(&|b| b[42] = 1), None, "reserved");
    assert_eq!(with(&|b| b[1] = 4), None, "an unknown type");
    let link = |size: u64, flag: u8| {
        with(&|b| {
            b[1] = 3;
            b[3] = flag;
            b[8..16].copy_from_slice(&size.to_le_bytes());
            b[40..42].fill(0);
        })
        .is_some()
    };
    assert!(link(1, 0) && link(4095, 0));
    assert!(!link(0, 0) && !link(4096, 0) && !link(1, 1));
}

/// A target that does not match its inode is an error, not a shorter path.
#[test]
fn forged_targets_are_errors() {
    for forged in [&b"tar"[..], b"targets", b"tar\0et"] {
        let mut fs = new_fs();
        let l = fs.symlink(V, ROOT_OBJ, b"l", b"target").unwrap();
        fs.volume_tree(V)
            .insert(Key::new(l, KIND_DATA, 0), forged)
            .unwrap();
        assert_eq!(
            fs.read_link(V, l),
            Err(FsError::InvalidChunk { obj: l, pos: 0 })
        );
    }
}
