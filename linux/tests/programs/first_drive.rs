// SPDX-License-Identifier: MIT OR Apache-2.0
//! For the case `linux-windows`: stands in for the shell that makes a first `C:` with Wine (user/linux-runtime/src/wine.rs). It
//! gets `-c`, the script, a name and the version of Wine, and leaves only the file that says that the `C:` is whole.
use std::{env, fs, io};

fn main() -> io::Result<()> {
    let version = env::args().nth(4).unwrap_or_default();
    let prefix = env::home_dir().unwrap_or_default().join(".wine");
    fs::create_dir_all(&prefix)?;
    fs::write(prefix.join("toren-version"), &version)?;
    println!("a first C: for version {version}");
    Ok(())
}
