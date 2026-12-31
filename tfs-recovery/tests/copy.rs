// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copying out: whole trees, single files, no overwriting, damaged data.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use tfs_recovery::copy::{Report, copy_out, host_name};
use tfs_recovery::{PoolPath, Unlock, open, resolve};

fn fresh_dir(name: &str) -> PathBuf {
    let d =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Where a pool path lands under `root`, with each name made host-safe.
fn host_path(root: &Path, pool_path: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in pool_path.trim_start_matches('/').split('/') {
        p.push(host_name(part.as_bytes()).0);
    }
    p
}

/// `/link` becomes the same link where the host has them, and is reported elsewhere. Returns what
/// else was reported.
fn problems_besides_the_link(r: &Report, dest: &Path) -> Vec<(String, String)> {
    let (link, others): (Vec<_>, Vec<_>) =
        r.problems.iter().cloned().partition(|(p, _)| p == "/link");
    if cfg!(unix) {
        assert_eq!((r.links, link.len()), (1, 0), "{link:?}");
        let target = std::fs::read_link(dest.join("link")).unwrap();
        assert_eq!(target, Path::new(LINK_TARGET));
    } else {
        assert_eq!((r.links, link.len()), (0, 1), "{link:?}");
        assert!(link[0].1.contains(LINK_TARGET), "{link:?}");
        assert!(std::fs::symlink_metadata(dest.join("link")).is_err());
    }
    others
}

#[test]
fn whole_volume_copies_and_a_second_copy_overwrites_nothing() {
    let img = write_temp("cp-all", &sealed_disk());
    let mut pool = open(&img, Unlock::Typed(PASSWORD)).unwrap();
    let (vol, obj) = resolve(&mut pool, &PoolPath::parse("/"), None).unwrap();
    let out = fresh_dir("cp-all");
    let dest = out.join("home");
    let mut seen = Vec::new();
    let r = copy_out(&mut pool, vol, obj, "/", &dest, &mut |p| {
        seen.push(p.to_string())
    });
    let problems = problems_besides_the_link(&r, &dest);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(r.files, files().len() as u64);
    assert_eq!(r.dirs, 3, "home, docs, docs/deep");
    assert_eq!(r.renamed.len(), 1, "{:?}", r.renamed);
    assert!(seen.contains(&"/docs/deep/big.bin".to_string()), "{seen:?}");
    for (p, data) in files() {
        let host = host_path(&dest, p);
        assert_eq!(std::fs::read(&host).unwrap(), data, "{p}");
        let mtime = std::fs::metadata(&host).unwrap().modified().unwrap();
        let secs = mtime
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(secs, 1_797_597_296, "{p} keeps its time");
    }

    // Again into the same place: everything is reported, nothing touched.
    std::fs::write(dest.join("a.txt"), b"mine").unwrap();
    let r = copy_out(&mut pool, vol, obj, "/", &dest, &mut |_| {});
    assert_eq!(r.files, 0);
    assert_eq!(
        r.problems.len(),
        1,
        "the root itself exists: {:?}",
        r.problems
    );
    let (_, a) = resolve(&mut pool, &PoolPath::parse("/a.txt"), None).unwrap();
    let r = copy_out(
        &mut pool,
        vol,
        a,
        "/a.txt",
        &dest.join("a.txt"),
        &mut |_| {},
    );
    assert_eq!(r.files, 0);
    assert!(
        r.problems[0].1.contains("not overwritten"),
        "{:?}",
        r.problems
    );
    assert_eq!(std::fs::read(dest.join("a.txt")).unwrap(), b"mine");

    drop(pool);
    std::fs::remove_dir_all(out).unwrap();
    std::fs::remove_file(img).unwrap();
}

/// Damage in a file's data: that file is reported and kept as `.partial`, every other file
/// is copied.
#[test]
fn damaged_data_is_reported_and_the_rest_is_copied() {
    let clean = sealed_pool(4096);
    let words = recovery_words();
    for block in (0..clean.len() / 4096).rev() {
        if clean[block * 4096..(block + 1) * 4096]
            .iter()
            .all(|&b| b == 0)
        {
            continue;
        }
        let mut damaged = clean.clone();
        damaged[block * 4096 + 2000] ^= 0x01;
        let img = write_temp(&format!("cp-damaged-{block}"), &damaged);
        let Ok(mut pool) = open(&img, Unlock::Typed(&words)) else {
            std::fs::remove_file(img).unwrap();
            continue;
        };
        let (vol, obj) = resolve(&mut pool, &PoolPath::parse("/"), None).unwrap();
        let out = fresh_dir(&format!("cp-damaged-{block}"));
        let dest = out.join("home");
        let r = copy_out(&mut pool, vol, obj, "/", &dest, &mut |_| {});
        let only = |(p, _): &&(String, String)| p != "/link";
        let others = r.problems.iter().filter(only).count();
        if others != 1 || r.files as usize != files().len() - 1 {
            drop(pool);
            std::fs::remove_dir_all(out).unwrap();
            std::fs::remove_file(img).unwrap();
            continue;
        }
        let problems = problems_besides_the_link(&r, &dest);
        let (bad, why) = &problems[0];
        assert_eq!(bad, "/docs/deep/big.bin", "{why}");
        assert!(why.contains("read failed"), "{why}");
        let partial = host_path(&dest, "/docs/deep/big.bin.partial");
        assert!(partial.exists(), "{why}");
        assert!(!host_path(&dest, "/docs/deep/big.bin").exists());
        for (p, data) in files() {
            if p != "/docs/deep/big.bin" {
                assert_eq!(std::fs::read(host_path(&dest, p)).unwrap(), data, "{p}");
            }
        }
        drop(pool);
        assert_eq!(std::fs::read(&img).unwrap(), damaged, "the image changed");
        std::fs::remove_dir_all(out).unwrap();
        std::fs::remove_file(img).unwrap();
        return;
    }
    panic!("no block whose damage only breaks big.bin");
}
