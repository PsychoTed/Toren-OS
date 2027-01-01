// SPDX-License-Identifier: MIT OR Apache-2.0

//! A program that locks itself in as Chromium's zygote does: its root becomes an empty folder that belongs to a program that
//! has ended. Prints what it can still do.
//! With `refused`: what works on Linux and not on Toren, where such a program can do less.
//! With `leftovers`, only on Toren: whether something that it had read before is still in the memory of the runtime, which is
//! in the same process.
//! With `hostile`, only on Toren: goes past the library (`hostile.rs`).
//! With one more word after either: it locks itself in with a filter for its system calls, and has other threads.
//! With `app`, only as an installed app on Toren: the files of each of its folders.

use std::arch::asm;
use std::ffi::{CStr, c_int, c_void};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};

#[macro_use]
mod call;
mod hostile;
use call::call;

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const LSEEK: usize = 8;
const MMAP: usize = 9;
const ACCESS: usize = 21;
const DUP2: usize = 33;
const GETPID: usize = 39;
const SOCKET: usize = 41;
const CONNECT: usize = 42;
const SOCKETPAIR: usize = 53;
const CLONE: usize = 56;
const EXECVE: usize = 59;
/// Of all threads.
const EXIT: usize = 231;
const WAIT4: usize = 61;
const KILL: usize = 62;
const GETCWD: usize = 79;
const CHDIR: usize = 80;
const FCHDIR: usize = 81;
const MKDIR: usize = 83;
const UMASK: usize = 95;
const SYSINFO: usize = 99;
const CAPSET: usize = 126;
const PRCTL: usize = 157;
const CHROOT: usize = 161;
const GETDENTS: usize = 217;
const OPENAT: usize = 257;
const NEWFSTATAT: usize = 262;
const READLINKAT: usize = 267;
const PIPE: usize = 293;
const SECCOMP: usize = 317;
const MEMFD_CREATE: usize = 319;

const HERE: usize = -100isize as usize;
const NEWUSER: usize = 0x1000_0000;
const NEWPID: usize = 0x2000_0000;
const NEWNET: usize = 0x4000_0000;
const SIGCHLD: usize = 17;
const VM: usize = 0x100;
const FS: usize = 0x200;
const FILES: usize = 0x400;
const VFORK: usize = 0x4000;
const SETTLS: usize = 0x8_0000;
const SYS_CHROOT: u32 = 1 << 18;
const SYS_ADMIN: u32 = 1 << 21;
const O_RDWR: usize = 2;
const O_CREAT: usize = 0o100;
const O_DIRECTORY: usize = 0o20_0000;

// `clone`, as the C library has it, but musl's refuses `CLONE_SETTLS`.
std::arch::global_asm!(
    ".global start_child",
    "start_child:",
    "sub rsi, 16",
    "mov [rsi], rcx",
    "mov [rsi + 8], r8",
    "mov r8, rdx",
    "xor edx, edx",
    "xor r10d, r10d",
    "mov eax, 56",
    "syscall",
    "test eax, eax",
    "jnz 1f",
    "pop rax",
    "pop rdi",
    "call rax",
    "mov edi, eax",
    "mov eax, 60",
    "syscall",
    "1: ret",
);

unsafe extern "C" {
    fn start_child(
        flags: usize,
        stack: *mut u128,
        storage: *mut usize,
        run: extern "C" fn(*mut c_void) -> c_int,
        arg: *mut c_void,
    ) -> isize;
}

fn capset(set: u32) {
    let header = [0x2008_0522u32, 0];
    let sets = [set, set, 0, 0, 0, 0];
    show!(
        "capset",
        CAPSET,
        header.as_ptr() as usize,
        sets.as_ptr() as usize
    );
}

/// Run it in a child, and print what it wrote. What it writes comes here through a pipe: a program that is locked in has
/// no terminal.
fn child(what: &str, flags: usize, run: impl FnOnce()) {
    println!("-- {what}");
    std::io::stdout().flush().unwrap();
    let mut ends = [0i32; 2];
    call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
    let [read, write] = ends.map(|end| end as usize);
    let pid = call(CLONE, [flags | SIGCHLD, 0, 0, 0, 0, 0]);
    if pid == 0 {
        call(DUP2, [write, 1, 0, 0, 0, 0]);
        call(DUP2, [write, 2, 0, 0, 0, 0]);
        call(CLOSE, [read, 0, 0, 0, 0, 0]);
        call(CLOSE, [write, 0, 0, 0, 0, 0]);
        run();
        std::io::stdout().flush().unwrap();
        call(EXIT, [0; 6]);
    }
    call(CLOSE, [write, 0, 0, 0, 0, 0]);
    let mut text = String::new();
    // SAFETY: nobody else has it.
    let mut read = unsafe { File::from_raw_fd(read as i32) };
    read.read_to_string(&mut text).unwrap();
    print!("{text}");
    let mut status = 0u32;
    let ended = call(
        WAIT4,
        [pid as usize, (&raw mut status) as usize, 0, 0, 0, 0],
    );
    println!("ended {} {status:x}", ended == pid);
}

/// With a filter for system calls and other threads that run, as Firefox locks itself in (`filtered.rs`). What the filter
/// stops is what finds and changes files: the least that a filter has to stop to be taken for a lock.
fn filtered_lock_in(threads: impl Fn() + Copy + Send + 'static) {
    for i in 0..2 {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            threads();
            tell.send(()).unwrap();
            // One runs, and one sleeps.
            while i == 0 {
                std::hint::spin_loop();
            }
            std::thread::sleep(std::time::Duration::from_secs(1000));
        });
        told.recv().unwrap();
    }
    const STOPPED: [u64; 32] = [
        2, 59, 76, 82, 83, 84, 85, 86, 87, 88, 90, 92, 94, 132, 133, 188, 235, 257, 258, 259, 260,
        261, 263, 264, 265, 266, 268, 280, 304, 316, 322, 437,
    ];
    // Load the number, and for each: if it is that, "permission denied".
    let mut code = vec![0x20u64];
    code.extend(
        STOPPED
            .iter()
            .flat_map(|n| [0x15 | 1 << 24 | n << 32, 6 | 0x5_000d << 32]),
    );
    code.push(6 | 0x7fff_0000 << 32);
    let program = [code.len(), code.as_ptr() as usize];
    call(PRCTL, [38, 1, 0, 0, 0, 0]);
    let result = call(SECCOMP, [1, 1, program.as_ptr() as usize, 0, 0, 0]);
    println!("filter: {result}");
}

/// With the memory of its parent, and thread-local storage that nobody has set up.
extern "C" fn lock_in(results: *mut c_void) -> c_int {
    let results = results.cast::<[isize; 4]>();
    let base: usize;
    // SAFETY: the parent put its own address there.
    unsafe { asm!("mov {}, fs:[0]", out(reg) base) };
    let root = c"/proc/self/fdinfo/".as_ptr() as usize;
    let chroot = call(CHROOT, [root, 0, 0, 0, 0, 0]);
    let chdir = call(CHDIR, [c"/".as_ptr() as usize, 0, 0, 0, 0, 0]);
    let umask = call(UMASK, [0o77, 0, 0, 0, 0, 0]);
    // SAFETY: the parent waits until this one has ended.
    unsafe { *results = [chroot, chdir, umask, base as isize] };
    0
}

/// As in Chromium's `sandbox/linux/services/credentials.cc`.
fn borrowed_lock_in(flags: usize) {
    let mut stack = vec![0u128; 4096];
    let mut storage = [0usize; 64];
    storage[0] = storage.as_ptr() as usize;
    let mut results = [7isize; 4];
    let top = stack.as_mut_ptr_range().end;
    // SAFETY: it only runs `lock_in`, on that stack, and this one waits.
    let pid = unsafe {
        start_child(
            flags | VM | VFORK | SETTLS | SIGCHLD,
            top,
            storage.as_mut_ptr(),
            lock_in,
            (&raw mut results).cast(),
        )
    };
    let mut status = 0u32;
    let ended = call(
        WAIT4,
        [pid as usize, (&raw mut status) as usize, 0, 0, 0, 0],
    );
    let [chroot, chdir, umask, base] = results;
    println!(
        "locked in: {} {status:x} chroot {chroot} chdir {chdir} umask {umask:o} storage {}",
        ended == pid,
        base as usize == storage.as_ptr() as usize
    );
}

fn stat(folder: usize, path: &CStr) {
    let mut stat = [0u64; 18];
    let result = call(
        NEWFSTATAT,
        [
            folder,
            path.as_ptr() as usize,
            stat.as_mut_ptr() as usize,
            0x100,
            0,
            0,
        ],
    );
    let mode = stat[3] as u32;
    println!("stat {path:?}: {result} {mode:o} {} links", stat[2]);
}

/// The names in a folder, but for `.` and `..`, which Linux leaves out in one whose program has ended.
fn list(folder: usize, path: &CStr) -> Vec<String> {
    let fd = open(folder, path, O_DIRECTORY);
    let mut names = Vec::new();
    if fd < 0 {
        return names;
    }
    let mut buf = [0u64; 512];
    loop {
        let len = call(
            GETDENTS,
            [fd as usize, buf.as_mut_ptr() as usize, 4096, 0, 0, 0],
        );
        if len <= 0 {
            break;
        }
        // SAFETY: the buffer, as bytes.
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len as usize) };
        let mut at = 0;
        while at < bytes.len() {
            let size = usize::from(u16::from_le_bytes([bytes[at + 16], bytes[at + 17]]));
            let name = CStr::from_bytes_until_nul(&bytes[at + 19..]).unwrap();
            names.push(name.to_str().unwrap().into());
            at += size;
        }
    }
    call(CLOSE, [fd as usize, 0, 0, 0, 0, 0]);
    names.retain(|name| !name.starts_with('.'));
    names.sort();
    names
}

fn open(folder: usize, path: &CStr, flags: usize) -> isize {
    call(OPENAT, [folder, path.as_ptr() as usize, flags, 0o644, 0, 0])
}

fn read(what: &str, fd: usize) {
    let mut text = [0u8; 16];
    call(LSEEK, [fd, 0, 0, 0, 0, 0]);
    let len = call(READ, [fd, text.as_mut_ptr() as usize, 16, 0, 0, 0]);
    let text = text[..len.max(0) as usize].escape_ascii();
    println!("read {what}: {len} \"{text}\"");
}

/// What the zygote has open when it locks itself in.
struct Had {
    proc: File,
    read_only: File,
    writable: File,
    written: File,
    mapped: *const u8,
}

impl Had {
    fn new() -> Had {
        fs::write("locked-a", "to read").unwrap();
        fs::write("locked-b", "to write").unwrap();
        fs::write("locked-c", vec![b'm'; 9000]).unwrap();
        let mapped = File::open("locked-c").unwrap();
        // Its pages are read when they are touched, which is later.
        let at = call(MMAP, [0, 9000, 1, 2, mapped.as_raw_fd() as usize, 0]);
        let had = Had {
            proc: File::open("/proc").unwrap(),
            read_only: File::open("locked-a").unwrap(),
            writable: File::options()
                .read(true)
                .write(true)
                .open("locked-b")
                .unwrap(),
            written: File::options().write(true).open("locked-b").unwrap(),
            mapped: at as *const u8,
        };
        for name in ["locked-a", "locked-b", "locked-c"] {
            // Not all: a file that is still there is no more in reach than one without a name.
            if name != "locked-a" {
                fs::remove_file(name).unwrap();
            }
        }
        had
    }

    fn fds(&self) -> [usize; 4] {
        [&self.proc, &self.read_only, &self.writable, &self.written]
            .map(|file| file.as_raw_fd() as usize)
    }
}

fn names_after() {
    stat(HERE, c"/");
    stat(HERE, c".");
    stat(HERE, c"..");
    println!("{:?}", list(HERE, c"/"));
    let mut cwd = [0u8; 64];
    let len = call(GETCWD, [cwd.as_mut_ptr() as usize, 64, 0, 0, 0, 0]);
    println!(
        "current folder {len} {:?}",
        CStr::from_bytes_until_nul(&cwd)
    );
    for path in [
        c"/proc",
        c"/proc/self/fd/0",
        c"/dev/null",
        c"/dev/fd/1",
        c"/dev/tty",
        c"/etc/passwd",
        c"locked-a",
        c"/locked-a",
        c"../../locked-a",
        c"nowhere#",
    ] {
        println!("open {path:?}: {}", open(HERE, path, 0));
        stat(HERE, path);
    }
    let mut link = [0u8; 64];
    let exe = c"/proc/self/exe".as_ptr() as usize;
    show!("exe", READLINKAT, HERE, exe, link.as_mut_ptr() as usize, 64);
    show!("access", ACCESS, c"/dev/null".as_ptr() as usize, 0);
    show!("exec", EXECVE, exe, 0, 0);
    // The folder's program has ended.
    println!("create: {}", open(HERE, c"/new", O_CREAT | O_RDWR));
    show!("mkdir", MKDIR, c"/new".as_ptr() as usize, 0o755);
}

/// What the zygote does with `/proc`, which it had open.
fn own_things(proc: usize) {
    stat(proc, c"self/task/");
    let threads = list(proc, c"self/task/");
    println!("{} thread", threads.len());
    let fds = list(proc, c"self/fd/");
    let kinds = fds.iter().map(|fd| {
        let mut stat = [0u64; 18];
        let path = format!("self/fd/{fd}\0");
        let args = [proc, path.as_ptr() as usize, stat.as_mut_ptr() as usize];
        let result = call(NEWFSTATAT, [args[0], args[1], args[2], 0, 0, 0]);
        // The list has the descriptor that listed it, which is closed.
        (result == 0).then(|| stat[3] as u32 >> 12)
    });
    let mut kinds: Vec<_> = kinds.flatten().collect();
    kinds.retain(|kind| *kind == 4);
    println!("folders among its files: {}", kinds.len());
    // The machine's memory and what is free. Chromium's pages choose the size of their heaps by it.
    let mut info = [0u64; 14];
    show!("sysinfo", SYSINFO, info.as_mut_ptr() as usize);
    println!("memory: {}", info[4] > 1 << 20 && info[5] > 0);
}

fn files_after(had: &Had) {
    let [proc, read_only, writable, written] = had.fds();
    read("a", read_only);
    let data = b"new".as_ptr() as usize;
    show!("write a", WRITE, read_only, data, 3);
    show!("write b", WRITE, written, data, 3);
    read("b", writable);
    read("b, only for writing", written);
    // SAFETY: mapped, as long as the program runs.
    let page = unsafe { std::slice::from_raw_parts(had.mapped, 9000) };
    println!(
        "mapped {}",
        page.iter().filter(|byte| **byte == b'm').count()
    );
    let path = std::ffi::CString::new(format!("self/fd/{read_only}")).unwrap();
    let again = open(proc, &path, 0);
    read("a, opened again", again as usize);
    let at = call(MMAP, [0, 7, 1, 2, read_only, 0]) as *const u8;
    // SAFETY: mapped, as long as the program runs.
    println!("a mapped: {:?}", unsafe { *at } as char);

    let memory = call(MEMFD_CREATE, [c"new".as_ptr() as usize, 0, 0, 0, 0, 0]) as usize;
    show!("write memory", WRITE, memory, data, 3);
    read("memory", memory);
    let shared = call(MMAP, [0, 4096, 3, 0x21, usize::MAX, 0]) as *mut u8;
    let mut pair = [0i32; 2];
    show!(
        "a pair of sockets",
        SOCKETPAIR,
        1,
        1,
        0,
        pair.as_mut_ptr() as usize
    );
    child("its child", 0, || {
        println!("number {}", call(GETPID, [0; 6]) > 1);
        read("a", read_only);
        stat(HERE, c"/proc");
        // SAFETY: shared with the parent, which waits.
        unsafe { *shared = 5 };
        show!("send", WRITE, pair[1] as usize, data, 3);
    });
    // SAFETY: mapped, and the child has ended.
    println!("from the child: {}", unsafe { *shared });
    let mut text = [0u8; 8];
    show!(
        "receive",
        READ,
        pair[0] as usize,
        text.as_mut_ptr() as usize,
        8
    );
}

fn zygote() {
    let had = Had::new();
    let proc = had.fds()[0];
    borrowed_lock_in(FS);
    names_after();
    own_things(proc);
    files_after(&had);
    show!("chroot again", CHROOT, c"/".as_ptr() as usize);
    capset(SYS_ADMIN);
    show!("chroot without the right", CHROOT, c"/".as_ptr() as usize);
    // As for every page.
    child("a renderer", NEWPID, || {
        println!("number {}", call(GETPID, [0; 6]));
        capset(0);
        stat(HERE, c"/");
        println!("open: {}", open(HERE, c"/locked-a", 0));
        read("a", had.fds()[1]);
        show!("kill", KILL, 2, 0);
    });
    long_messages();
    capset(0);
}

/// To one that is locked in, and back.
fn long_messages() {
    let sizes = [4000, 4060, 9000, 60_000];
    let pairs = sizes.map(|size: usize| {
        let mut pair = [0u32; 2];
        call(SOCKETPAIR, [1, 1, 0, pair.as_mut_ptr() as usize, 0, 0]);
        let text: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        // SAFETY: nobody else has these numbers.
        let [mut ours, theirs] = pair.map(|fd| unsafe { File::from_raw_fd(fd as i32) });
        ours.write_all(&text).unwrap();
        (ours, theirs, text)
    });
    child("long messages", 0, || {
        for (_, mut theirs, mut text) in pairs.iter().map(|(a, b, text)| (a, b, text.clone())) {
            let mut got = vec![0; text.len()];
            theirs.read_exact(&mut got).unwrap();
            println!("to it: {} {}", got.len(), got == text);
            text.reverse();
            theirs.write_all(&text).unwrap();
        }
    });
    for (mut ours, _, mut text) in pairs {
        let mut got = vec![0; text.len()];
        ours.read_exact(&mut got).unwrap();
        text.reverse();
        println!("from it: {} {}", got.len(), got == text);
    }
}

fn refused() {
    child("another root", NEWUSER, || {
        show!("a folder with files", CHROOT, c"/".as_ptr() as usize);
        fs::create_dir("locked-folder").unwrap();
        println!("list {:?}", list(HERE, c"locked-folder"));
    });
    // Its parent would be locked in without having asked for it.
    child("not shared", NEWUSER, || {
        borrowed_lock_in(0);
        println!("still there: {}", open(HERE, c"/proc", 0) >= 0);
    });
    child("ways out", NEWUSER | NEWNET, || {
        let folder = File::open(".").unwrap();
        let had = Had::new();
        let [proc, read_only, ..] = had.fds();
        let outside = call(110, [0; 6]) as usize;
        borrowed_lock_in(FS);
        println!(
            "the old root: {}",
            open(folder.as_raw_fd() as usize, c"locked-a", 0)
        );
        show!("the old root", FCHDIR, folder.as_raw_fd() as usize);
        println!("from there: {}", open(HERE, c"locked-a", 0));
        println!("above /proc: {}", open(proc, c"../locked-a", 0));
        println!(
            "programs {}",
            list(proc, c".")
                .iter()
                .filter(|n| n.parse::<u32>().is_ok())
                .count()
        );
        let parent = std::ffi::CString::new(format!("{outside}/stat")).unwrap();
        println!("the parent: {}", open(proc, &parent, 0));
        let path = std::ffi::CString::new(format!("self/fd/{read_only}")).unwrap();
        let more = open(proc, &path, O_RDWR);
        show!(
            "more than it had",
            WRITE,
            more as usize,
            b"new".as_ptr() as usize,
            3
        );
        show!("signal", KILL, outside, 0);
        let name = b"\x01\0\0toren";
        let socket = call(SOCKET, [1, 1, 0, 0, 0, 0]) as usize;
        show!(
            "connect",
            CONNECT,
            socket,
            name.as_ptr() as usize,
            name.len()
        );
    });
}

/// An app's own files, its runtime's and its data are in folders with a capability for each.
fn app() {
    fs::write("/home/kept", "data").unwrap();
    child("an app", NEWUSER | NEWNET, || {
        let read_only =
            ["/app/share/text", "/usr/etc/platform"].map(|name| File::open(name).unwrap());
        let kept = File::options().read(true).write(true).open("/home/kept");
        let kept = kept.unwrap();
        let proc = File::open("/proc").unwrap();
        borrowed_lock_in(FS);
        let data = b"new".as_ptr() as usize;
        for file in &read_only {
            let fd = file.as_raw_fd() as usize;
            read("a file to read", fd);
            let path = std::ffi::CString::new(format!("self/fd/{fd}")).unwrap();
            let more = open(proc.as_raw_fd() as usize, &path, O_RDWR) as usize;
            show!("more than that", WRITE, more, data, 3);
        }
        let kept = kept.as_raw_fd() as usize;
        show!("write", WRITE, kept, data, 3);
        read("the data", kept);
        for path in [c"/app/share/text", c"/usr/etc/platform", c"/home/kept"] {
            println!("open {path:?}: {}", open(HERE, path, 0));
        }
    });
    println!("afterwards: {:?}", fs::read_to_string("/home/kept"));
}

/// The secret, never as it is in the program's own memory or registers.
const HIDDEN: [u64; 2] = [0x9be2_1f0c_73d5_a846, 0x2c61_d8f7_4e0b_935a];
const MASK: u64 = 0x5555_aaaa_3333_cccc;

/// Where the runtime's memory is: `GS` leads to what it knows of this thread, which has its own address.
fn runtime() -> (usize, usize) {
    for at in (0..512).step_by(8) {
        let value: usize;
        // SAFETY: only reads. On Toren this is mapped.
        unsafe { asm!("mov {}, gs:[{}]", out(reg) value, in(reg) at) };
        let is_address =
            value > 0x100_0000_0000 && value < 0x4000_0000_0000 && value.is_multiple_of(16);
        if is_address && load(value + at) == Some(value as u64) {
            // The heap begins this far below the first stack, which has 256 KiB with this at its end.
            let stack = value.next_multiple_of(4096) - (256 << 10);
            // Other addresses in there are of its code, and of what it always has, which is behind that. They are from the
            // stack on. Before it are this program's registers, and after it what it calculated with. If it is interrupted
            // while the number below is in one of them, that looks like the address of the code (DOS-332).
            let words = (at / 8 - 1..at / 8 + 7).filter_map(|i| load(value + i * 8));
            let image = words
                .map(|word| word as usize)
                .filter(|word| (0x5000_0000_0000..0x6000_0000_0000).contains(word));
            let code = image.min().expect("where the runtime is");
            return (stack, code - code % 4096);
        }
    }
    panic!("no runtime");
}

std::arch::global_asm!(
    ".global load_or_fail, load_failed, restore_registers",
    "load_or_fail:",
    "mov rax, [rdi]",
    "xor edx, edx",
    "ret",
    "load_failed:",
    "mov edx, 1",
    "ret",
    "restore_registers:",
    "mov eax, 15",
    "syscall",
);

unsafe extern "C" {
    fn load_or_fail();
    fn load_failed();
    fn restore_registers();
}

/// Go on after `load_or_fail` could not read.
extern "C" fn cannot_read(_: c_int, info: *const usize, context: *mut usize) {
    // SAFETY: the context's registers begin after 40 bytes, and `rip` is the 17th.
    let rip = unsafe { &mut *context.add(5 + 16) };
    if *rip != load_or_fail as *const () as usize {
        // SAFETY: the address is the third word.
        let address = unsafe { info.add(2).read() };
        println!("fault at {address:#x} in {rip:#x}");
        call(EXIT, [9, 0, 0, 0, 0, 0]);
    }
    *rip = load_failed as *const () as usize;
}

/// The word at this address, if there is something.
fn load(address: usize) -> Option<u64> {
    let (word, failed): (u64, u64);
    // SAFETY: reads, and `cannot_read` goes on if it cannot.
    unsafe {
        asm!("call {}", sym load_or_fail, in("rdi") address, out("rax") word, out("rdx") failed);
    }
    (failed == 0).then_some(word)
}

/// How often the secret is in these parts of the runtime's memory.
fn look(stack: usize, code: usize) -> [usize; 3] {
    let heap = stack - 0x3000_0000;
    let parts = [
        heap..heap + (4 << 20),
        // The first three stacks.
        stack..stack + 3 * (260 << 10),
        code..code + (8 << 20),
    ];
    parts.map(|part| {
        let mut found = 0;
        for page in part.step_by(4096) {
            if load(page).is_none() {
                continue;
            }
            // Also where the bytes are not aligned.
            for at in page..page + 4096 - 16 {
                // SAFETY: the page is there.
                let words = unsafe { (at as *const [u64; 2]).read_unaligned() };
                found += usize::from(words[0] ^ MASK == HIDDEN[0] && words[1] ^ MASK == HIDDEN[1]);
            }
        }
        found
    })
}

/// [`load`] can try any address.
fn catch_faults() {
    // `SA_SIGINFO` and `SA_RESTORER`.
    let action = [
        cannot_read as *const () as usize,
        0x0400_0004,
        restore_registers as *const () as usize,
        0,
    ];
    show!("handler", 13, 11, action.as_ptr() as usize, 0, 8);
}

fn leftovers(with_filter: bool) {
    catch_faults();
    let secret = || {
        HIDDEN
            .map(|word| (word ^ MASK).to_le_bytes())
            .as_flattened()
            .repeat(2500)
    };
    fs::write("locked-a", secret()).unwrap();
    child("leftovers", NEWUSER | NEWNET, || {
        // In small parts and large ones, by this thread and by others, from a pipe and as pages.
        let read_all = |size: usize| {
            let mut file = File::open("locked-a").unwrap();
            let mut buf = vec![0; size];
            while file.read(&mut buf).unwrap() > 0 {}
        };
        read_all(16);
        read_all(1000);
        read_all(40_000);
        for _ in 0..2 {
            std::thread::spawn(move || read_all(3000)).join().unwrap();
        }
        let mut ends = [0i32; 2];
        call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
        // SAFETY: nobody else has them.
        let [mut from, mut to] = ends.map(|end| unsafe { File::from_raw_fd(end) });
        to.write_all(&secret()[..8000]).unwrap();
        from.read_exact(&mut [0; 8000]).unwrap();
        let mapped = File::open("locked-a").unwrap();
        let at = call(MMAP, [0, 40_000, 1, 2, mapped.as_raw_fd() as usize, 0]) as usize;
        let _ = [load(at), load(at + 20_000)];

        let (stack, code) = runtime();
        // At least what the library keeps of files that are read a little at a time. If not, this looks in the wrong place.
        println!("before: {}", look(stack, code)[0] > 0);
        if with_filter {
            filtered_lock_in(move || read_all(3000));
        } else {
            borrowed_lock_in(FS);
        }
        println!("after: {:?}", look(stack, code));
        // What a program that it starts gets.
        child("its child", 0, || {
            println!("after: {:?}", look(stack, code))
        });
    });
    fs::remove_file("locked-a").unwrap();
}

fn main() {
    let had_input = File::open("/dev/null").unwrap();
    call(DUP2, [had_input.as_raw_fd() as usize, 0, 0, 0, 0, 0]);
    drop(had_input);
    let with_filter = std::env::args().nth(2).is_some();
    match std::env::args().nth(1).as_deref() {
        Some("refused") => refused(),
        Some("app") => return app(),
        Some("hostile") => return hostile::run(with_filter),
        Some("racing") => return hostile::racing(),
        Some(_) => return leftovers(with_filter),
        None => {
            child("Chromium's zygote", NEWUSER | NEWNET, zygote);
            child("without the right", NEWUSER, || {
                capset(!SYS_CHROOT);
                borrowed_lock_in(FS);
                show!("a file", CHROOT, c"/proc/self/stat".as_ptr() as usize);
                show!("nowhere", CHROOT, c"/none".as_ptr() as usize);
            });
            show!(
                "shares the folder in a new namespace",
                CLONE,
                NEWUSER | FS | SIGCHLD
            );
            show!(
                "shares the files too",
                CLONE,
                FILES | SIGCHLD | NEWUSER | FS
            );
        }
    }
    let left = fs::read("locked-a").map(|data| data[..7].escape_ascii().to_string());
    println!("what is still there: {left:?}");
    fs::remove_file("locked-a").unwrap();
}
