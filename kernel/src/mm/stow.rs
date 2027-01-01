// SPDX-License-Identifier: MIT OR Apache-2.0
//! Stowed pages (ADR-0039, section 6): what ordinary programs have in memory and do not use, compressed in memory, and from there encrypted
//! on the disk.
//!
//! **What it is for.** With a disk to swap to, programs can be promised more memory than there is (`frame::Promise`). When few
//! pages are free, a thread of the kernel looks through the programs' own pages for some that have not been used for a while
//! (`AddressSpace::stow_some`), and puts them here. A page that is used again comes back, and the program notices only the time.
//! Without a disk nothing is stowed: every page that somebody was promised has its place in memory then, so there is nothing to
//! gain.
//!
//! **Where they are.** A page is compressed (LZ4) into a part of a *group*, which is one page of memory with up to 15 parts of the same
//! size. One that cannot be made half as large is a group by itself. When the groups take too much memory, or programs need it,
//! the oldest go to the disk, each encrypted as a whole with ChaCha20-Poly1305. The key is made when the disk is attached, and
//! is nowhere but here: after a restart nobody can read the disk, and who serves it sees nothing and can change nothing without
//! being found out. Each write has a nonce of its own, a counter, which is kept here. So an older page with a good tag is refused too.
//!
//! **Who does what.** The disk is written and read by a program, `swap-service`, with one thread for each (`next_write`,
//! `next_read`). Everything that it and the disk's driver need is in memory that is never stowed, so they never wait for
//! what only they can bring.
//!
//! **Locks.** A space's tables, then `STORE`, then `mm::frame`. Nobody waits with one of them held: who needs free pages asks [`room`]
//! first, and who finds a page on the disk lets go of everything, waits ([`wait_for`]) and looks again.

use super::frame::{self, Account, PhysicalBlock};
use super::{PAGE_SIZE, phys_to_virt};
use crate::process::Process;
use crate::sched::{self, Waiters};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use chacha20poly1305::aead::inout::InOutBuf;
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use lz4_flex::block::{CompressTable, compress_into_with_table, decompress_into, get_maximum_output_size};

// The kernel saves no SIMD registers (see entropy.rs).
#[cfg(not(poly1305_backend = "soft"))]
compile_error!("build the kernel with --cfg poly1305_backend=\"soft\" (kernel/.cargo/config.toml)");

const BYTES: usize = PAGE_SIZE as usize;
/// How many parts a group can have, by class. The last class is for one page as it is.
const PARTS: [u16; 9] = [15, 12, 10, 8, 6, 5, 4, 3, 2];
const WHOLE: u8 = PARTS.len() as u8;
/// A part begins with the length of what is in it.
const LENGTH: usize = 2;
/// The most groups that go to the disk in one request: what the service has room for (448 KiB).
pub const MOST_WRITTEN: usize = 112;
/// The most groups that come back in one request.
pub const MOST_READ: usize = 16;
/// So many programs, or places in them, can come back in order at the same time.
const STREAMS: usize = 4;
/// A number is the group's times this, and the part's.
const NUMBERS: u64 = 16;
const NONE: u32 = u32::MAX;

fn part_size(class: u8) -> usize {
    PARTS.get(class as usize).map_or(BYTES, |parts| (BYTES / *parts as usize) & !7)
}

/// The smallest class whose parts have room for `len` compressed bytes.
fn class_for(len: usize) -> Option<u8> {
    (0..WHOLE).find(|class| part_size(*class) >= len + LENGTH)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// Nobody uses this record.
    Unused,
    /// In memory at `place`, and in the list of ages.
    Here,
    /// Like `Here`, and being written to the disk. Not in the list.
    Leaving,
    /// On the disk in the page `place`.
    Away,
    /// Like `Away`, and somebody waits for it: in the list of those to read.
    Wanted,
    /// Being read.
    Coming,
    /// The disk did not give it back.
    Lost,
}

#[derive(Clone, Copy)]
struct Group {
    place: u64,
    nonce: u64,
    tag: [u8; 16],
    /// Its neighbours in the list that it is in: by age, to read or unused. On the disk `newer` is the group that was written after it, if that
    /// one has not been used for anything else since.
    newer: u32,
    older: u32,
    /// Its neighbours among the groups of its class that are here and have a free part.
    next_open: u32,
    before_open: u32,
    /// Which parts hold something.
    used: u16,
    class: u8,
    state: State,
}

impl Group {
    const UNUSED: Group = Group {
        place: 0,
        nonce: 0,
        tag: [0; 16],
        newer: NONE,
        older: NONE,
        next_open: NONE,
        before_open: NONE,
        used: 0,
        class: 0,
        state: State::Unused,
    };
}

const PER_CHUNK: usize = BYTES / size_of::<Group>();
type Chunk = [Group; PER_CHUNK];
const _: () = assert!(size_of::<Chunk>() <= BYTES && size_of::<Group>() == 56);

/// A list through the groups' `newer` and `older`.
struct Ages {
    newest: u32,
    oldest: u32,
}

struct Store {
    /// The records, a page at a time, as they are needed. They stay.
    chunks: Vec<&'static mut Chunk>,
    unused: u32,
    ages: Ages,
    wanted: Ages,
    /// The first group with a free part, for each class.
    open: [u32; PARTS.len()],
    /// A bit for each page of the disk: whether a group has it.
    disk: Vec<u64>,
    slots: usize,
    /// Where to look for room first.
    disk_next: usize,
    /// The groups that are being written, in this order from the disk's page `.0` on.
    leaving: (u64, Vec<u32>),
    /// The groups that are being read, which follow each other on the disk, and how many they are.
    coming: ([u32; MOST_READ], usize),
    /// Groups that are wanted next if what was read lately goes on, and how many were read together last.
    streams: [(u32, usize); STREAMS],
    next_stream: usize,
    /// The last group that was written.
    last_written: u32,
    cipher: Option<ChaCha20Poly1305>,
    nonce: u64,
    /// Stowed pages, and groups on the disk.
    pages: u64,
    away: u64,
    /// Those who wait for a group from the disk.
    waiters: Waiters,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    chunks: Vec::new(),
    unused: NONE,
    ages: Ages { newest: NONE, oldest: NONE },
    wanted: Ages { newest: NONE, oldest: NONE },
    open: [NONE; PARTS.len()],
    disk: Vec::new(),
    slots: 0,
    disk_next: 0,
    leaving: (0, Vec::new()),
    coming: ([NONE; MOST_READ], 0),
    streams: [(NONE, 0); STREAMS],
    next_stream: 0,
    last_written: NONE,
    cipher: None,
    nonce: 0,
    pages: 0,
    away: 0,
    waiters: Waiters::new(),
});

/// The disk works. Once it has failed, nothing more goes there.
static WORKS: AtomicBool = AtomicBool::new(false);
/// The threads that look for pages to stow, write to the disk and read from it. 0: there is none.
static STOWER: AtomicU64 = AtomicU64::new(0);
static WRITER: AtomicU64 = AtomicU64::new(0);
static READER: AtomicU64 = AtomicU64::new(0);
/// Counts pages that were stowed, written or read: as long as it changes, those who wait can hope.
static MOVED: AtomicU64 = AtomicU64::new(0);
/// Free pages that somebody waits for.
static WANTED: AtomicU64 = AtomicU64::new(0);
/// Those who wait for free pages.
static FOR_ROOM: Mutex<Waiters> = Mutex::new(Waiters::new());
/// The program that serves the disk.
static SERVICE: Mutex<Weak<Process>> = Mutex::new(Weak::new());
/// Where the thread that writes encrypts a page.
static OUT: Mutex<Option<Vec<u8>>> = Mutex::new(None);
/// Bytes written to the disk and read from it.
static WRITTEN: AtomicU64 = AtomicU64::new(0);
static READ: AtomicU64 = AtomicU64::new(0);

/// A stowed page is on the disk. [`wait_for`] it, without any lock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NotHere(u32);

/// What became of a page (`put`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Put {
    /// It held nothing but zeroes, and is not stored.
    Zeroes,
    /// It is stored under this number.
    Stored(u64),
    /// It is stored under this number, and the store keeps the page itself (`Promise::keep_in_pool`).
    Kept(u64),
    /// There is no room.
    Full,
}

/// What compressing needs, for one thread.
pub struct Scratch {
    table: CompressTable,
    /// `lz4_flex` wants room for the worst case before it begins.
    out: Box<[u8]>,
}

impl Scratch {
    pub fn new() -> Box<Scratch> {
        Box::new(Scratch { table: CompressTable::small(), out: alloc::vec![0; get_maximum_output_size(BYTES)].into() })
    }
}

/// # Safety
/// `phys` is a page that nobody writes to for as long as the answer is used.
unsafe fn page<'a>(phys: u64) -> &'a [u8; BYTES] {
    // SAFETY: as the caller says; the direct map has every page of memory.
    unsafe { &*phys_to_virt(phys).cast() }
}

/// # Safety
/// `phys` is a page that only the caller has for as long as the answer is used.
unsafe fn page_mut<'a>(phys: u64) -> &'a mut [u8; BYTES] {
    // SAFETY: as the caller says; the direct map has every page of memory.
    unsafe { &mut *phys_to_virt(phys).cast() }
}

impl Store {
    fn group(&mut self, index: u32) -> &mut Group {
        &mut self.chunks[index as usize / PER_CHUNK][index as usize % PER_CHUNK]
    }

    fn list(&mut self, wanted: bool) -> &mut Ages {
        if wanted { &mut self.wanted } else { &mut self.ages }
    }

    /// Put a group at the new end of a list.
    fn add(&mut self, wanted: bool, index: u32) {
        let before = core::mem::replace(&mut self.list(wanted).newest, index);
        let group = self.group(index);
        (group.newer, group.older) = (NONE, before);
        if before == NONE {
            self.list(wanted).oldest = index;
        } else {
            self.group(before).newer = index;
        }
    }

    fn remove(&mut self, wanted: bool, index: u32) {
        let Group { newer, older, .. } = *self.group(index);
        if newer == NONE {
            self.list(wanted).newest = older;
        } else {
            self.group(newer).older = older;
        }
        if older == NONE {
            self.list(wanted).oldest = newer;
        } else {
            self.group(older).newer = newer;
        }
    }

    fn open(&mut self, index: u32) {
        let class = self.group(index).class as usize;
        let next = core::mem::replace(&mut self.open[class], index);
        let group = self.group(index);
        (group.next_open, group.before_open) = (next, NONE);
        if next != NONE {
            self.group(next).before_open = index;
        }
    }

    fn close(&mut self, index: u32) {
        let Group { next_open, before_open, class, .. } = *self.group(index);
        if before_open == NONE {
            self.open[class as usize] = next_open;
        } else {
            self.group(before_open).next_open = next_open;
        }
        if next_open != NONE {
            self.group(next_open).before_open = before_open;
        }
    }

    fn is_full(group: &Group) -> bool {
        group.class == WHOLE || group.used.count_ones() == u32::from(PARTS[group.class as usize])
    }

    /// A record that nobody uses.
    fn unused(&mut self) -> Option<u32> {
        if self.unused == NONE {
            self.chunks.try_reserve(1).ok()?;
            let first = u32::try_from(self.chunks.len() * PER_CHUNK).ok().filter(|first| *first < NONE - PER_CHUNK as u32)?;
            let phys = frame::alloc_for_records()?;
            // SAFETY: the page is this store's own for ever, and nothing in it is read before the records are written.
            let chunk = unsafe { &mut *phys_to_virt(phys).cast::<Chunk>() };
            for (i, group) in chunk.iter_mut().enumerate() {
                let older = if i + 1 < PER_CHUNK { first + i as u32 + 1 } else { NONE };
                // SAFETY: a place for one record in the page.
                unsafe { core::ptr::write(group, Group { older, ..Group::UNUSED }) };
            }
            self.chunks.push(chunk);
            self.unused = first;
        }
        let index = self.unused;
        self.unused = self.group(index).older;
        Some(index)
    }

    /// The group at `index` holds nothing any more, and is in no list.
    fn end(&mut self, index: u32) {
        let older = core::mem::replace(&mut self.unused, index);
        *self.group(index) = Group { older, ..Group::UNUSED };
    }

    /// A new group that is here, in the page `place`.
    fn begin(&mut self, class: u8, place: u64, used: u16) -> Option<u32> {
        let index = self.unused()?;
        *self.group(index) = Group { place, class, used, state: State::Here, ..Group::UNUSED };
        self.add(false, index);
        Some(index)
    }

    /// Store the compressed `data` in a part of its own.
    fn store(&mut self, class: u8, data: &[u8]) -> Option<u64> {
        let index = match self.open[class as usize] {
            NONE => {
                let place = frame::alloc_for_pool()?;
                let Some(index) = self.begin(class, place, 0) else {
                    // SAFETY: nobody else has the new page.
                    unsafe { frame::free_from_pool(place) };
                    return None;
                };
                self.open(index);
                index
            }
            index => index,
        };
        let group = self.group(index);
        let part = group.used.trailing_ones() as usize;
        group.used |= 1 << part;
        let (place, full) = (group.place, Store::is_full(group));
        if full {
            self.close(index);
        }
        let at = part * part_size(class);
        // SAFETY: the page is the group's, and only who holds the lock uses it.
        let to = &mut unsafe { page_mut(place) }[at..at + LENGTH + data.len()];
        to[..LENGTH].copy_from_slice(&(data.len() as u16).to_le_bytes());
        to[LENGTH..].copy_from_slice(data);
        self.pages += 1;
        Some(u64::from(index) * NUMBERS + part as u64)
    }

    /// The part is empty. Whoever empties the last one frees the group, unless it is under way: then `next_write` or `next_read` does.
    fn empty(&mut self, index: u32, part: u32) {
        self.pages -= 1;
        let group = self.group(index);
        let was_full = Store::is_full(group);
        assert!(group.used & 1 << part != 0, "stow: an empty part");
        group.used &= !(1 << part);
        let Group { used, state, place, class, .. } = *group;
        match state {
            State::Here if used == 0 => {
                self.remove(false, index);
                if class != WHOLE && !was_full {
                    self.close(index);
                }
                self.end(index);
                // SAFETY: the group had the page, and is gone.
                unsafe { frame::free_from_pool(place) };
            }
            State::Here if was_full => self.open(index),
            State::Away | State::Wanted if used == 0 => {
                if state == State::Wanted {
                    self.remove(true, index);
                }
                self.leave_disk(place);
                self.end(index);
            }
            State::Lost if used == 0 => self.end(index),
            _ => {}
        }
    }

    fn leave_disk(&mut self, place: u64) {
        self.disk[place as usize / 64] &= !(1 << (place % 64));
        self.away -= 1;
    }

    /// Up to `most` free pages in a row on the disk: the first, and how many.
    fn disk_room(&mut self, most: usize) -> Option<(u64, usize)> {
        let pages = self.slots;
        let taken = |at: usize| self.disk[at / 64] & 1 << (at % 64) != 0;
        let mut at = self.disk_next;
        // Once around, and the word that it began in once more.
        for _ in 0..=self.disk.len() + 1 {
            if at >= pages {
                at = 0;
            }
            let free = !self.disk[at / 64] >> (at % 64);
            if free == 0 {
                at = (at / 64 + 1) * 64;
                continue;
            }
            // What is beyond the end is never free.
            at += free.trailing_zeros() as usize;
            let run = (at..pages.min(at + most)).take_while(|at| !taken(*at)).count();
            return Some((at as u64, run));
        }
        None
    }

    /// About `wanted` of the oldest groups begin to leave for pages in a row on the disk.
    fn leave(&mut self, wanted: u64) -> Option<Work> {
        // A few more than that, since a request costs about the same.
        let most = (wanted.max(16) as usize).min(MOST_WRITTEN);
        let (first, room) = self.disk_room(most)?;
        let mut pages = 0;
        while pages < room && self.ages.oldest != NONE {
            let index = self.ages.oldest;
            self.remove(false, index);
            if !Store::is_full(self.group(index)) {
                self.close(index);
            }
            self.nonce += 1;
            let nonce = self.nonce;
            let group = self.group(index);
            (group.state, group.nonce) = (State::Leaving, nonce);
            let slot = first as usize + pages;
            self.disk[slot / 64] |= 1 << (slot % 64);
            self.away += 1;
            self.leaving.1.push(index);
            pages += 1;
        }
        self.leaving.0 = first;
        self.disk_next = first as usize + pages;
        (pages > 0).then_some(Work { first, pages: pages as u64 })
    }

    /// The group at `index`, if it is on the disk at `place`.
    fn is_away(&mut self, index: u32, place: u64) -> Option<&mut Group> {
        (index != NONE).then(|| self.group(index)).filter(|group| group.state == State::Away && group.place == place)
    }

    /// Somebody waits for the group at `index`, which is on the disk. When groups are wanted in the order in which they were written, as when a
    /// program is used again after a while, those that follow are read with it: each time twice as many, up to `MOST_READ`.
    fn want(&mut self, index: u32) {
        let goes_on = self.streams.iter().position(|(next, _)| *next == index);
        let stream = goes_on.unwrap_or_else(|| {
            self.next_stream = (self.next_stream + 1) % STREAMS;
            self.next_stream
        });
        let most = if goes_on.is_some() { (self.streams[stream].1 * 2).min(MOST_READ) } else { 1 };
        let (mut at, mut count) = (index, 0);
        let next = loop {
            let Group { newer, place, .. } = *self.group(at);
            self.group(at).state = State::Wanted;
            self.add(true, at);
            count += 1;
            if self.is_away(newer, place + 1).is_none() {
                break NONE;
            }
            if count == most {
                break newer;
            }
            at = newer;
        };
        self.streams[stream] = (next, most);
    }

    /// The groups that were being written are on the disk now, or stay here if that did not work.
    fn written(&mut self, works: bool) {
        let works = works && WORKS.load(Ordering::Acquire);
        let (first, mut groups) = core::mem::take(&mut self.leaving);
        for (slot, index) in (first..).zip(groups.drain(..)) {
            let Group { place, used, class, .. } = *self.group(index);
            if works && used != 0 {
                // SAFETY: the group had the page, and its contents are on the disk.
                unsafe { frame::free_from_pool(place) };
                let group = self.group(index);
                (group.state, group.place, group.newer) = (State::Away, slot, NONE);
                if let Some(before) = self.is_away(self.last_written, slot.wrapping_sub(1)) {
                    before.newer = index;
                }
                self.last_written = index;
                continue;
            }
            self.leave_disk(slot);
            if used == 0 {
                self.end(index);
                // SAFETY: nobody has anything there any more.
                unsafe { frame::free_from_pool(place) };
                continue;
            }
            self.group(index).state = State::Here;
            self.add(false, index);
            if class != WHOLE && !Store::is_full(self.group(index)) {
                self.open(index);
            }
        }
        // Its memory is for the next time.
        self.leaving = (0, groups);
    }
}

fn nonce_bytes(nonce: u64) -> [u8; 12] {
    let mut bytes = [0; 12];
    bytes[..8].copy_from_slice(&nonce.to_le_bytes());
    bytes
}

/// Store the page at `phys`, which nobody can use meanwhile.
pub fn put(phys: u64, scratch: &mut Scratch) -> Put {
    // SAFETY: as the caller says.
    let from = unsafe { page(phys) };
    // SAFETY: the same bytes, as whole words: a page is aligned for any type.
    let (_, words, _) = unsafe { from.align_to::<u64>() };
    if words.iter().all(|word| *word == 0) {
        return Put::Zeroes;
    }
    let len = compress_into_with_table(from, &mut scratch.out, &mut scratch.table).ok();
    let mut store = STORE.lock();
    if let Some((len, class)) = len.and_then(|len| Some((len, class_for(len)?))) {
        if let Some(number) = store.store(class, &scratch.out[..len]) {
            return Put::Stored(number);
        }
        // There is not even a page for the pool. As it is it can go to the disk without one.
    }
    // Only worth it if it goes to the disk.
    if !WORKS.load(Ordering::Acquire) {
        return Put::Full;
    }
    let Some(index) = store.begin(WHOLE, phys, 1) else { return Put::Full };
    store.pages += 1;
    Put::Kept(u64::from(index) * NUMBERS)
}

fn split(number: u64) -> (u32, u32) {
    ((number / NUMBERS) as u32, (number % NUMBERS) as u32)
}

/// Whether the page with this number is in memory. If so, it stays for as long as the caller holds the lock of the space that it is from.
///
/// It may leave for the disk meanwhile, and `take_out` still finds it in memory: a group that is written stays until `written`, and that
/// needs the lock that `take_out` takes. So the caller calls it at once, and it says what happened.
pub fn is_here(number: u64) -> Result<(), NotHere> {
    let (index, _) = split(number);
    match STORE.lock().group(index).state {
        State::Here | State::Leaving => Ok(()),
        _ => Err(NotHere(index)),
    }
}

/// Put the page with this number in the new page at `phys`, which only the caller has, and forget it here. An error, and nothing
/// changed, if it is on the disk.
pub fn take_out(number: u64, phys: u64) -> Result<(), NotHere> {
    let (index, part) = split(number);
    let mut store = STORE.lock();
    let Group { place, class, state, .. } = *store.group(index);
    if !matches!(state, State::Here | State::Leaving) {
        return Err(NotHere(index));
    }
    // SAFETY: the page is the group's, and it stays while the lock is held. Nobody writes to what is in use.
    let from = unsafe { page(place) };
    // SAFETY: as the caller says.
    let to = unsafe { page_mut(phys) };
    if class == WHOLE {
        to.copy_from_slice(from);
    } else {
        let at = part as usize * part_size(class);
        let len = usize::from(u16::from_le_bytes([from[at], from[at + 1]]));
        let done = decompress_into(&from[at + LENGTH..][..len], to);
        // Written here, and if it was away, with a good tag.
        assert!(done.is_ok_and(|len| len == BYTES), "stow: a page that cannot be unpacked");
    }
    store.empty(index, part);
    Ok(())
}

/// Whether the page with this number went with the disk.
pub fn is_lost(number: u64) -> bool {
    let (index, _) = split(number);
    !matches!(STORE.lock().group(index).state, State::Here | State::Leaving) && !WORKS.load(Ordering::Acquire)
}

/// Nobody needs the page with this number any more.
pub fn forget(number: u64) {
    let (index, part) = split(number);
    STORE.lock().empty(index, part);
}

/// Wait until a page that was on the disk is here. `false`: it is lost, and so is the program that needs it, or that is ending already. The
/// caller looks again after this, since the page can be away again already.
pub fn wait_for(NotHere(index): NotHere) -> bool {
    loop {
        {
            let mut store = STORE.lock();
            match store.group(index).state {
                // `failed` is on its way to it.
                State::Away | State::Wanted | State::Coming | State::Lost if !WORKS.load(Ordering::Acquire) => {
                    store.waiters.remove_current();
                    return false;
                }
                State::Away => {
                    store.want(index);
                    sched::wake(READER.load(Ordering::Acquire));
                }
                State::Wanted | State::Coming => {}
                // Here, or another thread of the program has used it or let go of it.
                _ => {
                    store.waiters.remove_current();
                    return true;
                }
            }
            if crate::process::ending() {
                store.waiters.remove_current();
                return false;
            }
            store.waiters.add_current();
        }
        sched::block(u64::MAX);
    }
}

/// Wait until somebody who wants `pages` pages that were promised can take them for `account`. At once without a disk to swap to. Not with
/// a lock held. `false`: the program is ending, or the disk has failed and there is no memory for what was promised.
///
/// The pages of a computer whose disk does not keep up can take long, but they come: everything that was promised has a place. If for a long
/// time nothing at all moves, something else is wrong, and then it is better that a program ends than that all of them stand still.
#[must_use]
pub fn room(account: Account, pages: u64) -> bool {
    /// How long somebody waits for others to end when the disk has failed.
    const WITHOUT_DISK_MS: u64 = 3_000;
    /// How long somebody waits while nothing moves. A disk that does not answer has failed before that.
    const STANDING_STILL_MS: u64 = 60_000;
    if !frame::swaps() {
        return true;
    }
    let wanted = frame::wanted_for(account, pages);
    if frame::free_now() >= wanted {
        if frame::free_now() < few() {
            sched::wake(STOWER.load(Ordering::Acquire));
        }
        return true;
    }
    /// Nobody gives up before this. One program at a time does, since its memory can be enough for the others.
    static NEXT_TO_GIVE_UP: AtomicU64 = AtomicU64::new(0);
    let mut until = sched::deadline_after_ms(WITHOUT_DISK_MS);
    let mut moved = MOVED.load(Ordering::Relaxed);
    let mut standing = sched::deadline_after_ms(STANDING_STILL_MS);
    WANTED.fetch_max(wanted, Ordering::AcqRel);
    while frame::free_now() < wanted {
        if crate::process::ending() {
            return false;
        }
        let now = MOVED.load(Ordering::Relaxed);
        if now != moved {
            (moved, standing) = (now, sched::deadline_after_ms(STANDING_STILL_MS));
        }
        let hopeless = if WORKS.load(Ordering::Acquire) { standing } else { until };
        if crate::time::ticks() >= hopeless {
            let next = NEXT_TO_GIVE_UP.load(Ordering::Acquire);
            let after = sched::deadline_after_ms(WITHOUT_DISK_MS);
            if crate::time::ticks() >= next && NEXT_TO_GIVE_UP.compare_exchange(next, after, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return false;
            }
            until = after.min(NEXT_TO_GIVE_UP.load(Ordering::Acquire));
            standing = until;
        }
        FOR_ROOM.lock().add_current();
        sched::wake(STOWER.load(Ordering::Acquire));
        // Now and then it looks itself, in case nobody thinks of it.
        sched::block(crate::arch::monotonic_ns().saturating_add(20_000_000));
        FOR_ROOM.lock().remove_current();
        WANTED.fetch_max(wanted, Ordering::AcqRel);
    }
    true
}

/// A page of `promise`, which this waits for if need be. Not with a lock held. `None`: none is left of the promise, or there will be none
/// ([`room`]).
pub fn take(promise: &mut frame::Promise) -> Option<PhysicalBlock> {
    loop {
        if let Some(page) = promise.take_if_plenty() {
            return Some(page);
        }
        if !frame::swaps() || promise.is_empty() || !room(promise.account(), 1) {
            return None;
        }
    }
}

/// Stow pages when fewer than this are free, until there are [`enough`].
fn few() -> u64 {
    frame::wanted_for(Account::Apps, 0) + super::reserve().kernel
}

fn enough() -> u64 {
    few() + few() / 2
}

/// The most memory that the groups should take. The oldest go to the disk then.
fn pool_should_be() -> u64 {
    frame::stats().0 / 5
}

/// So many groups should go to the disk now.
fn to_write() -> u64 {
    let pool = frame::pool();
    let over = pool.saturating_sub(pool_should_be());
    // Who waits needs the memory more than the disk needs to be spared.
    let missing = WANTED.load(Ordering::Acquire).max(few() / 2).saturating_sub(frame::free_now());
    over.max(missing.min(pool))
}

/// Where the thread that looks for pages to stow is: the process, and the address in it.
#[derive(Default)]
struct Hand {
    process: u64,
    /// Weak, so that a program's memory is free when it ends and not when the thread comes this way again.
    space: Option<Weak<super::addrspace::AddressSpace>>,
    virt: u64,
}

impl Hand {
    /// Stow what some of the next pages hold that are not in use, and say how many.
    ///
    /// It goes around through the memory of all ordinary programs. A page that it finds used stays, but it finds out the next time
    /// whether the page has been used since.
    fn stow_some(&mut self, scratch: &mut Scratch) -> u64 {
        const LOOKS: usize = 64;
        let mut stowed = 0;
        for _ in 0..LOOKS {
            let Some(space) = self.space.as_ref().and_then(Weak::upgrade) else {
                match sched::next_process(self.process) {
                    Some(p) => {
                        self.process = p.id;
                        self.virt = 0;
                        self.space = (p.account() == Account::Apps).then(|| Arc::downgrade(p.space()));
                        if self.space.is_none() {
                            continue;
                        }
                    }
                    // Around again.
                    None => self.process = 0,
                }
                continue;
            };
            let (n, next) = space.stow_from(self.virt, scratch);
            stowed += n;
            match next {
                Some(virt) => self.virt = virt,
                None => self.space = None,
            }
        }
        stowed
    }
}

/// The thread that looks for pages to stow.
fn stow() {
    /// So many times in a row whoever keeps files in memory is asked first.
    const ASKED: u32 = 20;
    let mut scratch = Scratch::new();
    let mut hand = Hand::default();
    let mut asked = 0;
    loop {
        if WORKS.load(Ordering::Acquire) && SERVICE.lock().upgrade().is_none_or(|p| p.status().is_some()) {
            failed();
        }
        if frame::owes() {
            end_one();
        }
        let wanted = WANTED.load(Ordering::Acquire);
        let free = frame::free_now();
        if free >= wanted {
            WANTED.store(0, Ordering::Release);
            FOR_ROOM.lock().wake_all();
        }
        let goal = if wanted > 0 { enough().max(wanted) } else if free < few() { enough() } else { 0 };
        if free >= goal {
            asked = 0;
            super::given_back::enough();
            sched::block(crate::arch::monotonic_ns().saturating_add(100_000_000));
            continue;
        }
        // What is kept of files is read again faster than a program's page.
        if asked < ASKED && free >= frame::wanted_for(Account::Apps, 0) / 2 && super::given_back::ask(goal) {
            asked += 1;
            sched::sleep_ms(10);
            continue;
        }
        let stowed = hand.stow_some(&mut scratch);
        MOVED.fetch_add(stowed, Ordering::Relaxed);
        if to_write() > 0 {
            sched::wake(WRITER.load(Ordering::Acquire));
        }
        if stowed == 0 {
            // All of it is in use, or the disk has to take something first.
            sched::sleep_ms(1);
        }
    }
}

/// The disk has failed, and there is not enough memory for all that was promised. Programs that have lost something would end anyway, but only when
/// they come to it, and that can be hours. So the one that has lost most ends now, and if none has lost anything, the largest.
fn end_one() {
    let (mut after, mut worst) = (0, None);
    while let Some(p) = sched::next_process(after) {
        after = p.id;
        if p.account() == Account::Apps && p.status().is_none() {
            let size = (p.space().lost(), p.space().pages());
            if worst.as_ref().is_none_or(|(most, _)| *most < size) {
                worst = Some((size, p));
            }
        }
    }
    let Some(((lost, _), p)) = worst else { return };
    crate::println!("swap: {} (process {}) ends: {lost} of its pages were on the disk that failed, and there is too little memory", p.name(), p.id);
    p.kill();
    let space = Arc::downgrade(p.space());
    drop(p);
    // Its memory comes back when its last thread is gone, and for a large one that takes a while. The next one ends only if nothing comes any more.
    let (mut free, mut without) = (frame::free_now(), 0);
    while frame::owes() && without < if space.strong_count() == 0 { 10 } else { 200 } {
        sched::sleep_ms(10);
        let now = frame::free_now();
        without = if now > free { 0 } else { without + 1 };
        free = now;
    }
}

/// Of a swap partition, at most this many times the memory is used.
pub const MOST_TIMES: u64 = 4;

/// The swap service has a disk with room for `pages` pages, and does what `next_write` and `next_read` say from now on. Once.
pub fn attach(pages: u64, service: &Arc<Process>) -> Result<(), ()> {
    let memory = frame::stats().0;
    // Each group has a number that fits in an entry of the page tables, and a place in the lists. The records stay in memory: with
    // `MOST_TIMES` they take at most 7 % of it, however large a partition somebody made.
    let pages = pages.min(u64::from(NONE / 4)).min(memory * MOST_TIMES);
    // There are at most as many groups as the disk and the memory have pages, and each has a record.
    let records = (pages + memory).div_ceil(PER_CHUNK as u64);
    let promised = pages.checked_sub(records).filter(|left| *left > 0).ok_or(())?;
    let mut out = Vec::new();
    out.try_reserve_exact(BYTES).map_err(|_| ())?;
    out.resize(BYTES, 0);
    let mut disk = Vec::new();
    let mut leaving = Vec::new();
    disk.try_reserve_exact(pages.div_ceil(64) as usize).map_err(|_| ())?;
    leaving.try_reserve_exact(MOST_WRITTEN).map_err(|_| ())?;
    disk.resize(pages.div_ceil(64) as usize, 0);
    // What is beyond the end is taken for ever.
    if let (Some(last), rest @ 1..) = (disk.last_mut(), pages % 64) {
        *last = u64::MAX << rest;
    }
    let mut key = crate::entropy::key().ok_or(())?;
    {
        let mut store = STORE.lock();
        if store.cipher.is_some() {
            return Err(());
        }
        store.cipher = Some(ChaCha20Poly1305::new((&key).into()));
        crate::entropy::wipe(&mut key);
        (store.disk, store.slots, store.leaving) = (disk, pages as usize, (0, leaving));
    }
    let id = sched::spawn("stow", stow).map_err(|_| ())?;
    STOWER.store(id, Ordering::Release);
    *OUT.lock() = Some(out);
    *SERVICE.lock() = Arc::downgrade(service);
    WORKS.store(true, Ordering::Release);
    frame::set_swap(promised);
    Ok(())
}

/// The disk does not work, or nobody serves it any longer. Nobody is promised more than there is from now on. What is there is lost.
pub fn failed() {
    let mut store = STORE.lock();
    // Under the lock, so that nobody gives the disk anything after this.
    if !WORKS.swap(false, Ordering::AcqRel) {
        return;
    }
    frame::set_swap(0);
    store.written(false);
    store.coming.1 = 0;
    let groups = (store.chunks.len() * PER_CHUNK) as u32;
    drop(store);
    // There can be millions, so a part at a time: interrupts are off while the lock is held. Nothing goes to the disk any more, and nobody waits
    // for what is there (`wait_for`).
    const PART: u32 = 4096;
    for first in (0..groups).step_by(PART as usize) {
        let mut store = STORE.lock();
        for index in first..groups.min(first + PART) {
            let Group { state, place, used, .. } = *store.group(index);
            if !matches!(state, State::Away | State::Wanted | State::Coming) {
                continue;
            }
            if state == State::Wanted {
                store.remove(true, index);
            }
            store.leave_disk(place);
            if used == 0 { store.end(index) } else { store.group(index).state = State::Lost }
        }
    }
    STORE.lock().waiters.wake_all();
    FOR_ROOM.lock().wake_all();
    sched::wake(STOWER.load(Ordering::Acquire));
    crate::println!("swap: WARNING the disk failed: programs whose memory was there end when they need it");
}

/// Pages on the disk for the service: the first, and how many.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Work {
    pub first: u64,
    pub pages: u64,
}

/// For the thread of the service that writes: what it was given last is on the disk. Waits until there is something to write, and
/// gives it to `copy`, one encrypted page after the other. `None` if the disk has failed or the program is ending.
pub fn next_write(copy: impl FnMut(usize, &[u8]) -> bool) -> Option<Work> {
    // One thread at a time: the second one finds nothing here.
    let mut out = OUT.lock().take()?;
    WRITER.store(sched::current_id(), Ordering::Release);
    let work = write(&mut out, copy);
    *OUT.lock() = Some(out);
    work
}

fn write(out: &mut [u8], mut copy: impl FnMut(usize, &[u8]) -> bool) -> Option<Work> {
    STORE.lock().written(true);
    FOR_ROOM.lock().wake_all();
    let work = loop {
        if crate::process::ending() {
            return None;
        }
        let wanted = to_write();
        {
            let mut store = STORE.lock();
            if !WORKS.load(Ordering::Acquire) {
                return None;
            }
            if wanted > 0 && let Some(work) = store.leave(wanted) {
                break work;
            }
        }
        sched::block(u64::MAX);
    };
    for i in 0..work.pages as usize {
        let (index, nonce) = {
            let mut store = STORE.lock();
            // None if the disk has failed meanwhile.
            let index = *store.leaving.1.get(i)?;
            let Group { place, nonce, .. } = *store.group(index);
            // SAFETY: the page is the group's until `written`. Nobody writes to it while it leaves.
            out.copy_from_slice(unsafe { page(place) });
            (index, nonce)
        };
        let tag = encrypt(out, nonce)?;
        STORE.lock().group(index).tag = tag;
        if !copy(i, out) {
            failed();
            return None;
        }
    }
    WRITTEN.fetch_add(work.pages * PAGE_SIZE, Ordering::Relaxed);
    MOVED.fetch_add(work.pages, Ordering::Relaxed);
    Some(work)
}

/// A copy of the cipher, so that no lock is held while it works.
fn cipher() -> Option<ChaCha20Poly1305> {
    STORE.lock().cipher.clone()
}

fn encrypt(data: &mut [u8], nonce: u64) -> Option<[u8; 16]> {
    cipher()?.encrypt_inout_detached(&nonce_bytes(nonce).into(), b"", InOutBuf::from(data)).ok().map(Into::into)
}

/// For the thread of the service that reads: `copy` gives the pages that it was asked for last, by their number. Waits until there is something to
/// read. `None` as for `next_write`.
pub fn next_read(mut copy: impl FnMut(usize, &mut [u8]) -> bool) -> Option<Work> {
    READER.store(sched::current_id(), Ordering::Release);
    let coming = STORE.lock().coming.1;
    for i in 0..coming {
        finish_read(i, |page| copy(i, page))?;
    }
    STORE.lock().coming.1 = 0;
    loop {
        if crate::process::ending() {
            return None;
        }
        {
            let mut store = STORE.lock();
            if !WORKS.load(Ordering::Acquire) {
                return None;
            }
            let mut work = Work { first: 0, pages: 0 };
            while (work.pages as usize) < MOST_READ && store.wanted.oldest != NONE {
                let index = store.wanted.oldest;
                let place = store.group(index).place;
                if work.pages == 0 {
                    work.first = place;
                } else if place != work.first + work.pages {
                    break;
                }
                store.remove(true, index);
                store.group(index).state = State::Coming;
                store.coming.0[work.pages as usize] = index;
                work.pages += 1;
            }
            if work.pages > 0 {
                store.coming.1 = work.pages as usize;
                return Some(work);
            }
        }
        sched::block(u64::MAX);
    }
}

/// The `i`th group of those that were being read is here.
fn finish_read(i: usize, copy: impl FnOnce(&mut [u8]) -> bool) -> Option<()> {
    let place = loop {
        // What is kept for promises is for this too: it is how one of them is kept.
        if let Some(place) = frame::alloc_for_pool() {
            break place;
        }
        if crate::process::ending() || !WORKS.load(Ordering::Acquire) {
            return None;
        }
        sched::wake(STOWER.load(Ordering::Acquire));
        sched::sleep_ms(1);
    };
    // SAFETY: nobody else has the new page.
    let to = unsafe { page_mut(place) };
    let index = STORE.lock().coming.0[i];
    let Group { nonce, tag, .. } = *STORE.lock().group(index);
    let good = copy(to)
        && cipher().is_some_and(|c| {
            c.decrypt_inout_detached(&nonce_bytes(nonce).into(), b"", InOutBuf::from(&mut to[..]), &tag.into()).is_ok()
        });
    if !good {
        // SAFETY: as above.
        unsafe { frame::free_from_pool(place) };
        failed();
        return None;
    }
    READ.fetch_add(PAGE_SIZE, Ordering::Relaxed);
    MOVED.fetch_add(1, Ordering::Relaxed);
    let mut store = STORE.lock();
    if store.coming.1 == 0 {
        // The disk has failed meanwhile, and nobody waits for it any more.
        drop(store);
        // SAFETY: as above.
        unsafe { frame::free_from_pool(place) };
        return None;
    }
    let Group { place: slot, used, class, .. } = *store.group(index);
    store.leave_disk(slot);
    if used == 0 {
        store.end(index);
        // SAFETY: as above.
        unsafe { frame::free_from_pool(place) };
    } else {
        let group = store.group(index);
        (group.state, group.place) = (State::Here, place);
        store.add(false, index);
        if class != WHOLE && !Store::is_full(store.group(index)) {
            store.open(index);
        }
    }
    store.waiters.wake_all();
    Some(())
}

/// What is stowed, for `mem`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Stats {
    /// Pages that the disk has room for. 0: there is none.
    pub disk: u64,
    /// Pages of programs that are stowed, in memory or on the disk.
    pub stowed: u64,
    /// Pages of memory that they take.
    pub in_memory: u64,
    /// Pages of the disk that they take.
    pub on_disk: u64,
    /// Bytes since the start.
    pub written: u64,
    pub read: u64,
}

/// Give back the records, for a self-test that looks for lost memory. Nothing is stowed.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn forget_records() {
    let mut store = STORE.lock();
    assert!(store.pages == 0 && store.cipher.is_none());
    store.unused = NONE;
    for chunk in core::mem::take(&mut store.chunks) {
        // SAFETY: it came from `alloc_for_records`, and no number leads to it any more.
        unsafe { frame::free_raw(core::ptr::from_mut(chunk) as u64 - super::hhdm_offset(), 0) };
    }
}

pub fn stats() -> Stats {
    let (stowed, on_disk) = {
        let store = STORE.lock();
        (store.pages, store.away)
    };
    Stats {
        disk: frame::swap(),
        stowed,
        in_memory: frame::pool(),
        on_disk,
        written: WRITTEN.load(Ordering::Relaxed),
        read: READ.load(Ordering::Relaxed),
    }
}
