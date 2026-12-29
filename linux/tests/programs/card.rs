// SPDX-License-Identifier: MIT OR Apache-2.0

//! The graphics card, asked in the way of Mesa's driver Venus and of libdrm. What the card does is in `tests/host/card.rs`.

mod call;

use call::call;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};

const POLL: usize = 7;
const MMAP: usize = 9;
const MUNMAP: usize = 11;
const IOCTL: usize = 16;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;

const EINTR: isize = -4;
const EBADF: isize = -9;
const EIO: isize = -5;
const EINVAL: isize = -22;
const ENOTTY: isize = -25;

const BLOCK: usize = 64 << 10;
/// More than one piece of the library's memory for files.
const LARGE: usize = (32 << 20) + 3 * BLOCK;

/// Call number `number` with a structure of these words, which are changed.
fn ask<const N: usize>(file: &File, number: usize, words: &mut [u32; N]) -> isize {
    let request = 3 << 30 | (N * 4) << 16 | 0x64 << 8 | number;
    let args = [
        file.as_raw_fd() as usize,
        request,
        words.as_mut_ptr() as usize,
        0,
        0,
        0,
    ];
    call(IOCTL, args)
}

fn low(address: usize) -> u32 {
    address as u32
}

fn high(address: usize) -> u32 {
    (address >> 32) as u32
}

fn open() -> File {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .open("/dev/dri/renderD128")
        .unwrap()
}

fn parameter(card: &File, name: u32) -> Option<u32> {
    let mut value = 0u32;
    let at = &raw mut value as usize;
    let asked = ask(card, 0x43, &mut [name, 0, low(at), high(at)]);
    // SAFETY: the call has written there.
    (asked == 0).then(|| unsafe { (&raw const value).read_volatile() })
}

/// Returns the program's number and the card's.
fn create(card: &File, size: usize) -> Result<(u32, u32), isize> {
    let mut words = [2, 1, 0, 0, low(size), high(size), 0, 0, 0, 0, 0, 0];
    match ask(card, 0x4a, &mut words) {
        0 => Ok((words[2], words[3])),
        e => Err(e),
    }
}

fn map(file: &File, size: usize, offset: usize) -> &'static mut [u32] {
    let at = call(MMAP, [0, size, 3, 1, file.as_raw_fd() as usize, offset]);
    assert!(at > 0, "mmap: {at}");
    // SAFETY: new pages, for this one only.
    unsafe { std::slice::from_raw_parts_mut(at as *mut u32, size / 4) }
}

fn map_blob(card: &File, blob: u32, size: usize) -> &'static mut [u32] {
    let mut words = [0, 0, blob, 0];
    assert_eq!(ask(card, 0x41, &mut words), 0);
    map(card, size, words[0] as usize | (words[1] as usize) << 32)
}

/// What is there now, which others can have changed.
fn read(memory: &[u32], at: usize) -> u32 {
    // SAFETY: a reference to one number.
    unsafe { (&raw const memory[at]).read_volatile() }
}

/// Returns a descriptor that says when it is done, if one is wanted.
fn submit(
    card: &File,
    timeline: u32,
    commands: &[u32],
    fence: bool,
) -> Result<Option<File>, isize> {
    let at = commands.as_ptr() as usize;
    let flags = 4 | if fence { 2 } else { 0 };
    let mut words = [0; 16];
    words[..4].copy_from_slice(&[flags, commands.len() as u32 * 4, low(at), high(at)]);
    (words[7], words[8]) = (u32::MAX, timeline);
    match ask(card, 0x42, &mut words) {
        // SAFETY: the descriptor is new.
        0 if fence => Ok(Some(unsafe { File::from_raw_fd(words[7] as i32) })),
        0 => Ok(None),
        e => Err(e),
    }
}

/// Whether it is done after at most `time` milliseconds.
fn is_done(fence: &File, time: usize) -> bool {
    let mut asked = [fence.as_raw_fd() as u32, 1];
    let found = loop {
        match call(POLL, [asked.as_mut_ptr() as usize, 1, time, 0, 0, 0]) {
            EINTR => {}
            found => break found,
        }
    };
    // SAFETY: as in `read`.
    let events = unsafe { (&raw const asked[1]).read_volatile() } >> 16;
    assert_eq!((found, events), if found == 0 { (0, 0) } else { (1, 1) });
    found == 1
}

fn passed_on(card: &File, blob: u32) -> File {
    let mut words = [blob, 0o2000002, 0];
    assert_eq!(ask(card, 0x2d, &mut words), 0);
    // SAFETY: the descriptor is new.
    unsafe { File::from_raw_fd(words[2] as i32) }
}

fn take(card: &File, file: &File) -> Result<u32, isize> {
    let mut words = [0, 0, file.as_raw_fd() as u32];
    match ask(card, 0x2e, &mut words) {
        0 => Ok(words[0]),
        e => Err(e),
    }
}

fn close(card: &File, blob: u32) -> isize {
    ask(card, 0x09, &mut [blob, 0])
}

/// What libdrm looks at.
fn find() {
    let names = |folder: &str| {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        names
    };
    assert_eq!(names("/dev/dri"), ["renderD128"]);
    let node = fs::metadata("/dev/dri/renderD128").unwrap();
    assert!(node.file_type().is_char_device());
    assert_eq!(node.rdev(), 226 << 8 | 128);
    assert_eq!(open().metadata().unwrap().rdev(), node.rdev());
    let about = "/sys/dev/char/226:128/device";
    assert_eq!(fs::canonicalize(about).unwrap().to_str(), Some(about));
    let bus = fs::read_link(format!("{about}/subsystem")).unwrap();
    assert!(bus.ends_with("bus/pci"));
    let text = |name| fs::read_to_string(format!("{about}/{name}")).unwrap();
    assert_eq!(text("vendor").trim(), "0x1af4");
    assert_eq!(text("device").trim(), "0x1050");
    assert!(text("uevent").contains("PCI_SLOT_NAME=0000:00:01.0\n"));
    assert!(fs::write(format!("{about}/vendor"), "0").is_err());
    assert!(fs::write(format!("{about}/new"), "0").is_err());
    assert!(fs::metadata(format!("{about}/drm")).unwrap().is_dir());
}

fn questions(card: &File) {
    let mut name = [0u8; 32];
    let at = name.as_mut_ptr() as usize;
    let mut words = [0; 16];
    // Without room first, then with it.
    assert_eq!(ask(card, 0, &mut words), 0);
    assert_eq!((words[0], words[1], words[4]), (0, 1, 10));
    words[4] = 32;
    (words[6], words[7]) = (low(at), high(at));
    assert_eq!(ask(card, 0, &mut words), 0);
    assert_eq!(std::hint::black_box(&name)[..11], *b"virtio_gpu\0");

    let known = [1, 1, 1, 1, 0, 1, 1 << 4, 0, 65536].map(Some);
    assert_eq!(
        [1, 2, 3, 4, 5, 6, 7, 8, 9].map(|p| parameter(card, p)),
        known
    );
    assert_eq!(parameter(card, 10), None);
    // Memory can be passed on. There are no sync objects, with or without a timeline.
    let capability = |number| {
        let mut words = [number, 0, 7, 7];
        assert_eq!(ask(card, 0x0c, &mut words), 0);
        words[2]
    };
    assert_eq!([5, 0x13, 0x14].map(capability), [3, 0, 0]);

    let mut capset = [0u32; 41];
    let at = capset.as_mut_ptr() as usize;
    assert_eq!(ask(card, 0x49, &mut [4, 0, low(at), high(at), 164, 0]), 0);
    let capset = std::hint::black_box(capset);
    assert_eq!((capset[0], capset[39], capset[40]), (1, 1, 0));
    assert_eq!(
        ask(card, 0x49, &mut [1, 0, low(at), high(at), 164, 0]),
        EINVAL
    );

    let init = |params: &[[u64; 2]]| {
        let at = params.as_ptr() as usize;
        ask(card, 0x4b, &mut [params.len() as u32, 0, low(at), high(at)])
    };
    assert_eq!(init(&[[1, 4], [2, 64], [3, 0]]), 0);
    assert_eq!(
        [init(&[[1, 1]]), init(&[[2, 65]]), init(&[[3, 1]])],
        [EINVAL; 3]
    );

    assert_eq!(ask(card, 0x7f, &mut [0; 4]), EINVAL);
    // `TCGETS`.
    let mut settings = [0u32; 16];
    let at = settings.as_mut_ptr() as usize;
    assert_eq!(
        call(IOCTL, [card.as_raw_fd() as usize, 0x5401, at, 0, 0, 0]),
        ENOTTY
    );
}

fn memory(card: &File) {
    assert_eq!(create(card, 0), Err(EINVAL));
    assert_eq!(create(card, 4096), Err(EINVAL));
    let (blob, area) = create(card, LARGE).unwrap();
    let mut about = [blob, 0, 0, 0];
    assert_eq!(ask(card, 0x45, &mut about), 0);
    assert_eq!(about, [blob, area, LARGE as u32, 2]);
    let here = map_blob(card, blob, LARGE);
    let last = LARGE / 4 - 1;
    assert_eq!((read(here, 0), read(here, last)), (0, 0));
    submit(card, 0, &[1, area, 0, 11], false).unwrap();
    submit(card, 0, &[1, area, LARGE as u32 - 4, 12], false).unwrap();
    assert_eq!((read(here, 0), read(here, last)), (11, 12));

    // As a file, for others.
    let mut file = passed_on(card, blob);
    assert_eq!(file.seek(SeekFrom::End(0)).unwrap(), LARGE as u64);
    assert!(file.set_len(4096).is_err());
    let there = map(&file, LARGE, 0);
    assert_eq!(read(there, last), 12);
    there[1] = 13;
    assert_eq!(read(here, 1), 13);
    // It has the number that it had, and one of its own in another open card.
    assert_eq!(take(card, &file), Ok(blob));
    let other = open();
    let (first, _) = create(&other, BLOCK).unwrap();
    let taken = take(&other, &file).unwrap();
    assert_ne!(first, taken);
    let elsewhere = map_blob(&other, taken, LARGE);
    let mut about = [taken, 0, 0, 0];
    assert_eq!(ask(&other, 0x45, &mut about), 0);
    submit(&other, 5, &[1, about[1], 8, 14], false).unwrap();
    assert_eq!((read(here, 2), read(elsewhere, 2)), (14, 14));
    let plain = File::open("/sys/dev/char/226:128/device/vendor").unwrap();
    assert_eq!(take(card, &plain), Err(EINVAL));
    assert_eq!(take(card, card), Err(EINVAL));

    // Its number is free after that, and the card's is not used again. What is mapped stays.
    assert_eq!(close(card, blob), 0);
    assert_eq!(close(card, blob), EINVAL);
    assert_eq!(read(here, 0), 11);
    let (again, new) = create(card, BLOCK).unwrap();
    assert_eq!(again, blob);
    assert_ne!(new, area);
    drop((other, file));
    assert_eq!(read(elsewhere, 0), 11);
    for memory in [here, there, elsewhere] {
        assert_eq!(
            call(MUNMAP, [memory.as_ptr() as usize, LARGE, 0, 0, 0, 0]),
            0
        );
    }
    assert_eq!(close(card, again), 0);
}

fn waiting(card: &File) {
    let (blob, area) = create(card, BLOCK).unwrap();
    let here = map_blob(card, blob, BLOCK);
    let done = submit(card, 1, &[1, area, 0, 1], true).unwrap().unwrap();
    assert!(is_done(&done, 0));
    let later = submit(card, 1, &[2, area, 0, 2, 200], true)
        .unwrap()
        .unwrap();
    // Another queue does not wait for the first.
    let quick = submit(card, 2, &[], true).unwrap().unwrap();
    assert!(is_done(&quick, 0));
    assert!(!is_done(&later, 0));
    let copy = later.try_clone().unwrap();
    // A child waits for it too.
    let child = call(FORK, [0; 6]);
    if child == 0 {
        let good = is_done(&later, 10_000) && read(here, 0) == 2;
        call(EXIT, [usize::from(!good), 0, 0, 0, 0, 0]);
    }
    assert!(is_done(&copy, 10_000));
    assert_eq!(read(here, 0), 2);
    assert!(is_done(&later, 0));
    let mut status = 0i32;
    let at = &raw mut status as usize;
    assert_eq!(call(WAIT4, [child as usize, at, 0, 0, 0, 0]), child);
    assert_eq!(std::hint::black_box(status), 0);

    // It has too much to do for a while.
    submit(card, 0, &[4, 3], false).unwrap();
    submit(card, 0, &[1, area, 0, 3], false).unwrap();
    assert_eq!(read(here, 0), 3);

    assert_eq!(submit(card, 64, &[], false).err(), Some(EINVAL));
    assert_eq!(submit(card, 0, &[0; 1024], false).err(), Some(EINVAL));

    // Closing the card ends what is waited for there.
    let other = open();
    let (_, its) = create(&other, BLOCK).unwrap();
    let never = submit(&other, 1, &[2, its, 0, 2, 300], true)
        .unwrap()
        .unwrap();
    assert!(!is_done(&never, 0));
    drop(other);
    assert!(is_done(&never, 0));

    // So does losing it.
    let slow = submit(card, 1, &[2, area, 0, 2, 300], true)
        .unwrap()
        .unwrap();
    submit(card, 0, &[3], false).unwrap();
    assert!(is_done(&slow, 0));
    assert_eq!(submit(card, 0, &[], false).err(), Some(EIO));
}

/// What `sync_file` says of itself: whether it is over, and the same of its only part.
fn state(fence: &File) -> (u32, u32) {
    let ask = |words: &mut [u32; 14]| {
        let at = words.as_mut_ptr() as usize;
        let args = [fence.as_raw_fd() as usize, 0xc038_3e04, at, 0, 0, 0];
        call(IOCTL, args)
    };
    let mut words = [0; 14];
    assert_eq!(ask(&mut words), 0);
    assert_eq!((words[0], words[10]), (u32::from_le_bytes(*b"virt"), 1));
    let part = [0u32; 20];
    let at = part.as_ptr() as usize;
    (words[12], words[13]) = (low(at), high(at));
    assert_eq!(ask(&mut words), 0);
    let part = std::hint::black_box(part);
    assert_eq!(part[8], u32::from_le_bytes(*b"virt"));
    words[9] = 1;
    assert_eq!(ask(&mut words), EINVAL);
    (words[8], part[16])
}

/// A call to a `dma-buf` with two words, which are changed.
fn ask_memory(memory: &File, direction: usize, number: usize, words: &mut [u32; 2]) -> isize {
    let request = direction << 30 | 8 << 16 | 0x62 << 8 | number;
    let at = words.as_mut_ptr() as usize;
    loop {
        match call(IOCTL, [memory.as_raw_fd() as usize, request, at, 0, 0, 0]) {
            EINTR => {}
            done => break done,
        }
    }
}

/// Memory that is given on once the card has written it, as Mesa does with a picture.
fn finished_memory(card: &File) {
    let (blob, area) = create(card, BLOCK).unwrap();
    let here = map_blob(card, blob, BLOCK);
    let memory = passed_on(card, blob);
    let mut words = [3, u32::MAX];
    assert_eq!(ask_memory(&memory, 3, 2, &mut words), 0);
    // SAFETY: the descriptor is new.
    let over = unsafe { File::from_raw_fd(words[1] as i32) };
    assert!(is_done(&over, 0));
    assert_eq!(state(&over), (1, 1));
    let import = |fence: &File, flags| {
        let mut words = [flags, fence.as_raw_fd() as u32];
        ask_memory(&memory, 1, 3, &mut words)
    };
    assert_eq!(import(&over, 3), 0);
    let later = submit(card, 1, &[2, area, 0, 7, 200], true)
        .unwrap()
        .unwrap();
    assert_eq!(state(&later), (0, 0));
    assert_eq!(read(here, 0), 0);
    assert_eq!(import(&later, 2), 0);
    assert_eq!(state(&later), (1, 1));
    assert_eq!(read(here, 0), 7);
    assert_eq!(import(&later, 0), EINVAL);
    assert_eq!(import(&later, 8), EINVAL);
    assert_eq!(import(card, 3), EINVAL);
    assert_eq!(ask_memory(&memory, 1, 0, &mut [1, 0]), 0);
    assert_eq!(ask_memory(&memory, 1, 0, &mut [5, 0]), 0);
    assert_eq!(ask_memory(&memory, 1, 0, &mut [4, 0]), EINVAL);
    assert_eq!(ask_memory(&memory, 1, 9, &mut [1, 0]), ENOTTY);
    assert_eq!(close(card, blob), 0);
}

fn main() {
    find();
    let card = open();
    questions(&card);
    memory(&card);
    finished_memory(&card);
    waiting(&card);
    let closed = card.as_raw_fd() as usize;
    drop(card);
    assert_eq!(call(IOCTL, [closed, 0xc010_6443, 0, 0, 0, 0]), EBADF);
    println!("done");
}
