// SPDX-License-Identifier: MIT OR Apache-2.0
//! Command line for `tfs-recovery`. See README.md.

#![forbid(unsafe_code)]

use std::io::{self, BufRead, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tfs::fs::{DirEntry, ObjKind};
use tfs_recovery::{OpenError, Pool, PoolPath, Unlock, copy, show};
use zeroize::Zeroizing;

const USAGE: &str = "\
tfs-recovery: read files from a Toren TFS disk or image, with the recovery key or a password.
It only reads: nothing on the disk is ever changed.

Usage: tfs-recovery [OPTIONS] DISK COMMAND [ARGS]

DISK is an image file (.img, .raw) or a whole disk:
  Linux   /dev/sdb or /dev/nvme0n1        (run as root, or with read access to the device)
  macOS   /dev/rdisk2                     (sudo; `diskutil list` shows the number)
  Windows \\\\.\\PhysicalDrive1               (as administrator; `Get-Disk` shows the number)
The Toren partition is found in the disk's GPT.

Commands:
  info              where the pool is, its key slots and volumes
  ls [PATH]         list a directory (default /)
  snapshots [VOL]   list the snapshots of a volume (default `home`), oldest first
  cp PATH DEST      copy a file, or a directory with everything in it, to DEST on this
                    computer (into DEST if it is a directory). Existing files are never
                    overwritten; unreadable files are reported and the copy goes on.

PATH is /a/b in the volume `home` (where Toren keeps your files), or VOLUME:/a/b.

Options:
  --snapshot NAME   ls and cp read this snapshot of the volume (its name, or its number from
                    `snapshots`) instead of what is in the volume now
  --secret-stdin    read the recovery key or password as one line from standard input
                    (for scripts; normally it is asked for without showing what you type)
  -h, --help        this text
  -V, --version     the version

Exit status: 0 done, 1 error, 2 wrong usage, 3 wrong recovery key or password.";

struct Args {
    secret_stdin: bool,
    snapshot: Option<String>,
    disk: PathBuf,
    command: String,
    rest: Vec<String>,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut secret_stdin = false;
    let mut snapshot = None;
    let mut positional = Vec::new();
    let mut options_done = false;
    let mut words = std::env::args().skip(1);
    while let Some(a) = words.next() {
        if options_done || !a.starts_with('-') || a == "-" {
            positional.push(a);
            continue;
        }
        match a.as_str() {
            "--" => options_done = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("tfs-recovery {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--secret-stdin" => secret_stdin = true,
            "--snapshot" => snapshot = Some(words.next().ok_or("--snapshot needs a NAME")?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let mut it = positional.into_iter();
    let disk = it.next().ok_or("no DISK given")?.into();
    let command = it.next().ok_or("no COMMAND given")?;
    Ok(Some(Args {
        secret_stdin,
        snapshot,
        disk,
        command,
        rest: it.collect(),
    }))
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(a)) => a,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tfs-recovery: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(e)) => {
            eprintln!("tfs-recovery: {e}\nTry tfs-recovery --help.");
            ExitCode::from(2)
        }
        Err(Failure::NotUnlocked(e)) => {
            eprintln!("tfs-recovery: {e}");
            ExitCode::from(3)
        }
        Err(Failure::Other(e)) => {
            eprintln!("tfs-recovery: {e}");
            ExitCode::from(1)
        }
    }
}

enum Failure {
    Usage(String),
    NotUnlocked(String),
    Other(String),
}

impl From<String> for Failure {
    fn from(e: String) -> Self {
        Failure::Other(e)
    }
}

fn run(args: &Args) -> Result<(), Failure> {
    let max_args = match args.command.as_str() {
        "info" => 0,
        "ls" | "snapshots" => 1,
        "cp" => 2,
        other => return Err(Failure::Usage(format!("unknown command {other}"))),
    };
    if args.command == "cp" && args.rest.len() != 2 {
        return Err(Failure::Usage("cp needs PATH and DEST".into()));
    }
    if args.rest.len() > max_args {
        return Err(Failure::Usage(format!(
            "too many arguments for {}",
            args.command
        )));
    }
    let snapshot = args.snapshot.as_deref();
    if snapshot.is_some() && !matches!(args.command.as_str(), "ls" | "cp") {
        return Err(Failure::Usage(format!(
            "--snapshot does not go with {}",
            args.command
        )));
    }
    let mut pool = open(args)?;
    match args.command.as_str() {
        "info" => info(&mut pool)?,
        "ls" => ls(
            &mut pool,
            args.rest.first().map_or("/", String::as_str),
            snapshot,
        )?,
        "snapshots" => list_snapshots(&mut pool, args.rest.first().map(String::as_str))?,
        "cp" => cp(&mut pool, &args.rest[0], Path::new(&args.rest[1]), snapshot)?,
        _ => unreachable!(),
    }
    note_refused(&pool);
    Ok(())
}

fn note_refused(pool: &Pool) {
    let refused = pool.refused_writes();
    if refused > 0 {
        eprintln!(
            "note: TFS wanted to repair {refused} damaged block copies; nothing was written \
             (the intact copies were read)"
        );
    }
}

fn cp(pool: &mut Pool, src: &str, dest: &Path, snapshot: Option<&str>) -> Result<(), Failure> {
    let p = PoolPath::parse(src);
    let (vol, obj) = tfs_recovery::resolve(pool, &p, snapshot)?;
    let name: Vec<u8> = match p.path.rsplit(|&c| c == b'/').find(|s| !s.is_empty()) {
        Some(n) => n.to_vec(),
        None => tfs_recovery::volume(pool, p.volume.as_deref())?.name,
    };
    let (target, renamed) =
        copy::target(dest, &name).map_err(|e| format!("{}: {e}", dest.display()))?;
    if renamed {
        eprintln!(
            "note: {} is saved as {}",
            show::name(&name),
            target.display()
        );
    }
    let label = show::name(&p.path);
    let r = copy::copy_out(pool, vol, obj, &label, &target, &mut |path| {
        eprintln!("{path}")
    });
    for (from, to) in &r.renamed {
        eprintln!("renamed: {from} -> {}", to.display());
    }
    for (path, why) in &r.problems {
        eprintln!("NOT COPIED: {path}: {why}");
    }
    eprintln!(
        "copied {} files ({}), {} links and {} directories to {}; {} not copied",
        r.files,
        show::size(r.bytes),
        r.links,
        r.dirs,
        target.display(),
        r.problems.len()
    );
    if r.problems.is_empty() {
        Ok(())
    } else {
        note_refused(pool);
        Err(Failure::Other(format!(
            "{} files or directories could not be copied (listed above)",
            r.problems.len()
        )))
    }
}

/// Opens the pool, asking for the secret only if it is encrypted. Three tries at a prompt.
fn open(args: &Args) -> Result<Pool, Failure> {
    match tfs_recovery::open(&args.disk, Unlock::None) {
        Ok(p) => return Ok(p),
        Err(OpenError::Locked) => {}
        Err(e) => return Err(Failure::Other(e.to_string())),
    }
    let tries = if args.secret_stdin { 1 } else { 3 };
    let mut last = String::new();
    for _ in 0..tries {
        let secret = read_secret(args.secret_stdin).map_err(|e| format!("reading the key: {e}"))?;
        if !args.secret_stdin {
            eprintln!("Unlocking (a password can take a few seconds and up to 4 GiB of memory)...");
        }
        match tfs_recovery::open(&args.disk, Unlock::Typed(secret.trim())) {
            Ok(p) => return Ok(p),
            Err(e @ OpenError::NotUnlocked { .. }) => {
                last = e.to_string();
                if !args.secret_stdin {
                    eprintln!("{last}");
                }
            }
            Err(e) => return Err(Failure::Other(e.to_string())),
        }
    }
    Err(Failure::NotUnlocked(last))
}

fn read_secret(from_stdin: bool) -> io::Result<Zeroizing<String>> {
    if from_stdin {
        let mut line = Zeroizing::new(String::new());
        io::stdin().lock().read_line(&mut line)?;
        return Ok(line);
    }
    if !io::stderr().is_terminal() && !io::stdin().is_terminal() {
        return Err(io::Error::other(
            "no terminal to ask on: use --secret-stdin",
        ));
    }
    eprintln!("The pool is encrypted.");
    rpassword::prompt_password("Recovery key (24 words) or password: ").map(Zeroizing::new)
}

fn info(pool: &mut Pool) -> Result<(), String> {
    println!("pool:       {}", pool.location.how);
    println!(
        "size:       {}",
        show::size(pool.location.blocks * tfs::format::BLOCK_SIZE as u64)
    );
    match pool.unlocked_with {
        Some(how) => println!("encryption: on, unlocked with the {how}"),
        None => println!("encryption: off"),
    }
    if let Some(ks) = pool.fs.tree().keystore() {
        for (i, kind, params) in ks.slots() {
            match params {
                Some(p) => println!(
                    "key slot {i}: {kind:?} (Argon2id {} MiB, {} passes)",
                    p.m_kib / 1024,
                    p.t
                ),
                None => println!("key slot {i}: {kind:?}"),
            }
        }
    }
    let vols = pool
        .fs
        .volumes()
        .map_err(|e| format!("listing volumes: {e}"))?;
    let default = tfs_recovery::default_volume(&vols).map(|v| v.id);
    for v in &vols {
        let mut notes = Vec::new();
        if Some(v.id) == default {
            notes.push("default");
        }
        if v.system {
            notes.push("system");
        }
        if v.encryption_off {
            notes.push("unencrypted");
        }
        let snaps = pool.fs.snapshots(v.id).map(|s| s.len()).unwrap_or(0);
        println!(
            "volume:     {}{}{}",
            show::name(&v.name),
            if notes.is_empty() {
                String::new()
            } else {
                format!(" ({})", notes.join(", "))
            },
            if snaps > 0 {
                format!(", {snaps} snapshots")
            } else {
                String::new()
            }
        );
    }
    Ok(())
}

fn list_snapshots(pool: &mut Pool, volume: Option<&str>) -> Result<(), String> {
    // As in a path, a colon may follow the name.
    let name = volume.map(|v| v.strip_suffix(':').unwrap_or(v).as_bytes());
    let vol = tfs_recovery::volume(pool, name)?;
    for s in tfs_recovery::snapshots(pool, &vol)? {
        println!(
            "{:>10}  {}  {}",
            s.id,
            show::time(s.created_ns),
            show::name(&s.name)
        );
    }
    Ok(())
}

fn ls(pool: &mut Pool, path: &str, snapshot: Option<&str>) -> Result<(), String> {
    let p = PoolPath::parse(path);
    let (vol, obj) = tfs_recovery::resolve(pool, &p, snapshot)?;
    let ino = pool.fs.stat(vol, obj).map_err(|e| format!("{path}: {e}"))?;
    if ino.kind != ObjKind::Dir {
        println!("{}", line(ino.kind, ino.size, ino.mtime_ns, &p.path));
        return Ok(());
    }
    let mut entries: Vec<DirEntry> = pool
        .fs
        .read_dir(vol, obj)
        .map_err(|e| format!("{path}: {e}"))?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    for e in entries {
        match pool.fs.stat(vol, e.obj) {
            Ok(i) => println!("{}", line(i.kind, i.size, i.mtime_ns, &e.name)),
            Err(err) => println!("?  {}  (unreadable: {err})", show::name(&e.name)),
        }
    }
    Ok(())
}

fn line(kind: ObjKind, size: u64, mtime_ns: u64, name: &[u8]) -> String {
    let (k, slash) = match kind {
        ObjKind::Dir => ('d', "/"),
        ObjKind::File => ('-', ""),
        ObjKind::Symlink => ('l', ""),
    };
    format!(
        "{k} {:>10}  {}  {}{slash}",
        if kind == ObjKind::Dir {
            String::new()
        } else {
            show::size(size)
        },
        show::time(mtime_ns),
        show::name(name)
    )
}
