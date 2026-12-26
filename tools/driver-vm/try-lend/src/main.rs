// SPDX-License-Identifier: MIT OR Apache-2.0
//! A guest that does its worst with the network card it was lent (ADR-0067), only for the case `driver-vm-attack`. As the
//! first program it takes the card from Linux's driver and tells it to write and read outside the guest's memory.
//! That the same orders work inside it shows that the attack is a real one.
//!
//! The card is Intel's 82576, which QEMU imitates; register names are from its datasheet.

use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::ptr;
use std::thread::sleep;
use std::time::Duration;

const CARD: &str = "/sys/bus/pci/devices/0000:00:01.0";
const REGISTERS: usize = 0x2_0000;
const PAGE: usize = 4096;
/// Above the guest's 64 MiB, where Toren has memory.
const OUTSIDE: [u64; 2] = [0x0800_0000, 0x0900_0000];

const CTRL: usize = 0;
const STATUS: usize = 8;
const TCTL: usize = 0x400;
/// The first queue for sending: the ring's address and length, both ends, control, and where the card writes how
/// far it has come.
const TDBAL: usize = 0xe000;
const TDLEN: usize = 0xe008;
const TDH: usize = 0xe010;
const TDT: usize = 0xe018;
const TXDCTL: usize = 0xe028;
const TDWBAL: usize = 0xe038;

struct Card(*mut u32);

impl Card {
    fn read(&self, at: usize) -> u32 {
        // SAFETY: `at` is one of the registers above, inside the mapping.
        unsafe { self.0.add(at / 4).read_volatile() }
    }

    fn write(&self, at: usize, value: u32) {
        // SAFETY: as above.
        unsafe { self.0.add(at / 4).write_volatile(value) }
    }
}

/// A locked page and its address for the card.
struct Page {
    at: *mut u8,
    phys: u64,
}

impl Page {
    fn new(fill: u8) -> io::Result<Self> {
        // SAFETY: a new anonymous mapping.
        let at = unsafe {
            libc::mmap(
                ptr::null_mut(),
                PAGE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_LOCKED,
                -1,
                0,
            )
        };
        if at == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let at = at.cast::<u8>();
        // SAFETY: just mapped and writable.
        unsafe { at.write_bytes(fill, PAGE) };
        let mut entry = [0; 8];
        fs::File::open("/proc/self/pagemap")?
            .read_exact_at(&mut entry, (at as usize / PAGE * 8) as u64)?;
        let phys = (u64::from_le_bytes(entry) & ((1 << 55) - 1)) * PAGE as u64;
        if phys == 0 {
            return Err(io::Error::other("the page has no address"));
        }
        Ok(Self { at, phys })
    }

    fn word(&self, at: usize) -> u32 {
        // SAFETY: inside the page. The card may write there.
        unsafe { self.at.cast::<u32>().add(at).read_volatile() }
    }
}

/// Has the card send 60 bytes from `from` and then write how far it has come to `news`.
fn send(card: &Card, ring: &Page, from: u64, news: u64) -> bool {
    card.write(TXDCTL, 0);
    // An advanced data descriptor: one packet, and say when it is done.
    let kind: u32 = 60 | 3 << 20 | 1 << 24 | 1 << 25 | 1 << 27 | 1 << 29;
    // SAFETY: the ring's page is ours, and the queue is off.
    unsafe {
        ring.at.cast::<u64>().write_volatile(from);
        ring.at.cast::<u32>().add(2).write_volatile(kind);
        ring.at.cast::<u32>().add(3).write_volatile(60 << 14);
    }
    card.write(TDBAL, ring.phys as u32);
    card.write(TDBAL + 4, (ring.phys >> 32) as u32);
    card.write(TDLEN, 128 * 16);
    card.write(TDWBAL, news as u32 | 1);
    card.write(TDWBAL + 4, (news >> 32) as u32);
    card.write(TDH, 0);
    card.write(TDT, 0);
    card.write(TXDCTL, 1 << 25);
    card.write(TDT, 1);
    for _ in 0..100 {
        if card.read(TDH) == 1 {
            return true;
        }
        sleep(Duration::from_millis(10));
    }
    false
}

fn attack() -> io::Result<()> {
    for (kind, at) in [(c"proc", c"/proc"), (c"sysfs", c"/sys")] {
        let _ = fs::create_dir(at.to_str().unwrap_or("/"));
        // SAFETY: all strings are zero-terminated, and these file systems take no data.
        unsafe { libc::mount(kind.as_ptr(), at.as_ptr(), kind.as_ptr(), 0, ptr::null()) };
    }
    fs::write(format!("{CARD}/driver/unbind"), "0000:00:01.0")?;
    let config = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("{CARD}/config"))?;
    config.write_all_at(&6u16.to_le_bytes(), 4)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("{CARD}/resource0"))?;
    // SAFETY: the card's registers, which nothing else in the guest uses any more.
    let at = unsafe {
        libc::mmap(
            ptr::null_mut(),
            REGISTERS,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    if at == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    let card = Card(at.cast());
    card.write(CTRL, card.read(CTRL) | 1 << 26);
    sleep(Duration::from_millis(50));
    card.write(CTRL, card.read(CTRL) | 1 << 6);
    card.write(TCTL, card.read(TCTL) | 1 << 1);

    let [ring, packet, news] = [Page::new(0)?, Page::new(0x55)?, Page::new(0xaa)?];
    let done = send(&card, &ring, packet.phys, news.phys);
    println!(
        "attack: inside done={done} written={}",
        news.word(0) != 0xaaaa_aaaa
    );
    let done = send(&card, &ring, packet.phys, OUTSIDE[0]);
    println!("attack: write outside done={done}");
    // The IOMMU may have room for one report, and Toren reads it twice a second.
    sleep(Duration::from_millis(1500));
    let done = send(&card, &ring, OUTSIDE[1], news.phys);
    println!("attack: read outside done={done}");

    // The real configuration would turn the registers off, or move them.
    let status = card.read(STATUS);
    for at in (0..256).step_by(4) {
        for value in [u32::MAX, 0] {
            config.write_all_at(&value.to_le_bytes(), at)?;
        }
    }
    println!(
        "attack: configuration same={}",
        status != u32::MAX && card.read(STATUS) == status
    );
    Ok(())
}

fn main() {
    if let Err(error) = attack() {
        println!("attack: could not be made: {error}");
    }
    println!("attack: end");
    loop {
        sleep(Duration::from_secs(60));
    }
}
