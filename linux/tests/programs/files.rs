// SPDX-License-Identifier: MIT OR Apache-2.0

//! File system calls, usual and unusual, in the current folder. Prints every result, so that the
//! test can compare the library's answers with Linux's. The test also compares what is in the
//! folder afterwards.

#[macro_use]
mod call;

use call::call;
use std::ffi::CStr;

const HERE: usize = -100isize as usize;
const BAD: usize = usize::MAX - 8;

const READ: usize = 0;
const WRITE: usize = 1;
const OPEN: usize = 2;
const CLOSE: usize = 3;
const STAT: usize = 4;
const FSTAT: usize = 5;
const LSTAT: usize = 6;
const LSEEK: usize = 8;
const MMAP: usize = 9;
const PREAD: usize = 17;
const PWRITE: usize = 18;
const READV: usize = 19;
const ACCESS: usize = 21;
const DUP: usize = 32;
const SENDFILE: usize = 40;
const FCNTL: usize = 72;
const FLOCK: usize = 73;
const FSYNC: usize = 74;
const TRUNCATE: usize = 76;
const FTRUNCATE: usize = 77;
const GETCWD: usize = 79;
const CHDIR: usize = 80;
const FCHDIR: usize = 81;
const RENAME: usize = 82;
const MKDIR: usize = 83;
const RMDIR: usize = 84;
const CREAT: usize = 85;
const LINK: usize = 86;
const UNLINK: usize = 87;
const SYMLINK: usize = 88;
const READLINK: usize = 89;
const CHMOD: usize = 90;
const FCHMOD: usize = 91;
const CHOWN: usize = 92;
const UMASK: usize = 95;
const GETDENTS: usize = 217;
const OPENAT: usize = 257;
const FSTATAT: usize = 262;
const UNLINKAT: usize = 263;
const LINKAT: usize = 265;
const FCHMODAT: usize = 268;
const FACCESSAT: usize = 269;
const UTIMENSAT: usize = 280;
const RENAMEAT2: usize = 316;

const FADVISE: usize = 221;
const STATX: usize = 332;
const CLOSE_RANGE: usize = 436;

const RDONLY: usize = 0;
const WRONLY: usize = 1;
const RDWR: usize = 2;
const O_CREAT: usize = 0o100;
const O_EXCL: usize = 0o200;
const O_TRUNC: usize = 0o1000;
const O_APPEND: usize = 0o2000;
const O_DIRECTORY: usize = 0o200000;
const O_NOFOLLOW: usize = 0o400000;
const O_PATH: usize = 0o10000000;

fn at(text: &CStr) -> usize {
    text.as_ptr() as usize
}

fn open(path: &CStr, flags: usize) -> usize {
    call(OPEN, [at(path), flags, 0o666, 0, 0, 0]) as usize
}

/// Kind, permissions, links, size and time, without what depends on the file system.
fn describe(path: &CStr) {
    let mut stat = [0u64; 18];
    let result = call(LSTAT, [at(path), stat.as_mut_ptr() as usize, 0, 0, 0, 0]);
    let mode = stat[3] as u32;
    println!("{path:?}: {result}, mode {mode:o}");
    if mode & 0o170000 == 0o100000 {
        println!("  links {}, size {}, blocks of {}", stat[2], stat[6], stat[7]);
    }
}

fn names(fd: usize) -> Vec<String> {
    let mut names = Vec::new();
    let mut buf = [0u8; 200];
    loop {
        let n = call(GETDENTS, [fd, buf.as_mut_ptr() as usize, buf.len(), 0, 0, 0]);
        if n <= 0 {
            names.sort();
            names.push(format!("then {n}"));
            return names;
        }
        let mut rest = &buf[..n as usize];
        while !rest.is_empty() {
            let size = usize::from(u16::from_le_bytes([rest[16], rest[17]]));
            let name = CStr::from_bytes_until_nul(&rest[19..size]).unwrap();
            names.push(format!("{name:?} type {}", rest[18]));
            rest = &rest[size..];
        }
    }
}

fn opening() {
    show!("open nothing", OPEN, at(c""), RDONLY);
    show!("open a bad address", OPEN, BAD, RDONLY);
    show!("open what is missing", OPEN, at(c"missing"), RDONLY);
    show!("open below what is missing", OPEN, at(c"missing/a"), O_CREAT);
    show!("open below a file", OPEN, at(c"file/a"), RDONLY);
    show!("open a file as a folder", OPEN, at(c"file/"), RDONLY);
    show!("open a file/.", OPEN, at(c"file/."), RDONLY);
    show!("open a file with O_DIRECTORY", OPEN, at(c"file"), O_DIRECTORY);
    show!("open a folder to write", OPEN, at(c"folder"), WRONLY);
    show!("open a folder to create", OPEN, at(c"folder"), O_CREAT);
    show!("create with a slash", OPEN, at(c"new/"), O_CREAT | WRONLY, 0o666);
    show!("create what exists", OPEN, at(c"file"), O_CREAT | O_EXCL | WRONLY, 0o666);
    show!("create over a dangling link", OPEN, at(c"dangling"), O_CREAT | O_EXCL | WRONLY, 0o666);
    show!("open a dangling link", OPEN, at(c"dangling"), RDONLY);
    show!("open a loop", OPEN, at(c"loop"), RDONLY);
    show!("do not follow a link", OPEN, at(c"link"), O_NOFOLLOW);
    let long = std::ffi::CString::new([b'n'; 256]).unwrap();
    show!("a name of 256", OPEN, at(&long), RDONLY);
    let long = std::ffi::CString::new([b'/'; 4096]).unwrap();
    show!("a path of 4096", OPEN, at(&long), RDONLY);
    show!("a path of 4095", ACCESS, at(&long) + 1, 0);
    show!("open from a closed folder", OPENAT, 99, at(c"file"), RDONLY);
    show!("open from a file", OPENAT, 0, at(c"file"), RDONLY);
    show!("open without permission", OPEN, at(c"secret"), RDONLY);
    show!("write without permission", OPEN, at(c"readonly"), WRONLY);
    show!("create in a locked folder", OPEN, at(c"locked/new"), O_CREAT | WRONLY, 0o666);
    show!("look in a folder without search", OPEN, at(c"unsearchable/a"), RDONLY);

    let fd = open(c"dangling", O_CREAT | WRONLY);
    println!("create through a dangling link: {}", fd < 100);
    describe(c"target");
    show!("close it", CLOSE, fd);
    show!("creat", CREAT, at(c"created"), 0o7777);
    show!("umask", UMASK, 0o77777);
    show!("umask back", UMASK, 0o27);
    show!("creat", CREAT, at(c"created-private"), 0o666);
    show!("close both", CLOSE, 3);
    show!("close both", CLOSE, 4);
    describe(c"created");
    describe(c"created-private");
    show!("umask", UMASK, 0o22);
}

fn reading_and_writing() {
    let mut buf = [0u8; 32];
    let b = buf.as_mut_ptr() as usize;
    let fd = open(c"data", O_CREAT | RDWR);
    show!("write", WRITE, fd, at(c"0123456789"), 10);
    show!("read at the end", READ, fd, b, 32);
    show!("seek", LSEEK, fd, 4, 0);
    show!("read", READ, fd, b, 3);
    println!("{:?}", &buf[..3]);
    show!("seek back", LSEEK, fd, -2isize as usize, 1);
    show!("seek before the start", LSEEK, fd, -9isize as usize, 1);
    show!("seek from the end", LSEEK, fd, 5, 2);
    show!("seek from nowhere", LSEEK, fd, 0, 9);
    show!("seek too far", LSEEK, fd, 1, 0);
    show!("find data", LSEEK, fd, 3, 3);
    show!("find a hole", LSEEK, fd, 3, 4);
    show!("find data after the end", LSEEK, fd, 10, 3);
    show!("write after a gap", PWRITE, fd, at(c"ab"), 2, 5000);
    show!("read over the gap", PREAD, fd, b, 32, 4980);
    println!("{:?}", &buf[..22]);
    show!("negative position", PREAD, fd, b, 1, usize::MAX);
    show!("pread from a pipe", PREAD, 0, b, 1, 0);
    show!("read to a bad address", PREAD, fd, BAD, 1, 0);
    show!("read nothing to a bad address", READ, fd, BAD, 0);
    show!("position is unchanged", LSEEK, fd, 0, 1);
    let copy = call(DUP, [fd, 0, 0, 0, 0, 0]) as usize;
    show!("read through a copy", READ, copy, b, 2);
    show!("position is shared", LSEEK, fd, 0, 1);
    let vectors = [b, 3, b + 3, 4];
    show!("seek", LSEEK, fd, 1, 0);
    show!("readv", READV, fd, vectors.as_ptr() as usize, 2);
    println!("{:?}", &buf[..7]);

    show!("cut", FTRUNCATE, fd, 6);
    show!("cut a negative size", FTRUNCATE, fd, usize::MAX);
    show!("cut a pipe", FTRUNCATE, 1, 0);
    show!("cut a closed file", FTRUNCATE, 99, 0);
    show!("grow", TRUNCATE, at(c"data"), 9000);
    show!("cut a folder", TRUNCATE, at(c"folder"), 0);
    show!("cut without permission", TRUNCATE, at(c"readonly"), 0);
    describe(c"data");

    let append = open(c"data", O_APPEND | WRONLY);
    show!("append", WRITE, append, at(c"end"), 3);
    show!("position after append", LSEEK, append, 0, 1);
    show!("read from a write-only file", READ, append, b, 1);
    show!("get flags", FCNTL, append, 3);
    show!("set flags", FCNTL, append, 4, 0);
    show!("get flags again", FCNTL, append, 3);
    show!("write at 0", PWRITE, append, at(c"X"), 1, 0);
    let read = open(c"data", RDONLY);
    show!("write to a read-only file", WRITE, read, at(c"X"), 1);
    show!("cut a read-only file", FTRUNCATE, read, 1);

    show!("send to a file", SENDFILE, append, read, 0, 5);
    show!("position of the source", LSEEK, read, 0, 1);
    show!("position of the target", LSEEK, append, 0, 1);
    let mut from = 9000usize;
    show!("send from a position", SENDFILE, 1, read, &raw mut from as usize, 100);
    println!("\nsent up to {from}");
    show!("send at the end", SENDFILE, 1, read, &raw mut from as usize, 100);
    show!("send from a pipe", SENDFILE, append, append, 0, 1);

    show!("sync", FSYNC, fd);
    show!("sync a pipe", FSYNC, 1);
    show!("lock", FLOCK, fd, 2);
    show!("unlock", FLOCK, fd, 8);
    show!("bad lock", FLOCK, fd, 77);

    show!("map a write-only file", MMAP, 0, 4096, 1, 2, append, 0);
    let map = call(MMAP, [0, 8192, 3, 2, read, 8192]) as *mut u8;
    // SAFETY: two private pages; the file ends in the first.
    unsafe {
        println!("mapped {:?}", std::slice::from_raw_parts(map.add(806), 6));
        map.write(b'Z');
    }
    show!("private changes stay private", PREAD, read, b, 1, 8192);
    println!("{}", buf[0]);
    show!("close-on-exec", CLOSE, copy);
    for fd in [fd, append, read] {
        show!("close", CLOSE, fd);
    }

    let path = open(c"file", O_PATH);
    show!("read a path", READ, path, b, 1);
    show!("chmod a path", FCHMOD, path, 0o600);
    show!("close it", CLOSE, path);
}

fn folders() {
    let mut buf = [0u8; 512];
    let b = buf.as_mut_ptr() as usize;
    show!("mkdir", MKDIR, at(c"made/"), 0o7777);
    describe(c"made");
    show!("mkdir again", MKDIR, at(c"made"), 0o777);
    show!("mkdir over a file", MKDIR, at(c"file"), 0o777);
    show!("mkdir the root", MKDIR, at(c"/"), 0o777);
    show!("mkdir ..", MKDIR, at(c".."), 0o777);
    show!("mkdir below nothing", MKDIR, at(c"missing/a"), 0o777);
    show!("mkdir in a locked folder", MKDIR, at(c"locked/a"), 0o777);
    show!("mkdir inside", MKDIR, at(c"made/inner"), 0o777);

    let fd = open(c"folder", RDONLY);
    show!("read a folder", READ, fd, b, 1);
    show!("write a folder", WRITE, fd, b, 1);
    show!("list in too little room", GETDENTS, fd, b, 10);
    println!("{:?}", names(fd));
    show!("rewind", LSEEK, fd, 0, 0);
    println!("{:?}", names(fd));
    show!("list a pipe", GETDENTS, 0, b, 512);
    show!("open from the folder", OPENAT, fd, at(c"one"), RDONLY);
    show!("close it", CLOSE, fd + 1);
    show!("not from there", FSTATAT, fd, at(c"file"), b, 0);
    show!("absolute from there", FACCESSAT, fd, at(c"/"), 0);
    show!("the folder itself", FSTATAT, fd, at(c""), b, 0x1000);
    show!("an empty path", FSTATAT, fd, at(c""), b, 0);
    show!("unknown flags", FSTATAT, fd, at(c""), b, 1);

    show!("rmdir with files", RMDIR, at(c"folder"));
    show!("rmdir a file", RMDIR, at(c"file"));
    show!("rmdir .", RMDIR, at(c"made/."));
    show!("rmdir ..", RMDIR, at(c"made/.."));
    show!("rmdir the root", RMDIR, at(c"/"));
    show!("rmdir a link", RMDIR, at(c"folder-link"));
    show!("unlink a folder", UNLINK, at(c"made"));
    show!("unlink .", UNLINK, at(c"made/."));
    show!("unlink what is missing", UNLINK, at(c"missing"));
    show!("unlink file/", UNLINK, at(c"file/"));
    show!("unlink with flags", UNLINKAT, HERE, at(c"file"), 1);
    show!("unlink in a locked folder", UNLINK, at(c"locked/file"));

    show!("chdir", CHDIR, at(c"folder-link"));
    let n = call(GETCWD, [b, 512, 0, 0, 0, 0]);
    println!("{:?}", CStr::from_bytes_until_nul(&buf[..n as usize]));
    show!("getcwd in little room", GETCWD, b, 5);
    show!("getcwd to a bad address", GETCWD, BAD, 512);
    show!("one", ACCESS, at(c"one"), 4);
    show!("..", ACCESS, at(c"../file"), 4);
    show!("chdir to a file", CHDIR, at(c"one"));
    show!("chdir to nothing", CHDIR, at(c"missing"));
    show!("chdir to a pipe", FCHDIR, 0);
    show!("chdir without search", CHDIR, at(c"../unsearchable"));

    // The current folder moves, and then disappears.
    show!("move the current folder", RENAME, at(c"../folder"), at(c"../made/moved"));
    let n = call(GETCWD, [b, 512, 0, 0, 0, 0]);
    println!("{:?}", CStr::from_bytes_until_nul(&buf[..n as usize]));
    show!("its new neighbour", ACCESS, at(c"../inner"), 0);
    show!("move its parent into it", RENAME, at(c"../../made"), at(c"made"));
    show!("go to the neighbour", CHDIR, at(c"../inner"));
    show!("remove it", RMDIR, at(c"../inner"));
    show!("getcwd of nothing", GETCWD, b, 512);
    show!("create in nothing", CREAT, at(c"a"), 0o666);
    show!("mkdir in nothing", MKDIR, at(c"a"), 0o777);
    show!("link in nothing", SYMLINK, at(c"a"), at(c"b"));
    show!("back through a descriptor", FCHDIR, fd);
    show!("and up", CHDIR, at(c"../.."));
    show!("where we were", ACCESS, at(c"file"), 0);
    show!("close it", CLOSE, fd);
}

fn names_and_links() {
    let mut buf = [0u8; 64];
    let b = buf.as_mut_ptr() as usize;
    show!("symlink", SYMLINK, at(c"some/where"), at(c"new-link"));
    show!("symlink again", SYMLINK, at(c"x"), at(c"new-link"));
    show!("symlink to nothing", SYMLINK, at(c""), at(c"empty"));
    show!("readlink", READLINK, at(c"new-link"), b, 64);
    show!("readlink in little room", READLINK, at(c"new-link"), b, 4);
    show!("readlink in no room", READLINK, at(c"new-link"), b, 0);
    show!("readlink of a file", READLINK, at(c"file"), b, 64);
    describe(c"new-link");
    show!("stat a dangling link", STAT, at(c"new-link"), b);
    show!("stat to a bad address", STAT, at(c"file"), BAD);
    show!("fstat a pipe to a bad address", FSTAT, 1, BAD);

    show!("link", LINK, at(c"file"), at(c"second"));
    show!("link again", LINK, at(c"file"), at(c"second"));
    show!("link a folder", LINK, at(c"made"), at(c"second-folder"));
    show!("link nothing", LINK, at(c"missing"), at(c"third"));
    show!("link a link", LINK, at(c"new-link"), at(c"new-link-2"));
    show!("follow a link", LINKAT, HERE, at(c"link"), HERE, at(c"third"), 0x400);
    show!("link with flags", LINKAT, HERE, at(c"link"), HERE, at(c"fourth"), 1);
    describe(c"second");
    describe(c"new-link-2");

    show!("rename over the same file", RENAME, at(c"file"), at(c"second"));
    show!("rename", RENAME, at(c"second"), at(c"renamed"));
    show!("rename nothing", RENAME, at(c"missing"), at(c"renamed"));
    show!("rename over a file", RENAME, at(c"created"), at(c"renamed"));
    show!("rename a file over a folder", RENAME, at(c"file"), at(c"made"));
    show!("rename a folder over a file", RENAME, at(c"made"), at(c"file"));
    show!("rename over a full folder", RENAME, at(c"locked"), at(c"made"));
    show!("rename a file to a folder's name", RENAME, at(c"file"), at(c"a/"));
    show!("rename a folder", RENAME, at(c"made"), at(c"made2/"));
    show!("rename into itself", RENAME, at(c"made2"), at(c"made2/moved/x"));
    show!("rename to its parent", RENAME, at(c"made2/moved"), at(c"made2"));
    show!("rename .", RENAME, at(c"."), at(c"dot"));
    show!("rename the root", RENAME, at(c"/"), at(c"dot"));
    show!("rename from a locked folder", RENAME, at(c"locked/file"), at(c"unlocked"));
    show!("move a locked folder", RENAME, at(c"locked"), at(c"made2/locked"));
    show!("rename a locked folder", RENAME, at(c"locked"), at(c"locked2"));
    show!("do not replace", RENAMEAT2, HERE, at(c"file"), HERE, at(c"renamed"), 1);
    show!("replace nothing", RENAMEAT2, HERE, at(c"third"), HERE, at(c"fourth"), 1);
    show!("unknown flags", RENAMEAT2, HERE, at(c"file"), HERE, at(c"renamed"), 8);

    // A file without a name lives as long as it is open.
    let fd = open(c"temporary", O_CREAT | O_TRUNC | RDWR);
    show!("write", WRITE, fd, at(c"alive"), 5);
    show!("unlink", UNLINK, at(c"temporary"));
    show!("read it", PREAD, fd, b, 64, 0);
    println!("{:?}", &buf[..5]);
    show!("close", CLOSE, fd);
}

fn permissions_and_times() {
    show!("chmod", CHMOD, at(c"file"), 0o170123);
    describe(c"file");
    show!("may read", ACCESS, at(c"file"), 4);
    show!("may run", ACCESS, at(c"file"), 1);
    show!("odd access", ACCESS, at(c"file"), 8);
    show!("chmod back", FCHMODAT, HERE, at(c"file"), 0o640);
    show!("may run", ACCESS, at(c"file"), 1);
    show!("chmod nothing", CHMOD, at(c"missing"), 0o640);
    show!("chmod a closed file", FCHMOD, 99, 0o640);
    show!("chown to the same", CHOWN, at(c"file"), usize::MAX, usize::MAX);
    show!("chown to another", CHOWN, at(c"file"), 77, usize::MAX);
    show!("chown nothing", CHOWN, at(c"missing"), usize::MAX, usize::MAX);

    let time = |path: &CStr| {
        let mut stat = [0u64; 18];
        call(LSTAT, [at(path), stat.as_mut_ptr() as usize, 0, 0, 0, 0]);
        println!("{path:?} changed at {}.{}", stat[11], stat[12]);
    };
    let set = [1u64, 2, 1_000_000_000, 987_654_321];
    show!("set times", UTIMENSAT, HERE, at(c"file"), set.as_ptr() as usize, 0);
    time(c"file");
    let omit = [1u64, 2, 0, (1 << 30) - 2];
    show!("leave the time", UTIMENSAT, HERE, at(c"file"), omit.as_ptr() as usize, 0);
    time(c"file");
    show!("times of a link", UTIMENSAT, HERE, at(c"new-link"), set.as_ptr() as usize, 0x100);
    time(c"new-link");
    let odd = [1u64, 1_000_000_000, 0, 0];
    show!("a bad time", UTIMENSAT, HERE, at(c"file"), odd.as_ptr() as usize, 0);
    show!("times of nothing", UTIMENSAT, HERE, at(c"missing"), 0, 0);
    let fd = open(c"file", RDONLY);
    show!("times of a descriptor", UTIMENSAT, fd, 0, set.as_ptr() as usize, 0);
    show!("close", CLOSE, fd);
}

fn devices() {
    let mut buf = [7u8; 8];
    let b = buf.as_mut_ptr() as usize;
    for path in [c"/dev/null", c"/dev/zero", c"/dev/urandom"] {
        let fd = open(path, RDWR | O_TRUNC | O_CREAT);
        println!("{path:?}");
        show!("write", WRITE, fd, b, 8);
        show!("read", READ, fd, b, 8);
        show!("seek", LSEEK, fd, 5, 0);
        show!("close", CLOSE, fd);
        if path == c"/dev/zero" {
            println!("{buf:?}");
        }
    }
    describe(c"/dev/null");
    show!("run it", ACCESS, at(c"/dev/null"), 1);
    show!("write it", ACCESS, at(c"/dev/null"), 2);
}

fn describe_more(name: &str, folder: usize, path: usize, flags: usize) {
    let mut statx = [0u32; 64];
    let result = call(STATX, [folder, path, flags, 0x7FF, statx.as_mut_ptr() as usize, 0]);
    // Which fields are filled in, without the one for the mount.
    println!("statx {name}: {result}, {:x}, mode {:o}", statx[0] & 0x7FF, statx[7] & 0xFFFF);
    if statx[7] & 0o170000 == 0o100000 {
        println!("  links {}, size {}, blocks {}", statx[4], statx[10], statx[12]);
        println!("  written {}", statx[28]);
    }
}

fn newer_calls() {
    const HERE: usize = -100isize as usize;
    const EMPTY: usize = 0x1000;
    describe_more("file", HERE, at(c"readonly"), 0);
    describe_more("folder", HERE, at(c"folder"), 0);
    describe_more("link", HERE, at(c"link"), 0x100);
    describe_more("through a link", HERE, at(c"link"), 0);
    describe_more("missing", HERE, at(c"missing"), 0);
    describe_more("bad flags", HERE, at(c"file"), 0x20);
    describe_more("both kinds of freshness", HERE, at(c"file"), 0x6000);
    describe_more("bad address", HERE, BAD, 0);
    let file = open(c"readonly", RDONLY);
    describe_more("open file", file, at(c""), EMPTY);
    describe_more("closed", 99, at(c""), EMPTY);
    describe_more("device", HERE, at(c"/dev/null"), 0);
    show!("reserved", STATX, HERE, at(c"file"), 0, 0x8000_0000);

    let mut buf = [0u8; 16];
    let b = buf.as_mut_ptr() as usize;
    show!("read on", READ, file, b, 4);
    let path = std::ffi::CString::new(format!("/proc/self/fd/{file}")).unwrap();
    let again = open(&path, RDONLY);
    show!("its own position", READ, again, b, 16);
    show!("no more than before", OPEN, at(&path), WRONLY);
    show!("is it there", ACCESS, at(&path), 0);
    show!("may it be written", ACCESS, at(&path), 2);
    show!("closed", OPEN, at(c"/dev/fd/99"), RDONLY);
    show!("not a number", OPEN, at(c"/dev/fd/+1"), RDONLY);
    let mut ends = [0u32; 2];
    show!("pipe", 22, ends.as_mut_ptr() as usize);
    let path = std::ffi::CString::new(format!("/dev/fd/{}", ends[0])).unwrap();
    let reader = open(&path, RDONLY);
    let writer = open(&path, WRONLY);
    show!("write", WRITE, writer, b, 5);
    show!("read", READ, reader, b, 16);
    show!("not that end", READ, writer, b, 16);

    show!("advice", FADVISE, file, 0, 0, 3);
    show!("bad advice", FADVISE, file, 0, 0, 6);
    show!("negative length", FADVISE, file, 0, usize::MAX, 0);
    show!("advice for a pipe", FADVISE, reader, 0, 0, 0);
    show!("not a socket", 52, file, b, b);
    show!("closed socket", 52, 99, b, b);
    show!("attribute of what is missing", 191, at(c"missing"), at(c"user.a"), b, 16);
    show!("attribute of what is closed", 193, 99, at(c"user.a"), b, 16);

    show!("the wrong way", CLOSE_RANGE, 5, 4);
    show!("bad flags", CLOSE_RANGE, 5, 6, 1);
    show!("mark all", CLOSE_RANGE, 3, u32::MAX as usize, 4);
    show!("marked", 72, file, 1);
    show!("close one", CLOSE_RANGE, reader, reader);
    show!("closed", 72, reader, 1);
    show!("still open", 72, writer, 1);
    show!("close all", CLOSE_RANGE, 3, u32::MAX as usize);
    show!("closed", 72, file, 1);
    show!("nothing left", CLOSE_RANGE, 3, u32::MAX as usize);
}

/// The names of open files, as programs ask for them that only have the descriptor.
fn names_of_descriptors() {
    let folder = std::env::current_dir().unwrap();
    let name = |what: &str, fd: usize| {
        let link = std::fs::read_link(format!("/proc/self/fd/{fd}")).unwrap();
        let link = link.strip_prefix(&folder).unwrap_or(&link);
        println!("name of {what}: {}", link.display());
    };
    std::fs::create_dir("named").unwrap();
    std::fs::write("named/one", "1").unwrap();
    std::os::unix::fs::symlink("one", "named/link").unwrap();
    let file = open(c"named/../named/link", RDONLY);
    name("a file", file);
    let path = std::ffi::CString::new(format!("/proc/self/fd/{file}")).unwrap();
    name("the same", open(&path, RDONLY));
    name("a folder", open(c"named", RDONLY));
    name("a device", open(c"/dev/null", RDONLY));
    std::fs::write("named/two", "2").unwrap();
    std::fs::rename("named/two", "named/one").unwrap();
    name("a replaced file", file);
    let gone = open(c"named/one", RDONLY);
    std::fs::remove_dir_all("named").unwrap();
    name("a removed file", gone);
}

fn main() {
    opening();
    reading_and_writing();
    folders();
    names_and_links();
    permissions_and_times();
    devices();
    newer_calls();
    names_of_descriptors();
}
