// SPDX-License-Identifier: MIT OR Apache-2.0
//! The memory that clients share with the server: for `TREE_READ_SHARED` ([`Buffers`]) and for files that
//! programs map ([`part`]).
//!
//! The server makes the memory, and clients get a capability for it. So no client can take it away while
//! the server uses it, or make the server pay for more than this. A buffer's last client loses its
//! capability and mapping before the buffer is used again, and a part's clients when it is dropped.
//!
//! The pages for `TREE_PAGES` ([`kept`]) are memory for ordinary programs, beside this server's own, and each client that
//! maps them has them as its own. The server only answers for the objects that they come in, a few at a time ([`Buffers::lend`]).

use crate::protocol::{COUNTS, MAPPED_BYTES, SHARED_BYTES, SHARED_PAGES};
use crate::service::kept::Lent;
use crate::service::mapped::{PARTS, PARTS_FOR_COPIES, Pages};
use crate::service::told::Counts;
use crate::service::trees::MAX_TREES;
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering, fence};
use libtoren::{
    Error, Handle, MAX_CAPS, OwnedHandle, flags, mem_create, mem_create_for_apps, mem_lend,
    mem_map_object_part, mem_map_to_lend, mem_map_to_lend_until_told, mem_unmap, rights, window,
};

/// Above the window of `block.rs`.
const START: u64 = 0x3900_0000;
const PAGE: u64 = 4096;
const WORD: usize = 8;
/// So many clients can read at the same time. One more only makes the slowest start over.
const OBJECTS: usize = 8;
/// The parts of files that programs map, above the pages to lend.
const PARTS_START: u64 = KEPT_START + KEPT as u64 * PART_BYTES;
/// Each part may need a second one, for what the file held ([`crate::service::mapped`]).
const PLACES: usize = 2 * PARTS;
const _: () = assert!(PARTS_FOR_COPIES < PARTS);
/// One of Toren's own programs can map 4096 objects.
const _: () =
    assert!(PLACES + OBJECTS + MAX_TREES < 4096 && MAPPED_BYTES.is_multiple_of(PAGE as usize));

/// An object that is mapped here.
struct Memory {
    object: OwnedHandle,
    address: u64,
    pages: u64,
}

impl Memory {
    /// # Safety
    /// The range must be reserved for this object.
    unsafe fn new(address: u64, pages: u64) -> Result<Memory, Error> {
        // SAFETY: see the function's contract.
        unsafe { Memory::map(mem_create(pages)?, address, pages) }
    }

    /// # Safety
    /// The range must be reserved for this object, which has `pages` pages.
    unsafe fn map(object: OwnedHandle, address: u64, pages: u64) -> Result<Memory, Error> {
        // SAFETY: see the function's contract. Only `at` leads there.
        unsafe { libtoren::mem_map_object(object.handle(), address, true)? };
        Ok(Memory {
            object,
            address,
            pages,
        })
    }

    /// The address of the `len` bytes from `at`. Clients use them too, so all access is atomic.
    fn at(&self, at: usize, len: usize) -> *mut u8 {
        let end = at.checked_add(len);
        assert!(end.is_some_and(|end| end as u64 <= self.pages * PAGE));
        (self.address as *mut u8).wrapping_add(at)
    }

    fn byte(&self, at: usize) -> &AtomicU8 {
        // SAFETY: inside the mapping, which `self` keeps. Its root capability made it, so nobody can
        // revoke it.
        unsafe { AtomicU8::from_ptr(self.at(at, 1)) }
    }

    fn word(&self, at: usize) -> &AtomicU64 {
        assert!(at.is_multiple_of(WORD));
        // SAFETY: as in `byte`, and aligned.
        unsafe { AtomicU64::from_ptr(self.at(at, WORD).cast()) }
    }

    /// Exactly these bytes: a program may write those beside them at the same time.
    fn write(&self, mut at: usize, mut data: &[u8]) {
        while let Some((first, rest)) = data.split_first() {
            if let (true, Some((word, rest))) = (at.is_multiple_of(WORD), data.split_first_chunk())
            {
                self.word(at)
                    .store(u64::from_ne_bytes(*word), Ordering::Relaxed);
                (at, data) = (at + WORD, rest);
            } else {
                self.byte(at).store(*first, Ordering::Relaxed);
                (at, data) = (at + 1, rest);
            }
        }
    }

    fn read(&self, mut at: usize, mut out: &mut [u8]) {
        while !out.is_empty() {
            if at.is_multiple_of(WORD) && out.len() >= WORD {
                let (word, rest) = out.split_at_mut(WORD);
                word.copy_from_slice(&self.word(at).load(Ordering::Relaxed).to_ne_bytes());
                (at, out) = (at + WORD, rest);
            } else {
                let (byte, rest) = out.split_at_mut(1);
                byte.fill(self.byte(at).load(Ordering::Relaxed));
                (at, out) = (at + 1, rest);
            }
        }
    }

    fn client(&self, access: u32) -> Result<OwnedHandle, Error> {
        self.object
            .handle()
            .derive(access | rights::MAP, flags::TRANSFERABLE)
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        let _ = self.object.handle().revoke();
        // SAFETY: mapped by `new`, and nothing borrows from `self` now.
        let _ = unsafe { libtoren::mem_unmap(self.address, self.pages * PAGE) };
    }
}

#[derive(Default)]
pub struct Buffers {
    objects: [Option<Memory>; OBJECTS],
    next: usize,
    /// Objects with pages that clients are about to map.
    lent: [Option<OwnedHandle>; OBJECTS * MAX_CAPS],
    next_lent: usize,
}

/// An object that no client can see yet.
pub struct Buffer<'a>(&'a Memory);

impl Buffers {
    /// The one that was used longest ago.
    pub fn take(&mut self) -> Result<Buffer<'_>, Error> {
        let i = self.next;
        self.next = (i + 1) % OBJECTS;
        let slot = &mut self.objects[i];
        if slot.is_none() {
            let address = window(START) + i as u64 * SHARED_PAGES * PAGE;
            // SAFETY: the range is reserved for this buffer.
            *slot = Some(unsafe { Memory::new(address, SHARED_PAGES)? });
        }
        let memory = slot.as_ref().ok_or(Error::InvalidArgument)?;
        memory.word(0).store(0, Ordering::Relaxed);
        // A client that finds zeros or anything new in the rest must then find this 0.
        fence(Ordering::SeqCst);
        memory.object.handle().revoke()?;
        Ok(Buffer(memory))
    }

    /// The capability for the client, which works until so many others got theirs.
    pub fn lend(&mut self, object: OwnedHandle) -> Result<OwnedHandle, Error> {
        let i = self.next_lent;
        self.next_lent = (i + 1) % self.lent.len();
        let old = self.lent[i].replace(object);
        if let Some(old) = old {
            old.handle().revoke()?;
        }
        let object = self.lent[i].as_ref().ok_or(Error::InvalidArgument)?;
        let access = rights::READ | rights::MAP;
        object.handle().derive(access, flags::TRANSFERABLE)
    }

    /// Nobody uses them now.
    pub fn clear(&mut self) {
        *self = Buffers::default();
    }
}

impl Buffer<'_> {
    pub fn write(&self, at: usize, data: &[u8]) {
        self.0.write(PAGE as usize + at, data);
    }

    /// The first `len` bytes are filled: the capability for the client.
    pub fn finish(self, len: usize) -> Result<OwnedHandle, Error> {
        // What another client read stays its own.
        const ZEROS: [u8; PAGE as usize] = [0; PAGE as usize];
        let mut at = len;
        while at < SHARED_BYTES {
            let zeros = ZEROS.len().min(SHARED_BYTES - at);
            self.write(at, &ZEROS[..zeros]);
            at += zeros;
        }
        self.0.word(0).store(1, Ordering::Release);
        self.0.client(rights::READ)
    }
}

/// Where the bytes of a `TREE_WRITE_SHARED` are while they are copied, above the buffers.
const WRITES_START: u64 = 0x3970_0000;
const _: () = assert!(START + OBJECTS as u64 * SHARED_PAGES * PAGE <= WRITES_START);
const _: () = assert!(WRITES_START + SHARED_BYTES as u64 <= COUNTS_START);

impl Buffers {
    /// The first `len` bytes of a client's object. Only one thread has the buffers, and with them this place.
    pub fn read_client(&mut self, memory: &OwnedHandle, len: usize) -> Result<Vec<u8>, Error> {
        if len == 0 || len > SHARED_BYTES {
            return Err(Error::InvalidArgument);
        }
        let pages = (len as u64).div_ceil(PAGE);
        let start = window(WRITES_START);
        // SAFETY: the range is reserved for this, and nothing is there between two calls.
        unsafe { mem_map_object_part(memory.handle(), start, false, 0, pages as u32)? };
        let mut bytes = vec![0; len.next_multiple_of(WORD)];
        for (i, out) in bytes.as_chunks_mut::<WORD>().0.iter_mut().enumerate() {
            // SAFETY: inside what was just mapped, and aligned. The client may write there, so all access is atomic. If it takes the
            // memory back there are zeros.
            let word = unsafe { AtomicU64::from_ptr((start as *mut u64).add(i)) };
            *out = word.load(Ordering::Relaxed).to_ne_bytes();
        }
        // SAFETY: from above, and there are no references.
        unsafe { mem_unmap(start, pages * PAGE)? };
        bytes.truncate(len);
        Ok(bytes)
    }
}

/// Which places from `PARTS_START` are used.
static USED: [AtomicBool; PLACES] = [const { AtomicBool::new(false) }; PLACES];

/// A place that is used.
struct Place(usize);

impl Drop for Place {
    fn drop(&mut self) {
        USED[self.0].store(false, Ordering::Release);
    }
}

/// The memory goes before its place is free.
struct Part {
    memory: Memory,
    _place: Place,
}

/// Memory for one part of a file. It is the ordinary programs', who mapped the file: else they could use up what is there for
/// the desktop (DOS-351).
pub fn part() -> Option<Box<dyn Pages>> {
    let free = |used: &AtomicBool| !used.swap(true, Ordering::Acquire);
    let place = Place(USED.iter().position(free)?);
    let address = window(PARTS_START) + (place.0 * MAPPED_BYTES) as u64;
    let pages = MAPPED_BYTES as u64 / PAGE;
    let object = mem_create_for_apps(pages).ok()?;
    // SAFETY: the range is reserved for this place, which was free.
    let memory = unsafe { Memory::map(object, address, pages) }.ok()?;
    Some(Box::new(Part {
        memory,
        _place: place,
    }))
}

impl Pages for Part {
    fn read(&self, at: usize, out: &mut [u8]) {
        self.memory.read(at, out);
    }

    fn write(&self, at: usize, data: &[u8]) {
        self.memory.write(at, data);
    }

    fn share(&self, writable: bool) -> Result<OwnedHandle, Error> {
        self.memory
            .client(rights::READ | if writable { rights::WRITE } else { 0 })
    }
}

/// A page for each tree, between the buffers and [`PROBE`].
const COUNTS_START: u64 = 0x3980_0000;
const _: () = assert!(START + OBJECTS as u64 * SHARED_PAGES * PAGE <= COUNTS_START);
const _: () = assert!(COUNTS_START + MAX_TREES as u64 * PAGE <= PROBE);
const _: () = assert!(COUNTS * WORD == PAGE as usize);

static COUNTS_USED: [AtomicBool; MAX_TREES] = [const { AtomicBool::new(false) }; MAX_TREES];

/// The memory goes before its place is free.
struct CountsPage {
    memory: Memory,
    _place: CountsPlace,
}

struct CountsPlace(usize);

impl Drop for CountsPlace {
    fn drop(&mut self) {
        COUNTS_USED[self.0].store(false, Ordering::Release);
    }
}

/// The counts of one tree. When they are dropped, its clients see zeros.
pub fn counts() -> Option<Box<dyn Counts>> {
    let free = |used: &AtomicBool| !used.swap(true, Ordering::Acquire);
    let place = CountsPlace(COUNTS_USED.iter().position(free)?);
    let address = window(COUNTS_START) + place.0 as u64 * PAGE;
    // SAFETY: the range is reserved for this place, which was free.
    let memory = unsafe { Memory::new(address, 1) }.ok()?;
    Some(Box::new(CountsPage {
        memory,
        _place: place,
    }))
}

impl Counts for CountsPage {
    fn raise(&self, at: usize) {
        // A count of 64 bits never comes back to where it was.
        self.memory.word(at * WORD).fetch_add(1, Ordering::Release);
    }

    fn share(&self) -> Result<OwnedHandle, Error> {
        self.memory.client(rights::READ)
    }
}

/// Far above the heap and its large ranges (`heap.rs`).
const KEPT_START: u64 = 0x20_0000_0000;
/// Places for 64 GiB. How many get used is up to the kernel: at most half of the machine's memory, and only while plenty is left.
const KEPT: usize = 1 << 20;
const PART_BYTES: u64 = MAPPED_BYTES as u64;
/// A page for [`has_room`].
const PROBE: u64 = 0x3a00_0000;
const _: () = assert!(PARTS_START + PLACES as u64 * PART_BYTES <= libtoren::WINDOW_SPAN);

/// Which places from `KEPT_START` are used, one bit each.
static KEPT_USED: [AtomicU64; KEPT / 64] = [const { AtomicU64::new(0) }; KEPT / 64];
/// All places are used in the words before this one.
static KEPT_FROM: AtomicUsize = AtomicUsize::new(0);

/// The first free place, which is used from now on. Only the thread that has the pool comes here and to [`free_kept`].
fn take_kept() -> Option<usize> {
    let from = KEPT_FROM.load(Ordering::Acquire);
    let free = |(_, word): &(usize, &AtomicU64)| word.load(Ordering::Acquire) != u64::MAX;
    let (at, word) = KEPT_USED.iter().enumerate().skip(from).find(free)?;
    KEPT_FROM.store(at, Ordering::Release);
    let bit = word.load(Ordering::Acquire).trailing_ones();
    word.fetch_or(1 << bit, Ordering::AcqRel);
    Some(at * 64 + bit as usize)
}

fn free_kept(place: usize) {
    KEPT_USED[place / 64].fetch_and(!(1 << (place % 64)), Ordering::AcqRel);
    KEPT_FROM.fetch_min(place / 64, Ordering::AcqRel);
}

/// Pages to lend, at a place from `KEPT_START`. Nobody can write to them.
struct KeptPart(usize);

impl KeptPart {
    fn address(&self) -> u64 {
        window(KEPT_START) + self.0 as u64 * PART_BYTES
    }
}

/// `data`, as long as a part, in pages to lend.
pub fn kept(data: &[u8]) -> Option<Box<dyn Lent>> {
    let place = take_kept()?;
    let part = KeptPart(place);
    // SAFETY: the range is reserved for this place, which was free.
    if data.len() != MAPPED_BYTES || unsafe { mem_map_to_lend(part.address(), data) }.is_err() {
        core::mem::forget(part);
        free_kept(place);
        return None;
    }
    Some(Box::new(part))
}

impl Lent for KeptPart {
    fn lend(&self) -> Result<OwnedHandle, Error> {
        mem_lend(self.address(), PART_BYTES / PAGE)
    }

    fn read(&self, at: usize, out: &mut [u8]) {
        assert!(at <= MAPPED_BYTES && out.len() <= MAPPED_BYTES - at);
        let from = (self.address() + at as u64) as *const u8;
        // SAFETY: `kept` mapped the whole part, nobody can write to it, and the range is inside it.
        unsafe { core::ptr::copy_nonoverlapping(from, out.as_mut_ptr(), out.len()) }
    }
}

impl Drop for KeptPart {
    fn drop(&mut self) {
        // SAFETY: mapped by `kept`, and nothing has references there.
        let _ = unsafe { libtoren::mem_unmap(self.address(), PART_BYTES) };
        free_kept(self.0);
    }
}

/// Whether there is plenty of memory, so that this server may have some more to lend. From now on `bits` in `told` are raised when a
/// program waits for memory.
pub fn has_room(told: Handle, bits: u64) -> bool {
    static ZEROS: [u8; PAGE as usize] = [0; PAGE as usize];
    let address = window(PROBE);
    // SAFETY: the page is reserved for this, and only the thread that has the pool comes here.
    unsafe {
        mem_map_to_lend_until_told(address, &ZEROS, told, bits).is_ok()
            && libtoren::mem_unmap(address, PAGE).is_ok()
    }
}
