// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts what `make wine-dialogs` built into `linux-runtime` (`TOREN_WINE_DIALOGS`, a folder). Without it (a plain workspace
//! build, the host tests) the files are empty, and Windows programs keep Wine's own dialogs.

use std::path::{Path, PathBuf};

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    println!("cargo:rerun-if-env-changed=TOREN_WINE_DIALOGS");
    let from = std::env::var("TOREN_WINE_DIALOGS")
        .ok()
        .filter(|from| !from.is_empty());
    for name in ["ask", "comdlg32-x86_64.dll", "comdlg32-i386.dll"] {
        let data = from.as_ref().map_or_else(Vec::new, |from| {
            let path = Path::new(from).join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        });
        std::fs::write(out.join(name), data).expect("write the file");
    }
}
