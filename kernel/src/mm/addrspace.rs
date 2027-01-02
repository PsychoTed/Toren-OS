//! Adressrymder per process (0.4).
//!
//! En `AddressSpace` är en egen användarhalva (lägre halvan, under
//! `arch::paging::USER_END`) med kärnhalvan gemensam för alla. Den delas av
//! trådarna i en process via `Arc`, och försvinner när sista tråden städats
//! bort (`sched::reap`).
//!
//! **Lås och livslängd (ersätter DOS-014:s antagande).** Fram till 0.3 läste
//! `paging::translate` alla tabeller utan lås, vilket bara var sunt för att
//! inga tabeller någonsin frigjordes. Användarhalvans tabeller frigörs nu när
//! rymden försvinner, så:
//!
//! - Kärnhalvan: oförändrat. Tabellerna frigörs aldrig, PML4-posterna är
//!   frysta efter uppstarten, och `paging::translate` läser utan lås, men
//!   svarar bara för kärnhalvan.
//! - Användarhalvan: tabellerna (`UserTables`) nås **bara** genom `tables`,
//!   ett lås per rymd. `translate`, `map` och `unmap` tar låset, så ingen
//!   läsare kan följa en pekare till en tabell som frigörs samtidigt.
//!   Tabellerna frigörs bara i `Drop`, när ingen `Arc` finns kvar, och då
//!   kan ingen annan heller hålla låset.
//! - **Ingen kärna har roten laddad när den frigörs.** `active` är en mask
//!   över kärnor som har rymden i CR3. Schemaläggaren sätter bit för den nya
//!   rymden innan CR3 byts och nollar den gamla efteråt (under sitt lås).
//!   Utan PCID tömmer bytet alla icke-globala TLB-poster och
//!   sidtabellscacher, så en kärna som lämnat rymden har inget kvar av den.
//!   `Drop` kontrollerar att masken är 0 (`address_space_active` annars).
//! - **TLB vid `unmap`:** posten tas bort under låset, sedan TLB-shootdown
//!   till kärnorna i `active` (`forget`), och först därefter lämnas sidan
//!   tillbaka.
//!
//! Låsordning: `tables` → `mm::frame`. Aldrig schemaläggarens lås samtidigt.
//!
//! Användarminne nås från kärnan bara via HHDM, med rymdens lås hållet
//! (`copy_from_user`, `copy_to_user`). SMAP är på hela tiden; kärnan sätter
//! aldrig AC (`stac`).

use super::frame::{self, Account, PhysicalBlock, Promise};
use super::memobj::{CreateError, MemObject, PageSet, Part};
use super::tryarc::TryArc;
use super::{MapError, MapFlags, PAGE_SIZE, Search, given_back, stow};
use crate::arch::paging::{Access, Cold, Removed, Share, USER_END, UserPage, UserTables};
use crate::sync::Mutex;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Lägsta adress som får mappas i användarhalvan (64 KiB, som Linux
/// `mmap_min_addr`): en nollpekare plus en liten förskjutning hamnar aldrig
/// på en mappad sida.
pub const USER_MIN: u64 = 0x1_0000;

/// Exclusive end of a range wholly within the mappable user address space.
pub(crate) fn user_range_end(addr: u64, len: u64) -> Option<u64> {
    let end = addr.checked_add(len)?;
    (addr >= USER_MIN && end <= USER_END).then_some(end)
}

/// Exclusive end of `pages` whole pages (at least one) from `virt`, all mappable for a program.
fn page_range(virt: u64, pages: u64) -> Option<u64> {
    let end = user_range_end(virt, pages.checked_mul(PAGE_SIZE)?)?;
    (pages > 0 && virt.is_multiple_of(PAGE_SIZE)).then_some(end)
}

/// Längsta kopiering till eller från användarminne i ett anrop (64 KiB): låset
/// hålls under kopieringen, så den ska vara kort.
pub const MAX_USER_COPY: usize = 64 * 1024;

/// How many pages a program gets at a time when it touches new memory from the
/// start to the end (`AddressSpace::touch`). With 1, filling 2 MiB in QEMU took
/// a quarter longer than with memory that is there from the start.
pub const TOUCH_AHEAD: u64 = 8;

/// Varför `map_new` vägrades. Inget är mappat när ett fel returneras.
#[derive(Debug)]
#[allow(dead_code)] // fälten läses genom `Debug`
pub enum MapNewError {
    /// Ojusterad adress, 0 sidor, utanför `USER_MIN..USER_END` eller överflöd.
    BadRange,
    /// Rymden skulle få fler sidor än gränsen.
    Quota,
    /// Inga fysiska sidor kvar.
    NoMemory,
    /// En sida i intervallet var redan mappad, eller W^X (`WriteAndExecute`).
    Map(MapError),
}

/// Varför en kopiering till eller från användarminne vägrades. Inget har
/// kopierats när ett fel returneras.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UserCopyError {
    /// Utanför användarhalvan, under `USER_MIN`, eller adress + längd flödar över.
    BadRange,
    /// Längre än `MAX_USER_COPY`.
    TooLong,
    /// Någon sida saknas, eller är inte skrivbar för programmet (vid skrivning).
    NotMapped,
}

pub struct AddressSpace {
    tables: Mutex<UserTables>,
    /// Rotens fysiska adress (ändras aldrig), för CR3 utan lås.
    root: u64,
    /// Whom its memory is for: its pages, their tables and the memory objects that its process creates.
    account: Account,
    /// Kärnor som har rymden laddad (bit = kärnindex).
    active: AtomicU64,
    /// Sidor som rymden äger. Ökas under låset (`map`, `map_new`) och
    /// minskas efter att låset släppts (`unmap`), så under låset är värdet
    /// aldrig lägre än det verkliga: kvoten i `map_new` kan bara vara för
    /// sträng ett ögonblick, aldrig för generös (DOS-031).
    pages: AtomicU64,
    /// Pages of the memory objects this space's process created and that
    /// still exist (`mm::memobj`): counted in its quota, also while another
    /// process holds them. Shared with the objects, which subtract
    /// themselves when they go.
    object_pages: Arc<AtomicU64>,
    /// In a trusted program's space: the pages of its objects in memory for ordinary programs (`create_object_for_apps`),
    /// counted in the same way, but not in its quota.
    object_pages_for_apps: Arc<AtomicU64>,
    /// The memory objects mapped here, with how many of their pages are
    /// mapped. Holds them alive until their last page here is unmapped (and
    /// shot down). Locked only with `tables` held (order `tables` →
    /// `shared` → an object's records). Dropped after `tables`, so the borrowed entries are gone
    /// first.
    shared: Mutex<alloc::vec::Vec<(TryArc<MemObject>, u64)>>,
    /// In a trusted program's space: its pages of the memory for ordinary programs (`map_to_lend`, `map_for_apps`). Not in `pages`.
    to_lend: AtomicU64,
    /// Those pages can be asked for (`given_back`): it has called `map_to_lend`.
    lends: AtomicBool,
}

/// The pages that a trusted program may have to lend, beside its budget: half of the machine's memory.
/// Nothing else comes out of this, so a fault elsewhere in the program still meets the budget.
pub fn most_to_lend() -> u64 {
    frame::stats().0 / 2
}

/// How much has to be left for ordinary programs when a trusted one that has `lent` pages to lend asks for more, of a machine with `total`.
/// The first of them help the most, so little has to be left. For the rest it is a quarter: the program that lends looks a few times a
/// second whether to give pages back, and until then nobody else can have them.
pub const fn left_beside(lent: u64, total: u64) -> u64 {
    let first = if total / 8 < (256 << 20) / PAGE_SIZE { total / 8 } else { (256 << 20) / PAGE_SIZE };
    if lent <= first { total / 16 } else { total / 4 }
}
const _: () = {
    let gib = (1 << 30) / PAGE_SIZE;
    assert!(left_beside(gib / 4, 16 * gib) == gib && left_beside(gib / 4 + 1, 16 * gib) == 4 * gib);
    assert!(left_beside(gib / 8, gib) == gib / 16 && left_beside(gib / 8 + 1, gib) == gib / 4);
};

/// The page tables for all of those pages (a 512th), and what the program that lends them remembers about each 64 KiB (less than
/// 256 bytes). They are its own.
pub const fn tables_to_lend(total: u64) -> u64 {
    total / 2 / 512 * 3
}

/// The pages that the objects of a trusted program may have in memory for ordinary programs: a quarter of the machine's memory.
pub fn most_in_objects() -> u64 {
    frame::stats().0 / 4
}

/// So much has to be left for ordinary programs when a trusted one asks for pages for their windows or files.
pub fn left_beside_lent() -> u64 {
    frame::stats().0 / 16
}

/// At most this many different memory objects mapped in one space.
pub const MAX_SHARED_OBJECTS: usize = crate::cap::MAX_MAPPED as usize;
/// The same for one of Toren's own programs.
const MOST_TRUSTED: usize = crate::cap::TRUSTED_MAPPED as usize;

/// Why `map_object` was refused. Nothing is mapped when it returns an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapObjectError {
    /// Unaligned address, outside `USER_MIN..USER_END` or overflow.
    BadRange,
    /// The page tables needed would exceed the quota, or the space already
    /// maps `MAX_SHARED_OBJECTS` objects, or no kernel memory.
    NoMemory,
    /// A page in the range was already mapped.
    Overlap,
    /// The mapping's capability was revoked meanwhile (`alive` said no).
    Revoked,
}

/// A call goes on in steps of this many pages (16 MiB), so that no lock is held, with interrupts off,
/// for longer than a step takes.
const STEP: u64 = 4096;
/// The most pages of one `map_filled` (1 MiB).
pub const MAX_FILLED: u64 = 256;

/// What somebody has to wait for, without a lock, before a page can be used.
enum Wait {
    /// So many free pages.
    ForRoom(u64),
    /// A stowed page that is on the disk.
    For(stow::NotHere),
}

/// Why `AddressSpace::protect` changed nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProtectError {
    /// Some page is not there, or its access cannot be changed.
    NotChangeable,
    NoMemory,
}

/// What the new pages of `map_step` hold, and their access.
#[derive(Clone, Copy)]
struct Filled {
    source: u64,
    access: Access,
}

/// How many pages have to be promised before the program with the tables `t` may write to `pages` pages from `virt`.
fn copies_missing(t: &UserTables, virt: u64, pages: u64) -> u64 {
    (0..pages).filter_map(|i| t.asks_to_write(virt + i * PAGE_SIZE)).map(frame::copies_missing).sum()
}

/// Before the program with the tables `t` gets the right to write to `pages` pages from `virt`: each copy that a write
/// may need is promised, with `promise` first.
///
/// The number of owners may have grown since `promise` was made, if one of the others was copied. So this can fail in
/// the middle. The pages before that have their promises then, which they do not need yet: they come back when
/// the owners let go of the pages.
fn let_write(t: &UserTables, virt: u64, pages: u64, promise: &mut Promise) -> Result<(), ProtectError> {
    let all = (0..pages).filter_map(|i| t.asks_to_write(virt + i * PAGE_SIZE)).all(|phys| frame::let_write(phys, promise));
    all.then_some(()).ok_or(ProtectError::NoMemory)
}

/// `pages` pages from `virt` in steps: the start and the number of pages of each.
fn steps(virt: u64, pages: u64) -> impl Iterator<Item = (u64, u64)> {
    (0..pages).step_by(STEP as usize).map(move |done| (virt + done * PAGE_SIZE, (pages - done).min(STEP)))
}

/// A core has its interrupts off for so many pages at a time.
const SHOOTDOWN_BATCH: u64 = 64;

impl AddressSpace {
    /// The space of an ordinary program.
    pub fn new() -> Result<Arc<AddressSpace>, MapError> {
        AddressSpace::new_for(Account::Apps)
    }

    /// A space whose memory is for `account`, which is not the kernel's.
    pub fn new_for(account: Account) -> Result<Arc<AddressSpace>, MapError> {
        let tables = UserTables::new(account)?;
        let root = tables.root();
        let object_pages = super::try_arc(AtomicU64::new(0)).map_err(|_| MapError::OutOfMemory)?;
        let object_pages_for_apps = super::try_arc(AtomicU64::new(0)).map_err(|_| MapError::OutOfMemory)?;
        super::try_arc(AddressSpace {
            tables: Mutex::new(tables),
            root,
            account,
            active: AtomicU64::new(0),
            pages: AtomicU64::new(0),
            object_pages,
            object_pages_for_apps,
            shared: Mutex::new(alloc::vec::Vec::new()),
            to_lend: AtomicU64::new(0),
            lends: AtomicBool::new(false),
        })
        .map_err(|_| MapError::OutOfMemory)
    }

    /// Mappa en ägd sida på `virt`. Rymden äger sidan efteråt. Vid fel får
    /// anroparen tillbaka den. W^X gäller (`WriteAndExecute`), och bara
    /// adresser i `USER_MIN..USER_END` godtas.
    pub fn map(&self, virt: u64, page: PhysicalBlock, flags: MapFlags) -> Result<(), (MapError, PhysicalBlock)> {
        if !(USER_MIN..USER_END).contains(&virt) || page.order() != 0 {
            return Err((MapError::InvalidRange, page));
        }
        let mut t = self.tables.lock();
        match t.map(virt, page.phys(), flags) {
            Ok(()) => {
                let _ = page.into_raw();
                self.pages.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(e) => Err((e, page)),
        }
    }

    /// Map `pages` new, zeroed pages from `virt`, all or nothing, with at most
    /// `limit` pages in the space afterwards (DOS-031).
    ///
    /// All the memory is promised first, so the call does not fail half way
    /// for lack of pages. Then it goes in steps, each with the quota's check,
    /// its mappings and what must be undone under **one** hold of the space's
    /// lock: two calls cannot both pass the quota and exceed it together, and
    /// only pages that the step mapped are removed again. A later step that
    /// fails also unmaps the steps before it. If another thread of the
    /// program has unmapped some of them meanwhile and mapped its own there,
    /// those go too.
    pub fn map_new(&self, virt: u64, pages: u64, flags: MapFlags, limit: u64) -> Result<(), MapNewError> {
        page_range(virt, pages).ok_or(MapNewError::BadRange)?;
        let mut promise = self.promise_new(virt, pages, limit)?;
        for (start, n) in steps(virt, pages) {
            // Somebody ended the program: it gets no answer.
            let step = if crate::process::ending() { Err(MapNewError::NoMemory) } else { self.map_step(start, n, flags, limit, &mut promise, None, false) };
            if step.is_err() {
                self.undo_steps(virt, start);
                return step;
            }
        }
        Ok(())
    }

    /// Like `map_new`, for at most `MAX_FILLED` pages that begin as a copy of the program's memory from
    /// `source`, and that no thread sees before they hold it (ADR-0061). The bytes are read once.
    ///
    /// The caller checks that the process may have new code before it asks for `ReadExecute`.
    pub fn map_filled(&self, virt: u64, pages: u64, source: u64, access: Access, limit: u64) -> Result<(), MapNewError> {
        if pages > MAX_FILLED {
            return Err(MapNewError::BadRange);
        }
        page_range(virt, pages).ok_or(MapNewError::BadRange)?;
        let mut promise = self.promise_new(virt, pages, limit)?;
        let flags = if access == Access::ReadWrite { MapFlags::RW } else { MapFlags::READ };
        self.map_step(virt, pages, flags, limit, &mut promise, Some(Filled { source, access }), false)
    }

    /// Like `map_filled`, to read, in memory for ordinary programs, so that it can be lent. A trusted program has a room of its own for such
    /// pages (`most_to_lend`), and gets none when little memory is left (`left_beside`).
    pub fn map_to_lend(&self, virt: u64, pages: u64, source: u64, limit: u64) -> Result<(), MapNewError> {
        if self.account == Account::Apps {
            return self.map_filled(virt, pages, source, Access::Read, limit);
        }
        if pages > MAX_FILLED {
            return Err(MapNewError::BadRange);
        }
        page_range(virt, pages).ok_or(MapNewError::BadRange)?;
        let mut promise = Promise::new(Account::Apps);
        let left = left_beside(self.to_lend.load(Ordering::Acquire) + pages, frame::stats().0).max(given_back::wanted());
        if frame::spare() < left.saturating_add(pages) || !promise.add(pages) {
            return Err(MapNewError::NoMemory);
        }
        self.to_lend.try_update(Ordering::AcqRel, Ordering::Acquire, |before| Some(before + pages).filter(|all| *all <= most_to_lend()))
            .map_err(|_| MapNewError::Quota)?;
        let mapped = self.map_step(virt, pages, MapFlags::READ, limit, &mut promise, Some(Filled { source, access: Access::Read }), true);
        if mapped.is_err() {
            self.to_lend.fetch_sub(pages, Ordering::AcqRel);
        } else {
            // From the first time on all of `to_lend` counts, also pages for windows that it may have.
            let before = self.lends.swap(true, Ordering::AcqRel);
            given_back::kept(if before { pages } else { self.to_lend.load(Ordering::Acquire) });
        }
        mapped
    }

    /// A memory object with `pages` pages of the program's own from `virt`, which it shares with them instead of having
    /// new ones (ADR-0066). The program can read the pages, and neither write nor run them, and they are of the memory
    /// for ordinary programs. No owner of a page ever sees what another writes (`own`), so nobody can change what the object holds.
    pub fn lend(&self, virt: u64, pages: u64, limit: u64) -> Result<TryArc<MemObject>, CreateError> {
        if pages > MAX_FILLED {
            // As for an object of new pages that is too big.
            return Err(CreateError::Quota);
        }
        page_range(virt, pages).ok_or(CreateError::BadSize)?;
        let (used, charge) = self.object_charge();
        let mut t = loop {
            let t = self.tables.lock();
            // What is stowed has to come back first, also if it held nothing but zeroes.
            let Some(away) = (0..pages).map(|i| virt + i * PAGE_SIZE).find(|v| t.untouched(*v)) else { break t };
            drop(t);
            if !self.touch(away, false, false) {
                return Err(CreateError::BadSize);
            }
        };
        let object = MemObject::lend(pages, charge, used, limit, |i| t.lend(virt + i * PAGE_SIZE));
        // Another thread may have closed the pages for writing just now, and some CPU not know it yet.
        self.forget(virt, pages);
        object
    }

    /// Map `part` of `object`, which `lend` made, from `virt`: to read, or as code. The program gets the pages as its
    /// own, as if it were a copy of the one that lent them (`copy`), and nothing here remembers the object.
    ///
    /// The caller checks that the process may have new code before it asks for `ReadExecute`.
    pub fn map_lent(&self, virt: u64, object: &MemObject, part: Part, access: Access, limit: u64) -> Result<(), MapNewError> {
        // A trusted program's own pages are never of the memory for others, except those that it has to lend.
        if !object.is_lent() || part.pages > MAX_FILLED || access == Access::ReadWrite || self.account != Account::Apps {
            return Err(MapNewError::BadRange);
        }
        page_range(virt, part.pages).ok_or(MapNewError::BadRange)?;
        let mut mapped = 0;
        let result = {
            let mut t = self.tables.lock();
            if self.pages_after(&t, virt, part.pages) > limit {
                return Err(MapNewError::Quota);
            }
            (0..part.pages).try_for_each(|i| {
                let at = virt + i * PAGE_SIZE;
                let phys = object.frame(part.first + i);
                // The object is an owner of the page meanwhile, so it is there and nobody writes to it.
                let (page, shared) = match frame::share(phys, false) {
                    frame::Shared::Yes => (phys, true),
                    frame::Shared::Full => (frame::copy_of(phys).ok_or(MapNewError::NoMemory)?.into_raw(), false),
                    frame::Shared::NoMemory => return Err(MapNewError::NoMemory),
                };
                if let Err(e) = t.map_changeable(at, page, MapFlags::READ) {
                    // SAFETY: the owner that was added, or the new page. No table names it.
                    unsafe { frame::free_raw(page, 0) };
                    return Err(MapNewError::Map(e));
                }
                self.pages.fetch_add(1, Ordering::Relaxed);
                mapped += 1;
                if shared {
                    t.lend(at);
                }
                // As in `map_step`.
                if access == Access::ReadExecute {
                    t.protect(at, access);
                }
                Ok(())
            })
        };
        if result.is_err() {
            self.undo_steps(virt, virt + mapped * PAGE_SIZE);
        }
        result
    }

    /// The memory for `pages` new pages, if the quota allows them from `virt`.
    fn promise_new(&self, virt: u64, pages: u64, limit: u64) -> Result<Promise, MapNewError> {
        // First without the tables, whose number takes time to work out.
        if pages > limit || self.pages_after(&self.tables.lock(), virt, pages) > limit {
            return Err(MapNewError::Quota);
        }
        let mut promise = Promise::of_program(self.account);
        if !promise.add(pages) {
            return Err(MapNewError::NoMemory);
        }
        Ok(promise)
    }

    /// Unmap what the steps from `virt` up to `start` mapped.
    fn undo_steps(&self, virt: u64, start: u64) {
        if start > virt {
            self.unmap_range(virt, (start - virt) / PAGE_SIZE);
        }
    }

    /// New, zeroed pages to read and write, at most `STEP`, in memory for ordinary programs, for a trusted program that
    /// keeps something for them: the desktop, the pixels of their windows (ADR-0074). They are not in its budget, so that
    /// is left for what the program needs itself, and it gets none when little memory is left (`left_beside_lent`).
    ///
    /// The caller checks who asks. For an ordinary program there is no such thing: all its memory is of that kind.
    pub fn map_for_apps(&self, virt: u64, pages: u64, limit: u64) -> Result<(), MapNewError> {
        if pages > STEP || self.account != Account::Trusted {
            return Err(MapNewError::BadRange);
        }
        page_range(virt, pages).ok_or(MapNewError::BadRange)?;
        let mut promise = Promise::new(Account::Apps);
        if frame::spare() < left_beside_lent().saturating_add(pages) || !promise.add(pages) {
            return Err(MapNewError::NoMemory);
        }
        self.to_lend.fetch_add(pages, Ordering::AcqRel);
        let mapped = self.map_step(virt, pages, MapFlags::RW, limit, &mut promise, None, true);
        if mapped.is_err() {
            self.to_lend.fetch_sub(pages, Ordering::AcqRel);
        } else if self.lends.load(Ordering::Acquire) {
            given_back::kept(pages);
        }
        mapped
    }

    /// One step of `map_new`, with pages from `promise`. `filled`: for `map_filled` and `map_to_lend`. `for_apps`: the
    /// pages are of a trusted program, in memory for ordinary ones, and not in its budget.
    fn map_step(
        &self,
        virt: u64,
        pages: u64,
        flags: MapFlags,
        limit: u64,
        promise: &mut Promise,
        filled: Option<Filled>,
        for_apps: bool,
    ) -> Result<(), MapNewError> {
        // Sidorna (som nollställs) och platsen för återställningen tas före
        // låset: inget nollställande av upp till 16 MiB med låset hållet.
        let mut frames: alloc::vec::Vec<PhysicalBlock> = alloc::vec::Vec::new();
        let mut undo: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        if frames.try_reserve_exact(pages as usize).is_err() || undo.try_reserve_exact(pages as usize).is_err() {
            return Err(MapNewError::NoMemory);
        }
        // Once for all of them, and again when others took what was there.
        if !stow::room(self.account, pages) {
            return Err(MapNewError::NoMemory);
        }
        for _ in 0..pages {
            match stow::take(promise) {
                Some(page) => frames.push(page),
                None => {
                    frames.into_iter().for_each(frame::free_block);
                    return Err(MapNewError::NoMemory);
                }
            }
        }
        if let Some(Filled { source, .. }) = filled {
            // Without the lock. `copy_from_user` takes it for each page, and finds out if another thread
            // unmapped the source meanwhile.
            let copied = frames.iter().zip((source..).step_by(PAGE_SIZE as usize)).try_for_each(|(page, from)| {
                // SAFETY: the page is this call's own, and nothing else has its address yet.
                let page = unsafe { core::slice::from_raw_parts_mut(super::phys_to_virt(page.phys()), PAGE_SIZE as usize) };
                self.copy_from_user(from, page)
            });
            if copied.is_err() {
                frames.into_iter().for_each(frame::free_block);
                return Err(MapNewError::BadRange);
            }
        }
        let mut frames = frames.into_iter();
        let err = {
            let mut t = self.tables.lock();
            // The page tables the call creates count too (DOS-038): exactly
            // the missing ones, worked out under the same lock.
            let after = self.pages_after(&t, virt, pages) - if for_apps { pages } else { 0 };
            if after > limit {
                drop(t);
                frames.for_each(frame::free_block);
                return Err(MapNewError::Quota);
            }
            let mut err = None;
            let mut mapped = 0;
            if !for_apps {
                t.add_promise(promise.split_taken(pages));
            }
            for page in frames.by_ref() {
                let v = virt + mapped * PAGE_SIZE;
                match t.map_changeable(v, page.phys(), flags) {
                    Ok(()) => {
                        let _ = page.into_raw();
                        self.pages.fetch_add((!for_apps).into(), Ordering::Relaxed);
                        mapped += 1;
                        if let Some(Filled { access: Access::ReadExecute, .. }) = filled {
                            // Nobody could ever write to it. A core that looked in between knows it as a page that
                            // cannot be executed, faults, and goes on (`touch`).
                            t.protect(v, Access::ReadExecute);
                        }
                    }
                    Err(e) => {
                        frame::free_block(page);
                        err = Some(MapNewError::Map(e));
                        break;
                    }
                }
            }
            if err.is_some() {
                // Exakt de sidor det här anropet mappade, under samma lås:
                // sidan som krockade tillhör någon annan och rörs inte.
                for i in 0..mapped {
                    // Pages this call mapped: owned, never borrowed.
                    if let Some(Removed::Owned(phys)) = t.unmap(virt + i * PAGE_SIZE) {
                        undo.push(phys);
                    }
                }
            }
            t.settle();
            err
        };
        // Sidor som aldrig hann mappas.
        frames.for_each(frame::free_block);
        let Some(err) = err else { return Ok(()) };
        if !undo.is_empty() {
            self.forget(virt, undo.len() as u64);
            if !for_apps {
                self.pages.fetch_sub(undo.len() as u64, Ordering::Relaxed);
            }
            for phys in undo {
                // SAFETY: sidan mappades av det här anropet (into_raw ovan),
                // posten är borta och ingen kärna har den kvar i sin TLB.
                unsafe { frame::free_raw(phys, 0) };
            }
        }
        Err(err)
    }

    /// What the quota would count with `pages` more pages of the space's own from `virt`.
    fn pages_after(&self, t: &UserTables, virt: u64, pages: u64) -> u64 {
        self.pages.load(Ordering::Relaxed)
            .saturating_add(self.object_pages.load(Ordering::Acquire))
            .saturating_add(pages)
            .saturating_add(t.table_pages())
            .saturating_add(t.tables_needed(virt, pages))
    }

    /// Like `map_new`, but each page is zeroed and mapped only when it is
    /// first touched (`touch`), by the program or by the kernel for it.
    /// Everything that can fail does so here: the pages count in the quota
    /// and are promised (`frame::Promise`), and their page tables are made.
    pub fn map_on_demand(&self, virt: u64, pages: u64, write: bool, limit: u64) -> Result<(), MapNewError> {
        page_range(virt, pages).ok_or(MapNewError::BadRange)?;
        // Held until the end, so that it does not fail half way.
        let mut promise = self.promise_new(virt, pages, limit)?;
        for (start, n) in steps(virt, pages) {
            let step = self.map_untouched_step(start, n, write, limit, &mut promise);
            if step.is_err() {
                self.undo_steps(virt, start);
                return step;
            }
        }
        Ok(())
    }

    /// One step of `map_on_demand`. Its pages leave `promise` for the space's own.
    fn map_untouched_step(&self, virt: u64, pages: u64, write: bool, limit: u64, promise: &mut Promise) -> Result<(), MapNewError> {
        let end = virt + pages * PAGE_SIZE;
        let mut t = self.tables.lock();
        if self.pages_after(&t, virt, pages) > limit {
            return Err(MapNewError::Quota);
        }
        t.add_promise(promise.split(pages));
        for v in (virt..end).step_by(PAGE_SIZE as usize) {
            if let Err(e) = t.map_untouched(v, write) {
                // Under the same lock, so nobody has seen or touched them.
                (virt..v).step_by(PAGE_SIZE as usize).for_each(|v| assert_eq!(t.unmap(v), Some(Removed::Untouched)));
                t.give_back(pages);
                return Err(MapNewError::Map(e));
            }
        }
        t.settle();
        self.pages.fetch_add(pages, Ordering::Relaxed);
        Ok(())
    }

    /// The program touched `addr` and there was no page. True if it may go
    /// on: there is one now, or another thread was first.
    ///
    /// A program that has the page before this one is most likely filling
    /// its memory from the start, and would fault on every page. It gets the
    /// next ones too, `TOUCH_AHEAD` in all.
    pub fn touch(&self, addr: u64, write: bool, fetch: bool) -> bool {
        let virt = addr & !(PAGE_SIZE - 1);
        let mut t = loop {
            let mut t = self.tables.lock();
            let Some(page) = t.page(virt, write) else { return false };
            if fetch && !t.executable(virt) {
                return false;
            }
            if let UserPage::At(_) = page {
                return true;
            }
            let wait = match page {
                _ if !frame::plenty(self.account) => Wait::ForRoom(1),
                UserPage::Stowed => match t.bring(virt) {
                    Ok(_) => return true,
                    Err(away) => Wait::For(away),
                },
                UserPage::Shared(phys) => {
                    self.own(&mut t, virt, phys);
                    return true;
                }
                _ => break t,
            };
            drop(t);
            if !self.wait(wait) {
                return false;
            }
        };
        let pages = if t.translate(virt.wrapping_sub(PAGE_SIZE)).is_some() { TOUCH_AHEAD } else { 1 };
        // Stops at the first one that is there, is closed, or is not mapped.
        (0..pages).take_while(|i| t.touch(virt + i * PAGE_SIZE).is_some()).count() > 0
    }

    /// Wait for what `bring` or a touch needs, with no lock held. `false`: it will not come.
    fn wait(&self, wait: Wait) -> bool {
        match wait {
            Wait::ForRoom(pages) => stow::room(self.account, pages),
            Wait::For(away) => stow::wait_for(away),
        }
    }

    /// Bring back what is stowed at `virt`, if anything is, whether the program may use it now or not. `false`: it is lost.
    fn bring(&self, virt: u64) -> bool {
        loop {
            let wait = {
                let mut t = self.tables.lock();
                match t.stowed_number(virt) {
                    None => return true,
                    Some(_) if !frame::plenty(self.account) => Wait::ForRoom(1),
                    Some(_) => match t.bring(virt) {
                        Ok(_) => return true,
                        Err(away) => Wait::For(away),
                    },
                }
            };
            if !self.wait(wait) {
                return false;
            }
        }
    }

    /// How many of the program's pages went with the disk (`stow::failed`).
    pub(super) fn lost(&self) -> u64 {
        let (mut at, mut lost) = (USER_MIN, 0);
        loop {
            // A part at a time, since interrupts are off while the lock is held.
            let t = self.tables.lock();
            for _ in 0..256 {
                match t.next_used(at, USER_END) {
                    Search::Found(found) => {
                        lost += u64::from(t.stowed_number(found).is_some_and(stow::is_lost));
                        at = found + PAGE_SIZE;
                    }
                    Search::GoOn(next) => {
                        at = next;
                        break;
                    }
                    Search::Nothing => return lost,
                }
            }
            if at >= USER_END {
                return lost;
            }
        }
    }

    /// Stow what some of the program's pages from `virt` on hold that are not in use (`mm::stow`): how many, and where to go on, if
    /// there is more.
    pub(super) fn stow_from(&self, virt: u64, scratch: &mut stow::Scratch) -> (u64, Option<u64>) {
        // The lock is held, with interrupts off, while so many pages are compressed or so many entries are looked at.
        const PAGES: usize = 8;
        const LOOKS: usize = 256;
        let mut t = self.tables.lock();
        let (mut at, mut looks, mut count) = (virt.max(USER_MIN), 0, 0);
        let mut cold = [(0, 0); PAGES];
        while count < PAGES && looks < LOOKS {
            let found = match t.next_used(at, USER_END) {
                Search::Found(found) => found,
                Search::GoOn(next) => {
                    at = next;
                    break;
                }
                Search::Nothing => {
                    at = USER_END;
                    break;
                }
            };
            // One shootdown covers them all.
            if count > 0 && found - cold[0].0 >= SHOOTDOWN_BATCH * PAGE_SIZE {
                break;
            }
            looks += 1;
            at = found + PAGE_SIZE;
            if let Cold::At(phys) = t.cold(found) {
                cold[count] = (found, phys);
                count += 1;
            }
        }
        let cold = &cold[..count];
        let mut stowed = 0;
        if let (Some((first, _)), Some((last, _))) = (cold.first(), cold.last()) {
            let mut entries = [0; PAGES];
            for (entry, (virt, _)) in entries.iter_mut().zip(cold) {
                *entry = t.close(*virt);
            }
            self.forget(*first, (last - first) / PAGE_SIZE + 1);
            for (entry, (virt, phys)) in entries.into_iter().zip(cold) {
                stowed += 1;
                match stow::put(*phys, scratch) {
                    stow::Put::Zeroes => t.stowed(*virt, entry, None, false),
                    stow::Put::Stored(number) => t.stowed(*virt, entry, Some(number), false),
                    stow::Put::Kept(number) => t.stowed(*virt, entry, Some(number), true),
                    stow::Put::Full => {
                        t.put_back(*virt, entry);
                        stowed -= 1;
                    }
                }
            }
        }
        (stowed, (at < USER_END).then_some(at))
    }

    /// The program, or the kernel for it, is about to write to a page that other processes may have
    /// too (`copy`): from now on it has one of its own. Returns where it is. Cannot fail, the memory was
    /// promised when the page was shared.
    ///
    /// Another thread may be reading the old page. So the entry is empty until every CPU has
    /// forgotten it: nobody sees the old contents after somebody wrote to the new.
    fn own(&self, t: &mut UserTables, virt: u64, phys: u64) -> u64 {
        let Some(page) = t.own(virt) else { return phys };
        self.forget(virt, 1);
        t.put(virt, page)
    }

    /// Every CPU that runs in this space forgets `pages` pages from `virt`. The caller has changed the
    /// entries. A CPU that loads the space from now on finds the new ones: it marks itself before it
    /// loads (`mark_active`), and a load empties its TLB, also for the program's own root
    /// (`isolation::prepare`). One that has left has loaded another root.
    fn forget(&self, virt: u64, pages: u64) {
        // The entries are written before the mask is read, as `mark_active` does it the other way around.
        core::sync::atomic::fence(Ordering::SeqCst);
        crate::arch::smp::tlb_shootdown_on(self.active.load(Ordering::SeqCst), virt, pages);
    }

    /// `forget` for a range of any size.
    fn forget_in_batches(&self, virt: u64, pages: u64) {
        for done in (0..pages).step_by(SHOOTDOWN_BATCH as usize) {
            self.forget(virt + done * PAGE_SIZE, (pages - done).min(SHOOTDOWN_BATCH));
        }
    }

    /// A new space with what the program has here, at the same addresses and with the same access, but
    /// without the pages of memory objects (ADR-0050). Each page is shared until one of the two
    /// writes to it (`own`). Both count it, and the memory for the copies is promised now.
    ///
    /// Other threads can go on meanwhile. For each page there is one moment when it is shared, and what
    /// they write after that is not in the copy.
    pub fn copy(&self, limit: u64) -> Result<Arc<AddressSpace>, MapNewError> {
        let new = AddressSpace::new_for(self.account).map_err(MapNewError::Map)?;
        let mut next = USER_MIN;
        // The first stowed page, which comes back before the copying goes on there.
        let mut stowed = None;
        while next < USER_END {
            if let Some(virt) = stowed.take()
                && !self.bring(virt)
            {
                return Err(MapNewError::NoMemory);
            }
            let Some(start) = self.next_used(next, USER_END) else { break };
            // Always in this order. Nobody else has the new space.
            let mut from = self.tables.lock();
            let mut to = new.tables.lock();
            let end = (start + SHOOTDOWN_BATCH * PAGE_SIZE).min(USER_END);
            let mut flush = false;
            let mut result = Ok(());
            let mut at = Some(start);
            while let Some(virt) = at {
                match from.share(virt, &mut to) {
                    Ok(Share::Nothing) => {}
                    Ok(Share::Stowed) => {
                        stowed = Some(virt);
                        break;
                    }
                    Ok(Share::Done { flush: f }) => {
                        flush |= f;
                        new.pages.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(MapError::OutOfMemory) => result = Err(MapNewError::NoMemory),
                    Err(e) => result = Err(MapNewError::Map(e)),
                }
                if result.is_err() {
                    break;
                }
                at = match from.next_used(virt + PAGE_SIZE, end) {
                    Search::Found(virt) => Some(virt),
                    // It looks further than to `end`.
                    Search::Nothing | Search::GoOn(_) => None,
                };
            }
            if flush {
                // Before anybody can get a page of its own here: another CPU might still write to
                // the shared one.
                self.forget(start, (end - start) / PAGE_SIZE);
            }
            result?;
            if new.pages.load(Ordering::Relaxed) + to.table_pages() > limit {
                return Err(MapNewError::Quota);
            }
            next = stowed.unwrap_or(end);
        }
        Ok(new)
    }

    /// The first address from `at` and before `end` where the program has something, if any. The space's
    /// lock is not held all the time, so other threads can change that meanwhile.
    fn next_used(&self, mut at: u64, end: u64) -> Option<u64> {
        loop {
            let search = self.tables.lock().next_used(at, end);
            match search {
                Search::Found(virt) => return Some(virt),
                Search::Nothing => return None,
                Search::GoOn(from) => at = from,
            }
        }
    }

    /// Ta bort mappningen på `virt` och lämna tillbaka sidan, efter att alla
    /// kärnor glömt den. `false` om inget var mappat.
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn unmap(&self, virt: u64) -> bool {
        self.unmap_range(virt & !(PAGE_SIZE - 1), 1) == 1
    }

    /// Remove the mappings of `pages` pages from `virt` (page-aligned) and
    /// give the pages back; returns how many were mapped (DOS-037). In
    /// batches of `UNMAP_BATCH`: each batch is removed under the lock, then
    /// **one** TLB shootdown covers it, then its pages are freed. Before,
    /// every page cost its own shootdown, a round trip to every core.
    ///
    /// A page borrowed from a memory object is not freed: the space's count
    /// of that object's pages goes down, and when it reaches 0 the space
    /// lets go of the object, after the shootdown (the object may free its
    /// pages then).
    pub fn unmap_range(&self, virt: u64, pages: u64) -> u64 {
        const UNMAP_BATCH: u64 = 64;
        /// A batch ends early after it had to look for so many objects: each search goes through all
        /// of the space's objects, with interrupts off.
        const SEARCHES: usize = 4;
        let mut removed = 0;
        let mut done = 0;
        while done < pages {
            if pages - done > UNMAP_BATCH {
                // Most of a large range can be empty.
                let Some(used) = self.next_used(virt + done * PAGE_SIZE, virt + pages * PAGE_SIZE) else { break };
                done = (used - virt) / PAGE_SIZE;
            }
            let mut n = (pages - done).min(UNMAP_BATCH);
            let start = virt + done * PAGE_SIZE;
            let mut phys = [0u64; UNMAP_BATCH as usize];
            let mut count = 0;
            let mut borrowed = 0;
            let mut untouched = 0;
            // Objects whose last page here went in this batch: let go of
            // them only after the shootdown.
            let mut released: [Option<TryArc<MemObject>>; SEARCHES] = [const { None }; SEARCHES];
            // Objects one of whose mappings lost its last page here: their
            // records (and nodes) go after the locks are released (DOS-056).
            let mut emptied: [Option<TryArc<MemObject>>; SEARCHES] = [const { None }; SEARCHES];
            {
                let mut t = self.tables.lock();
                let mut shared = self.shared.lock();
                // Where the last page's object is in `shared`: the next page is often of the same.
                let mut last = None;
                let mut searches = 0;
                for i in 0..n {
                    match t.unmap(start + i * PAGE_SIZE) {
                        Some(Removed::Owned(p)) => {
                            phys[count] = p;
                            count += 1;
                        }
                        // A revoked read-only page: the zero page belongs to
                        // no object and is never freed.
                        Some(Removed::Borrowed(p)) if p == super::memobj::zero_page() => borrowed += 1,
                        Some(Removed::Borrowed(p)) => {
                            borrowed += 1;
                            let k = last.filter(|&k: &usize| shared[k].0.contains(p)).unwrap_or_else(|| {
                                searches += 1;
                                shared.iter().position(|(o, _)| o.contains(p)).expect("addrspace: borrowed page of no mapped object")
                            });
                            last = Some(k);
                            let o = &shared[k].0;
                            if o.unmapped(self, start + i * PAGE_SIZE, p) && !emptied.iter().flatten().any(|e| TryArc::ptr_eq(e, o)) {
                                let slot = emptied.iter_mut().find(|r| r.is_none()).expect("addrspace: more objects than slots");
                                *slot = Some(o.clone());
                            }
                            shared[k].1 -= 1;
                            if shared[k].1 == 0 {
                                let (o, _) = shared.swap_remove(k);
                                last = None;
                                let slot = released.iter_mut().find(|r| r.is_none()).expect("addrspace: more objects than slots");
                                *slot = Some(o);
                            }
                        }
                        Some(Removed::Untouched) => untouched += 1,
                        None => {}
                    }
                    if searches == SEARCHES {
                        n = i + 1;
                        break;
                    }
                }
                t.give_back(untouched);
            }
            self.pages.fetch_sub(untouched, Ordering::Relaxed);
            // No TLB has an untouched page.
            if count + borrowed > 0 {
                self.forget(start, n);
                let lent = if self.account == Account::Apps { 0 } else { phys[..count].iter().filter(|p| frame::is_for_apps(**p)).count() };
                self.to_lend.fetch_sub(lent as u64, Ordering::AcqRel);
                let kept = if self.lends.load(Ordering::Acquire) { lent as u64 } else { 0 };
                self.pages.fetch_sub((count - lent) as u64, Ordering::Relaxed);
                for &p in &phys[..count] {
                    // SAFETY: the page was given to the tables in `map`
                    // (into_raw), its entry is gone and no core has it in
                    // its TLB any more (shootdown above).
                    unsafe { frame::free_raw(p, 0) };
                }
                given_back::gave_back(kept);
            }
            crate::testhook::pause(crate::testhook::Point::UnmapBeforeReap);
            for o in emptied.iter_mut().filter_map(Option::take) {
                o.reap(self);
            }
            for o in released.iter_mut().filter_map(Option::take) {
                o.forget(self);
            }
            removed += (count + borrowed) as u64 + untouched;
            done += n;
        }
        removed
    }

    /// Make `pages` pages from `virt` (page-aligned) read-only (DOS-234).
    /// All or nothing: `false`, and nothing changed, unless every page is
    /// mapped and the process's own (a memory object's pages have their
    /// rights from its capability). On return no core can write to them, and
    /// `protect` cannot give the access back. If another thread takes pages
    /// away during a call for more than `STEP` pages, the answer is `false`
    /// with some of them changed.
    pub fn make_read_only(&self, virt: u64, pages: u64) -> bool {
        self.in_steps(virt, pages, |t, v| t.owned(v), |virt, pages| self.make_read_only_step(virt, pages))
    }

    /// `change` for each step of `pages` pages from `virt`, if `may` says yes for every page. `change` asks again.
    fn in_steps(&self, virt: u64, pages: u64, may: impl Fn(&UserTables, u64) -> bool, change: impl Fn(u64, u64) -> bool) -> bool {
        self.may_step(virt, pages, may) && steps(virt, pages).all(|(start, n)| change(start, n))
    }

    /// Whether `pages` pages from `virt` are a range of the program's half and, if they take several steps, `may` says
    /// yes for every page. The only step of a shorter range asks itself.
    fn may_step(&self, virt: u64, pages: u64, may: impl Fn(&UserTables, u64) -> bool) -> bool {
        let all_may = || steps(virt, pages).all(|(start, n)| {
            let t = self.tables.lock();
            (0..n).all(|i| may(&t, start + i * PAGE_SIZE))
        });
        user_range_end(virt, pages.saturating_mul(PAGE_SIZE)).is_some() && (pages <= STEP || all_may())
    }

    fn make_read_only_step(&self, virt: u64, pages: u64) -> bool {
        let end = virt + pages * PAGE_SIZE;
        {
            let mut t = self.tables.lock();
            if !(virt..end).step_by(PAGE_SIZE as usize).all(|v| t.owned(v)) {
                return false;
            }
            (virt..end).step_by(PAGE_SIZE as usize).for_each(|v| t.remove_write(v));
        }
        // Another core may still have the writable translation.
        self.forget_in_batches(virt, pages);
        true
    }

    /// Change the access to `pages` pages from `virt` (page-aligned). All or
    /// nothing: `NotChangeable`, and nothing changed, unless every page came from
    /// `map_new` and is not locked by `make_read_only`. The contents and the
    /// space's page count stay, also without access. On return every core
    /// uses the new access.
    ///
    /// `NoMemory`, and nothing changed, if the program is to write to pages that it shares with a copy of
    /// itself, nobody could write to them until now, and there is no memory for the copies that are
    /// needed when somebody does (ADR-0050). A write never fails.
    ///
    /// The caller checks that the process may have new code before it asks
    /// for `ReadExecute` (ADR-0047). For more than `STEP` pages, see
    /// `make_read_only`.
    pub fn protect(&self, virt: u64, pages: u64, access: Access) -> Result<(), ProtectError> {
        if !self.may_step(virt, pages, |t, v| t.changeable(v)) {
            return Err(ProtectError::NotChangeable);
        }
        if pages > STEP && access == Access::ReadWrite {
            // For all of them before the first step changes anything.
            let mut missing = 0;
            for (start, n) in steps(virt, pages) {
                missing += copies_missing(&self.tables.lock(), start, n);
            }
            let mut promise = Promise::new(Account::Apps);
            if !promise.add(missing) {
                return Err(ProtectError::NoMemory);
            }
            for (start, n) in steps(virt, pages) {
                let_write(&self.tables.lock(), start, n, &mut promise)?;
            }
        }
        steps(virt, pages).try_for_each(|(start, n)| self.protect_step(start, n, access))
    }

    fn protect_step(&self, virt: u64, pages: u64, access: Access) -> Result<(), ProtectError> {
        let end = virt + pages * PAGE_SIZE;
        let range = || (virt..end).step_by(PAGE_SIZE as usize);
        {
            let mut t = self.tables.lock();
            if !range().all(|v| t.changeable(v)) {
                return Err(ProtectError::NotChangeable);
            }
            if access == Access::ReadWrite {
                // Mostly 0. Then nobody can share more of these pages either while the lock is held.
                let missing = copies_missing(&t, virt, pages);
                if missing > 0 {
                    let mut promise = Promise::new(Account::Apps);
                    if !promise.add(missing) {
                        return Err(ProtectError::NoMemory);
                    }
                    let_write(&t, virt, pages, &mut promise)?;
                }
            }
            if access == Access::ReadExecute || range().any(|v| t.executable(v)) {
                drop(t);
                return self.protect_code(virt, pages, access);
            }
            let mut touched = false;
            for v in range() {
                touched |= !t.untouched(v);
                t.protect(v, access);
            }
            if !touched {
                // No TLB has any of them, and none ever had.
                return Ok(());
            }
        }
        // No page is freed, so this can come after the lock. Also when access
        // was only added (a write through an old read-only translation would
        // fault), and when the entry was as wanted or not present: another
        // thread may have changed it just now, and not come to this line yet.
        self.forget_in_batches(virt, pages);
        Ok(())
    }

    /// `protect` for pages that become code, or are code now. No core may
    /// have an old writable translation of a page when another gets an
    /// executable one, or the other way around. So the pages go through a
    /// state without access, and every core forgets them before they come
    /// back, all with the lock held: a thread that touches one meanwhile
    /// faults, waits for the lock in `touch`, and goes on.
    ///
    /// The lock is given back after each batch. If another thread takes the
    /// pages away in between, the answer is an error with some of them changed.
    fn protect_code(&self, virt: u64, pages: u64, access: Access) -> Result<(), ProtectError> {
        (0..pages).step_by(SHOOTDOWN_BATCH as usize).try_for_each(|done| {
            let (start, n) = (virt + done * PAGE_SIZE, (pages - done).min(SHOOTDOWN_BATCH));
            let batch = || (0..n).map(|i| start + i * PAGE_SIZE);
            let mut t = self.tables.lock();
            if !batch().all(|v| t.changeable(v)) {
                return Err(ProtectError::NotChangeable);
            }
            if access == Access::ReadWrite {
                // `protect_step` did it already, unless another thread put other pages here since.
                let_write(&t, start, n, &mut Promise::new(Account::Apps))?;
            }
            if !batch().all(|v| t.untouched(v)) {
                batch().for_each(|v| t.protect(v, Access::None));
                self.forget(start, n);
            }
            batch().for_each(|v| t.protect(v, access));
            Ok(())
        })
    }

    /// Map `part` of memory object `obj` from `virt` (page-aligned), writable
    /// or read-only, never executable. All or nothing. Its pages do not
    /// count in this space's pages (the creator pays for them); the page
    /// tables the call creates do, checked against `limit` like `map_new`.
    /// Returns the number of pages.
    ///
    /// `alive` is asked under the lock once everything is mapped: `false`
    /// (the capability was revoked) undoes the mapping (`Revoked`). A
    /// revocation after that waits for the lock and finds the mapping.
    pub fn map_object(&self, obj: &TryArc<MemObject>, part: Part, virt: u64, writable: bool, limit: u64, alive: &dyn Fn() -> bool) -> Result<u64, MapObjectError> {
        page_range(virt, part.pages).ok_or(MapObjectError::BadRange)?;
        for (start, n) in steps(virt, part.pages) {
            let done = (start - virt) / PAGE_SIZE;
            // Asked when the last one is in place. A revocation before that finds nothing to cut.
            let alive = || done + n < part.pages || alive();
            let step = self.map_object_step(obj, Part { first: part.first + done, pages: n }, start, writable, limit, &alive);
            if step.is_err() {
                self.undo_steps(virt, start);
                return step;
            }
        }
        Ok(part.pages)
    }

    /// One step of `map_object`.
    fn map_object_step(&self, obj: &TryArc<MemObject>, part: Part, virt: u64, writable: bool, limit: u64, alive: &dyn Fn() -> bool) -> Result<u64, MapObjectError> {
        let pages = part.pages;
        let flags = MapFlags { cache: obj.cache(), ..if writable { MapFlags::RW } else { MapFlags::READ } };
        let mut t = self.tables.lock();
        let mut shared = self.shared.lock();
        let known = shared.iter().position(|(o, _)| TryArc::ptr_eq(o, obj));
        let most = if self.account == Account::Trusted { MOST_TRUSTED } else { MAX_SHARED_OBJECTS };
        if known.is_none() && (shared.len() >= most || shared.try_reserve(1).is_err()) {
            return Err(MapObjectError::NoMemory);
        }
        let after = self.pages.load(Ordering::Relaxed)
            .saturating_add(self.object_pages.load(Ordering::Acquire))
            .saturating_add(t.table_pages())
            .saturating_add(t.tables_needed(virt, pages));
        if after > limit {
            return Err(MapObjectError::NoMemory);
        }
        let mut mapped = 0;
        let mut err = None;
        while mapped < pages {
            match t.map_borrowed(virt + mapped * PAGE_SIZE, obj.frame(part.first + mapped), flags) {
                Ok(()) => mapped += 1,
                Err(MapError::AlreadyMapped) => {
                    err = Some(MapObjectError::Overlap);
                    break;
                }
                Err(_) => {
                    err = Some(MapObjectError::NoMemory);
                    break;
                }
            }
        }
        if err.is_none() && !alive() {
            err = Some(MapObjectError::Revoked);
        }
        if let Some(e) = err {
            for i in 0..mapped {
                // Borrowed: mapped above.
                let _ = t.unmap(virt + i * PAGE_SIZE);
            }
            drop(shared);
            drop(t);
            if mapped > 0 {
                // Nothing to free (the pages are the object's), but no core
                // may keep them in its TLB.
                self.forget(virt, mapped);
            }
            return Err(e);
        }
        match known {
            Some(k) => shared[k].1 += pages,
            None => shared.push((obj.clone(), pages)),
        }
        Ok(pages)
    }

    /// Cut this space's mapping of `obj` at `virt` (its capability was
    /// revoked, `MemObject::node_gone`): every page there that is still
    /// that page of the object is unmapped if `writable`, else pointed at
    /// the zero page (read-only, so a reader sees zeros and never faults).
    /// Pages unmapped or replaced since are left alone (`left`: those that the
    /// mapping still had, from page `part.first` of the object). In batches with one
    /// shootdown each, like `unmap_range`. Returns the pages cut.
    pub fn revoke_object(&self, obj: &MemObject, part: Part, left: &PageSet, virt: u64, writable: bool) -> u64 {
        const BATCH: u64 = 64;
        let zero = super::memobj::zero_page();
        let pages = part.pages;
        let mut cut = 0;
        let mut done = 0;
        while done < pages {
            let n = (pages - done).min(BATCH);
            let start = virt + done * PAGE_SIZE;
            let mut here = 0;
            let mut released = None;
            {
                let mut t = self.tables.lock();
                let mut shared = self.shared.lock();
                let Some(k) = shared.iter().position(|(o, _)| core::ptr::eq(&**o, obj)) else { break };
                for i in 0..n {
                    let v = start + i * PAGE_SIZE;
                    let page = obj.frame(part.first + done + i);
                    let ours = left.has(done + i) && t.translate(v).is_some_and(|(p, e)| crate::arch::paging::borrowed(e) && p == page);
                    if !ours {
                        continue;
                    }
                    let gone = if writable { t.unmap(v).is_some() } else { t.swap_borrowed_readonly(v, zero).is_some() };
                    if gone {
                        here += 1;
                    }
                }
                shared[k].1 -= here;
                if shared[k].1 == 0 {
                    released = Some(shared.swap_remove(k).0);
                }
            }
            if here > 0 {
                self.forget(start, n);
            }
            cut += here;
            done += n;
            if let Some(o) = released {
                // Nothing of it is left here (other mappings of the same
                // object in this space included).
                o.forget(self);
                drop(o);
                break;
            }
        }
        cut
    }

    /// The charge for memory objects this space's process creates (see
    /// `mm::memobj`): (its other pages now, the shared counter).
    pub fn object_charge(&self) -> (u64, &Arc<AtomicU64>) {
        let used = self.pages.load(Ordering::Relaxed).saturating_add(self.tables.lock().table_pages());
        (used, &self.object_pages)
    }

    /// A new memory object of `pages` pages, which its process pays for, with at most `limit` pages in all.
    pub fn create_object(&self, pages: u64, limit: u64) -> Result<TryArc<MemObject>, CreateError> {
        let (used, charge) = self.object_charge();
        MemObject::create(self.account, pages, charge, used, limit)
    }

    /// A new memory object in memory for ordinary programs, for a trusted program that keeps something for them: the file
    /// service, the files that they have mapped (DOS-351). It is not in the program's budget (`most_in_objects` instead), and
    /// there is none when little memory is left (`left_beside_lent`).
    pub fn create_object_for_apps(&self, pages: u64) -> Result<TryArc<MemObject>, CreateError> {
        if self.account != Account::Trusted {
            return Err(CreateError::BadSize);
        }
        if frame::available(Account::Apps) < left_beside_lent().saturating_add(pages) {
            return Err(CreateError::NoMemory);
        }
        MemObject::create(Account::Apps, pages, &self.object_pages_for_apps, 0, most_in_objects())
    }

    pub fn account(&self) -> Account {
        self.account
    }

    /// Everything that its process pays for: its pages, touched or not, their tables, and the memory
    /// objects that it created and that still exist.
    pub fn charged_pages(&self) -> u64 {
        let (used, objects) = self.object_charge();
        used.saturating_add(objects.load(Ordering::Acquire)).saturating_add(self.to_lend.load(Ordering::Acquire))
            .saturating_add(self.object_pages_for_apps.load(Ordering::Acquire))
    }

    /// Page-table pages this space owns, the root included (DOS-038).
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn table_pages(&self) -> u64 {
        self.tables.lock().table_pages()
    }

    /// Slå upp `virt` under låset: (fysisk adress, egenskaper).
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn translate(&self, virt: u64) -> Option<(u64, MapFlags)> {
        let t = self.tables.lock();
        let (phys, e) = t.translate(virt)?;
        Some((phys, crate::arch::paging::decode(e)))
    }

    /// Kopiera från användarminne `[src, src + buf.len())` till `buf`.
    ///
    /// **Ingen `stac`/`clac`, inga fel att fånga.** Intervallet kontrolleras
    /// och varje sida slås upp under rymdens lås, och kopieringen sker via
    /// HHDM medan låset hålls. Ingen annan tråd kan avmappa en sida mitt i
    /// (unmap tar samma lås), så kärnan rör aldrig en frigjord sida, och SMAP
    /// är på hela tiden: kärnan rör aldrig användaradresser direkt.
    pub fn copy_from_user(&self, src: u64, buf: &mut [u8]) -> Result<(), UserCopyError> {
        self.copy_user(src, buf.len(), false, |off, page, n| {
            // SAFETY: sidan är mappad i rymden och kan inte frigöras medan
            // låset hålls; HHDM-adressen är kärnans egen.
            unsafe { core::ptr::copy_nonoverlapping(page, buf[off..].as_mut_ptr(), n) }
        })
    }

    /// Kopiera `data` till användarminne från `dst`. Varje sida måste vara
    /// skrivbar för programmet. Se `copy_from_user`.
    pub fn copy_to_user(&self, dst: u64, data: &[u8]) -> Result<(), UserCopyError> {
        self.copy_user(dst, data.len(), true, |off, page, n| {
            // SAFETY: som ovan; sidan är skrivbar för programmet och ägs av rymden.
            unsafe { core::ptr::copy_nonoverlapping(data[off..].as_ptr(), page, n) }
        })
    }

    /// Gemensam del: kontrollera hela intervallet först (inget kopieras om
    /// någon sida saknas eller har fel rättigheter), sedan kopiera, allt
    /// under låset.
    ///
    /// An untouched page reads as zeroes without getting a page. A write
    /// gives it one, so at most 17 pages are zeroed with the lock held.
    fn copy_user(&self, addr: u64, len: usize, write: bool, f: impl FnMut(usize, *mut u8, usize)) -> Result<(), UserCopyError> {
        if len == 0 {
            return Ok(());
        }
        if len > MAX_USER_COPY {
            return Err(UserCopyError::TooLong);
        }
        let end = user_range_end(addr, len as u64).ok_or(UserCopyError::BadRange)?;
        // Most are small and lie in one page: no room for 17 is made and cleared for those.
        if (addr ^ (end - 1)) < PAGE_SIZE {
            self.copy_pages(addr, end, write, &mut [UserPage::Untouched], f)
        } else {
            self.copy_pages(addr, end, write, &mut [UserPage::Untouched; MAX_USER_COPY / PAGE_SIZE as usize + 1], f)
        }
    }

    /// `copy_user` for a range that has been checked, with room in `pages` for each page that it touches.
    fn copy_pages(&self, addr: u64, end: u64, write: bool, pages: &mut [UserPage], mut f: impl FnMut(usize, *mut u8, usize)) -> Result<(), UserCopyError> {
        let len = (end - addr) as usize;
        // Page by page, so that each is looked up once.
        let first = addr & !(PAGE_SIZE - 1);
        let mut t = loop {
            let mut t = self.tables.lock();
            let mut wait = None;
            // Whether some page has to be made free before, which cannot be done with the lock held.
            let mut needs = 0;
            for (state, page) in pages.iter_mut().zip((first..end).step_by(PAGE_SIZE as usize)) {
                *state = t.page(page, write).ok_or(UserCopyError::NotMapped)?;
                needs += u64::from(!matches!(state, UserPage::At(_)) && (write || *state == UserPage::Stowed));
            }
            if needs > 0 && !frame::plenty(self.account) {
                wait = Some(Wait::ForRoom(needs));
            } else if needs > 0 {
                for (state, page) in pages.iter_mut().zip((first..end).step_by(PAGE_SIZE as usize)).filter(|(s, _)| **s == UserPage::Stowed) {
                    match t.bring(page) {
                        Ok(phys) => *state = UserPage::At(phys),
                        Err(away) => {
                            wait = Some(Wait::For(away));
                            break;
                        }
                    }
                }
            }
            let Some(wait) = wait else { break t };
            drop(t);
            if !self.wait(wait) {
                return Err(UserCopyError::NotMapped);
            }
        };
        let mut off = 0usize;
        for &mut state in pages {
            if off == len {
                break;
            }
            let virt = addr + off as u64;
            let in_page = (virt & (PAGE_SIZE - 1)) as usize;
            let n = (PAGE_SIZE as usize - in_page).min(len - off);
            let phys = match state {
                UserPage::At(phys) => phys,
                UserPage::Shared(phys) => self.own(&mut t, virt & !(PAGE_SIZE - 1), phys),
                UserPage::Untouched if write => t.touch(virt & !(PAGE_SIZE - 1)).ok_or(UserCopyError::NotMapped)?,
                UserPage::Untouched => super::memobj::zero_page(),
                UserPage::Stowed => unreachable!("brought back above"),
            };
            f(off, super::phys_to_virt(phys + in_page as u64), n);
            off += n;
        }
        Ok(())
    }

    /// Sidtabellsroten (för CR3).
    pub fn root(&self) -> u64 {
        self.root
    }

    /// Kärnor som har rymden laddad just nu (bitmask).
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn active_cpus(&self) -> u64 {
        self.active.load(Ordering::Acquire)
    }

    /// Antal sidor som är mappade.
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn pages(&self) -> u64 {
        self.pages.load(Ordering::Relaxed)
    }

    /// Schemaläggaren: kärna `cpu` laddar rymden (före CR3-bytet).
    pub(crate) fn mark_active(&self, cpu: usize) {
        self.active.fetch_or(1 << cpu, Ordering::AcqRel);
    }

    /// Schemaläggaren: kärna `cpu` har lämnat rymden (efter CR3-bytet).
    pub(crate) fn mark_inactive(&self, cpu: usize) {
        self.active.fetch_and(!(1 << cpu), Ordering::AcqRel);
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        // Ingen `Arc` finns kvar, så ingen tråd kan köra i rymden. Har ändå
        // någon kärna roten i CR3 är det en bugg: tabellerna får inte frigöras.
        if self.active.load(Ordering::Acquire) != 0 {
            crate::panic::bug(crate::panic::Bug::AddressSpaceActive);
        }
        if *self.lends.get_mut() {
            given_back::gave_back(*self.to_lend.get_mut());
        }
        // `UserTables::drop` lämnar tillbaka sidor, tabeller och rot.
        // The objects still mapped forget this space (their records would
        // otherwise keep capability nodes until the object goes). Taken out
        // of `shared` first: `forget` closes nodes, which takes the
        // capability arena, never under a space's lock. Put back after, so
        // the objects outlive the borrowed entries (fields drop in order).
        let objects = core::mem::take(&mut *self.shared.lock());
        for (o, _) in objects.iter() {
            o.forget(self);
        }
        *self.shared.lock() = objects;
    }
}
