// SPDX-License-Identifier: MIT OR Apache-2.0

//! A program that starts itself through `zypak-wrapper` and `cobalt`, as scripts in apps from Flathub start browsers.
//! Neither is there: the library does their work (`starters.rs`).

use std::fs;
use std::process::Command;

fn run(program: &str, args: &[&str]) {
    match Command::new(program).args(args).status() {
        Ok(status) => println!("{program}: {:?}", status.code()),
        Err(e) => println!("{program}: error {}", e.raw_os_error().unwrap_or(0)),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args[0].starts_with("/app/") {
        println!("browser: {args:?}");
        return;
    }
    for folder in ["/app/one", "/app/etc", "/app/bin"] {
        fs::create_dir_all(folder).unwrap();
    }
    let own = std::env::current_exe().unwrap();
    fs::copy(own, "/app/one/one").unwrap();

    run("/app/bin/zypak-wrapper", &["/app/one/one", "--new"]);
    run("/app/bin/zypak-wrapper.sh", &["/app/none"]);
    run("/app/bin/cobalt", &["no settings"]);
    let settings = [
        "[Application]\nName=one\n",
        "[Application]\nEntryPoint=/app/one/one\n",
        "[Application]\nName=none\n",
    ];
    for text in settings {
        fs::write("/app/etc/cobalt.ini", text).unwrap();
        run("/app/bin/cobalt", &["--new", "page"]);
    }
}
