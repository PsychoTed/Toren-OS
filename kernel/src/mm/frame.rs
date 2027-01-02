//! Fysisk sidallokator: en buddy-allokator.
//!
//! Minnet delas i block om 2^k sidor (k = 0..=MAX_ORDER, dvs 4 KiB till 4 MiB).
//! Ett block som frigörs slås ihop med sin "kompis" (buddy) om den också är
//! ledig, så stora sammanhängande områden finns kvar (behövs för DMA och
//! stora sidor). Lediga block bildar dubbellänkade listor som lagras i själva
//! de lediga sidorna, så allokatorn kostar bara en byte metadata per sida.
//! Large holes between the banks of memory have no bytes ([`Banks`], DOS-118).
//!
//! **Ägarskap (DOS-008).** `alloc_block` ger ett `PhysicalBlock` som inte går
//! att kopiera, och `free_block` tar det som värde, med rätt storlek. Där
//! blocket i stället ägs av en mappning (sidtabeller, heap, stackar) görs
//! övergången uttrycklig: `into_raw` lämnar ifrån sig ägarskapet och
//! `free_raw` (unsafe) tar tillbaka det.
//!
//! **Kontroll vid frigöring.** Metadatabyten säger för varje sida om den är
//! början på ett allokerat block (och dess storlek), inne i ett allokerat
//! block, ledig eller inte hanterad alls. `free` kräver att adressen är början
//! på ett allokerat block med exakt den storleken. Dubbel frigöring, fel
//! storlek, en adress mitt i ett block eller utanför hanterat minne stoppar
//! kärnan (`panic::bug`) innan något ändras, i stället för att förstöra de
//! fria listorna. Det kostar ingen extra metadata, bara att varje sida i ett
//! block märks när det delas ut och frigörs.
//!
//! Säkerhet: varje block nollställs innan det lämnas ut. Ingen får se data
//! som någon annan lämnat kvar.
//!
//! Reclaimable pages have separate pending states for ACPI and the
//! bootloader. Only whole pages with an unambiguous memory-map type can
//! become allocator frames. Kernel image, metadata and reserved pages
//! remain unmanaged. See DOS-022 and DOS-045.
//!
//! **Promised pages (ADR-0039, section 3).** A `Promise` counts pages that
//! somebody was told they have but that nobody has taken yet. They stay free,
//! but only the holder of the promise can get them: every other allocation
//! fails as if they were gone. Single pages only, so that fragmentation
//! cannot break a promise.
//!
//! **Accounts (ADR-0039, section 1).** Every allocated page and every promised one is
//! counted in the [`Account`] that asked for it. The page itself says which
//! (its metadata byte), so it leaves the right one whoever frees it.

//!
//! **With a disk to swap to (ADR-0039, section 6)** more pages can be promised than there are: as many more as the disk has room
//! for. Some promised pages are then stowed away (`mm::stow`), and a promise is kept by stowing another page first. For that
//! there must always be one that can be stowed: a program's own, which nothing else uses ([`PAGEABLE`]). So all the others
//! together may never fill the memory (`Buddy::room_for_fixed`), and nobody takes the last [`FLOOR`] free pages but for a promise.

use super::{PAGE_SIZE, phys_to_virt};
use crate::limine::{self, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE, MEMMAP_USABLE, MemmapEntry};
use crate::sync::Mutex;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const MAX_ORDER: usize = 10;
/// Pages in a large one (2 MiB).
pub const LARGE_PAGE: u64 = 512;
const NONE: u64 = u64::MAX;
const DMA32_END_PFN: u64 = (1 << 32) / PAGE_SIZE;
// On x86, Limine's active direct map may lack pages above 4 GiB even
// when its memory map lists them as usable. Build our tables from low RAM.
#[cfg(target_arch = "x86_64")]
const BOOTSTRAP_END_PFN: u64 = DMA32_END_PFN;
#[cfg(not(target_arch = "x86_64"))]
const BOOTSTRAP_END_PFN: u64 = u64::MAX;
const HIGH_PENDING: u8 = 0xFB;
const BOOT_DENIED: u8 = 0xFA;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub(crate) const BOOTSTRAP_TEST_HOLE: u64 = (64 << 20) / PAGE_SIZE;
const LOW: usize = 0;
const HIGH: usize = 1;
// An aligned buddy block, including one formed by coalescing, cannot
// straddle this boundary because it is aligned at the largest order.
const _: () = assert!(DMA32_END_PFN.is_multiple_of(1 << MAX_ORDER));

fn zone(pfn: u64) -> usize {
    if pfn < DMA32_END_PFN { LOW } else { HIGH }
}
// Metadata per sida:
// 0..=MAX_ORDER        början på ett ledigt block av den storleken
/// `| account << 4 | order`: the first page of an allocated block.
const ALLOC_HEAD: u8 = 0x40;
/// The first page of the largest block of the last account.
const ALLOC_HEAD_LAST: u8 = Account::Apps.head(MAX_ORDER);
const ALLOC_TAIL: u8 = ALLOC_HEAD_LAST + 1; // inne i ett allokerat block
/// One allocated page with several owners, from 2 to `MAX_OWNERS`. With one owner it is `ALLOC_HEAD`, as
/// any page. Only pages of [`Account::Apps`] have several owners. There are two kinds:
///
/// - `COPIED_BY_2` and up: an owner may write to it, and gets a copy then (`own`). For each owner after the
///   first, one page is promised.
/// - `READ_BY_2` and up: no owner may write to it, so nothing is promised. `let_write` makes it the
///   other kind. The way back is that all owners but one let go of it.
const ONE_OWNER: u8 = Account::Apps.head(0);
const COPIED_BY_2: u8 = ALLOC_TAIL + 1;
const COPIED_BY_MAX: u8 = COPIED_BY_2 + (MAX_OWNERS - 2);
const READ_BY_2: u8 = COPIED_BY_MAX + 1;
const READ_BY_MAX: u8 = READ_BY_2 + (MAX_OWNERS - 2);
/// The most that there is room for before the values below. One more gets a page of its own (`copy_of`).
pub const MAX_OWNERS: u8 = 70;
const ACPI_PENDING: u8 = 0xFC;
const BOOTLOADER_PENDING: u8 = 0xFD;
const FREE_TAIL: u8 = 0xFE; // inne i ett ledigt block
const UNMANAGED: u8 = 0xFF; // inte i allokatorn (kärnan, metadatan, ...)
const _: () = assert!(READ_BY_MAX < BOOT_DENIED);

/// Who memory is for (ADR-0039, section 1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Account {
    /// The kernel itself: its heap, stacks and page tables.
    Kernel,
    /// The programs that must go on working when memory is short, so that the user can end the one that
    /// took it (`programs::TRUSTED`).
    Trusted,
    /// Every other program.
    Apps,
}

/// Pages that ordinary programs cannot have (ADR-0039, section 1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reserve {
    /// Always free for the kernel, whatever it has already. So what it uses for programs is taken from
    /// what programs can have.
    pub kernel: u64,
    /// For [`Account::Trusted`], which can have this many whatever the others do.
    pub trusted: u64,
}

impl Reserve {
    pub fn pages(self) -> u64 {
        self.kernel + self.trusted
    }
}

/// Keep `reserve` from ordinary programs from now on. What they have already they keep.
pub fn set_reserve(reserve: Reserve) {
    BUDDY.lock().reserve = reserve;
}

impl Account {
    const COUNT: usize = 3;

    const fn head(self, order: usize) -> u8 {
        ALLOC_HEAD | (self as u8) << 4 | order as u8
    }

    /// The account and the order of the allocated block whose first page has `meta`.
    fn of_head(meta: u8) -> Option<(Account, usize)> {
        if !(ALLOC_HEAD..=ALLOC_HEAD_LAST).contains(&meta) {
            return None;
        }
        let account = match (meta - ALLOC_HEAD) >> 4 {
            0 => Account::Kernel,
            1 => Account::Trusted,
            _ => Account::Apps,
        };
        Some((account, usize::from(meta & 0xF)))
    }
}

#[repr(C)]
struct Node {
    next: u64,
    prev: u64,
}

/// The size of the largest block. A bank begins and ends at a multiple of it, so a block and its buddy are in the same one.
const BLOCK: u64 = 1 << MAX_ORDER;
/// The most banks. With more stretches of memory than that, those with the smallest holes between them share one.
const MAX_BANKS: usize = 16;
/// A smaller hole than this gets bytes too (64 MiB, which costs 16 KiB at most), so that firmware's many small ones do not take
/// the banks.
const SMALL_HOLE: u64 = (64 << 20) / PAGE_SIZE;

/// A stretch of page numbers with a byte for each page. What is between two banks has none (DOS-118).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Bank {
    start: u64,
    end: u64,
    /// The bytes of all banks before this one.
    at: u64,
}

/// The banks, lowest first.
#[derive(Clone, Copy)]
struct Banks {
    list: [Bank; MAX_BANKS],
    count: usize,
}

impl Banks {
    const fn empty() -> Banks {
        Banks { list: [Bank { start: 0, end: 0, at: 0 }; MAX_BANKS], count: 0 }
    }

    fn all(&self) -> &[Bank] {
        &self.list[..self.count]
    }

    /// Make room for the pages `start..end`, in any order and also if some are there already.
    fn add(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let mut new = Bank { start: start / BLOCK * BLOCK, end: end.next_multiple_of(BLOCK), at: 0 };
        // One more than there is room for, and then the two with the smallest hole between them become one.
        let mut list = [new; MAX_BANKS + 1];
        let mut count = 0;
        let mut placed = false;
        for bank in self.all() {
            if bank.end + SMALL_HOLE <= new.start {
                list[count] = *bank;
                count += 1;
            } else if new.end + SMALL_HOLE <= bank.start {
                if !placed {
                    list[count] = new;
                    count += 1;
                    placed = true;
                }
                list[count] = *bank;
                count += 1;
            } else {
                new.start = new.start.min(bank.start);
                new.end = new.end.max(bank.end);
            }
        }
        if !placed {
            list[count] = new;
            count += 1;
        }
        if count > MAX_BANKS {
            let first = (0..count - 1).min_by_key(|&i| list[i + 1].start - list[i].end).unwrap_or(0);
            list[first].end = list[first + 1].end;
            list.copy_within(first + 2..count, first + 1);
            count -= 1;
        }
        let mut at = 0;
        for bank in &mut list[..count] {
            bank.at = at;
            at += bank.end - bank.start;
        }
        self.list.copy_from_slice(&list[..MAX_BANKS]);
        self.count = count;
    }

    /// Bytes for all of them.
    fn bytes(&self) -> u64 {
        self.all().last().map_or(0, |bank| bank.at + bank.end - bank.start)
    }

    /// Where the byte of a page is, or `None` between the banks.
    fn index(&self, pfn: u64) -> Option<u64> {
        let bank = self.all().iter().find(|bank| pfn < bank.end)?;
        Some(bank.at + pfn.checked_sub(bank.start)?)
    }
}

struct Buddy {
    meta: *mut u8,
    banks: Banks,
    /// The first page number after all memory that the allocator has.
    frames: u64,
    heads: [[u64; MAX_ORDER + 1]; 2],
    total: u64,
    free: u64,
    /// Of the free pages, those that belong to a [`Promise`]. Never more than `free`.
    promised: u64,
    /// Pages allocated or promised, for each [`Account`].
    charged: [u64; Account::COUNT],
    /// The most that [`Account::Trusted`] has had.
    trusted_peak: u64,
    reserve: Reserve,
    boot_denied: u64,
}

unsafe impl Send for Buddy {}

static BUDDY: Mutex<Buddy> = Mutex::new(Buddy::empty());

/// What the disk has room for, in pages. 0: nothing is stowed on a disk.
static SWAP: AtomicU64 = AtomicU64::new(0);
/// There is such a disk, or there was: more may be promised than there is.
static OVER: AtomicBool = AtomicBool::new(false);
/// Pages of ordinary programs, in memory, promised or stowed, that can be stowed when the program does not use them.
static PAGEABLE: AtomicU64 = AtomicU64::new(0);
/// Pages in memory that hold stowed ones (`mm::stow`). They are the kernel's, and can go to the disk.
static POOL: AtomicU64 = AtomicU64::new(0);
/// The free pages, for who looks without the lock.
static FREE: AtomicU64 = AtomicU64::new(0);
/// With a disk to swap to, so many free pages are for promised ones alone. A CPU takes at most 17 with a space's lock held, and
/// looks first ([`plenty`]), so they are always there.
const FLOOR: u64 = 1024;
/// The most that all CPUs together can be about to take, after they have looked.
const ABOUT_TO: u64 = 17 * crate::sync::MAX_CPUS as u64;
/// The kernel's own allocations may take more of them, but not all. Messages to the disk are among them, so everybody else stops earlier.
const KERNEL_FLOOR: u64 = ABOUT_TO + 16;
/// Without more pages for the pool, pages still go to the disk as they are (`stow::put`), and then there is more.
const POOL_FLOOR: u64 = KERNEL_FLOOR + 128;
/// For Toren's own programs, some of which serve the disk.
const TRUSTED_FLOOR: u64 = POOL_FLOOR + 128;
/// For what the kernel makes for ordinary programs. Most of it is tables for memory that was promised, so it comes before what they wait for.
const TABLES_FLOOR: u64 = TRUSTED_FLOOR + 128;
/// Where ordinary programs begin to wait.
const APPS_FLOOR: u64 = TABLES_FLOOR + 128;
/// What the pages that cannot be stowed must leave.
const MARGIN: u64 = 4 * FLOOR;
const _: () = assert!(APPS_FLOOR <= FLOOR);

fn node(pfn: u64) -> *mut Node {
    phys_to_virt(pfn * PAGE_SIZE) as *mut Node
}

/// What `share` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shared {
    Yes,
    /// Nothing: the page has `MAX_OWNERS`. The next one needs a page of its own (`copy_of`).
    Full,
    /// Nothing: there is no memory for the copy that a write may need.
    NoMemory,
}

/// What kind of page an owner has let go of (`Buddy::leave`).
enum Left {
    /// One with a promise for that owner, which is now the caller's.
    Copied,
    /// One that nobody may write to. Nothing was promised.
    Read,
}

impl Buddy {
    const fn empty() -> Buddy {
        Buddy {
            meta: core::ptr::null_mut(),
            banks: Banks::empty(),
            frames: 0,
            heads: [[NONE; MAX_ORDER + 1]; 2],
            total: 0,
            free: 0,
            promised: 0,
            charged: [0; Account::COUNT],
            trusted_peak: 0,
            reserve: Reserve { kernel: 0, trusted: 0 },
            boot_denied: 0,
        }
    }

    fn charge(&mut self, account: Account, pages: u64) {
        self.charged[account as usize] += pages;
        if account == Account::Trusted {
            self.trusted_peak = self.trusted_peak.max(self.charged[Account::Trusted as usize]);
        }
    }

    fn uncharge(&mut self, account: Account, pages: u64) {
        self.charged[account as usize] -= pages;
    }

    fn meta(&self, pfn: u64) -> u8 {
        match self.banks.index(pfn) {
            // SAFETY: `meta` has `banks.bytes()` bytes, and `index` is below that.
            Some(index) => unsafe { *self.meta.add(index as usize) },
            None => UNMANAGED,
        }
    }

    fn set_meta(&mut self, pfn: u64, v: u8) {
        let index = self.banks.index(pfn).expect("frame: a page outside the memory banks");
        // SAFETY: as in `meta`.
        unsafe { *self.meta.add(index as usize) = v };
    }

    /// The first run of pages from `from` on whose byte is `value`. There is always a hole between two
    /// banks, so a run ends where its bank does.
    fn next_run(&self, from: u64, value: u8) -> Option<(u64, u64)> {
        for bank in self.banks.all() {
            let first = from.max(bank.start);
            if let Some(start) = (first..bank.end).find(|&pfn| self.meta(pfn) == value) {
                let end = (start..bank.end).find(|&pfn| self.meta(pfn) != value).unwrap_or(bank.end);
                return Some((start, end));
            }
        }
        None
    }

    fn push(&mut self, order: usize, pfn: u64) {
        let head = self.heads[zone(pfn)][order];
        unsafe {
            *node(pfn) = Node { next: head, prev: NONE };
            if head != NONE {
                (*node(head)).prev = pfn;
            }
        }
        self.heads[zone(pfn)][order] = pfn;
        self.set_meta(pfn, order as u8);
    }

    fn remove(&mut self, order: usize, pfn: u64) {
        let Node { next, prev } = unsafe { core::ptr::read(node(pfn)) };
        if prev != NONE {
            unsafe { (*node(prev)).next = next };
        } else {
            self.heads[zone(pfn)][order] = next;
        }
        if next != NONE {
            unsafe { (*node(next)).prev = prev };
        }
        self.set_meta(pfn, FREE_TAIL);
    }

    fn mark(&mut self, pfn: u64, order: usize, head: u8, tail: u8) {
        self.set_meta(pfn, head);
        for p in pfn + 1..pfn + (1 << order) {
            self.set_meta(p, tail);
        }
    }

    /// Whether `account` can have `pages` more pages: without breaking a promise, and for ordinary programs
    /// without touching what the reserve still has to give the others.
    fn can_spare(&self, pages: u64, account: Account) -> bool {
        self.available(account) >= pages
    }

    /// How many more pages `account` can have.
    fn available(&self, account: Account) -> u64 {
        let kept = match account {
            Account::Kernel | Account::Trusted => 0,
            Account::Apps => self.reserve.kernel + self.reserve.trusted.saturating_sub(self.charged[Account::Trusted as usize]),
        };
        let (swap, pool) = (SWAP.load(Ordering::Acquire), POOL.load(Ordering::Acquire));
        // The pool goes to the disk when its memory is needed.
        let extra = if swap > 0 || pool > 0 { swap + pool } else { 0 };
        (self.free + extra).saturating_sub(self.promised).saturating_sub(kept)
    }

    /// How many more pages can be such that they have to stay in memory. Without a disk, as many as are free.
    fn room_for_fixed(&self, account: Account) -> u64 {
        let free = self.available(account);
        if SWAP.load(Ordering::Acquire) == 0 {
            return free;
        }
        let kept = if account == Account::Apps { self.reserve.kernel + self.reserve.trusted } else { 0 };
        let moves = PAGEABLE.load(Ordering::Acquire) + POOL.load(Ordering::Acquire);
        let fixed = self.charged.iter().sum::<u64>().saturating_sub(moves);
        free.min(self.total.saturating_sub(fixed + kept + MARGIN))
    }

    /// Whether an allocation leaves enough free pages for the promises that are kept with a lock held.
    fn leaves_floor(&self, pages: u64, account: Account) -> bool {
        let floor = match account {
            // Also after the disk has failed: what was promised is kept with a lock held as before.
            _ if !swaps() => 0,
            Account::Kernel => KERNEL_FLOOR,
            Account::Trusted => TRUSTED_FLOOR,
            Account::Apps => TABLES_FLOOR,
        };
        self.free >= pages + floor
    }

    /// Whether `pages` can be allocated at once, for anything. Most of it has to stay in memory, such as the tables of a program that uses a
    /// little here and a little there, and the kernel cannot tell it from the rest.
    fn can_allocate(&self, pages: u64, account: Account) -> bool {
        let fits = account != Account::Apps || self.room_for_fixed(account) >= pages;
        fits && self.can_spare(pages, account) && self.leaves_floor(pages, account)
    }

    fn promise(&mut self, pages: u64, account: Account, pageable: bool) -> bool {
        let ok = self.can_spare(pages, account) && (pageable || self.room_for_fixed(account) >= pages);
        if ok {
            self.promised += pages;
            self.charge(account, pages);
        }
        ok
    }

    fn give_back(&mut self, pages: u64, account: Account) {
        self.promised -= pages;
        self.uncharge(account, pages);
    }

    /// One of the pages promised to `account`. There is always one, any free block will do, but with a disk to swap to it may have to
    /// be made free first: `None`, and nothing changed.
    fn alloc_promised(&mut self, account: Account) -> Option<u64> {
        if self.free == 0 {
            return None;
        }
        self.give_back(1, account);
        // Not `alloc`: the reserve was asked when the page was promised.
        self.take(0, account)
    }

    /// As [`Self::alloc_promised`], 2^order pages in a row, each allocated on its own. `None`, and nothing changed, if there is
    /// no such block, or if it is needed for promises that are kept with a lock held.
    fn alloc_promised_row(&mut self, order: usize, account: Account) -> Option<u64> {
        if swaps() && self.free < (1 << order) + FLOOR {
            return None;
        }
        self.find_general_block(order)?;
        self.give_back(1 << order, account);
        let pfn = self.take(order, account)?;
        for page in pfn..pfn + (1 << order) {
            self.set_meta(page, account.head(0));
        }
        Some(pfn)
    }

    /// One more owner for the allocated page `pfn`. If the owners may write (`writes`), or some owner of the page
    /// may already, a page is promised for when one of them does (`own`).
    fn share(&mut self, pfn: u64, writes: bool) -> Shared {
        let shared = match self.meta(pfn) {
            ONE_OWNER if writes => COPIED_BY_2,
            ONE_OWNER => READ_BY_2,
            COPIED_BY_MAX | READ_BY_MAX => return Shared::Full,
            m @ COPIED_BY_2..=COPIED_BY_MAX => m + 1,
            // An owner that may write has asked `let_write`.
            m @ READ_BY_2..=READ_BY_MAX if !writes => m + 1,
            // Not a page that programs share. The copy of the program is refused.
            _ => return Shared::NoMemory,
        };
        if shared < READ_BY_2 {
            if !self.promise(1, Account::Apps, true) {
                return Shared::NoMemory;
            }
            // The copy will be.
            can_be_stowed(1);
        }
        self.set_meta(pfn, shared);
        Shared::Yes
    }

    fn is_shared(&self, pfn: u64) -> bool {
        (COPIED_BY_2..=READ_BY_MAX).contains(&self.meta(pfn))
    }

    /// One owner less for `pfn`, if it has several.
    fn leave(&mut self, pfn: u64) -> Option<Left> {
        let (left, was) = match self.meta(pfn) {
            COPIED_BY_2 => (ONE_OWNER, Left::Copied),
            m @ COPIED_BY_2..=COPIED_BY_MAX => (m - 1, Left::Copied),
            READ_BY_2 => (ONE_OWNER, Left::Read),
            m @ READ_BY_2..=READ_BY_MAX => (m - 1, Left::Read),
            _ => return None,
        };
        self.set_meta(pfn, left);
        Some(was)
    }

    /// How many pages have to be promised before an owner of `pfn` may write to it.
    fn copies_missing(&self, pfn: u64) -> u64 {
        match self.meta(pfn) {
            m @ READ_BY_2..=READ_BY_MAX => u64::from(m - READ_BY_2) + 1,
            _ => 0,
        }
    }

    fn find_general_block(&self, order: usize) -> Option<(u64, usize)> {
        for zone in [HIGH, LOW] {
            if let Some(k) = (order..=MAX_ORDER).find(|&k| self.heads[zone][k] != NONE) {
                return Some((self.heads[zone][k], k));
            }
        }
        None
    }

    fn alloc(&mut self, order: usize, account: Account) -> Option<u64> {
        if !self.can_allocate(1 << order, account) {
            return None;
        }
        self.take(order, account)
    }

    fn take(&mut self, order: usize, account: Account) -> Option<u64> {
        let (pfn, k) = self.find_general_block(order)?;
        Some(self.take_block(pfn, k, order, account))
    }

    fn alloc_dma32(&mut self, order: usize, account: Account) -> Option<u64> {
        if !self.can_allocate(1 << order, account) {
            return None;
        }
        let k = (order..=MAX_ORDER).find(|&k| self.heads[LOW][k] != NONE)?;
        Some(self.take_block(self.heads[LOW][k], k, order, account))
    }

    /// `count` free blocks of the largest size in a row, wholly below page `end`. The first one's page.
    fn alloc_run(&mut self, count: u64, end: u64, account: Account) -> Option<u64> {
        if !self.can_spare(count * BLOCK, account) {
            return None;
        }
        let banks = self.banks;
        for bank in banks.all() {
            let mut run = 0;
            for block in bank.start / BLOCK..bank.end.min(end) / BLOCK {
                run = if self.meta(block * BLOCK) == MAX_ORDER as u8 { run + 1 } else { 0 };
                if run == count {
                    let first = block + 1 - count;
                    for block in first..=block {
                        self.take_block(block * BLOCK, MAX_ORDER, MAX_ORDER, account);
                    }
                    return Some(first * BLOCK);
                }
            }
        }
        None
    }

    fn take_block(&mut self, pfn: u64, mut k: usize, order: usize, account: Account) -> u64 {
        self.remove(k, pfn);
        while k > order {
            k -= 1;
            self.push(k, pfn + (1 << k));
        }
        self.free -= 1 << order;
        FREE.store(self.free, Ordering::Release);
        self.charge(account, 1 << order);
        self.mark(pfn, order, account.head(order), ALLOC_TAIL);
        pfn
    }

    /// Kontrollera att `pfn` är början på ett allokerat block om 2^order sidor.
    /// The account it is in.
    fn check_free(&self, pfn: u64, order: usize) -> Result<Account, crate::panic::Bug> {
        use crate::panic::Bug;
        if order > MAX_ORDER || pfn >= self.frames || pfn & ((1 << order) - 1) != 0 {
            return Err(Bug::FrameInvalid);
        }
        let meta = self.meta(pfn);
        match Account::of_head(meta) {
            Some((account, of)) if of == order => return Ok(account),
            _ => {}
        }
        match meta {
            m if m <= MAX_ORDER as u8 || m == FREE_TAIL => Err(Bug::FrameDoubleFree),
            _ => Err(Bug::FrameInvalid),
        }
    }

    /// Lägg tillbaka ett block (kontrollerat av anroparen) och slå ihop.
    fn free(&mut self, mut pfn: u64, mut order: usize) {
        self.free += 1 << order;
        FREE.store(self.free, Ordering::Release);
        self.mark(pfn, order, FREE_TAIL, FREE_TAIL);
        while order < MAX_ORDER {
            let buddy = pfn ^ (1 << order);
            if buddy >= self.frames || self.meta(buddy) != order as u8 {
                break;
            }
            self.remove(order, buddy);
            pfn = pfn.min(buddy);
            order += 1;
        }
        self.push(order, pfn);
    }

    fn add_range(&mut self, start: u64, end: u64) {
        let mut p = start;
        while p < end {
            let mut k = MAX_ORDER;
            while k > 0 && (p & ((1 << k) - 1) != 0 || p + (1 << k) > end) {
                k -= 1;
            }
            self.total += 1 << k;
            self.free(p, k);
            p += 1 << k;
        }
    }
}

// A candidate must cover a full page. Any differently typed entry touching
// that page vetoes it, even if the other entry covers only one byte.
fn eligible_ranges(
    entry: &MemmapEntry,
    entries: impl Iterator<Item = MemmapEntry> + Clone,
    mut range: impl FnMut(u64, u64),
    mut conflict: impl FnMut(u64, u64),
) {
    let mut start = entry.base.div_ceil(PAGE_SIZE);
    let end = (entry.base + entry.length) / PAGE_SIZE;
    while start < end {
        let mut next = end;
        let mut blocked_until = start;
        for other in entries.clone().filter(|e| e.length != 0 && e.kind != entry.kind) {
            let first = other.base / PAGE_SIZE;
            let last = (other.base + other.length).div_ceil(PAGE_SIZE).min(end);
            if first <= start {
                blocked_until = blocked_until.max(last);
            } else {
                next = next.min(first);
            }
        }
        if blocked_until > start {
            conflict(start, blocked_until);
            start = blocked_until;
        } else {
            range(start, next);
            start = next;
        }
    }
}

/// Check every eligible usable interval in the supplied page-table root.
#[cfg(target_arch = "x86_64")]
pub(crate) fn check_usable_mappings(root: u64) {
    let map = limine::MEMMAP.response().expect("memory map missing");
    let entries = || super::allocator_boot_map(map);
    for entry in entries().filter(|e| e.kind == MEMMAP_USABLE) {
        eligible_ranges(&entry, entries(), |start, end| {
            crate::arch::paging::check_allocator_range(root, start * PAGE_SIZE, end * PAGE_SIZE);
        }, |_, _| {});
    }
}

fn bootstrap_ranges(start: u64, end: u64, mut visit: impl FnMut(u64, u64, bool)) {
    #[cfg(target_arch = "x86_64")]
    crate::arch::paging::bootstrap_allocator_ranges(start * PAGE_SIZE, end * PAGE_SIZE, |first, last, valid| {
        visit(first / PAGE_SIZE, last / PAGE_SIZE, valid);
    });
    #[cfg(not(target_arch = "x86_64"))]
    visit(start, end, true);
}

pub fn init() {
    let map = limine::MEMMAP.response().expect("memory map missing");
    let entries = || super::allocator_boot_map(map);
    // Validate before writing either allocator metadata or free-list nodes.
    for e in map.entries() {
        assert!(e.base.checked_add(e.length)
            .and_then(|end| end.checked_add(PAGE_SIZE - 1)).is_some(), "invalid boot memory range");
    }
    let usable = || entries().filter(|e| e.kind == MEMMAP_USABLE);
    let managed = || entries().filter(|e| matches!(e.kind,
        MEMMAP_USABLE | MEMMAP_BOOTLOADER_RECLAIMABLE | MEMMAP_ACPI_RECLAIMABLE));
    let (mut frames, mut used, mut conflicts) = (0, 0, 0);
    let mut banks = Banks::empty();
    for entry in managed() {
        eligible_ranges(&entry, entries(), |start, end| {
            frames = frames.max(end);
            banks.add(start, end);
            used += end - start;
        }, |start, end| {
            crate::println!("Memory map conflict: skipping physical pages {start:#x}..{end:#x}");
            conflicts += end - start;
        });
    }
    crate::skipped::note("memory map pages", used + conflicts, used, "firmware ranges overlap");
    let meta_pages = banks.bytes().div_ceil(PAGE_SIZE);
    #[cfg(feature = "selftest")]
    if crate::test::active() {
        crate::test::line(format_args!(
            "boot_memory buddy_metadata_bytes={} banks={} with_holes={}",
            meta_pages * PAGE_SIZE, banks.count, frames.next_multiple_of(PAGE_SIZE),
        ));
    }

    let mut backing = None;
    for entry in usable() {
        eligible_ranges(&entry, entries(), |start, end| {
            bootstrap_ranges(start, end.min(BOOTSTRAP_END_PFN), |start, end, valid| {
                if valid && backing.is_none() && end - start > meta_pages {
                    backing = Some(start);
                }
            });
        }, |_, _| {});
        if backing.is_some() {
            break;
        }
    }
    let meta_start = backing.expect("too little mapped usable memory for buddy metadata");
    let meta_end = meta_start + meta_pages;

    let mut b = BUDDY.lock();
    b.meta = phys_to_virt(meta_start * PAGE_SIZE);
    b.banks = banks;
    b.frames = frames;
    unsafe { core::ptr::write_bytes(b.meta, UNMANAGED, banks.bytes() as usize) };

    for entry in managed() {
        eligible_ranges(&entry, entries(), |mut p, end| {
            // Never page 0, which UEFI firmware can have here: to drivers a DMA address of 0 means "none" (DOS-292).
            p = p.max(1);
            while p < end {
                // Same-kind overlaps are harmless. Never insert an existing
                // frame twice or insert the allocator's own storage.
                if (meta_start..meta_end).contains(&p) || b.meta(p) != UNMANAGED {
                    p += 1;
                    continue;
                }
                let start = p;
                while p < end && !(meta_start..meta_end).contains(&p) && b.meta(p) == UNMANAGED {
                    p += 1;
                }
                match entry.kind {
                    MEMMAP_USABLE => {
                        bootstrap_ranges(start, p.min(BOOTSTRAP_END_PFN), |first, last, valid| {
                            if valid {
                                b.add_range(first, last);
                            } else {
                                crate::println!(
                                    "Boot direct map mismatch: skipping physical range {:#x}..{:#x}",
                                    first * PAGE_SIZE, last * PAGE_SIZE,
                                );
                                b.boot_denied += last - first;
                                for pfn in first..last {
                                    b.set_meta(pfn, BOOT_DENIED);
                                }
                            }
                        });
                        for pfn in start.max(BOOTSTRAP_END_PFN)..p {
                            b.set_meta(pfn, HIGH_PENDING);
                        }
                    }
                    kind => {
                        let pending = if kind == MEMMAP_ACPI_RECLAIMABLE { ACPI_PENDING } else { BOOTLOADER_PENDING };
                        for pfn in start..p {
                            b.set_meta(pfn, pending);
                        }
                    }
                }
            }
        }, |_, _| {});
    }
    crate::skipped::note("boot memory pages", used, used - b.boot_denied, "not in the boot page tables");
}

/// Admit usable high frames only after the kernel direct map is active.
#[cfg(target_arch = "x86_64")]
pub(super) fn admit_high_memory() {
    let mut b = BUDDY.lock();
    let mut from = BOOTSTRAP_END_PFN;
    while let Some((start, end)) = b.next_run(from, HIGH_PENDING) {
        b.add_range(start, end);
        from = end;
    }
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn check_bootstrap_zone() {
    let high_empty = BUDDY.lock().heads[HIGH] == [NONE; MAX_ORDER + 1];
    crate::test::line(format_args!("high_memory bootstrap_low_only={high_empty}"));
    assert!(high_empty, "high memory admitted before the kernel direct map");
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn test_high_memory(sparse: bool) -> bool {
    let Some(block) = alloc_block(MAX_ORDER) else { return false };
    let limit = DMA32_END_PFN * PAGE_SIZE;
    let hole = super::hhdm_offset() + limit - PAGE_SIZE;
    let mapping = crate::arch::paging::mapping;
    let hhdm = super::hhdm_offset();
    let bootstrap_denied = BUDDY.lock().meta(BOOTSTRAP_TEST_HOLE) == BOOT_DENIED;
    let ok = block.phys() >= limit && mapping(hole).is_none()
        && (!sparse || (bootstrap_denied
            && [4u64 << 30, 8u64 << 30].into_iter().all(|base| {
            mapping(hhdm + base).is_none()
                && mapping(hhdm + base + (2 << 20)) == Some((base + (2 << 20), super::MapFlags::RW))
                && BUDDY.lock().meta(base / PAGE_SIZE) == UNMANAGED
        })));
    free_block(block);
    ok
}

/// # Safety
/// The kernel owns all data needed after boot. All CPUs use kernel mappings
/// and stacks before bootloader frames are released.
pub unsafe fn reclaim_bootloader() -> u64 {
    reclaim(BOOTLOADER_PENDING)
}

/// # Safety
/// No ACPI consumer may retain a reference into firmware tables.
pub(super) unsafe fn reclaim_acpi() -> u64 {
    reclaim(ACPI_PENDING)
}

fn reclaim(pending: u8) -> u64 {
    let mut b = BUDDY.lock();
    let mut pages = 0;
    let mut from = 0;
    while let Some((start, p)) = b.next_run(from, pending) {
        from = p;
        crate::arch::smp_poll();
        #[cfg(target_arch = "x86_64")]
        {
            crate::arch::paging::check_allocator_range(
                crate::arch::paging::root_phys(),
                start * PAGE_SIZE,
                p * PAGE_SIZE,
            );
        }
        // Ownership has passed to the kernel. Poison before the buddy
        // writes its free-list links and before any allocation can reuse it.
        #[cfg(feature = "selftest")]
        unsafe { core::ptr::write_bytes(phys_to_virt(start * PAGE_SIZE), 0xA5, ((p - start) * PAGE_SIZE) as usize) };
        b.add_range(start, p);
        pages += p - start;
    }
    pages
}

#[cfg(feature = "selftest")]
pub fn test_conflicting_ranges() -> bool {
    let entry = |base, length, kind| MemmapEntry { base, length, kind };
    let map = [
        entry(1, 8 * PAGE_SIZE, MEMMAP_USABLE),
        entry(2 * PAGE_SIZE + 1, 1, limine::MEMMAP_RESERVED),
        entry(4 * PAGE_SIZE, 2 * PAGE_SIZE, MEMMAP_ACPI_RECLAIMABLE),
        entry(5 * PAGE_SIZE, PAGE_SIZE, MEMMAP_BOOTLOADER_RECLAIMABLE),
        entry(7 * PAGE_SIZE, 0, limine::MEMMAP_RESERVED),
    ];
    let allowed = |candidate: &MemmapEntry| {
        let mut frames = 0;
        eligible_ranges(candidate, map.iter().copied(), |start, end| {
            frames |= ((1u64 << end) - 1) ^ ((1u64 << start) - 1);
        }, |_, _| {});
        frames
    };
    allowed(&map[0]) == 0b1100_1010 && allowed(&map[2]) == 0 && allowed(&map[3]) == 0
}

/// Memory with large holes takes bytes for its pages alone, and every page finds its own byte (DOS-118).
#[cfg(feature = "selftest")]
pub fn test_banks() -> bool {
    const MIB: u64 = (1 << 20) / PAGE_SIZE;
    const GIB: u64 = 1024 * MIB;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::println!("  banks: {what}");
        }
        ok &= good;
    };
    let build = |ranges: &[(u64, u64)]| {
        let mut banks = Banks::empty();
        for &(start, end) in ranges {
            banks.add(start, end);
        }
        banks
    };
    // Every bank is whole blocks, they are apart and in order, and the bytes of one begin where those of the one before end.
    let sound = |banks: &Banks| {
        let mut at = 0;
        banks.all().iter().all(|bank| {
            let good = bank.start < bank.end && bank.start % BLOCK == 0 && bank.end % BLOCK == 0 && bank.at == at;
            at += bank.end - bank.start;
            good
        }) && banks.all().windows(2).all(|two| two[0].end < two[1].start) && at == banks.bytes()
    };

    // A server: 2 GiB, 14 GiB above 4 GiB, and a bank at 1 TiB with a page too many at each end.
    let ranges = [(1, 2 * GIB), (4 * GIB, 18 * GIB), (1024 * GIB - 1, 1040 * GIB + 1)];
    let server = build(&ranges);
    check("three banks", server.count == 3 && sound(&server));
    check("32 GiB take 8 MiB and not 260", server.bytes() == 32 * GIB + 2 * BLOCK);
    check("the holes have none", [2 * GIB, 4 * GIB - 1, 18 * GIB, 1000 * GIB, 1040 * GIB + BLOCK, u64::MAX]
        .iter().all(|&pfn| server.index(pfn).is_none()));
    check("a byte each", server.index(0) == Some(0) && server.index(4 * GIB) == Some(2 * GIB)
        && server.index(1024 * GIB) == Some(16 * GIB + BLOCK) && server.index(1040 * GIB) == Some(32 * GIB + BLOCK));
    let [a, b, c] = ranges;
    check("in any order", build(&[c, a, b, a]).all() == server.all());

    check("no memory", build(&[(5, 5)]).count == 0 && Banks::empty().index(0).is_none());
    check("a small hole", build(&[(0, MIB), (40 * MIB, 50 * MIB)]).count == 1);
    check("what is between joins both", build(&[(0, GIB), (2 * GIB, 3 * GIB), (GIB, 2 * GIB)]).count == 1);

    // More stretches than banks, from the top down: all pages still have a byte of their own.
    let mut many = Banks::empty();
    let place = |i: u64| i * i * GIB;
    for i in (1..=40).rev() {
        many.add(place(i), place(i) + GIB / 2);
        check("sound while it fills", sound(&many));
    }
    check("all banks", many.count == MAX_BANKS);
    check("every page", (1..=40).all(|i| many.index(place(i)).is_some() && many.index(place(i) + GIB / 2 - 1).is_some()));
    check("the largest holes are left out", many.index(place(40) - GIB).is_none() && many.index(place(2) - GIB).is_some());
    ok
}

/// Första fysiska adressen ovanför allt minne som allokatorn hanterar.
pub fn max_phys() -> u64 {
    BUDDY.lock().frames * PAGE_SIZE
}

/// Vad allokatorn vet om en fysisk sida (för självtest och felsökning).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub enum PageState {
    Free,
    Allocated,
    /// Bootladdarens minne som ännu inte återtagits.
    Reclaimable,
    /// Inte i allokatorn (kärnan, metadatan, reserverat, utanför RAM).
    Unmanaged,
}

#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn page_state(phys: u64) -> PageState {
    let b = BUDDY.lock();
    let pfn = phys / PAGE_SIZE;
    if pfn >= b.frames {
        return PageState::Unmanaged;
    }
    match b.meta(pfn) {
        UNMANAGED | BOOT_DENIED => PageState::Unmanaged,
        ACPI_PENDING | BOOTLOADER_PENDING => PageState::Reclaimable,
        m if m <= MAX_ORDER as u8 || m == FREE_TAIL => PageState::Free,
        _ => PageState::Allocated,
    }
}

/// Ett ägt block om 2^order sammanhängande fysiska sidor. Går inte att
/// kopiera. Lämnas tillbaka med `free_block`, eller lämnar ifrån sig
/// ägarskapet med `into_raw`.
#[must_use = "a block dropped without free_block leaks"]
pub struct PhysicalBlock {
    phys: u64,
    order: u8,
}

impl PhysicalBlock {
    pub fn phys(&self) -> u64 {
        self.phys
    }

    pub fn order(&self) -> usize {
        self.order as usize
    }

    /// Lämna ifrån sig ägarskapet, t.ex. till en mappning eller sidtabell.
    /// Tillbaka med `free_raw` med samma storlek.
    pub fn into_raw(self) -> u64 {
        // Ingen Drop att hoppa över: värdet förbrukas, adressen lämnas ut.
        let PhysicalBlock { phys, .. } = self;
        phys
    }
}

/// Allokera 2^order sammanhängande, nollställda sidor.
pub fn alloc_block(order: usize) -> Option<PhysicalBlock> {
    alloc_block_for(Account::Kernel, order)
}

/// 2^order zeroed pages in a row for `account`.
pub fn alloc_block_for(account: Account, order: usize) -> Option<PhysicalBlock> {
    if order > MAX_ORDER {
        return None;
    }
    #[cfg(feature = "selftest")]
    if super::heap::step_fault::fails() {
        return None;
    }
    let pfn = BUDDY.lock().alloc(order, account);
    let Some(pfn) = pfn else {
        if account == Account::Apps {
            // The program is told, and it says nothing about the system.
            return None;
        }
        let free = available(account);
        use crate::event::{Event, EventId, Key, Severity};
        Event::new(EventId::MemoryAllocationFailed, Severity::Error)
            .with(Key::Requested, PAGE_SIZE << order)
            .with(Key::Available, free * PAGE_SIZE)
            .emit();
        return None;
    };
    let phys = pfn * PAGE_SIZE;
    unsafe { core::ptr::write_bytes(phys_to_virt(phys), 0, (PAGE_SIZE << order) as usize) };
    Some(PhysicalBlock { phys, order: order as u8 })
}

/// Allocate a naturally aligned, zeroed block wholly below 4 GiB, for `account`.
pub fn alloc_dma32(account: Account, order: usize) -> Option<PhysicalBlock> {
    if order > MAX_ORDER {
        return None;
    }
    let pfn = BUDDY.lock().alloc_dma32(order, account)?;
    let phys = pfn * PAGE_SIZE;
    // SAFETY: the allocator owns the entire block and has not published it.
    unsafe { core::ptr::write_bytes(phys_to_virt(phys), 0, (PAGE_SIZE << order) as usize) };
    Some(PhysicalBlock { phys, order: order as u8 })
}

/// `pages` of memory in one piece, all of it below the address `below`. It is never given back, and not zeroed. For the
/// start, before the memory is in small pieces.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub fn set_aside(pages: u64, below: u64) -> Option<u64> {
    Some(BUDDY.lock().alloc_run(pages.div_ceil(1 << MAX_ORDER), below / PAGE_SIZE, Account::Kernel)? * PAGE_SIZE)
}

/// En nollställd sida.
pub fn alloc() -> Option<PhysicalBlock> {
    alloc_for(Account::Kernel)
}

/// A zeroed page for `account`.
pub fn alloc_for(account: Account) -> Option<PhysicalBlock> {
    alloc_block_for(account, 0)
}

/// Pages that will be there when they are needed. Dropping it gives back those that were not taken.
pub struct Promise {
    pages: u64,
    account: Account,
    /// They will be pages that can be stowed.
    pageable: bool,
    /// So many of them are in [`PAGEABLE`] without an entry in the program's tables that counts them, since they are on their way there.
    /// The tables for them are made meanwhile, and must not be refused because of them.
    coming: u64,
}

impl Promise {
    /// Of no pages. Those that are added are for `account`.
    pub const fn new(account: Account) -> Self {
        Self { pages: 0, account, pageable: false, coming: 0 }
    }

    /// Like `new`, for a program's own pages, which can be stowed if it is an ordinary one.
    pub const fn of_program(account: Account) -> Self {
        Self { pages: 0, account, pageable: matches!(account, Account::Apps), coming: 0 }
    }

    pub fn account(&self) -> Account {
        self.account
    }

    /// Promise so many more pages. False, and nothing changed, if there are not that many.
    #[must_use]
    pub fn add(&mut self, pages: u64) -> bool {
        let mut b = BUDDY.lock();
        let ok = b.promise(pages, self.account, self.pageable);
        if ok {
            self.pages += pages;
            if self.pageable {
                self.coming += pages;
                can_be_stowed(pages);
            }
        }
        ok
    }

    /// `pages` of these, on their own.
    pub fn split(&mut self, pages: u64) -> Promise {
        self.pages -= pages;
        let mut split = self.split_taken(pages);
        split.pages = pages;
        split
    }

    /// The same of pages that were taken, and get their entries now: a promise of none, which only knows of them.
    pub fn split_taken(&mut self, pages: u64) -> Promise {
        let coming = self.coming.min(pages);
        self.coming -= coming;
        Promise { pages: 0, account: self.account, pageable: self.pageable, coming }
    }

    /// An entry counts one of the pages from now on. `false`: none was on its way.
    pub fn arrived(&mut self) -> bool {
        let one = self.coming > 0;
        self.coming -= u64::from(one);
        one
    }

    /// No more entries come.
    pub fn settle(&mut self) {
        cannot_be_stowed(core::mem::take(&mut self.coming));
    }

    /// Add those of `other`, which is for the same account.
    pub fn join(&mut self, mut other: Promise) {
        assert!(self.account == other.account, "frame: a promise to another account");
        self.pages += core::mem::take(&mut other.pages);
        self.coming += core::mem::take(&mut other.coming);
    }

    /// One of the pages, zeroed. `None` if none is left of this promise, or if one has to be made free first, which only happens
    /// when `plenty` says no.
    pub fn take(&mut self) -> Option<PhysicalBlock> {
        self.take_above(0)
    }

    /// The same for who can wait, and so leaves what others need that cannot: not when `plenty` says no.
    pub fn take_if_plenty(&mut self) -> Option<PhysicalBlock> {
        self.take_above(if swaps() { plenty_for(self.account) } else { 0 })
    }

    fn take_above(&mut self, floor: u64) -> Option<PhysicalBlock> {
        let left = self.pages.checked_sub(1)?;
        let mut b = BUDDY.lock();
        if b.free < floor {
            return None;
        }
        let pfn = b.alloc_promised(self.account)?;
        drop(b);
        self.pages = left;
        let phys = pfn * PAGE_SIZE;
        // SAFETY: the allocator owned the page and nobody else has it yet.
        unsafe { core::ptr::write_bytes(phys_to_virt(phys), 0, PAGE_SIZE as usize) };
        Some(PhysicalBlock { phys, order: 0 })
    }

    /// [`LARGE_PAGE`] of them that make up one large page, zeroed. The address of the first: each is given back by itself, with
    /// [`free_raw`]. `None`, and nothing taken, if too few are left or the free memory is in smaller pieces.
    pub fn take_large(&mut self) -> Option<u64> {
        let left = self.pages.checked_sub(LARGE_PAGE)?;
        let phys = BUDDY.lock().alloc_promised_row(LARGE_PAGE.ilog2() as usize, self.account)? * PAGE_SIZE;
        self.pages = left;
        // SAFETY: as in `take`.
        unsafe { core::ptr::write_bytes(phys_to_virt(phys), 0, (LARGE_PAGE * PAGE_SIZE) as usize) };
        Some(phys)
    }

    pub fn is_empty(&self) -> bool {
        self.pages == 0
    }

    /// The page at `phys`, which was taken from a promise, is free again, and promised again: what it held is stowed.
    pub fn stow(&mut self, phys: u64) {
        let mut b = BUDDY.lock();
        let pfn = phys / PAGE_SIZE;
        assert!(b.meta(pfn) == self.account.head(0), "frame: a page that cannot be stowed");
        b.free(pfn, 0);
        b.promised += 1;
        self.pages += 1;
    }

    /// Like `stow`, but the page itself keeps what it held, and is one of the pool's from now on.
    pub fn keep_in_pool(&mut self, phys: u64) {
        let mut b = BUDDY.lock();
        let pfn = phys / PAGE_SIZE;
        assert!(b.meta(pfn) == self.account.head(0), "frame: a page that cannot be stowed");
        b.set_meta(pfn, Account::Kernel.head(0));
        b.charge(Account::Kernel, 1);
        b.promised += 1;
        POOL.fetch_add(1, Ordering::AcqRel);
        self.pages += 1;
    }

    /// Give back so many of the pages that were not taken. Any others have their entries.
    pub fn give_back(&mut self, pages: u64) {
        self.settle();
        self.pages -= pages;
        BUDDY.lock().give_back(pages, self.account);
    }

    #[cfg(feature = "selftest")]
    pub fn pages(&self) -> u64 {
        self.pages
    }
}

impl Drop for Promise {
    fn drop(&mut self) {
        self.give_back(self.pages);
    }
}

/// Lämna tillbaka ett block.
pub fn free_block(block: PhysicalBlock) {
    let order = block.order();
    // SAFETY: blocket ägdes av `block`, som tas här.
    unsafe { free_raw(block.into_raw(), order) }
}

/// One more owner for a page that was handed out with `into_raw`: each gives it back with `free_raw`.
/// `writes`: the owner that shares it may write to it, and so may the new one, but only after `own`.
/// Without `writes`, each owner has to ask `let_write` before it may.
#[must_use]
pub fn share(phys: u64, writes: bool) -> Shared {
    BUDDY.lock().share(phys / PAGE_SIZE, writes)
}

/// A page with the contents of the one at `phys`, for one more owner when `share` says `Full`. `None` if there is no
/// memory for it. The caller sees to it that nobody writes to the page meanwhile, and that it is not freed.
pub fn copy_of(phys: u64) -> Option<PhysicalBlock> {
    let copy = alloc_block_for(Account::Apps, 0)?;
    // SAFETY: nobody else has the new page yet, and the caller answers for the old one.
    unsafe { core::ptr::copy_nonoverlapping(phys_to_virt(phys), phys_to_virt(copy.phys), PAGE_SIZE as usize) };
    Some(copy)
}

/// How many pages `let_write` needs for the page at `phys`, if nobody else shares it or lets go of it meanwhile.
pub fn copies_missing(phys: u64) -> u64 {
    BUDDY.lock().copies_missing(phys / PAGE_SIZE)
}

/// An owner of the page at `phys` wants the right to write to it, with `own`. The copies that the owners may need
/// from now on are taken from `promise`, or promised now if it has too few. False, and nothing changed, if there is
/// no memory for them.
///
/// The number of owners, the kind of page and the promise change together, with the lock held. So of two owners
/// that ask, the first one promises for both, and an owner that comes meanwhile is counted.
#[must_use]
pub fn let_write(phys: u64, promise: &mut Promise) -> bool {
    assert!(promise.account == Account::Apps, "frame: a shared page of another account");
    let mut b = BUDDY.lock();
    let pfn = phys / PAGE_SIZE;
    let missing = b.copies_missing(pfn);
    if missing == 0 {
        return true;
    }
    let had = missing.min(promise.pages);
    if !b.promise(missing - had, Account::Apps, true) {
        return false;
    }
    can_be_stowed(missing);
    promise.pages -= had;
    let kind = b.meta(pfn) - READ_BY_2 + COPIED_BY_2;
    b.set_meta(pfn, kind);
    true
}

/// Whether the page at `phys` has several owners. If not, an owner that asks can rely on it: only it
/// can add one.
pub fn is_shared(phys: u64) -> bool {
    BUDDY.lock().is_shared(phys / PAGE_SIZE)
}

/// Whether the page at `phys` is of the memory for ordinary programs. The caller is one of its owners.
pub fn is_for_apps(phys: u64) -> bool {
    let b = BUDDY.lock();
    let pfn = phys / PAGE_SIZE;
    b.meta(pfn) == ONE_OWNER || b.is_shared(pfn)
}

/// An owner of the page at `phys` wants to write to it. `None` if it has no other owner: write. Else
/// a copy, which only the caller has and which counts as one that can be stowed, and `phys` has one owner less.
///
/// The copy is made with the lock held. Without it the owner that is left could write to the page, or
/// free it, before the copy is complete.
pub fn own(phys: u64) -> Option<PhysicalBlock> {
    let mut b = BUDDY.lock();
    match b.leave(phys / PAGE_SIZE)? {
        Left::Copied => {}
        // The copy would be made of a page that somebody else was promised.
        Left::Read => panic!("frame: a write to a page that nobody may write to"),
    }
    // `share` or `let_write` promised it.
    let copy = b.alloc_promised(Account::Apps).expect("a promised page") * PAGE_SIZE;
    // SAFETY: the allocator owned the new page and nobody else has it yet. The old one is allocated,
    // and has nobody who may write to it.
    unsafe { core::ptr::copy_nonoverlapping(phys_to_virt(phys), phys_to_virt(copy), PAGE_SIZE as usize) };
    Some(PhysicalBlock { phys: copy, order: 0 })
}

/// Lämna tillbaka ett block som lämnats ut med `into_raw`.
///
/// # Safety
/// `phys` och `order` ska komma från ett `PhysicalBlock` som lämnats ut med
/// `into_raw`, och ingen får använda sidorna efteråt. Dubbel frigöring, fel
/// storlek och adresser som inte är början på ett allokerat block upptäcks
/// och stoppar kärnan, men att sidorna fortfarande används av någon annan
/// kan allokatorn inte se.
pub unsafe fn free_raw(phys: u64, order: usize) {
    let mut b = BUDDY.lock();
    let pfn = phys / PAGE_SIZE;
    if !phys.is_multiple_of(PAGE_SIZE) {
        drop(b);
        crate::panic::bug(crate::panic::Bug::FrameInvalid);
    }
    if order == 0
        && pfn < b.frames
        && let Some(left) = b.leave(pfn)
    {
        // The others keep it, and need one copy less.
        if let Left::Copied = left {
            b.give_back(1, Account::Apps);
            cannot_be_stowed(1);
        }
        return;
    }
    let account = match b.check_free(pfn, order) {
        Ok(account) => account,
        Err(bug) => {
            drop(b);
            crate::panic::bug(bug);
        }
    };
    b.uncharge(account, 1 << order);
    b.free(pfn, order);
}

#[cfg(feature = "selftest")]
pub fn boot_excluded_pages() -> u64 {
    let b = BUDDY.lock();
    b.banks.bytes().div_ceil(PAGE_SIZE) + b.boot_denied
}

/// (totalt antal sidor, lediga sidor)
pub fn stats() -> (u64, u64) {
    let b = BUDDY.lock();
    (b.total, b.free)
}

/// How many more pages `account` can have.
pub fn available(account: Account) -> u64 {
    BUDDY.lock().available(account)
}

/// The free pages, a moment ago.
pub fn free_now() -> u64 {
    FREE.load(Ordering::Acquire)
}

/// Whether a promised page can be taken for `account` with a space's lock held, which every caller asks first. Else it lets go of the
/// lock and waits (`stow::room`).
pub fn plenty(account: Account) -> bool {
    !swaps() || free_now() >= plenty_for(account)
}

fn plenty_for(account: Account) -> u64 {
    if account == Account::Apps { APPS_FLOOR } else { TRUSTED_FLOOR }
}

/// How many pages must be free before somebody who waits for `pages` goes on. Toren's own programs wait as little as can be: some
/// of them serve the disk.
pub fn wanted_for(account: Account, pages: u64) -> u64 {
    pages + if account == Account::Apps { 2 * FLOOR } else { TRUSTED_FLOOR }
}

/// Whether more may be promised than there is: there is a disk to swap to, or there was one.
pub fn swaps() -> bool {
    OVER.load(Ordering::Relaxed)
}

/// The disk has room for `pages` from now on.
pub fn set_swap(pages: u64) {
    if pages > 0 {
        OVER.store(true, Ordering::Release);
    }
    SWAP.store(pages, Ordering::Release);
}

pub fn swap() -> u64 {
    SWAP.load(Ordering::Acquire)
}

/// Pages that hold stowed ones.
pub fn pool() -> u64 {
    POOL.load(Ordering::Acquire)
}

/// A page for the pool, not zeroed in any useful way. It may take from what is kept for promises: it is how more becomes free.
pub fn alloc_for_pool() -> Option<u64> {
    let mut b = BUDDY.lock();
    if b.free <= POOL_FLOOR {
        return None;
    }
    let pfn = b.take(0, Account::Kernel)?;
    POOL.fetch_add(1, Ordering::AcqRel);
    Some(pfn * PAGE_SIZE)
}

/// A page for the store's records, which it keeps. What the disk has room for was counted without these (`stow::attach`), so nobody has to
/// be asked.
pub fn alloc_for_records() -> Option<u64> {
    let mut b = BUDDY.lock();
    if b.free <= ABOUT_TO {
        return None;
    }
    Some(b.take(0, Account::Kernel)? * PAGE_SIZE)
}

/// Give back a page of the pool.
///
/// # Safety
/// It is one, and nobody uses it after this.
pub unsafe fn free_from_pool(phys: u64) {
    POOL.fetch_sub(1, Ordering::AcqRel);
    // SAFETY: as the caller says.
    unsafe { free_raw(phys, 0) };
}

/// Whether the tables of this processor's programs count their pages that can be stowed. Elsewhere none can (`Cold` in aarch64's paging.rs), and
/// [`PAGEABLE`] stays 0: nobody would take away what the allocator itself counts when it copies a shared page.
const STOWS: bool = cfg!(target_arch = "x86_64");

/// So many more pages of ordinary programs can be stowed from now on.
pub fn can_be_stowed(pages: u64) {
    if STOWS {
        PAGEABLE.fetch_add(pages, Ordering::AcqRel);
    }
}

/// So many fewer.
pub fn cannot_be_stowed(pages: u64) {
    if STOWS {
        PAGEABLE.fetch_sub(pages, Ordering::AcqRel);
    }
}

/// Whether so many pages of ordinary programs can be made such that they cannot be stowed.
pub fn may_fix(pages: u64) -> bool {
    !swaps() || room_for_fixed(Account::Apps) >= pages
}

/// How many more pages for `account` can be such that they have to stay in memory: as many as are `available`, without a disk to swap to.
pub fn room_for_fixed(account: Account) -> u64 {
    BUDDY.lock().room_for_fixed(account)
}

/// `f` with a disk that has room for `pages`, which nobody may use.
#[cfg(feature = "selftest")]
pub fn with_swap<T>(pages: u64, f: impl FnOnce() -> T) -> T {
    let before = (swap(), swaps());
    set_swap(pages);
    let result = f();
    set_swap(before.0);
    OVER.store(before.1, Ordering::Release);
    result
}

/// More has been promised than there is, and no disk to swap to: it has failed. Then even the kernel gets nothing until programs end. Half of what
/// is kept for the kernel and Toren's own programs has to be there again.
pub fn owes() -> bool {
    let b = BUDDY.lock();
    let kept = b.reserve.kernel + b.reserve.trusted.saturating_sub(b.charged[Account::Trusted as usize]);
    swaps() && swap() == 0 && b.promised + kept / 2 > b.free + pool()
}

/// Like `available` for ordinary programs, but only what is in memory: for what is not worth stowing anything else for.
pub fn spare() -> u64 {
    let b = BUDDY.lock();
    let available = b.available(Account::Apps);
    if swaps() { available.min(b.free.saturating_sub(b.reserve.kernel)) } else { available }
}

/// The free pages that an allocation can get, of all there are.
pub fn unpromised() -> u64 {
    let b = BUDDY.lock();
    b.free.min(b.available(Account::Kernel))
}

/// How many of the free pages belong to a [`Promise`].
pub fn promised() -> u64 {
    BUDDY.lock().promised
}

/// What the accounts have: pages in use, and those promised.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Charged {
    pub kernel: u64,
    pub trusted: u64,
    pub apps: u64,
    /// The most that `trusted` has been.
    pub trusted_peak: u64,
}

pub fn charged() -> Charged {
    let b = BUDDY.lock();
    let [kernel, trusted, apps] = b.charged;
    Charged { kernel, trusted, apps, trusted_peak: b.trusted_peak }
}

/// Whether every page is either free or in one account. A promised page is both.
#[cfg(feature = "selftest")]
pub fn accounts_add_up() -> bool {
    let b = BUDDY.lock();
    b.charged.iter().sum::<u64>() + b.free - b.promised == b.total
}

/// Antal lediga block per storlek, för `mem -v`.
pub fn free_blocks() -> [u64; MAX_ORDER + 1] {
    let b = BUDDY.lock();
    let mut out = [0; MAX_ORDER + 1];
    for (k, slot) in out.iter_mut().enumerate() {
        for heads in &b.heads {
            let mut p = heads[k];
            while p != NONE {
                *slot += 1;
                p = unsafe { (*node(p)).next };
            }
        }
    }
    out
}


#[cfg(feature = "selftest")]
pub fn test_dma32_zone_choice() -> bool {
    // Exercise the selector without changing the live allocator inventory.
    let mut buddy = Buddy::empty();
    let low = DMA32_END_PFN - 1;
    let high = DMA32_END_PFN;
    buddy.heads[LOW][0] = low;
    buddy.heads[HIGH][MAX_ORDER] = high;
    let prefers_high = buddy.find_general_block(0) == Some((high, MAX_ORDER));

    buddy.heads[HIGH][MAX_ORDER] = NONE;
    let falls_back = buddy.find_general_block(0) == Some((low, 0));
    let rejects_small = buddy.find_general_block(1).is_none();
    // Page 0 is not in the live allocator: to drivers its address means "no memory".
    let without_zero = BUDDY.lock().meta(0) == UNMANAGED;
    prefers_high && falls_back && rejects_small && without_zero
}

/// A promise holds against every other allocation, up to the last free page. Uses an allocator of its own, over
/// 16 pages of this one, so that nobody else runs out of memory meanwhile.
#[cfg(feature = "selftest")]
pub fn test_promise() -> bool {
    const ORDER: usize = 4;
    const PAGES: u64 = 1 << ORDER;
    let Some(block) = alloc_block(ORDER) else { return false };
    let first = block.phys() / PAGE_SIZE;
    // The block and its buddy, which is not in this allocator.
    let base = first & !(2 * PAGES - 1);
    let mut meta = [UNMANAGED; 2 * PAGES as usize];
    let mut banks = Banks::empty();
    // Not whole blocks as in the real one: nothing outside these pages is looked at, as they are not free.
    banks.list[0] = Bank { start: base, end: base + 2 * PAGES, at: 0 };
    banks.count = 1;
    let mut b = Buddy { meta: meta.as_mut_ptr(), banks, frames: base + 2 * PAGES, ..Buddy::empty() };
    b.add_range(first, first + PAGES);
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::println!("  promise: {what}");
        }
        ok &= good;
    };
    check("more than there is", !b.promise(PAGES + 1, Account::Apps, true) && b.promised == 0);
    check("some", b.promise(PAGES - 3, Account::Apps, true));
    check("more than is left", !b.promise(4, Account::Apps, true) && b.promised == PAGES - 3);
    check("a block that would break it", b.alloc(2, Account::Apps).is_none() && b.free == PAGES);
    let other = b.alloc(1, Account::Apps);
    check("a block that fits", other.is_some());
    check("the rest", b.promise(1, Account::Apps, true));
    check("one page more", b.alloc(0, Account::Apps).is_none());
    check("one page more for a device", b.alloc_dma32(0, Account::Trusted).is_none());
    let mut taken = [0u64; PAGES as usize - 2];
    for slot in &mut taken {
        // 0 is never a page of this block.
        *slot = b.alloc_promised(Account::Apps).unwrap_or(0);
    }
    check("every promised page", taken.iter().all(|pfn| (first..first + PAGES).contains(pfn)));
    check("nothing is left", b.free == 0 && b.promised == 0 && !b.promise(1, Account::Apps, true));
    for pfn in taken {
        b.free(pfn, 0);
    }
    if let Some(pfn) = other {
        b.free(pfn, 1);
    }
    check("the account", b.charged == [0, 0, PAGES]);
    check("all came back in one block", b.heads[zone(first)][ORDER] == first && b.free == PAGES);
    free_block(block);

    // The real one: what is taken, given back and dropped.
    let before = promised();
    let mut promise = Promise::new(Account::Apps);
    check("an empty promise has nothing", promise.take().is_none());
    check("too much", !promise.add(u64::MAX) && promise.pages() == 0);
    check("ten", promise.add(10) && promised() == before + 10);
    let page = promise.take();
    check("a taken page is promised no more", promised() == before + 9 && promise.pages() == 9);
    // SAFETY: the page is ours, and mapped in the kernel's direct map.
    let zeroed = page.as_ref().is_some_and(|page| unsafe {
        core::slice::from_raw_parts(phys_to_virt(page.phys()), PAGE_SIZE as usize).iter().all(|b| *b == 0)
    });
    check("it is zeroed", zeroed);
    if let Some(page) = page {
        free_block(page);
    }
    promise.give_back(4);
    check("given back", promised() == before + 5);
    drop(promise);
    check("dropped", promised() == before);
    ok
}
