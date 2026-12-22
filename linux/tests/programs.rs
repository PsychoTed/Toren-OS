// SPDX-License-Identifier: MIT OR Apache-2.0

//! Real Linux programs, statically linked with musl, run through the library and natively. Both
//! runs must give the same output and the same end, and leave the same files. Needs the Rust target
//! `x86_64-unknown-linux-musl` (`rustup target add`), which brings its own musl, and a static
//! BusyBox (`apt install busybox-static`).

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod host;

use host::{Finished, Tree};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown, lchown, symlink};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};
use toren_linux::{ElfError, Files, Kind, LoadError, Node, Program};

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

/// A folder for one test, which the program starts in.
struct Folder(PathBuf);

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
        let folder = Folder(path);
        folder.folder("");
        folder
    }

    fn own(&self, name: &str) {
        if is_root() {
            chown(self.0.join(name), Some(user()), Some(user())).unwrap();
        }
    }

    fn folder(&self, name: &str) {
        fs::create_dir(self.0.join(name)).unwrap();
        self.mode(name, 0o755);
        self.own(name);
    }

    fn file(&self, name: &str, data: &[u8]) {
        let path = self.0.join(name);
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
        fs::set_permissions(self.0.join(name), Permissions::from_mode(mode)).unwrap();
    }

    fn link(&self, name: &str, target: &str) {
        let path = self.0.join(name);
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
            let hidden = !metadata.is_symlink() && mode & 0o500 != 0o500;
            if hidden {
                fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
            }
            let node = if metadata.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                tree.create_link(to, name.as_bytes(), target.as_os_str().as_bytes())
                    .unwrap();
                tree.lookup(to, name.as_bytes()).unwrap()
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

    /// The files as the test host has them.
    fn tree(&self) -> (Tree, Node) {
        let mut tree = Tree::default();
        let node = tree.create_folders(self.0.to_str().unwrap());
        Folder::copy(&self.0, &mut tree, node);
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
    // SAFETY: `umask` is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o022);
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
    let out = child.wait_with_output().unwrap();
    Finished {
        status: out.status.code(),
        signal: out.status.signal(),
        stdout: out.stdout,
        stderr: out.stderr,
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
        folder: folder.0.as_os_str().as_bytes(),
    };
    let (mut tree, node) = folder.tree();
    // The program can start itself again.
    let parent = tree.create_folders(path.parent().unwrap().to_str().unwrap());
    let itself = path.file_name().unwrap().as_bytes();
    if tree.lookup(parent, itself).is_err() {
        let node = tree.create(parent, itself, Kind::File, 0o755).unwrap();
        assert_eq!(tree.write_file(node, 0, &file), Ok(file.len()));
    }
    let (ours, mut tree) = host::run(program, user(), input, tree).expect("load the program");
    let theirs = native(path, args, input, &folder.0);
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
fn files_and_folders() {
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
    let ours = compare_in(&f, &compile("files", false), &[], b"");
    assert_eq!(ours.status, Some(0));
}

#[test]
fn signals_and_handlers() {
    let program = compile("signals", true);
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

#[test]
fn pipes() {
    let ours = compare(compile("pipes", false), &[], b"");
    assert_eq!(ours.status, Some(0));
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
        host::run(program, 1000, b"", Tree::default()).map(|_| ())
    };
    let dynamic = fs::read("/proc/self/exe").unwrap();
    let interpreter = LoadError::Elf(ElfError::NeedsInterpreter);
    assert_eq!(load(&dynamic, "/"), Err(interpreter));
    let hello = fs::read(compile("hello", false)).unwrap();
    assert_eq!(load(&hello, "/missing"), Err(LoadError::Folder));
}

#[test]
fn locks_on_files() {
    let f = Folder::new("locks");
    f.file("file", &[b'x'; 100]);
    let program = compile("locks", true);
    let ours = compare_in(&f, &program, &[], b"");
    assert_eq!(ours.status, Some(0));
}

#[test]
fn several_processes() {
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
    let program = compile("processes", true);
    let ours = compare_in(&f, &program, &[], b"");
    assert_eq!(ours.status, Some(0));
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
