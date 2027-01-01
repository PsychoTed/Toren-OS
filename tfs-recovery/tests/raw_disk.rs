// SPDX-License-Identifier: MIT OR Apache-2.0
//! The command line on a disk of the system itself (`/dev/loopN`, `/dev/rdiskN`, `\\.\PhysicalDriveN`), which
//! has rules that an image file does not have: whole sectors only, and no size. Somebody has to
//! attach the disk, so these run only when asked, as in `.github/workflows/tfs-recovery.yml`:
//!
//! 1. `RAW_IMAGE=disk.img cargo test --test raw_disk image -- --ignored` makes the disk's contents.
//! 2. Attach it as a disk, for reading only.
//! 3. `RAW_DISK=<the disk> cargo test --test raw_disk reads -- --ignored`.

mod common;

use std::path::PathBuf;
use std::process::Command;

use common::*;

fn from_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

#[test]
#[ignore = "writes the file RAW_IMAGE"]
fn image() {
    std::fs::write(from_env("RAW_IMAGE"), sealed_disk()).unwrap();
}

#[test]
#[ignore = "needs the disk RAW_DISK"]
fn reads() {
    let disk = from_env("RAW_DISK");
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("raw-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let secret = dir.join("secret");
    std::fs::write(&secret, format!("{PASSWORD}\n")).unwrap();
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_tfs-recovery"))
            .args(["--secret-stdin", &disk])
            .args(args)
            .stdin(std::fs::File::open(&secret).unwrap())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success(), "{args:?}: {err}");
        String::from_utf8(o.stdout).unwrap()
    };

    let info = run(&["info"]);
    assert!(info.contains("Toren TFS"), "{info}");
    assert!(info.contains("unlocked with the password"), "{info}");
    assert!(run(&["ls", "/docs"]).contains("notes.md"));
    for (n, (path, data)) in files().into_iter().enumerate() {
        let to = dir.join(n.to_string());
        run(&["cp", path, to.to_str().unwrap()]);
        assert!(std::fs::read(&to).unwrap() == data, "{path} differs");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
