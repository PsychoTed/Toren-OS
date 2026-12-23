// SPDX-License-Identifier: MIT OR Apache-2.0

//! System calls with unusual arguments. Prints every result, so that the test can compare the
//! library's answers with Linux's.

#[macro_use]
mod call;

use call::call;

const PAGE: usize = 4096;

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const FSTAT: usize = 5;
const POLL: usize = 7;
const LSEEK: usize = 8;
const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const SIGACTION: usize = 13;
const SIGPROCMASK: usize = 14;
const IOCTL: usize = 16;
const WRITEV: usize = 20;
const MREMAP: usize = 25;
const MADVISE: usize = 28;
const DUP: usize = 32;
const DUP2: usize = 33;
const NANOSLEEP: usize = 35;
const FCNTL: usize = 72;
const SIGALTSTACK: usize = 131;
const PRCTL: usize = 157;
const GETUID: usize = 102;
const GETGID: usize = 104;
const SETUID: usize = 105;
const GETRESUID: usize = 118;
const GETRESGID: usize = 120;
const ARCH_PRCTL: usize = 158;
const FUTEX: usize = 202;
const SETAFFINITY_GET: usize = 204;
const CLOCK_GETTIME: usize = 228;
const DUP3: usize = 292;
const PRLIMIT: usize = 302;
const GETRANDOM: usize = 318;
const NO_SUCH_CALL: usize = 5000;

fn main() {
    let bad = usize::MAX - 8;
    let text = b"text\n";
    let text_at = text.as_ptr() as usize;

    show!("unknown call", NO_SUCH_CALL);
    show!("write to a closed file", WRITE, 99, text_at, 5);
    show!("write to a negative file", WRITE, usize::MAX, text_at, 5);
    show!("write with the upper half set", WRITE, 1 | 5 << 32, text_at, 5);
    show!("write from a bad address", WRITE, 1, bad, 5);
    show!("write from null", WRITE, 1, 0, 5);
    show!("write nothing", WRITE, 1, 0, 0);
    show!("read nothing", READ, 0, bad, 0);
    show!("read from a closed file", READ, 99, text_at, 5);
    show!("seek in a pipe", LSEEK, 1, 0, 0);
    show!("seek in a closed file", LSEEK, 99, 0, 0);

    let vectors = [text_at, 5, 0, 0, text_at, 4];
    let vectors_at = vectors.as_ptr() as usize;
    show!("writev", WRITEV, 1, vectors_at, 3);
    show!("writev with too many", WRITEV, 1, vectors_at, 1025);
    show!("writev with none", WRITEV, 1, vectors_at, 0);
    show!("writev with a bad table", WRITEV, 1, bad, 1);
    let huge = [text_at, usize::MAX, text_at, 1];
    show!("writev with a sum that wraps", WRITEV, 1, huge.as_ptr() as usize, 2);

    show!("map nothing", MMAP, 0, 0, 3, 0x22, usize::MAX, 0);
    show!("map without a type", MMAP, 0, PAGE, 3, 0x20, usize::MAX, 0);
    show!("map at an odd offset", MMAP, 0, PAGE, 3, 0x02, 1, 1);
    show!("map a closed file", MMAP, 0, PAGE, 3, 0x02, 99, 0);
    show!("map a pipe", MMAP, 0, PAGE, 1, 0x02, 0, 0);
    show!("map everything", MMAP, 0, 1 << 47, 0, 0x22, usize::MAX, 0);
    show!("map more than everything", MMAP, 0, usize::MAX, 0, 0x22, usize::MAX, 0);
    show!("map at an odd address", MMAP, 0x10_0001, PAGE, 3, 0x32, usize::MAX, 0);

    // Access that goes away and comes back. What the pages hold stays.
    let area = call(MMAP, [0, 2 * PAGE, 3, 0x22, usize::MAX, 0]) as usize;
    let letter = area as *mut u8;
    // SAFETY: mapped and writable.
    unsafe { letter.write_volatile(b'a') };
    for (access, protection) in [
        ("no access", 0),
        ("read", 1),
        ("no access", 0),
        ("write", 3),
        ("read", 1),
        ("read again", 1),
        ("write", 3),
    ] {
        println!("{access}");
        show!("protect both", MPROTECT, area, 2 * PAGE, protection);
        show!("the system reads it", WRITE, 1, area, 1);
        show!("the system writes to it", CLOCK_GETTIME, 1, area + PAGE);
        if protection == 3 {
            // SAFETY: writable again.
            unsafe { letter.write_volatile(letter.read_volatile() + 1) };
        }
    }
    show!("unmap it", MUNMAP, area, 2 * PAGE);

    let area = call(MMAP, [0, 8 * PAGE, 3, 0x22, usize::MAX, 0]) as usize;
    println!("area ok: {}", area.is_multiple_of(PAGE));
    let byte = |page: usize| (area + page * PAGE) as *mut u8;
    // SAFETY: the pages are mapped and writable here.
    unsafe { byte(5).write(1) };
    show!("map over it without permission", MMAP, area, PAGE, 3, 0x10_0022, usize::MAX, 0);
    show!("protect an odd address", MPROTECT, area + 1, PAGE, 1);
    show!("protect nothing", MPROTECT, area, 0, 1);
    show!("protect with an unknown bit", MPROTECT, area, PAGE, 0x100);
    show!("protect one page", MPROTECT, area + PAGE, PAGE, 1);
    show!("write nothing from it", WRITE, 1, area + PAGE, 0);
    show!("unmap a hole", MUNMAP, area + 2 * PAGE, PAGE);
    show!("unmap the hole again", MUNMAP, area + 2 * PAGE, PAGE);
    show!("unmap nothing", MUNMAP, area, 0);
    show!("unmap an odd address", MUNMAP, area + 1, PAGE);
    show!("protect across the hole", MPROTECT, area + 2 * PAGE, 2 * PAGE, 1);
    show!("read into a read-only page", GETRANDOM, area + PAGE, 8, 0);
    show!("discard", MADVISE, area + 5 * PAGE, PAGE, 4);
    // SAFETY: still mapped.
    println!("after discard: {}", unsafe { byte(5).read() });
    show!("discard the hole", MADVISE, area + 2 * PAGE, PAGE, 4);
    show!("odd advice address", MADVISE, area + 1, PAGE, 4);
    show!("unknown advice", MADVISE, area, PAGE, 999);
    show!("remap nothing", MREMAP, area, PAGE, 0, 1);
    show!("remap a hole", MREMAP, area + 2 * PAGE, PAGE, 2 * PAGE, 1);
    show!("remap in place without room", MREMAP, area, PAGE, 9 * PAGE, 0);

    let mut buf = [0u64; 32];
    let buf_at = buf.as_mut_ptr() as usize;
    show!("signal 0", SIGACTION, 0, 0, 0, 8);
    show!("signal 65", SIGACTION, 65, 0, 0, 8);
    show!("odd signal set", SIGACTION, 1, 0, 0, 4);
    show!("handle SIGKILL", SIGACTION, 9, buf_at, 0, 8);
    show!("bad action", SIGACTION, 1, bad, 0, 8);
    show!("bad mask operation", SIGPROCMASK, 9, buf_at, 0, 8);
    show!("only read the mask", SIGPROCMASK, 9, 0, buf_at, 8);
    buf[0] = u64::MAX;
    show!("block everything", SIGPROCMASK, 2, buf_at, 0, 8);
    show!("read it back", SIGPROCMASK, 0, 0, buf_at, 8);
    println!("mask {:x}", buf[0]);
    buf[..3].copy_from_slice(&[buf_at as u64, 0, 100]);
    show!("small signal stack", SIGALTSTACK, buf_at, 0);
    buf[..3].copy_from_slice(&[buf_at as u64, 5, 9000]);
    show!("signal stack flags", SIGALTSTACK, buf_at, 0);

    show!("dup a closed file", DUP, 99);
    show!("dup2 to itself", DUP2, 1, 1);
    show!("dup2 a closed file to itself", DUP2, 99, 99);
    show!("dup2 out of range", DUP2, 1, 1 << 30);
    show!("dup3 to itself", DUP3, 1, 1, 0);
    show!("dup3 with bad flags", DUP3, 1, 50, 1);
    show!("dup2", DUP2, 1, 50);
    show!("write to the copy", WRITE, 50, text_at, 5);
    show!("close-on-exec", FCNTL, 50, 1, 0);
    show!("set close-on-exec", FCNTL, 50, 2, 1);
    show!("close-on-exec again", FCNTL, 50, 1, 0);
    show!("copy from 60", FCNTL, 50, 0, 60);
    show!("copy from below zero", FCNTL, 50, 0, usize::MAX);
    show!("unknown fcntl", FCNTL, 50, 9999, 0);
    show!("close the copy", CLOSE, 50);
    show!("close it again", CLOSE, 50);
    show!("window size", IOCTL, 1, 0x5413, buf_at);
    show!("window size of a closed file", IOCTL, 99, 0x5413, buf_at);
    show!("fstat to a bad address", FSTAT, 1, bad);
    show!("fstat a closed file", FSTAT, 99, buf_at);

    show!("clock 99", CLOCK_GETTIME, 99, buf_at);
    show!("clock to a bad address", CLOCK_GETTIME, 0, bad);
    buf[..2].copy_from_slice(&[0, 1_000_000_000]);
    show!("sleep a bad time", NANOSLEEP, buf_at, 0);
    show!("sleep a null time", NANOSLEEP, 0, 0);
    buf[..3].copy_from_slice(&[0, 1000, 7]);
    show!("futex with another value", FUTEX, buf_at + 16, 128, 8, 0);
    show!("futex that times out", FUTEX, buf_at + 16, 128, 7, buf_at);
    show!("futex at an odd address", FUTEX, buf_at + 17, 128, 7, buf_at);
    show!("futex without bits", FUTEX, buf_at + 16, 137, 7, buf_at, 0, 0);
    show!("wake nobody", FUTEX, buf_at + 16, 129, 1);

    show!("set the name", PRCTL, 15, c"a name that is too long".as_ptr() as usize);
    show!("get the name", PRCTL, 16, buf_at);
    println!("{:x?}", &buf[..2]);
    show!("name at a bad address", PRCTL, 15, bad);
    show!("become root", SETUID, 0);
    let user = call(GETUID, [0; 6]) as u32;
    let mut users = [user + 1; 3];
    let [real, now, saved] = [0, 1, 2].map(|i| &raw mut users[i] as usize);
    show!("all users", GETRESUID, real, now, saved);
    println!("the same: {}", users == [user; 3]);
    show!("all groups", GETRESGID, real, now, saved);
    println!("the same: {}", users == [call(GETGID, [0; 6]) as u32; 3]);
    show!("users at a bad address", GETRESUID, real, bad, saved);

    show!("small CPU set", SETAFFINITY_GET, 0, 4, buf_at);
    show!("odd CPU set", SETAFFINITY_GET, 0, 9, buf_at);
    show!("unknown resource", PRLIMIT, 0, 16, 0, buf_at);
    show!("the limits of nobody", PRLIMIT, 0x3FFF_FFFF, 7, 0, buf_at);
    buf[..2].copy_from_slice(&[2, 1]);
    show!("soft above hard", PRLIMIT, 0, 7, buf_at, 0);
    buf[..2].copy_from_slice(&[0, 0]);
    show!("no core files", PRLIMIT, 0, 4, buf_at, 0);
    show!("read the limit", PRLIMIT, 0, 4, 0, buf_at);
    println!("limit {:?}", &buf[..2]);
    show!("bad random flags", GETRANDOM, buf_at, 8, 8);
    show!("conflicting random flags", GETRANDOM, buf_at, 8, 6);
    show!("no random", GETRANDOM, 0, 0, 0);
    show!("unknown arch_prctl", ARCH_PRCTL, 1, 0);
    show!("FS in the kernel", ARCH_PRCTL, 0x1002, 1 << 63);

    // Descriptor, events, result: input is at its end, output has room, 99 is closed, -1 skipped.
    let entry = |fd: u32, events: u32| u64::from(fd) | u64::from(events) << 32;
    buf[..4].copy_from_slice(&[entry(1, 4), entry(99, 1), entry(u32::MAX, 1), entry(1, 0)]);
    show!("poll", POLL, buf_at, 4, usize::MAX);
    println!("{:x?}", &buf[..4]);
    show!("poll too many", POLL, buf_at, 1 << 30, 0);
    show!("poll nothing", POLL, 0, 0, 1);
}
