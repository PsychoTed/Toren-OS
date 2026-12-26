// SPDX-License-Identifier: MIT OR Apache-2.0

//! A program that starts itself through `/usr/bin/bwrap`, as GTK's programs start the one that reads their pictures, and
//! prints what the helper can still do. There is no `bwrap` here: the library does its work (`bubblewrap.rs`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};

fn bwrap(options: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/bwrap");
    command.args(options);
    command
}

const OPTIONS: &[&str] = &[
    "--unshare-all",
    "--die-with-parent",
    "--chdir",
    "/",
    "--ro-bind",
    "/usr",
    "/usr",
    "--clearenv",
    "--setenv",
    "HOME",
    "/none",
];

/// A helper with these arguments. `forks`: with a copy of this program, not with its memory.
fn helper(what: &str, forks: bool) -> Command {
    let mut command = bwrap(OPTIONS);
    command.arg(std::env::current_exe().unwrap()).arg(what);
    if forks {
        // SAFETY: it does nothing.
        unsafe { command.pre_exec(|| Ok(())) };
    }
    command
}

fn outcome<T>(result: std::io::Result<T>) -> String {
    match result {
        Ok(_) => "yes".into(),
        Err(e) => format!("no, {}", e.raw_os_error().unwrap_or(0)),
    }
}

/// In the helper: tell what it can do.
fn tell() {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    println!("a file that it was given: {text}");
    println!(
        "HOME: {:?}, others: {}",
        std::env::var("HOME"),
        std::env::vars().count() - 1
    );
    println!(
        "folder: {:?}",
        std::env::current_dir().map_err(|e| e.kind())
    );
    println!(
        "its own program: {}",
        outcome(File::open(std::env::args().next().unwrap()))
    );
    println!("files in /: {:?}", fs::read_dir("/").map(Iterator::count));
    println!("/tmp: {}", outcome(fs::write("/tmp/helper", "x")));
    println!("a folder from here: {}", outcome(fs::read_dir(".")));
    println!(
        "sockets with a name: {}",
        outcome(UnixDatagram::unbound().and_then(|s| s.connect("/none")))
    );
    println!("network: {}", outcome(TcpStream::connect("127.0.0.1:9")));
    println!(
        "another program: {}",
        outcome(Command::new("/usr/bin/true").status())
    );
    let sum: u64 = std::thread::spawn(|| (0..1000).sum()).join().unwrap();
    println!("threads: {sum}");
    let (mut one, mut other) = UnixStream::pair().unwrap();
    one.write_all(b"hello").unwrap();
    drop(one);
    let mut text = String::new();
    other.read_to_string(&mut text).unwrap();
    println!("sockets of its own: {text}");
}

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("tell") => {
            tell();
            return ExitCode::from(3);
        }
        Some("wait") => loop {
            std::thread::park();
        },
        // Leaves a helper that waits for ever, with this program's output.
        Some("leave") => {
            helper("wait", true).spawn().unwrap();
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    // The disk of a test on Linux only has the folders of its own files.
    fs::create_dir_all(std::env::temp_dir()).unwrap();
    let file = std::env::temp_dir().join("helper-reads-this");
    fs::write(&file, "of the program").unwrap();
    for forks in [false, true] {
        println!("-- {}", if forks { "fork" } else { "vfork" });
        let output = helper("tell", forks)
            .stdin(File::open(&file).unwrap())
            .stderr(Stdio::inherit())
            .output()
            .unwrap();
        print!("{}", String::from_utf8(output.stdout).unwrap());
        println!("{}", output.status);
    }
    fs::remove_file(&file).unwrap();

    // Ends only when nobody has the output any more.
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("leave")
        .output()
        .unwrap();
    println!("-- its parent ended: {}", output.status);

    println!(
        "-- not there: {}",
        outcome(bwrap(OPTIONS).arg("/none").status())
    );
    ExitCode::SUCCESS
}
