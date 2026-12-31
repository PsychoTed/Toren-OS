// SPDX-License-Identifier: MIT OR Apache-2.0

//! Makes pseudoterminals and uses both sides: keys, lines, echoes, signals, sizes, sessions and hangups.

#[macro_use]
mod call;

use call::call;
use std::ffi::CString;
use std::sync::atomic::{AtomicU32, Ordering};

const O_RDWR: usize = 2;
const O_NOCTTY: usize = 0o400;
const O_NONBLOCK: usize = 0o4000;
const TCGETS: usize = 0x5401;
const TCSETS: usize = 0x5402;
const TCSETSF: usize = 0x5404;
const TCXONC: usize = 0x540A;
const TCFLSH: usize = 0x540B;
const TIOCSCTTY: usize = 0x540E;
const TIOCGPGRP: usize = 0x540F;
const TIOCSPGRP: usize = 0x5410;
const TIOCGWINSZ: usize = 0x5413;
const TIOCSWINSZ: usize = 0x5414;
const FIONREAD: usize = 0x541B;
const TIOCNOTTY: usize = 0x5422;
const TIOCGSID: usize = 0x5429;
const TIOCGPTN: usize = 0x8004_5430;
const TIOCSPTLCK: usize = 0x4004_5431;
const TIOCGPTPEER: usize = 0x5441;

const WINCH: usize = 28;
const HUP: usize = 1;
const INT: usize = 2;

static SEEN: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];

unsafe extern "C" {
    fn signal(number: i32, handler: usize) -> usize;
}

extern "C" fn note(number: i32) {
    SEEN[number as usize].fetch_add(1, Ordering::SeqCst);
}

fn seen(number: usize) -> u32 {
    SEEN[number].swap(0, Ordering::SeqCst)
}

fn ioctl(fd: usize, request: usize, arg: usize) -> isize {
    call(16, [fd, request, arg, 0, 0, 0])
}

fn open(path: &str, flags: usize) -> isize {
    let path = CString::new(path).unwrap();
    call(2, [path.as_ptr() as usize, flags, 0, 0, 0, 0])
}

fn close(fd: usize) {
    assert_eq!(call(3, [fd, 0, 0, 0, 0, 0]), 0);
}

fn write(fd: usize, data: &[u8]) -> isize {
    call(1, [fd, data.as_ptr() as usize, data.len(), 0, 0, 0])
}

fn read_up_to(fd: usize, len: usize) -> Result<String, isize> {
    let mut buf = vec![0_u8; len];
    let n = call(0, [fd, buf.as_mut_ptr() as usize, len, 0, 0, 0]);
    let n = usize::try_from(n).map_err(|_| n)?;
    Ok(buf[..n].escape_ascii().to_string())
}

fn read(fd: usize) -> Result<String, isize> {
    read_up_to(fd, 8192)
}

/// What there is to read, without waiting. Linux carries it over in the background.
fn poll(fd: usize, wait: usize) -> u32 {
    let mut entry = [fd as u32, 5];
    let n = call(7, [entry.as_mut_ptr() as usize, 1, wait, 0, 0, 0]);
    assert!(n >= 0);
    entry[1] >> 16
}

fn settle() {
    std::thread::sleep(std::time::Duration::from_millis(20));
}

/// A pair: the screen, the program's side and its number.
fn pair() -> (usize, usize, u32) {
    let screen = open("/dev/ptmx", O_RDWR | O_NOCTTY | O_NONBLOCK) as usize;
    let mut number = 0_u32;
    assert_eq!(ioctl(screen, TIOCGPTN, &raw mut number as usize), 0);
    let unlocked = 0_u32;
    assert_eq!(ioctl(screen, TIOCSPTLCK, &raw const unlocked as usize), 0);
    let program = open(
        &format!("/dev/pts/{number}"),
        O_RDWR | O_NOCTTY | O_NONBLOCK,
    );
    (screen, program as usize, number)
}

struct Settings([u8; 36]);

impl Settings {
    fn of(fd: usize) -> Settings {
        let mut settings = [0; 36];
        assert_eq!(ioctl(fd, TCGETS, settings.as_mut_ptr() as usize), 0);
        Settings(settings)
    }

    /// `at`: 0 input, 1 output, 3 local.
    fn with(mut self, at: usize, on: u32, off: u32) -> Settings {
        let field = &mut self.0[at * 4..][..4];
        let flags = u32::from_le_bytes(field.try_into().unwrap());
        field.copy_from_slice(&(flags & !off | on).to_le_bytes());
        self
    }

    fn key(mut self, key: usize, byte: u8) -> Settings {
        self.0[17 + key] = byte;
        self
    }

    fn set(&self, fd: usize) {
        assert_eq!(ioctl(fd, TCSETS, self.0.as_ptr() as usize), 0);
    }
}

// Local flags.
const ISIG: u32 = 1;
const ICANON: u32 = 2;
const ECHO: u32 = 8;
const ECHOE: u32 = 0x10;
const ECHOKE: u32 = 0x800;
const ECHONL: u32 = 0x40;
const NOFLSH: u32 = 0x80;
const RAW: u32 = ISIG | ICANON | ECHO;

fn type_and_show(what: &str, screen: usize, program: usize, keys: &[u8]) {
    let written = write(screen, keys);
    settle();
    let echo = read(screen);
    println!("{what}: {written} echo {echo:?} read {:?}", read(program));
}

fn names() {
    let screen = open("/dev/ptmx", O_RDWR | O_NOCTTY) as usize;
    let mut number = u32::MAX;
    println!(
        "number: {}",
        ioctl(screen, TIOCGPTN, &raw mut number as usize)
    );
    let path = format!("/dev/pts/{number}");
    println!("locked: {}", open(&path, O_RDWR | O_NOCTTY));
    println!("locked: {}", ioctl(screen, TIOCGPTPEER, O_RDWR | O_NOCTTY));
    let unlocked = 0_u32;
    assert_eq!(ioctl(screen, TIOCSPTLCK, &raw const unlocked as usize), 0);
    let peer = ioctl(screen, TIOCGPTPEER, O_RDWR | O_NOCTTY);
    println!("peer: {}", peer > 0);
    let link = std::fs::read_link(format!("/proc/self/fd/{peer}"));
    println!("name: {}", link.unwrap().to_str() == Some(&path));
    let mut stats = [[0_u64; 18]; 2];
    let c_path = CString::new(path.clone()).unwrap();
    show!("fstat", 5, peer as usize, stats[0].as_mut_ptr() as usize);
    show!(
        "stat",
        4,
        c_path.as_ptr() as usize,
        stats[1].as_mut_ptr() as usize
    );
    let [open, named] = stats;
    println!("same: {} {}", open[1] == named[1], open[5] == named[5]);
    println!(
        "device: {} mode {:o}",
        open[5] == 0x8800 + u64::from(number),
        open[3] as u32 & 0o170000
    );
    show!("position", 8, peer as usize, 0, 0);
    close(peer as usize);
    println!("without a program: {:?}", read(screen));
    close(screen);
    println!("gone: {}", self::open(&path, O_RDWR));
    println!("no such: {}", self::open("/dev/pts/99999", O_RDWR));
}

fn lines() {
    let (screen, program, _) = pair();
    println!("empty: {:?} {:?}", read(screen), read(program));
    println!("poll: {:x} {:x}", poll(screen, 0), poll(program, 0));
    let show = |what: &str, keys: &[u8]| type_and_show(what, screen, program, keys);
    show("half", b"ab");
    show("line", b"c\r");
    show("two lines", b"one\ntwo\n");
    println!("second: {:?}", read(program));
    show("erase", b"abc\x7f\x7fd\r");
    show("erase nothing", b"\x7f\r");
    show("control", b"a\x01\x7fb\r");
    show("tab", b"ab\tc\x7f\x7fd\r");
    show("word", b"one two-three  \x17\x17x\r");
    show("line away", b"hello\x15x\r");
    show("literal", b"a\x16\x03\x16\x7f\x16\n\r");
    show("again", b"abc\x12d\r");
    show("end after text", b"abc\x04");
    show("end", b"\x04");
    show("strange", b"\x1b[A\x07\r");
    show("utf-8", "å\x7f\r".as_bytes());
    Settings::of(program).with(0, 0x4000, 0).set(program);
    show("utf-8 known", "aå\x7f\r".as_bytes());
    Settings::of(program).with(3, 0, ECHOE).set(program);
    show("no way back", b"ab\x7f\x7f\x7fc\r");
    Settings::of(program).with(3, ECHOE, ECHOKE).set(program);
    show("line away, old way", b"ab\x15c\r");
    Settings::of(program).with(3, ECHONL, ECHO).set(program);
    show("hidden", b"secret\r");
    Settings::of(program)
        .with(3, ECHO, 0)
        .with(0, 0x40, 0x100)
        .set(program);
    show("enter and line feed changed", b"a\n\x04");
    Settings::of(program).with(0, 0x80, 0x40).set(program);
    show("no enter", b"a\rb\n");

    // A small buffer gets a line in parts.
    write(screen, b"abcdef\n");
    settle();
    let mut bytes = 0_u32;
    show!("waiting", 16, program, FIONREAD, &raw mut bytes as usize);
    println!(
        "bytes {bytes}: {:?} {:?} {:?}",
        read_up_to(program, 3),
        read_up_to(program, 4),
        read(program)
    );
    read(screen).unwrap();

    // Too much for one line.
    Settings::of(program)
        .with(3, 0, ECHO)
        .with(0, 0, 0x2000)
        .set(program);
    println!("long: {}", write(screen, &[b'x'; 3000]));
    settle();
    println!("longer: {}", write(screen, &[b'x'; 3000]));
    settle();
    println!("end: {}", write(screen, b"\n"));
    settle();
    println!(
        "got {:?}",
        read(program).map(|line| (4095..=4097).contains(&line.len()))
    );
    close(program);
    println!("closed: {:?} {:x}", read(screen), poll(screen, 0));
    close(screen);
}

fn keys() {
    let (screen, program, _) = pair();
    write(screen, b"ab");
    settle();
    read(screen).unwrap();
    let old = Settings::of(program);
    Settings::of(program)
        .with(3, 0, RAW)
        .with(0, 0, 0x500)
        .set(program);
    println!("half a line: {:?}", read(program));
    let show = |what: &str, keys: &[u8]| type_and_show(what, screen, program, keys);
    show("raw", b"\x03\r\n\x7f\x04\x13");
    Settings::of(program).with(3, ECHO, 0).set(program);
    show("raw with echo", b"a\r\n\t\x01");
    Settings::of(program)
        .with(3, 0, ECHO)
        .key(6, 3)
        .set(program);
    write(screen, b"ab");
    settle();
    println!("two of three: {:x}", poll(program, 0));
    write(screen, b"c");
    settle();
    println!("three: {:x} {:?}", poll(program, 0), read(program));
    write(screen, b"abc");
    settle();
    println!("less wanted: {:?}", read_up_to(program, 2));
    Settings::of(program).key(6, 0).key(5, 1).set(program);
    println!("one left: {:?}", read(program));
    // Without O_NONBLOCK.
    assert_eq!(call(72, [program, 4, O_RDWR, 0, 0, 0]), 0);
    println!("a tenth of a second: {:?}", read(program));
    Settings::of(program).key(6, 1).key(5, 0).set(program);
    let typist = std::thread::spawn(move || {
        settle();
        write(screen, b"late")
    });
    println!("waited: {:?} {}", read(program), typist.join().unwrap());
    write(screen, b"dropped");
    settle();
    assert_eq!(ioctl(program, TCSETSF, old.0.as_ptr() as usize), 0);
    write(screen, b"kept\r");
    println!("after a flush: {:?}", read(program));
    read(screen).unwrap();
    write(screen, b"dropped");
    settle();
    println!(
        "flush: {} {}",
        ioctl(program, TCFLSH, 0),
        ioctl(program, TCFLSH, 7)
    );
    write(screen, b"kept\r");
    println!("after it: {:?}", read(program));
    close(screen);
    println!(
        "no screen: {:?} {} {:x}",
        read(program),
        write(program, b"x"),
        poll(program, 0)
    );
    println!("{}", ioctl(program, TCGETS, old.0.as_ptr() as usize));
    close(program);
}

fn output() {
    let (screen, program, _) = pair();
    let show = |what: &str, data: &[u8]| {
        let written = write(program, data);
        settle();
        println!("{what}: {written} {:?}", read(screen));
    };
    show("output", b"a\n\tb\r\n");
    Settings::of(program).with(1, 0x1800, 0).set(program);
    show("tabs", b"a\tb\n\t12345678\tc\n");
    Settings::of(program).with(1, 0x18, 0x1804).set(program);
    show("carriage returns", b"\ra\rb\n\r");
    Settings::of(program).with(1, 0, 1).set(program);
    show("raw", b"\r\n\t");
    write(screen, b"\x13");
    settle();
    println!(
        "stopped: {:x} {}",
        poll(program, 0),
        write(program, b"later")
    );
    write(screen, b"\x11");
    settle();
    show("going", b"now");
    println!(
        "stop: {} {}",
        ioctl(program, TCXONC, 0),
        write(program, b"later")
    );
    println!(
        "go: {} {}",
        ioctl(program, TCXONC, 1),
        ioctl(program, TCXONC, 9)
    );
    show("going", b"now");
    let mut total = 0;
    // Linux moves what was written to the screen's side a little later, which makes room again. So it is full when it stays full.
    loop {
        let before = total;
        while let n @ 1.. = write(program, &[b'x'; 1000]) {
            total += n;
        }
        if total == before {
            break;
        }
        settle();
    }
    println!("full: {} {:x}", total >= 4096, poll(program, 0));
    let mut got = 0;
    while got < total {
        settle();
        got += read(screen).unwrap().len() as isize;
    }
    println!("all of it: {} {:x}", got == total, poll(program, 0));
    close(program);
    close(screen);
}

fn size(fd: usize) -> [u16; 4] {
    let mut size = [0; 4];
    assert_eq!(ioctl(fd, TIOCGWINSZ, size.as_mut_ptr() as usize), 0);
    size
}

fn size_answer(fd: usize) -> isize {
    let mut size = [0_u16; 4];
    ioctl(fd, TIOCGWINSZ, size.as_mut_ptr() as usize)
}

fn sessions() {
    for number in [WINCH, INT, HUP] {
        unsafe { signal(number as i32, note as extern "C" fn(i32) as usize) };
    }
    let (screen, program, number) = pair();
    println!("own terminal: {}", ioctl(program, TIOCSCTTY, 0));
    let pid = std::process::id();
    println!("session: {}", call(112, [0; 6]) == pid as isize);
    println!("leader: {}", call(124, [0; 6]) == pid as isize);
    println!("again: {}", call(112, [0; 6]));
    println!("no terminal: {}", open("/dev/tty", O_RDWR));
    let mut group = 0_u32;
    show!("no group", 16, program, TIOCGPGRP, &raw mut group as usize);
    // Opening it is enough.
    let mine = open(&format!("/dev/pts/{number}"), O_RDWR) as usize;
    show!("group", 16, program, TIOCGPGRP, &raw mut group as usize);
    println!("mine: {}", group == pid);
    show!(
        "group from the screen",
        16,
        screen,
        TIOCGPGRP,
        &raw mut group as usize
    );
    show!("session", 16, mine, TIOCGSID, &raw mut group as usize);
    println!("mine: {} {}", group == pid, ioctl(mine, TIOCSCTTY, 0));
    let tty = open("/dev/tty", O_RDWR | O_NONBLOCK);
    println!("terminal: {}", tty > 0);
    println!("through it: {}", write(tty as usize, b"hi"));
    settle();
    println!("shown: {:?}", read(screen));
    let (other_screen, other, _) = pair();
    println!("another: {}", ioctl(other, TIOCSCTTY, 0));
    show!("its group", 16, other, TIOCGPGRP, &raw mut group as usize);
    close(other);
    close(other_screen);

    println!("size: {:?}", size(program));
    let new = [24_u16, 80, 0, 0];
    show!("set", 16, screen, TIOCSWINSZ, new.as_ptr() as usize);
    show!("set again", 16, program, TIOCSWINSZ, new.as_ptr() as usize);
    println!("size: {:?} signals {}", size(program), seen(WINCH));

    write(screen, b"half\x03");
    settle();
    println!(
        "interrupt: {} {:?} {:?}",
        seen(INT),
        read(screen),
        read(program)
    );
    Settings::of(program).with(3, NOFLSH, 0).set(program);
    write(screen, b"half\x03 line\r");
    settle();
    println!(
        "interrupt: {} {:?} {:?}",
        seen(INT),
        read(screen),
        read(program)
    );

    let nobody = 4_000_000_u32;
    show!("nobody", 16, program, TIOCSPGRP, &raw const nobody as usize);
    let (mut out, mut ready) = ([0_u32; 2], [0_u8]);
    assert_eq!(call(22, [out.as_mut_ptr() as usize, 0, 0, 0, 0, 0]), 0);
    let child = call(57, [0; 6]);
    if child == 0 {
        // A group of its own, in front. Only the parent has the screen.
        close(screen);
        unsafe { signal(22, 1) };
        println!("group: {}", call(109, [0; 6]));
        println!("again a session: {}", call(112, [0; 6]));
        let own = std::process::id();
        show!(
            "front",
            16,
            tty as usize,
            TIOCSPGRP,
            &raw const own as usize
        );
        write(out[1] as usize, b"x");
        while SEEN[INT].load(Ordering::SeqCst) == 0 {
            settle();
        }
        println!("child: {} {}", seen(INT), seen(WINCH));
        write(out[1] as usize, b"x");
        while size_answer(mine) == 0 {
            settle();
        }
        println!("child: hung up {} {}", write(tty as usize, b"x"), seen(HUP));
        std::process::exit(3);
    }
    call(
        0,
        [out[0] as usize, ready.as_mut_ptr() as usize, 1, 0, 0, 0],
    );
    write(screen, b"\x03");
    call(
        0,
        [out[0] as usize, ready.as_mut_ptr() as usize, 1, 0, 0, 0],
    );
    println!("parent: {}", seen(INT));
    close(screen);
    let mut status = 0_u32;
    let ended = call(61, [child as usize, &raw mut status as usize, 0, 0, 0, 0]);
    println!("ended: {} {status:x} hangups {}", ended == child, seen(HUP));
    close(tty as usize);
    println!("no terminal: {}", open("/dev/tty", O_RDWR));
    show!("gone", 16, mine, TIOCNOTTY, 0);

    leaders_end([out[0] as usize, out[1] as usize]);
}

/// The end of the first program of a session is a hangup for the group in front, also when the screen
/// is gone already.
fn leaders_end([read_end, write_end]: [usize; 2]) {
    let mut ready = [0_u8];
    let mut wait = || call(0, [read_end, ready.as_mut_ptr() as usize, 1, 0, 0, 0]);
    let tell = || write(write_end, b"x");
    for screen_first in [false, true] {
        let (screen, program, number) = pair();
        let leader = call(57, [0; 6]);
        if leader == 0 {
            assert!(call(112, [0; 6]) > 0);
            assert!(open(&format!("/dev/pts/{number}"), O_RDWR) > 0);
            let child = call(57, [0; 6]);
            if child == 0 {
                close(screen);
                tell();
                while SEEN[HUP].load(Ordering::SeqCst) == 0 {
                    settle();
                }
                println!("orphan: hung up, terminal {}", open("/dev/tty", O_RDWR));
                tell();
                std::process::exit(0);
            }
            wait();
            if screen_first {
                close(screen);
                while seen(HUP) == 0 {
                    settle();
                }
            }
            println!("leader ends");
            std::process::exit(0);
        }
        if screen_first {
            close(screen);
        }
        call(61, [leader as usize, 0, 0, 0, 0, 0]);
        wait();
        if !screen_first {
            close(screen);
        }
        close(program);
    }
}

fn main() {
    // Not the first of its group, so that it can begin a session.
    if std::env::args().nth(1).is_none() {
        let me = std::env::args().next().unwrap();
        let status = std::process::Command::new(me)
            .arg("child")
            .status()
            .unwrap();
        println!("{status}");
        return;
    }
    names();
    lines();
    keys();
    output();
    sessions();
}
