// SPDX-License-Identifier: MIT OR Apache-2.0
//! For `apps/windows-shortcuts.py`: stands in for the shell that runs Wine (user/linux-runtime/src/wine.rs). As an installer
//! does, it puts a shortcut on the desktop of its `C:`, if there is one that waits, and ends. For a first `C:` it leaves the file that
//! says that it is whole, as `first_drive.rs`.
use std::{env, fs, io};

fn main() -> io::Result<()> {
    let version = env::args().nth(4).unwrap_or_default();
    let prefix = env::home_dir().unwrap_or_default().join(".wine");
    fs::create_dir_all(&prefix)?;
    fs::write(prefix.join("toren-version"), &version)?;
    let waits = prefix.join("Later.lnk");
    if waits.exists() {
        fs::rename(waits, prefix.join("drive_c/users/Public/Desktop/Later.lnk"))?;
        println!("installs: done");
    }
    Ok(())
}
