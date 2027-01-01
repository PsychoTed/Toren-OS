// SPDX-License-Identifier: MIT OR Apache-2.0

//! Real Linux programs, run through the library and natively. Both runs must give the same output
//! and the same end, and leave the same files. Most are compiled twice: statically with musl, and
//! dynamically with this system's glibc. Needs the Rust target `x86_64-unknown-linux-musl`
//! (`rustup target add`), which brings its own musl, a static BusyBox (`apt install
//! busybox-static`), Wine (`apt install wine64`) with the Rust target `x86_64-pc-windows-msvc`, and programs that every Ubuntu or Debian for developers has: Bash, coreutils,
//! Perl and Python.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod host;

use host::{Finished, TimeLimit, Tree};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, lchown, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};
use toren_linux::{ElfError, Files, Kind, LoadError, Node, Program};

/// How a test program is linked.
#[derive(Clone, Copy, Debug)]
enum Linked {
    /// Static with musl, at a fixed address.
    Static,
    /// Static with musl, at any address.
    Pie,
    /// With the C library of this system (glibc), by its `ld.so`.
    Dynamic,
}

/// Compile `tests/programs/<name>.rs`.
fn compile(name: &str, linked: Linked) -> PathBuf {
    static DONE: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let (target, model) = match linked {
        Linked::Static => ("x86_64-unknown-linux-musl", "static"),
        Linked::Pie => ("x86_64-unknown-linux-musl", "pie"),
        Linked::Dynamic => ("x86_64-unknown-linux-gnu", "pic"),
    };
    // Held while compiling: tests share programs, and one that runs cannot be written.
    let mut done = DONE.lock().unwrap_or_else(PoisonError::into_inner);
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{linked:?}"));
    if done.contains(&out) {
        return out;
    }
    let source = format!("{}/tests/programs/{name}.rs", env!("CARGO_MANIFEST_DIR"));
    let status = Command::new("rustc")
        .args(["--edition=2024", "-O", "--target", target])
        .args(["-C", &format!("relocation-model={model}")])
        .args(["-o".as_ref(), out.as_os_str(), source.as_ref()])
        .status()
        .expect("run rustc");
    assert!(status.success(), "is the target {target} installed?");
    done.insert(out.clone());
    out
}

/// The loader and the libraries that a program starts with.
fn libraries(program: &Path) -> Vec<PathBuf> {
    let out = Command::new("ldd").arg(program).output().expect("run ldd");
    let text = String::from_utf8(out.stdout).unwrap();
    text.split_whitespace()
        .filter(|word| word.starts_with('/') && !word.ends_with(':'))
        .map(PathBuf::from)
        .collect()
}

/// Put a program and its libraries in the test host's files, where this system has them.
fn install(tree: &mut Tree, program: &Path) {
    for path in std::iter::once(program.to_owned()).chain(libraries(program)) {
        let folder = tree.create_folders(path.parent().unwrap().to_str().unwrap());
        let name = path.file_name().unwrap().as_bytes();
        if tree.lookup(folder, name).is_err() {
            let data = fs::read(&path).unwrap();
            let file = tree.create(folder, name, Kind::File, 0o755).unwrap();
            assert_eq!(tree.write_file(file, 0, &data), Ok(data.len()));
        }
    }
}

/// The user that both runs have. Root is not held back by permissions, so it becomes another.
fn user() -> u32 {
    // SAFETY: only returns a number.
    match unsafe { libc::geteuid() } {
        0 => 1000,
        user => user,
    }
}

fn is_root() -> bool {
    // SAFETY: only returns a number.
    unsafe { libc::geteuid() == 0 }
}

/// A folder for one test, which the program starts in, and the files of the system around it.
struct Folder {
    path: PathBuf,
    system: Tree,
}

impl Folder {
    fn new(name: &str) -> Folder {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.files"));
        // Left over from a failed run, perhaps with a locked folder in it.
        if path.exists() {
            let status = Command::new("chmod")
                .arg("-R")
                .arg("u+rwx")
                .arg(&path)
                .status();
            assert!(status.unwrap().success());
            fs::remove_dir_all(&path).unwrap();
        }
        let folder = Folder {
            path,
            system: Folder::system(),
        };
        folder.folder("");
        folder
    }

    fn own(&self, name: &str) {
        if is_root() {
            chown(self.path.join(name), Some(user()), Some(user())).unwrap();
        }
    }

    fn folder(&self, name: &str) {
        fs::create_dir(self.path.join(name)).unwrap();
        self.mode(name, 0o755);
        self.own(name);
    }

    fn file(&self, name: &str, data: &[u8]) {
        let path = self.path.join(name);
        fs::write(&path, data).unwrap();
        self.mode(name, 0o644);
        // Old enough that `ls` shows the year, and not the time of day.
        let time = UNIX_EPOCH + Duration::from_secs(1_000_000_000 + data.len() as u64);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        self.own(name);
    }

    fn mode(&self, name: &str, mode: u32) {
        fs::set_permissions(self.path.join(name), Permissions::from_mode(mode)).unwrap();
    }

    fn link(&self, name: &str, target: &str) {
        let path = self.path.join(name);
        symlink(target, &path).unwrap();
        if is_root() {
            lchown(path, Some(user()), Some(user())).unwrap();
        }
    }

    /// Copy a real folder into the files of the test host.
    fn copy(from: &Path, tree: &mut Tree, to: Node) {
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let (path, name) = (entry.path(), entry.file_name());
            let metadata = entry.metadata().unwrap();
            let mode = (metadata.mode() & 0o7777) as u16;
            // The test must see what the program may not.
            let needed = if metadata.is_dir() { 0o500 } else { 0o400 };
            let hidden = !metadata.is_symlink() && mode & needed != needed;
            if hidden {
                fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
            }
            let node = if metadata.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                tree.create_link(to, name.as_bytes(), target.as_os_str().as_bytes())
                    .unwrap();
                tree.lookup(to, name.as_bytes()).unwrap().0
            } else if metadata.is_dir() {
                let node = tree
                    .create(to, name.as_bytes(), Kind::Folder, mode)
                    .unwrap();
                Folder::copy(&path, tree, node);
                node
            } else {
                let node = tree.create(to, name.as_bytes(), Kind::File, mode).unwrap();
                let data = fs::read(&path).unwrap();
                assert!(data.is_empty() || tree.write_file(node, 0, &data) == Ok(data.len()));
                node
            };
            if hidden {
                fs::set_permissions(&path, metadata.permissions()).unwrap();
            }
            let time = metadata.mtime() as u64 * 1_000_000_000 + metadata.mtime_nsec() as u64;
            tree.set_modified(node, time).unwrap();
        }
    }

    fn system() -> Tree {
        let mut tree = host::no_files();
        // Names of users and groups, and the program that the links of the shell test name.
        for (folder, names, mode) in [
            (
                "/etc",
                ["passwd", "group", "nsswitch.conf"].as_slice(),
                0o644,
            ),
            ("/usr/bin", &["busybox"], 0o755),
        ] {
            let to = tree.create_folders(folder);
            for name in names {
                if let Ok(data) = fs::read(Path::new(folder).join(name)) {
                    let file = tree.create(to, name.as_bytes(), Kind::File, mode).unwrap();
                    assert_eq!(tree.write_file(file, 0, &data), Ok(data.len()));
                }
            }
        }
        // What `system` and `popen` of the C library run.
        let bin = tree.create_folders("/bin");
        tree.create_link(bin, b"sh", b"/usr/bin/busybox").unwrap();
        tree
    }

    /// Give the programs a program or a folder of this system.
    fn needs(&mut self, path: &Path) {
        if path.is_dir() {
            let to = self.system.create_folders(path.to_str().unwrap());
            Folder::copy(path, &mut self.system, to);
        } else {
            install(&mut self.system, path);
        }
    }

    /// The files as the test host has them.
    fn tree(&self) -> (Tree, Node) {
        let mut tree = self.system.clone();
        let node = tree.create_folders(self.path.to_str().unwrap());
        Folder::copy(&self.path, &mut tree, node);
        (tree, node)
    }

    fn contents(tree: &mut Tree, node: Node) -> BTreeMap<String, (String, Vec<u8>)> {
        let mut out = BTreeMap::new();
        tree.contents(node, "", &mut out);
        out
    }
}

fn native(path: &Path, args: &[&str], input: &[u8], folder: &Path) -> Finished {
    let mut command = Command::new(path);
    if is_root() {
        command.uid(user()).gid(user());
    }
    // SAFETY: both functions are async-signal-safe, and the limit outlives the call.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o022);
            // No core files among the results.
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            libc::setrlimit(libc::RLIMIT_CORE, &raw const none);
            Ok(())
        });
    }
    let mut child = command
        .args(args)
        .env_clear()
        .env("GREETING", "hej")
        .env("PATH", "bin")
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run natively");
    // A program that does not read its input may already have ended.
    let _ = child.stdin.take().unwrap().write_all(input);
    let name = path.file_name().unwrap().display();
    let limit = TimeLimit::new(child.id(), format!("{name} {args:?} on Linux itself"));
    // Both are at their end when the program is, or when nobody has them any more.
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut errors = child.stderr.take().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| errors.read_to_end(&mut stderr).unwrap());
        let mut output = child.stdout.take().unwrap();
        output.read_to_end(&mut stdout).unwrap();
    });
    drop(limit);
    let status = child.wait().unwrap();
    Finished {
        status: status.code(),
        signal: status.signal(),
        stdout,
        stderr,
    }
}

/// Run a program both ways in the folder, and compare everything that can be seen of it.
fn compare_in(folder: &Folder, path: &Path, args: &[&str], input: &[u8]) -> Finished {
    let file = fs::read(path).unwrap();
    let name = path.to_str().unwrap();
    let argv: Vec<&[u8]> = std::iter::once(&name)
        .chain(args)
        .map(|arg| arg.as_bytes())
        .collect();
    let program = Program {
        file: &file,
        name: name.as_bytes(),
        args: &argv,
        env: &[b"GREETING=hej", b"PATH=bin"],
        folder: folder.path.as_os_str().as_bytes(),
    };
    let (mut tree, node) = folder.tree();
    install(&mut tree, path);
    let (ours, mut tree) =
        host::run(program, user(), input, tree, false).expect("load the program");
    let theirs = native(path, args, input, &folder.path);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let lines = |b: &[u8]| text(b).lines().map(String::from).collect::<Vec<_>>();
    let different: Vec<_> = lines(&ours.stdout)
        .into_iter()
        .zip(lines(&theirs.stdout))
        .filter(|(ours, theirs)| ours != theirs)
        .map(|(ours, theirs)| format!("\n ours: {ours}\nLinux: {theirs}"))
        .collect();
    assert!(different.is_empty(), "{args:?}:{}", different.concat());
    assert_eq!(
        text(&ours.stdout),
        text(&theirs.stdout),
        "{args:?}, errors: {}",
        text(&ours.stderr)
    );
    assert_eq!(text(&ours.stderr), text(&theirs.stderr), "{args:?}");
    assert_eq!(
        (ours.status, ours.signal),
        (theirs.status, theirs.signal),
        "{args:?}"
    );

    let ours_left = Folder::contents(&mut tree, node);
    let (mut native_tree, node) = folder.tree();
    let native_left = Folder::contents(&mut native_tree, node);
    let names: BTreeSet<_> = ours_left.keys().chain(native_left.keys()).collect();
    for name in names {
        let [ours, theirs] =
            [&ours_left, &native_left].map(|files| files.get(name).cloned().unwrap_or_default());
        assert_eq!(ours.0, theirs.0, "{name} after {args:?}");
        if ours.1 != theirs.1 {
            let same = ours.1.iter().zip(&theirs.1).take_while(|(a, b)| a == b);
            let at = same.count();
            let [a, b] = [&ours.1, &theirs.1].map(|data| text(&data[at..data.len().min(at + 80)]));
            panic!("{name} after {args:?}, from byte {at}:\n ours: {a:?}\nLinux: {b:?}");
        }
    }
    ours
}

fn compare(path: PathBuf, args: &[&str], input: &[u8]) -> Finished {
    let test = std::thread::current().name().unwrap().to_owned();
    compare_in(&Folder::new(&test), &path, args, input)
}

#[test]
fn hello_through_the_c_library() {
    for linked in [Linked::Static, Linked::Pie, Linked::Dynamic] {
        let ours = compare(compile("hello", linked), &["a", "b c"], b"");
        assert_eq!(
            (ours.status, ours.stdout.starts_with(b"hello, 3 arguments")),
            (Some(7), true)
        );
    }
}

#[test]
fn a_rust_program_with_heap_input_and_time() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("work", linked), &["work"], b"one\ntwo\nthree\n");
        assert_eq!(ours.status, Some(0));
    }
}

/// The program with which `tests/linux_programs.py` tries the disk on Toren.
#[test]
fn files_for_the_disk() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("disk", linked), &["save"], b"");
        assert_eq!(ours.stdout, b"still here, with 0 names\n");
    }
}

/// The disk gets full on Toren (`tests/linux_programs.py`).
#[test]
fn many_large_writes() {
    let ours = compare(compile("full", Linked::Static), &[], b"");
    assert_eq!(ours.status, Some(0));
}

/// What it does on a terminal is compared on Toren (`tests/linux_programs.py`).
#[test]
fn no_terminal() {
    let ours = compare(compile("terminal", Linked::Static), &[], b"");
    assert_eq!(ours.status, Some(0));
}

/// What programs like terminals and `ssh` do with `/dev/ptmx`.
#[test]
fn pseudoterminals() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("ptys", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

/// Only that the program works. The times that it is for are measured on Toren.
#[test]
fn how_long_things_take() {
    let f = Folder::new("speed");
    let ours = compare_in(&f, &compile("speed", Linked::Static), &["once"], b"");
    assert_eq!(ours.status, Some(0));
}

#[test]
fn a_panic_that_aborts() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("work", linked), &["abort"], b"");
        assert_eq!(ours.signal, Some(libc::SIGABRT));
    }
}

#[test]
fn answers_to_bad_arguments_are_the_same() {
    for linked in [Linked::Static, Linked::Dynamic] {
        compare(compile("edges", linked), &[], b"");
    }
}

#[test]
fn code_for_32_bits() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("code32", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn files_and_folders() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let f = Folder::new("files");
        f.file("file", b"contents\n");
        f.file("secret", b"secret");
        f.mode("secret", 0o200);
        f.file("readonly", b"read only");
        f.mode("readonly", 0o444);
        f.folder("folder");
        for name in [
            "one",
            "two",
            "a name that is long enough to fill the buffer",
            ".hidden",
        ] {
            f.file(&format!("folder/{name}"), name.as_bytes());
        }
        f.folder("folder/inside");
        f.link("folder/link", "one");
        f.folder("locked");
        f.file("locked/file", b"locked");
        f.folder("unsearchable");
        f.file("unsearchable/a", b"a");
        f.link("link", "folder/../file");
        f.link("folder-link", "./folder/");
        f.link("dangling", "target");
        f.link("loop", "loop");
        f.mode("locked", 0o555);
        f.mode("unsearchable", 0o644);
        let ours = compare_in(&f, &compile("files", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn signals_and_handlers() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("signals", linked);
        let ours = compare(program.clone(), &[], b"");
        assert_eq!(ours.status, Some(0));
        // Each of these ends the program.
        for (how, signal) in [
            ("null", libc::SIGSEGV),
            ("blocked-fault", libc::SIGSEGV),
            ("no-stack", libc::SIGSEGV),
            ("broken-frame", libc::SIGSEGV),
            ("pipe", libc::SIGPIPE),
            ("alarm", libc::SIGALRM),
            ("unblock", libc::SIGTERM),
            ("overflow", libc::SIGABRT),
        ] {
            assert_eq!(
                compare(program.clone(), &[how], b"").signal,
                Some(signal),
                "{how}"
            );
        }
    }
}

#[test]
fn registers_of_avx() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("vectors", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn sockets() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("sockets", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn sockets_with_messages() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("packets", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn network_interfaces() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("interfaces", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn many_open_files() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("many_files", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn threads_that_share_files() {
    // One kind only: this takes the test host several seconds.
    let f = Folder::new("turns");
    let ours = compare_in(&f, &compile("turns", Linked::Static), &[], b"");
    assert_eq!(ours.status, Some(0));
}

#[test]
fn long_messages() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("long", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn passing_open_files() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("passing", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn memory_and_code() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("memory", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn files_that_are_loaded_later() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("later", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn a_program_that_takes_all_shared_memory() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("greedy", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn shared_files() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("shared", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn memory_of_other_programs() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("other_memory", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn timers_that_are_files() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("timers", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn the_clock_without_system_calls() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("clock", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn watched_files() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let f = Folder::new("watching");
        f.file("file", b"a\n");
        f.file("secret", b"secret");
        f.mode("secret", 0o200);
        f.folder("folder");
        f.file("folder/one", b"1\n");
        f.folder("other");
        let ours = compare_in(&f, &compile("watching", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn users_priorities_and_locked_memory() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("asking", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

/// Some systems give programs without rights no namespaces, such as Ubuntu 24.04 with its AppArmor rules.
fn has_namespaces() -> bool {
    let mut command = Command::new("/usr/bin/unshare");
    if is_root() {
        command.uid(user()).gid(user());
    }
    let status = command
        .args(["--user", "--map-current-user", "true"])
        .status();
    status.is_ok_and(|status| status.success())
}

/// What the program prints with this library, also where Linux would not let it.
fn answers(program: &Path, args: &[&str]) -> String {
    answers_with(program, args, false)
}

/// The same, with a graphics card or without one.
fn answers_with(program: &Path, args: &[&str], card: bool) -> String {
    let file = fs::read(program).unwrap();
    let test = std::thread::current().name().unwrap().to_owned();
    let folder = Folder::new(&test);
    let (mut tree, _) = folder.tree();
    install(&mut tree, program);
    let name = program.to_str().unwrap();
    let args: Vec<&[u8]> = std::iter::once(&name)
        .chain(args)
        .map(|arg| arg.as_bytes())
        .collect();
    let asked = Program {
        file: &file,
        name: name.as_bytes(),
        args: &args,
        env: &[],
        folder: b"/",
    };
    let (ours, _) = host::run(asked, user(), b"", tree, card).unwrap();
    let text = String::from_utf8(ours.stdout).unwrap();
    let errors = String::from_utf8_lossy(&ours.stderr);
    assert_eq!(ours.status, Some(0), "{text}{errors}");
    text
}

#[test]
fn namespaces_for_users() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("namespaces", linked);
        if has_namespaces() {
            assert_eq!(compare(program.clone(), &[], b"").status, Some(0));
        } else {
            eprintln!("compared only with what a Linux answered earlier");
        }

        // From Linux 6.18, with the number of the user replaced.
        let user = user().to_string();
        let recorded = include_str!("programs/namespaces.txt");
        assert_eq!(
            answers(&program, &[])
                .replace(&format!("{user:>10}"), "      USER")
                .replace(&user, "USER"),
            recorded
        );

        // What takes something away from a program on Linux must not seem to work here.
        let expected = "\
            -- NEWNS\nno child: -22\nunshare -22\n\
            -- NEWUTS\nno child: -22\nunshare -22\n\
            -- both\nno child: -22\nunshare -22\n";
        assert_eq!(answers(&program, &["refused"]), expected);
    }
}

/// Without rights, as Chromium: Linux gives them to it in a namespace.
#[test]
fn programs_that_lock_themselves_in() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("locked_in", linked);
        let expected = include_str!("programs/locked_in.txt");
        if has_namespaces() {
            let ours = compare(program.clone(), &[], b"");
            assert_eq!(String::from_utf8(ours.stdout).unwrap(), expected);
        }
        assert_eq!(answers(&program, &[]), expected);
        let expected = include_str!("programs/locked_in_refused.txt");
        assert_eq!(answers(&program, &["refused"]), expected);
    }
}

/// As Firefox's processes for web pages: with a filter for system calls, threads, and a helper that changes the root.
#[test]
fn programs_that_filter_their_calls() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("filtered", linked);
        let expected = include_str!("programs/filtered.txt");
        if has_namespaces() {
            let ours = compare(program.clone(), &[], b"");
            assert_eq!(String::from_utf8(ours.stdout).unwrap(), expected);
        }
        assert_eq!(answers(&program, &[]), expected);
        let expected = include_str!("programs/filtered_refused.txt");
        assert_eq!(answers(&program, &["refused"]), expected);
    }
}

/// On Linux it would need `bwrap`, which gives the helper less protection than the library does.
#[test]
fn helpers_through_bwrap() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("helper", linked);
        let expected = include_str!("programs/helper.txt");
        assert_eq!(answers(&program, &[]), expected);
    }
}

/// On Linux they would need Flatpak.
#[test]
fn browsers_that_flatpak_would_start() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("starter", linked);
        let expected = include_str!("programs/starter.txt");
        assert_eq!(answers(&program, &[]), expected);
    }
}

#[test]
fn programs_that_stop() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("stopping", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn files_in_memory() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("memfd", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

/// This computer may have none, or another.
#[test]
fn a_graphics_card() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("card", linked);
        assert_eq!(answers_with(&program, &[], true), "done\n");
    }
}

#[test]
fn folders_in_memory() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("shm", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn sockets_with_names() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("names", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn code_that_is_loaded_later() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("loading", linked);
        let mut f = Folder::new("loading");
        f.needs(&program);
        let ours = compare_in(&f, &program, &[program.to_str().unwrap()], b"");
        assert_eq!(ours.status, Some(5));
    }
}

#[test]
fn threads() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let program = compile("threads", linked);
        let mut f = Folder::new("threads");
        f.needs(&program);
        for (how, status, signal) in [
            (None, Some(0), None),
            (Some("first-ends"), Some(5), None),
            (Some("exit"), Some(7), None),
            (Some("main-returns"), Some(0), None),
            (Some("exec"), Some(0), None),
            (Some("exec-first"), Some(0), None),
            (Some("crash"), None, Some(libc::SIGSEGV)),
            (Some("overflow"), None, Some(libc::SIGABRT)),
        ] {
            let ours = compare_in(&f, &program, how.as_slice(), b"");
            assert_eq!((ours.status, ours.signal), (status, signal), "{how:?}");
        }
    }
}

#[test]
fn pipes() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let ours = compare(compile("pipes", linked), &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

/// BusyBox as distributions ship it, static with glibc. It is GPL software: the test only runs it.
#[test]
fn busybox_tools() {
    let busybox = Path::new("/usr/bin/busybox");
    assert!(busybox.exists(), "is busybox-static installed?");
    let f = Folder::new("busybox");
    f.folder("in");
    f.folder("in/deep");
    f.file("in/deep/numbers", b"3\n1\n2\n2\n");
    f.file("in/poem", b"roses are red\nviolets are blue\n");
    f.file(
        "in/big",
        &[b"0123456789abcde\n".as_slice(); 20_000].concat(),
    );
    f.file("in/script", b"#!/bin/sh\n");
    f.mode("in/script", 0o755);
    f.link("in/link", "poem");
    f.file(".hidden", b"");

    // Every command starts with what the one before it left, in both worlds.
    let commands = [
        "echo hello world",
        "cat in/poem in/deep/numbers",
        "cat in/big",
        "cat missing",
        "cat -",
        "ls",
        "ls -a in",
        "ls -l in/poem in/script in/big",
        "ls -RF .",
        "ls in/poem in/link missing",
        "stat -c %n:%s:%a:%F:%Y in/poem in/script",
        "stat -c %n:%a:%F in in/link",
        "head -n 1 in/poem",
        "tail -n 1 in/poem",
        "tail -c 5 in/big",
        "wc in/poem in/big",
        "sort -u in/deep/numbers",
        "grep -n are in/poem",
        "grep -r red in/deep in/poem",
        "sed s/red/green/ in/poem",
        "sed -i s/red/green/ in/poem",
        "awk {n+=$1}END{print(n)} in/deep/numbers",
        "tr a-z A-Z",
        "md5sum in/big in/poem",
        "sha256sum in/big",
        "cp in/poem copy",
        "cp -a in in2",
        "cp -r in/deep in/deep2",
        "cp in/poem in/script in2",
        "cmp in/big in2/big",
        "diff -r in in2",
        "mv copy moved",
        "mv moved in/deep2",
        "mv -n in/poem in/big",
        "mv in/deep2 deep3",
        "ln -s in/big symbolic",
        "ln in/big hard",
        "ln in/big hard",
        "readlink symbolic",
        "readlink -f in/link",
        "realpath in/deep/../link",
        "pwd",
        "mkdir -p a/b/c",
        "mkdir a",
        "rmdir a/b/c",
        "rmdir a",
        "touch new",
        "touch -d @1000000000 new",
        "stat -c %Y new",
        "chmod 700 new",
        "chmod -R u+x,go-rwx in2",
        "test -x new",
        "test -d new",
        "dd if=in/big of=part bs=1000 skip=2 count=3 status=none",
        "dd if=in/poem of=part bs=1 seek=5 count=9 conv=notrunc status=none",
        "truncate -s 100 part",
        "tee out1 out2",
        "tar cf all.tar in/poem in/script in/link in/deep/numbers",
        "tar tf all.tar",
        "mkdir unpacked",
        "tar xf all.tar -C unpacked",
        "gzip -k in/big",
        "gunzip -c in/big.gz",
        "du -a in/deep/numbers",
        "rm in2",
        "rm -r in2 deep3",
        "rm missing",
        "rm -f missing hard symbolic",
        "unlink new",
        "id -u",
        "uname -s",
        "seq 5",
        "od -c in/deep/numbers",
        "hexdump -C in/poem",
    ];
    for command in commands {
        let args: Vec<&str> = command.split(' ').collect();
        compare_in(&f, busybox, &args, b"some input\n");
    }
}

#[test]
fn programs_that_cannot_start() {
    let load = |file: &[u8], folder: &str| {
        let program = Program {
            file,
            name: b"p",
            args: &[b"p"],
            env: &[],
            folder: folder.as_bytes(),
        };
        host::run(program, 1000, b"", host::no_files(), false).map(|_| ())
    };
    let dynamic = fs::read("/proc/self/exe").unwrap();
    assert_eq!(load(&dynamic, "/"), Err(LoadError::Interpreter));
    assert_eq!(load(b"text", "/"), Err(LoadError::Elf(ElfError::Invalid)));
    let hello = fs::read(compile("hello", Linked::Static)).unwrap();
    assert_eq!(load(&hello, "/missing"), Err(LoadError::Folder));
}

#[test]
fn locks_on_files() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let f = Folder::new("locks");
        f.file("file", &[b'x'; 100]);
        let program = compile("locks", linked);
        let ours = compare_in(&f, &program, &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

#[test]
fn several_processes() {
    for linked in [Linked::Static, Linked::Dynamic] {
        let f = Folder::new("processes");
        for (name, data, mode) in [
            ("plain", "text", 0o644),
            ("text", "only text\n", 0o755),
            ("empty", "", 0o755),
            ("lost", "#!/no/such/file\n", 0o755),
            ("itself", "#!itself\n", 0o755),
            ("script", "#! /usr/bin/busybox echo\n", 0o755),
        ] {
            f.file(name, data.as_bytes());
            f.mode(name, mode);
        }
        let program = compile("processes", linked);
        let ours = compare_in(&f, &program, &[], b"");
        assert_eq!(ours.status, Some(0));
    }
}

/// The BusyBox shell and its pipelines.
#[test]
fn busybox_shell() {
    let busybox = Path::new("/usr/bin/busybox");
    let f = Folder::new("shell");
    f.folder("bin");
    for name in [
        "sh", "cat", "ls", "sort", "wc", "head", "seq", "grep", "sed", "tr", "xargs", "find",
        "sleep", "env", "tee", "awk", "mkdir", "rm", "timeout", "nohup", "uniq", "basename", "cp",
    ] {
        f.link(&format!("bin/{name}"), "/usr/bin/busybox");
    }
    f.file("poem", b"roses are red\nviolets are blue\n");
    f.file(
        "script",
        b"#!bin/sh -e\necho \"$0 has $# arguments: $*\"\nfalse\necho not reached\n",
    );
    f.mode("script", 0o755);
    f.file("bare", b"echo no first line, $1\n");
    f.mode("bare", 0o755);
    f.file("lost", b"#!/no/such/shell\n");
    f.mode("lost", 0o755);
    f.file("notes", b"not to run\n");
    let scripts = [
        "echo hello; echo $((6 * 7)); echo $GREETING",
        "cat poem | tr a-z A-Z | sort -r",
        "seq 1 20000 | sort -n | head -n 3",
        "seq 1 100000 | wc",
        "ls | wc -l; echo $?",
        "x=$(cat poem | wc -l); echo \"lines: $x\"",
        "(echo a; echo b) > out; { echo c; bin/cat poem; } >> out; cat out",
        "echo one > shared; (echo two; bin/sh -c 'echo three'; echo four) >> shared; cat < shared",
        "exec > all; echo first; bin/echo second 2>/dev/null; bin/seq 3; echo last",
        "false; echo $?; bin/sh -c 'exit 7'; echo $?; bin/sh -c 'kill -9 $$'; echo $?",
        "./script a 'b c'; echo $?",
        "./bare argument; ./lost; echo $?; ./notes; echo $?; ./missing; echo $?; bin; echo $?",
        "cat <<END\nhere $((1 + 1))\nEND",
        "for i in 1 2 3; do echo $i & wait $!; done; wait; echo done",
        "sleep 0.05 & echo started; wait; echo ended",
        "(exit 3) & wait $!; echo $?",
        "trap 'echo bye' EXIT; echo work",
        "trap 'echo got it' USR1; kill -USR1 $$; echo after",
        "trap 'echo child got it; exit 5' TERM; (sleep 0.05; kill -TERM $$) & while :; do :; done",
        "sh -c 'trap \"echo stop; exit 4\" TERM; echo ready > flag; while :; do sleep 0.01; done' & while [ ! -s flag ]; do :; done; kill $!; wait $!; echo $?",
        // The shell says "Terminated" only if the child ends after `wait` has started. So one
        // script makes sure that it does, and the other that it does not.
        "sleep 100 & p=$!; (sleep 0.2; kill $p) & wait $p; echo $?",
        "sleep 100 & kill $!; sleep 0.2; wait $!; echo $?",
        "timeout 0.05 sleep 100; echo $?",
        "seq 100000 | head -n 1; echo $?",
        // It writes often enough to get memory for the pipe, is quiet while the reader sleeps, and ends.
        "(i=0; while [ $i -lt 90 ]; do echo $i; i=$((i + 1)); done; while [ $i -lt 30000 ]; do i=$((i + 1)); done) | cat | wc",
        "yes 2>/dev/null | head -n 2",
        "seq 5 | while read n; do echo \"<$n>\"; done",
        "find . -name 'p*' | sort | xargs grep -n are",
        "find bin -type l | xargs -n 1 basename | sort | head -n 4",
        "seq 9 | xargs -n 3 echo row",
        "env -i A=1 bin/env",
        "cat poem | tee copy | wc -c; cat copy",
        "read line < poem; echo \"$line\"",
        "mkdir d; cd d; ../bin/ls ..; pwd | sed 's/.*shell/shell/'",
        "set -o pipefail; false | true; echo $?",
        "f() { echo \"in f: $1\"; return 2; }; f x; echo $?",
        "a=$(seq 3 | sort -r | tr '\\n' ' '); echo $a",
        "awk 'BEGIN { \"echo from a command\" | getline x; print x; print \"b\\na\" | \"sort\" }'",
        "ulimit -n 100; ulimit -n; umask 077; echo secret > private; ls -l private | cut -c 1-10",
        "exec bin/cat poem",
        "exec 3> three; echo via three >&3; exec 3>&-; cat three",
        "echo $PPID > /dev/null; test -n \"$PPID\" && echo has a parent",
        "cat",
    ];
    for script in scripts {
        compare_in(
            &f,
            busybox,
            &["sh", "-c", script],
            b"some input\nand more\n",
        );
    }
}

/// Programs as the distribution ships them, with their libraries. Many are GPL software: the test
/// only runs them.
#[test]
fn distribution_programs() {
    let mut f = Folder::new("distribution");
    for name in [
        "bash",
        "cat",
        "ls",
        "sort",
        "wc",
        "head",
        "seq",
        "grep",
        "sed",
        "tr",
        "xargs",
        "find",
        "sleep",
        "env",
        "tee",
        "mkdir",
        "rm",
        "cp",
        "mv",
        "stat",
        "touch",
        "diff",
        "tar",
        "gzip",
        "xz",
        "sha256sum",
        "perl",
        "date",
        "id",
        "uname",
        "nproc",
        "timeout",
        "dd",
        "du",
        "df",
        "flock",
        "echo",
        "false",
        "cut",
        "free",
        "ln",
        "pgrep",
        "pkill",
        "ps",
        "readlink",
        "uptime",
    ] {
        f.needs(&Path::new("/usr/bin").join(name));
    }
    f.file("poem", b"roses are red\nviolets are blue\n");
    f.file("numbers", b"3\n1\n2\n2\n");
    for script in [
        "echo $((6 * 7)) $BASH_VERSION; ls -l; cat poem | tr a-z A-Z | sort -r",
        "seq 1 100000 | sort -rn | head -n 3; echo ${PIPESTATUS[@]}",
        "a=(x y z); for i in \"${!a[@]}\"; do echo $i=${a[$i]}; done; [[ abc =~ b(.) ]] && echo ${BASH_REMATCH[1]}",
        "mkdir -p d/e; cp -a poem d/e; mv d/e/poem d/other; find d | sort; du -a --apparent-size -b d/other",
        "tar czf all.tar.gz poem numbers; tar tzf all.tar.gz; mkdir out; tar xzf all.tar.gz -C out; diff -r poem out/poem && echo same",
        "sed -i s/red/green/ poem; grep -n green poem; sha256sum poem; stat -c '%n %s %a %F' poem numbers",
        "sort -u numbers > numbers.new; diff numbers numbers.new; echo $?",
        "find . -type f -print0 | sort -z | xargs -0 wc -c",
        "date -u -d @1000000000; id -u; uname -s; TZ=UTC touch -d 2001-01-01 new; stat -c %Y new",
        "sleep 100 & kill %1; wait; echo $?; timeout 0.05 sleep 100; echo $?",
        "set -m; sleep 0.2 & kill -STOP %1; until jobs | grep -q Stopped; do :; done; jobs; cut -d ' ' -f 3 /proc/$!/stat; fg; echo $?; jobs",
        "trap 'echo usr1' USR1; kill -USR1 $$; (exit 3); echo $?; missing; echo $?",
        "coproc cat; echo to it >&${COPROC[1]}; read -r x <&${COPROC[0]}; echo $x; exec {COPROC[1]}>&-",
        "flock lock -c 'echo locked'; dd if=poem of=part bs=5 count=2 status=none; cat part; cat < <(echo process substitution) || echo no",
        "seq 1 100000 | xz -T3 --block-size=64KiB -c > numbers.xz; xz -T3 -dc numbers.xz | sha256sum; stat -c %s numbers.xz",
        "cat <<< here; printf '%s\\n' {1..3} | while read n; do echo \"<$n>\"; done; echo -e 'a\\tb'",
        "exec 5<>file; echo text >&5; cat file; umask; cat /dev/fd/5; cat /proc/self/fd/7",
        "perl -e 'print join(\",\", map { $_ * 2 } 1..5), \"\\n\"; print `echo from a shell`; system(\"false\"); print $? >> 8, \"\\n\"; $SIG{ALRM} = sub { print \"alarm\\n\"; exit 4 }; alarm 1; sleep 5'; echo $?",
        "sleep 100 & p=$!; until [ $(cat /proc/$p/comm) = sleep ]; do :; done; tr '\\0' ' ' < /proc/$p/cmdline; echo; cat /proc/$p/comm; readlink /proc/$p/exe; ps -o comm=,args=,stat= -p $p; ps --ppid $$ -o comm= > names; sort names; rm names; pgrep -P $$ -x sleep | wc -l; pkill -P $$ sleep; wait $p; echo $?; ls /proc/$p 2>&1 | sed s/$p/it/",
        "cd /proc/$$; pwd | sed s/$$/me/; cat comm; cut -d ' ' -f 2,3 stat; ls -d exe fd stat; test $(readlink /proc/self) != $$ && echo another; ls -d /proc/self/fd/{0,1,2}; stat -c '%A %s' /proc/$$ stat exe",
        "stat -c '%A %h' /proc/$$/task; stat -c %A /proc/$$/task/$$; ls /proc/$$/task | sed s/$$/me/; ls -d /proc/$$/task/$$/{comm,stat,status} | sed s/$$/me/g; cat /proc/$$/task/$$/comm; ls /proc/$$/task/1 2>&1 | sed s/$$/me/; ls /proc/sys/fs/inotify | grep max_user",
        "ls -d /proc/net/{dev,route} /proc/$$/net/dev | sed s/$$/me/; readlink /proc/net; head -n 2 /proc/net/dev; grep -c '^ *lo:' /proc/net/dev; head -n 1 /proc/net/route; head -n 1 /proc/net/route | wc -c",
        "ls -d /proc/{version,uptime}; grep -c '^MemTotal: .* kB$' /proc/meminfo; free | wc -l; uptime | grep -c load; cat /proc/sys/kernel/ostype; echo x > /proc/version; echo $?; mkdir /proc/new; echo $?; ln /proc/version here; echo $?; cat /proc/99999999/stat; exec -a other sleep 100 & until grep -q '^other' /proc/$!/cmdline; do :; done; tr '\\0' ' ' < /proc/$!/cmdline; kill $!",
        // A program that writes over its arguments (DOS-308), as it sees it itself and as another one does.
        r#"env -i PATH=/usr/bin perl -e 'sub own { open my $f, "<", "/proc/self/cmdline"; local $/; my $t = <$f>; $t =~ s/\0+$/|/; $t =~ s/\0/,/g; print "$t\n" } $| = 1; own; $0 = "short"; own; system("tr -s \"\\0\" . < /proc/$$/cmdline; echo; cat /proc/$$/comm"); $0 = "a title " . "x" x 30; own' one two"#,
        // A title that is longer than the arguments goes on over the environment.
        r#"echo '$0 = "a longer title"; print `cat /proc/$$/cmdline | tr "\\0" .`; open my $f, "<", "/proc/self/cmdline"; print length(<$f>)' | env -i PATH=/usr/bin perl -"#,
        "perl -e 'my $pid = fork; if (!$pid) { exit 7 } waitpid $pid, 0; print $? >> 8, \"\\n\"; open my $f, \"<\", \"poem\"; print scalar(<$f>); print -s \"poem\", \"\\n\"'",
    ] {
        let script = format!("PATH=/usr/bin; {script}");
        compare_in(&f, Path::new("/usr/bin/bash"), &["-c", &script], b"input\n");
    }
}

/// A folder for a test with Python and its library. Returns also the program.
fn python_folder(test: &str) -> (Folder, PathBuf) {
    let python = fs::canonicalize("/usr/bin/python3").expect("is python3 installed?");
    let version = python.file_name().unwrap();
    let library = Path::new("/usr/lib").join(version);
    let mut f = Folder::new(test);
    f.needs(&library);
    let modules = library.join("lib-dynload");
    for name in fs::read_dir(modules).unwrap() {
        let name = name.unwrap().path();
        if name.to_str().unwrap().contains("sqlite3") {
            f.needs(&name);
        }
    }
    (f, python)
}

/// Servers and clients in several programs and threads, with sockets that have names.
#[test]
fn python_servers() {
    let (f, python) = python_folder("servers");
    f.file("test.py", include_bytes!("programs/servers.py"));
    // Python warns about `fork` in a program with threads, with the number of the program.
    let arguments = ["-B", "-W", "ignore", "test.py"];
    let ours = compare_in(&f, &python, &arguments, b"");
    assert_eq!(ours.status, Some(0));
}

/// `asyncio` waits with `epoll` for sockets, pipes, threads and signals.
#[test]
fn python_async() {
    let (mut f, python) = python_folder("async");
    f.needs(Path::new("/usr/bin/sort"));
    f.file("test.py", include_bytes!("programs/async.py"));
    let ours = compare_in(&f, &python, &["-B", "test.py"], b"");
    assert_eq!(ours.status, Some(0));
}

/// Python loads parts of itself with `dlopen`, starts programs with `vfork`, and brings SQLite, which
/// depends on file locks.
#[test]
fn python() {
    let (mut f, python) = python_folder("python");
    f.needs(Path::new("/usr/bin/sort"));
    f.file("test.py", include_bytes!("programs/test.py"));
    let ours = compare_in(&f, &python, &["-B", "test.py"], b"typed\n");
    assert_eq!(ours.status, Some(3));
}

/// Compile `tests/programs/windows.rs` for Windows.
fn compile_for_windows() -> PathBuf {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("windows.exe");
    let status = Command::new("rustc")
        .args(["--edition=2024", "-O", "--target", "x86_64-pc-windows-msvc"])
        .args(["-C", "panic=abort", "-C", "linker=rust-lld"])
        .args([
            "-C",
            "link-arg=/entry:start",
            "-C",
            "link-arg=/nodefaultlib",
        ])
        .arg("-o")
        .arg(&out)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/programs/windows.rs"
        ))
        .status()
        .expect("run rustc");
    assert!(
        status.success(),
        "is the target x86_64-pc-windows-msvc installed?"
    );
    out
}

/// A Windows program in Wine, which brings its server as a second program. Wine is LGPL software: the test only
/// runs it.
#[test]
fn wine() {
    let programs = Path::new("/usr/lib/wine");
    let modules = Path::new("/usr/lib/x86_64-linux-gnu/wine");
    let (wine, server) = (programs.join("wine64"), programs.join("wineserver64"));
    assert!(wine.exists(), "is wine64 installed?");

    let mut f = Folder::new("wine");
    f.needs(&wine);
    f.needs(&server);
    // The server's socket and files.
    f.system.create_folders("/tmp");
    for name in ["ntdll.so", "ws2_32.so"] {
        f.needs(&modules.join("x86_64-unix").join(name));
    }
    f.needs(Path::new("/usr/share/wine/nls"));
    // The C library opens it by name when a thread ends.
    f.needs(Path::new("/usr/lib/x86_64-linux-gnu/libgcc_s.so.1"));
    // Wine's `C:`, as small as it can be. The date keeps Wine from filling it with everything it has.
    f.file(".update-timestamp", b"disable\n");
    let mut path = String::new();
    for name in ["drive_c", "windows", "system32"] {
        path = format!("{path}{name}/");
        f.folder(&path);
    }
    f.folder("dosdevices");
    f.link("dosdevices/c:", "../drive_c");
    for name in [
        "kernel32.dll",
        "kernelbase.dll",
        "ntdll.dll",
        "ucrtbase.dll",
        "ws2_32.dll",
    ] {
        let module = modules.join("x86_64-windows").join(name);
        f.needs(&module);
        f.file(&format!("{path}{name}"), &fs::read(module).unwrap());
    }
    let program = fs::read(compile_for_windows()).unwrap();
    f.file("drive_c/test.exe", &program);

    let busybox = Path::new("/usr/bin/busybox");
    let args = [
        "env",
        &format!("WINEPREFIX={}", f.path.display()),
        &format!("WINESERVER={}", server.display()),
        "WINEDEBUG=-all",
        "WINEDLLOVERRIDES=services.exe,explorer.exe,conhost.exe,wineboot.exe=",
        wine.to_str().unwrap(),
        "C:\\test.exe",
        // The network of these tests has no way back to this machine.
        "offline",
    ];
    let argv: Vec<&[u8]> = std::iter::once(&"busybox")
        .chain(&args)
        .map(|arg| arg.as_bytes())
        .collect();
    let start = Program {
        file: &fs::read(busybox).unwrap(),
        name: busybox.as_os_str().as_bytes(),
        args: &argv,
        env: &[],
        folder: f.path.as_os_str().as_bytes(),
    };
    let (ours, _) = host::run(start, user(), b"", f.tree().0, false).expect("load the program");
    let theirs = native(busybox, &args, b"", &f.path);
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    assert_eq!(
        (text(&ours.stdout), text(&ours.stderr)),
        (text(&theirs.stdout), text(&theirs.stderr))
    );
    assert_eq!((ours.status, theirs.status), (Some(3), Some(3)));
}
