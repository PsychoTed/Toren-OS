// SPDX-License-Identifier: MIT OR Apache-2.0

//! Real Linux programs, statically linked with musl, run through the library and natively. Both
//! runs must give the same output and the same end. Needs the Rust target
//! `x86_64-unknown-linux-musl` (`rustup target add`), which brings its own musl.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod host;

use host::Finished;
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use toren_linux::{ElfError, LoadError, Program};

/// Compile `tests/programs/<name>.rs`, as a fixed-address or a position-independent program.
fn compile(name: &str, relocatable: bool) -> PathBuf {
    static DONE: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let kind = if relocatable { "pie" } else { "static" };
    // Held while compiling: tests share programs, and one that runs cannot be written.
    let mut done = DONE.lock().unwrap_or_else(PoisonError::into_inner);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{kind}"));
    if done.contains(&out) {
        return out;
    }
    let source = format!("{}/tests/programs/{name}.rs", env!("CARGO_MANIFEST_DIR"));
    let status = Command::new("rustc")
        .args([
            "--edition=2024",
            "-O",
            "--target=x86_64-unknown-linux-musl",
            "-C",
        ])
        .arg(format!("relocation-model={kind}"))
        .args(["-o".as_ref(), out.as_os_str(), source.as_ref()])
        .status()
        .expect("run rustc");
    assert!(
        status.success(),
        "is the target x86_64-unknown-linux-musl installed?"
    );
    done.insert(out.clone());
    out
}

fn native(path: &PathBuf, args: &[&str], input: &[u8]) -> Finished {
    let mut child = Command::new(path)
        .args(args)
        .env_clear()
        .env("GREETING", "hej")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run natively");
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    Finished {
        status: out.status.code(),
        signal: out.status.signal(),
        stdout: out.stdout,
        stderr: out.stderr,
    }
}

fn compare(path: PathBuf, args: &[&str], input: &[u8]) -> Finished {
    let file = std::fs::read(&path).unwrap();
    let name = path.to_str().unwrap();
    let argv: Vec<&str> = std::iter::once(name).chain(args.iter().copied()).collect();
    let program = Program {
        file: &file,
        name,
        args: &argv,
        env: &["GREETING=hej"],
    };
    let ours = host::run(program, input).expect("load the program");
    let theirs = native(&path, args, input);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    for (ours, theirs) in text(&ours.stdout).lines().zip(text(&theirs.stdout).lines()) {
        assert_eq!(ours, theirs);
    }
    assert_eq!(ours.stdout.len(), theirs.stdout.len());
    assert_eq!(text(&ours.stderr), text(&theirs.stderr));
    assert_eq!((ours.status, ours.signal), (theirs.status, theirs.signal));
    ours
}

#[test]
fn hello_through_the_c_library() {
    for relocatable in [false, true] {
        let ours = compare(compile("hello", relocatable), &["a", "b c"], b"");
        assert_eq!(
            (ours.status, ours.stdout.starts_with(b"hello, 3 arguments")),
            (Some(7), true)
        );
    }
}

#[test]
fn a_rust_program_with_heap_input_and_time() {
    let ours = compare(compile("work", true), &["work"], b"one\ntwo\nthree\n");
    assert_eq!(ours.status, Some(0));
}

#[test]
fn a_panic_that_aborts() {
    let ours = compare(compile("work", true), &["abort"], b"");
    assert_eq!(ours.signal, Some(libc::SIGABRT));
}

#[test]
fn answers_to_bad_arguments_are_the_same() {
    compare(compile("edges", false), &[], b"");
}

#[test]
fn a_dynamically_linked_program_is_refused() {
    let file = std::fs::read("/proc/self/exe").unwrap();
    let program = Program {
        file: &file,
        name: "p",
        args: &["p"],
        env: &[],
    };
    assert_eq!(
        host::run(program, b""),
        Err(LoadError::Elf(ElfError::NeedsInterpreter))
    );
}
