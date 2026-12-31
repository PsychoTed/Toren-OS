// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finding and unlocking pools, and reading them without writing a byte.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use common::*;
use tfs::fs::ROOT_OBJ;
use tfs_recovery::{OpenError, PoolPath, Unlock, open, resolve};

fn read_file(pool: &mut tfs_recovery::Pool, path: &str) -> Vec<u8> {
    let (vol, obj) = resolve(pool, &PoolPath::parse(path), None).unwrap();
    let size = pool.fs.stat(vol, obj).unwrap().size;
    pool.fs.read(vol, obj, 0, size as usize).unwrap()
}

#[test]
fn gpt_disk_opens_with_recovery_words_and_password_and_is_not_changed() {
    let disk = sealed_disk();
    let path = write_temp("gpt", &disk);
    assert!(matches!(open(&path, Unlock::None), Err(OpenError::Locked)));

    let words = recovery_words();
    let mut pool = open(&path, Unlock::Typed(&words)).unwrap();
    assert_eq!(pool.unlocked_with, Some("recovery key"));
    assert_eq!(pool.location.offset, 1 << 20);
    assert!(
        pool.location.how.contains("Toren TFS"),
        "{}",
        pool.location.how
    );
    for (p, data) in files() {
        assert_eq!(read_file(&mut pool, p), data, "{p}");
    }
    assert_eq!(pool.refused_writes(), 0);
    drop(pool);

    let mut pool = open(&path, Unlock::Typed(PASSWORD)).unwrap();
    assert_eq!(pool.unlocked_with, Some("password"));
    assert_eq!(read_file(&mut pool, "home:/a.txt"), b"hello from Toren\n");
    drop(pool);

    assert_eq!(std::fs::read(&path).unwrap(), disk, "the image changed");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn wrong_secrets_are_refused() {
    let path = write_temp("wrong", &sealed_disk());
    assert!(matches!(
        open(&path, Unlock::Typed("not the password")),
        Err(OpenError::NotUnlocked { hint: None })
    ));
    // 24 known words with a bad checksum: tried as a password, then explained.
    let mut w: Vec<String> = recovery_words().split(' ').map(String::from).collect();
    w.swap(0, 1);
    match open(&path, Unlock::Typed(&w.join(" "))) {
        Err(OpenError::NotUnlocked { hint: Some(why) }) => {
            assert!(why.contains("checksum"), "{why}")
        }
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("opened"),
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn bare_pool_image_opens() {
    let path = write_temp("bare", &sealed_pool(4096));
    let mut pool = open(&path, Unlock::Typed(&recovery_words().to_uppercase())).unwrap();
    assert_eq!(pool.location.offset, 0);
    assert_eq!(read_file(&mut pool, "/docs/notes.md"), b"# Notes\n");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn blank_disk_is_not_a_pool() {
    let path = write_temp("blank", &vec![0; 1 << 20]);
    match open(&path, Unlock::None) {
        Err(OpenError::Disk(e)) => assert!(e.contains("no TFS pool"), "{e}"),
        _ => panic!("expected no pool"),
    }
    std::fs::remove_file(path).unwrap();
}

fn cli(args: &[&str], stdin: &str) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tfs-recovery"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A usage error exits before reading: a broken pipe is fine then.
    let _ = c.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = c.wait_with_output().unwrap();
    (
        o.status.code().unwrap(),
        String::from_utf8(o.stdout).unwrap(),
        String::from_utf8(o.stderr).unwrap(),
    )
}

#[test]
fn command_line_info_and_ls() {
    let path = write_temp("cli", &sealed_disk());
    let p = path.to_str().unwrap();
    let (code, out, err) = cli(&["--secret-stdin", p, "info"], &format!("{PASSWORD}\n"));
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("unlocked with the password"), "{out}");
    assert!(out.contains("key slot 0: Recovery"), "{out}");
    assert!(out.contains("volume:     home (default, system)"), "{out}");

    let (code, out, err) = cli(&["--secret-stdin", p, "ls", "/docs"], &recovery_words());
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert!(
        lines[0].starts_with("d ") && lines[0].ends_with("deep/"),
        "{out}"
    );
    assert!(lines[1].contains(" 0 B  2026-12-18 12:34  empty"), "{out}");
    assert!(lines[2].ends_with("notes.md"), "{out}");

    let (code, _, err) = cli(&["--secret-stdin", p, "ls"], "nope\n");
    assert_eq!(code, 3, "{err}");
    let (code, _, _) = cli(&[p, "frobnicate"], "");
    assert_eq!(code, 2);
    std::fs::remove_file(path).unwrap();
}

/// What was removed or changed after a snapshot is still found in it, by its name or its number.
#[test]
fn a_snapshot_has_what_the_volume_had() {
    let mut number = 0;
    let image = sealed_pool_then(4096, |fs, vol| {
        number = fs.snapshot(vol, b"before").unwrap();
        let docs = fs.lookup(vol, ROOT_OBJ, b"docs").unwrap().unwrap().obj;
        fs.unlink(vol, docs, b"notes.md").unwrap();
        let a = fs.lookup(vol, ROOT_OBJ, b"a.txt").unwrap().unwrap().obj;
        fs.write(vol, a, 0, b"HELLO").unwrap();
        fs.snapshot(vol, b"after").unwrap();
    });
    let path = write_temp("snapshot", &image);
    let p = path.to_str().unwrap();
    let run = |args: &[&str]| cli(&[&["--secret-stdin"], args].concat(), PASSWORD);

    let (code, out, err) = run(&[p, "snapshots"]);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines[0].trim_start().starts_with(&format!("{number} ")));
    assert!(lines[0].ends_with(" before") && lines[1].ends_with(" after"));
    assert_eq!(run(&[p, "snapshots", "home:"]).1, out);

    let number = number.to_string();
    for (snapshot, has_notes) in [("before", true), (&number, true), ("after", false)] {
        let (code, out, err) = run(&["--snapshot", snapshot, p, "ls", "/docs"]);
        assert_eq!(code, 0, "{err}");
        assert_eq!(out.contains("notes.md"), has_notes, "{snapshot}: {out}");
    }
    let to = path.with_extension("copy");
    let to = to.to_str().unwrap();
    let (code, _, err) = run(&["--snapshot", "before", p, "cp", "/a.txt", to]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read(to).unwrap(), b"hello from Toren\n");
    let (code, _, err) = run(&["--snapshot", "never", p, "ls"]);
    assert_eq!(code, 1);
    assert!(err.contains("home has no snapshot never"), "{err}");
    assert_eq!(run(&["--snapshot", "before", p, "info"]).0, 2);
    assert_eq!(run(&[p, "ls", "--snapshot"]).0, 2);

    assert_eq!(std::fs::read(&path).unwrap(), image, "the image changed");
    std::fs::remove_file(to).unwrap();
    std::fs::remove_file(path).unwrap();
}

/// A damaged copy of a tree node: TFS reads the other copy and would repair the bad one. The
/// tool refuses that write, reads everything, and leaves the image exactly as it was.
#[test]
fn damaged_node_copy_is_read_around_and_not_repaired() {
    let clean = sealed_pool(4096);
    let words = recovery_words();
    // Find a block whose damage TFS wants to repair: a node copy.
    for block in 0..clean.len() / 4096 {
        if clean[block * 4096..(block + 1) * 4096]
            .iter()
            .all(|&b| b == 0)
        {
            continue;
        }
        let mut img = clean.clone();
        img[block * 4096 + 100] ^= 0x40;
        let path = write_temp(&format!("damaged-{block}"), &img);
        let opened = open(&path, Unlock::Typed(&words));
        let Ok(mut pool) = opened else {
            std::fs::remove_file(path).unwrap();
            continue;
        };
        if pool.refused_writes() == 0 {
            drop(pool);
            std::fs::remove_file(path).unwrap();
            continue;
        }
        for (p, data) in files() {
            assert_eq!(
                read_file(&mut pool, p),
                data,
                "{p} with block {block} damaged"
            );
        }
        drop(pool);
        assert_eq!(std::fs::read(&path).unwrap(), img, "the image changed");
        std::fs::remove_file(path).unwrap();
        return;
    }
    panic!("no block whose damage TFS repairs");
}

#[test]
fn command_line_cp() {
    let path = write_temp("cli-cp", &sealed_disk());
    let p = path.to_str().unwrap();
    let out =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-cp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let o = out.to_str().unwrap();

    let (code, _, err) = cli(&["--secret-stdin", p, "cp", "/docs", o], PASSWORD);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("copied 3 files"), "{err}");
    assert_eq!(
        std::fs::read(out.join("docs/notes.md")).unwrap(),
        b"# Notes\n"
    );

    // A file to a new name, then the same again: refused, exit 1.
    let to = out.join("copy.txt");
    let t = to.to_str().unwrap();
    let (code, _, err) = cli(&["--secret-stdin", p, "cp", "home:/a.txt", t], PASSWORD);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read(&to).unwrap(), b"hello from Toren\n");
    let (code, _, err) = cli(&["--secret-stdin", p, "cp", "/a.txt", t], PASSWORD);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("not overwritten"), "{err}");

    let (code, _, _) = cli(&["--secret-stdin", p, "cp", "/a.txt"], PASSWORD);
    assert_eq!(code, 2);
    std::fs::remove_dir_all(out).unwrap();
    std::fs::remove_file(path).unwrap();
}
