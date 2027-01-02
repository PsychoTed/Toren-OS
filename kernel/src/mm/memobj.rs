//! Memory objects: physical pages that several address spaces can map
//! (0.5, ADR-0019 G1, ADR-0017 requirement 5).
//!
//! An object is a fixed number of zeroed pages, allocated when it is created
//! and never resized, so a process that maps it can never lose pages under
//! its feet because the creator changed the object (the `wl_shm` problem in
//! ADR-0019). Each mapping has its own rights: the same object can be
//! writable in the program and read-only in the compositor.
//!
//! **Ownership of the pages.** The object owns its pages. An address space
//! that maps them marks the entries as borrowed (`UserTables::map_borrowed`)
//! and never frees them; instead it holds a reference to the object for as
//! long as any of its pages are mapped there (`AddressSpace::map_object`,
//! `unmap_range`, `Drop`). The pages are freed when the last capability and
//! the last mapping are gone, always after the TLB shootdown that removed
//! the last mapping.
//!
//! **Budget (creator pays).** The pages count against the memory quota of
//! the process that created the object for as long as the object exists,
//! also when the capability has been passed on. A process that ends stops
//! being charged; the pages stay with the object until its last holder lets
//! go (ADR-0023's rule for capabilities).
//!
//! **Revocation.** Every mapping hangs on a capability node of its own
//! (`cap::Table::derive_mapping`), a sibling of the capability it was made
//! with, and the object keeps a record of it. When that node is freed by a
//! revocation above it (`node_gone`), the mapping is cut at once, before
//! the revocation returns: read-only pages are pointed at a shared page of
//! zeros (a reader never faults), writable pages are unmapped (a writer
//! cannot go on writing into memory it lost). The mapping's notification
//! (if it gave one) gets its bits, and a `MEMORY_REVOKED` event tells the
//! system (decided by John 2026-12-11).

use super::addrspace::{AddressSpace, MapObjectError};
use super::frame::{self, Account};
use super::tryarc::TryArc;
use crate::cap::MappingNode;
use crate::ipc::Notification;
use crate::sync::Mutex;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// At most this many mappings of one object at a time (all spaces).
pub const MAX_MAPPINGS: usize = 64;

/// The page of zeros that revoked read-only mappings show. Allocated at
/// boot (`init`) and never freed or written.
static ZERO_PAGE: AtomicU64 = AtomicU64::new(0);

/// Allocate the zero page (from `mm::init`, before any process exists).
pub fn init() {
    let page = frame::alloc().expect("memobj: no page for the zero page");
    // Zeroed by the allocator; owned by the kernel for good.
    ZERO_PAGE.store(page.into_raw(), Ordering::Release);
}

/// The physical address of the zero page.
pub fn zero_page() -> u64 {
    ZERO_PAGE.load(Ordering::Acquire)
}

/// Which pages of an object a mapping shows: not empty, and inside the object (`MemObject::part`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Part {
    pub first: u64,
    pub pages: u64,
}

/// The pages that a mapping still has, counted from its start. A process can unmap some of them and
/// map the same pages of the object there again, so what is mapped at an address does not say which
/// mapping it belongs to.
pub struct PageSet {
    bits: Vec<u64>,
    count: u64,
}

impl PageSet {
    /// All of `pages`. `None` without kernel memory.
    fn all(pages: u64) -> Option<PageSet> {
        let mut bits = Vec::new();
        bits.try_reserve_exact(pages.div_ceil(64) as usize).ok()?;
        bits.extend((0..pages).step_by(64).map(|at| u64::MAX >> (64 - (pages - at).min(64))));
        Some(PageSet { bits, count: pages })
    }

    pub fn has(&self, page: u64) -> bool {
        self.bits.get((page / 64) as usize).is_some_and(|word| word >> (page % 64) & 1 != 0)
    }

    /// `has` said that it is there.
    fn remove(&mut self, page: u64) {
        self.bits[(page / 64) as usize] &= !(1 << (page % 64));
        self.count -= 1;
    }
}

/// Where a mapping stands (DOS-056).
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Recorded, not mapped yet (`map_through` before `map_object`
    /// commits). Nothing to cut: a revocation now makes the mapping fail.
    Pending,
    /// Mapped: the pages in `Record::left` still are (`unmapped`).
    Mapped,
    /// Every page unmapped by the process: nothing to cut, the record and
    /// its node go (`reap`).
    Unmapped,
}

/// One mapping of an object: where, how, and who to tell when it is cut.
struct Record {
    node: MappingNode,
    space: Weak<AddressSpace>,
    part: Part,
    virt: u64,
    writable: bool,
    state: State,
    left: PageSet,
    pid: u64,
    /// The notification and the bits to raise in it. Counted as a sender
    /// while the record exists, so a waiter is not told that no signal
    /// can come.
    notify: Option<(TryArc<Notification>, u64)>,
}

impl Drop for Record {
    fn drop(&mut self) {
        if let Some((n, _)) = &self.notify {
            n.holder_gone(crate::cap::rights::SEND);
        }
    }
}

/// Give the record list's memory back once it is empty: objects can live
/// as long as the system (the screen), and should not keep heap for
/// mappings that are gone.
fn release_if_empty(records: &mut Vec<Record>) {
    if records.is_empty() {
        *records = Vec::new();
    }
}

/// Why `map_through` was refused. Nothing is mapped when it fails, and the
/// mapping's node is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapThroughError {
    Map(MapObjectError),
    /// The capability was revoked while the mapping was being made.
    Revoked,
    /// `MAX_MAPPINGS` reached, or no kernel memory for the record.
    NoMemory,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static LIVE: AtomicU64 = AtomicU64::new(0);

/// Objects that exist now (self-tests check that none are left behind).
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn live() -> u64 {
    LIVE.load(Ordering::Relaxed)
}

pub struct MemObject {
    /// For `cap list` (a counter, never an address).
    pub id: u64,
    /// The pages in order (physical addresses, owned).
    frames: Vec<u64>,
    /// The same, sorted, to find the object of a page (`contains`).
    sorted: Vec<u64>,
    /// The creator's charge (`AddressSpace::object_pages`).
    charge: Option<Arc<AtomicU64>>,
    /// Device memory (the screen): the pages are not RAM the object owns,
    /// nobody is charged, nothing is freed.
    device: bool,
    pci_lease: Option<TryArc<crate::arch::pci::Device>>,
    /// Keep the DMA backing through the final CPU unmap and TLB shootdown.
    _dma: Option<TryArc<crate::arch::pci_dma::Backing>>,
    /// The pages have other owners (`lend`), and nobody writes to them.
    lent: bool,
    /// How mappings cache the pages (write-combining for the screen).
    cache: super::CacheMode,
    /// The mappings, to cut them when their node is revoked. A leaf lock:
    /// taken under a space's `tables` and `shared` (`activate`,
    /// `unmapped`), never the other way round, and nothing (the arena, a
    /// notification) is locked or dropped under it.
    records: Mutex<Vec<Record>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateError {
    /// 0 pages.
    BadSize,
    /// The creator's quota would be exceeded.
    Quota,
    /// No physical pages or kernel memory.
    NoMemory,
}

impl MemObject {
    /// A new object of `pages` zeroed pages for `account`, charged to `charge`
    /// (checked against `limit` together with `used`, the creator's other
    /// pages). See `AddressSpace::create_object`.
    pub fn create(account: Account, pages: u64, charge: &Arc<AtomicU64>, used: u64, limit: u64) -> Result<TryArc<MemObject>, CreateError> {
        if pages == 0 {
            return Err(CreateError::BadSize);
        }
        // Reserve only a charge that fits, in one atomic update.
        charge.try_update(Ordering::AcqRel, Ordering::Acquire, |before| {
            let after = before.checked_add(pages)?;
            (used.checked_add(after)? <= limit).then_some(after)
        }).map_err(|_| CreateError::Quota)?;
        // The memory first: it stops a size that there is no memory for before the lists are made.
        let mut promise = frame::Promise::new(account);
        let mut frames = Vec::new();
        let mut sorted = Vec::new();
        if !promise.add(pages) || frames.try_reserve_exact(pages as usize).is_err() || sorted.try_reserve_exact(pages as usize).is_err() {
            charge.fetch_sub(pages, Ordering::AcqRel);
            return Err(CreateError::NoMemory);
        }
        let mut looked = 0;
        while frames.len() < pages as usize {
            // Somebody may end the program meanwhile: it gets no answer.
            let ending = frames.len() - looked >= 4096 && {
                looked = frames.len();
                crate::process::ending()
            };
            // Large pages while there are any, for the page tables of virtual machines.
            if !ending && let Some(phys) = promise.take_large() {
                frames.extend((0..frame::LARGE_PAGE).map(|page| phys + page * super::PAGE_SIZE));
                continue;
            }
            match if ending { None } else { super::stow::take(&mut promise) } {
                // Zeroed by the allocator.
                Some(page) => frames.push(page.into_raw()),
                None => {
                    for &p in &frames {
                        // SAFETY: allocated just above with into_raw and
                        // never mapped anywhere.
                        unsafe { frame::free_raw(p, 0) };
                    }
                    charge.fetch_sub(pages, Ordering::AcqRel);
                    return Err(CreateError::NoMemory);
                }
            }
        }
        sorted.extend_from_slice(&frames);
        sorted.sort_unstable();
        LIVE.fetch_add(1, Ordering::Relaxed);
        let obj = MemObject { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), frames, sorted, charge: Some(charge.clone()), device: false, lent: false,
            pci_lease: None,
            _dma: None,
            cache: super::CacheMode::WriteBack, records: Mutex::new(Vec::new()) };
        // On failure the object is dropped, which frees the pages and the
        // charge and counts it out of `LIVE` again.
        TryArc::new(obj).map_err(|_| CreateError::NoMemory)
    }

    /// An object of `pages` pages that somebody has already, and shares with it (`AddressSpace::lend`): `page` gives
    /// each, or `None` if it cannot be shared. The object is one more owner of each. Charged as in `create`.
    pub fn lend(pages: u64, charge: &Arc<AtomicU64>, used: u64, limit: u64, mut page: impl FnMut(u64) -> Option<u64>) -> Result<TryArc<MemObject>, CreateError> {
        if pages == 0 {
            return Err(CreateError::BadSize);
        }
        let mut frames = Vec::new();
        let mut sorted = Vec::new();
        if frames.try_reserve_exact(pages as usize).is_err() || sorted.try_reserve_exact(pages as usize).is_err() {
            return Err(CreateError::NoMemory);
        }
        charge.try_update(Ordering::AcqRel, Ordering::Acquire, |before| {
            let after = before.checked_add(pages)?;
            (used.checked_add(after)? <= limit).then_some(after)
        }).map_err(|_| CreateError::Quota)?;
        LIVE.fetch_add(1, Ordering::Relaxed);
        let mut obj = MemObject { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), frames, sorted, charge: Some(charge.clone()), device: false, lent: true,
            pci_lease: None,
            _dma: None,
            cache: super::CacheMode::WriteBack, records: Mutex::new(Vec::new()) };
        for i in 0..pages {
            // On failure the object is dropped, which lets go of the pages that it has.
            let added = page(i).ok_or(CreateError::BadSize).and_then(|phys| match frame::share(phys, false) {
                frame::Shared::Yes => Ok(phys),
                frame::Shared::Full => frame::copy_of(phys).map(frame::PhysicalBlock::into_raw).ok_or(CreateError::NoMemory),
                frame::Shared::NoMemory => Err(CreateError::NoMemory),
            });
            match added {
                Ok(phys) => obj.frames.push(phys),
                Err(e) => {
                    charge.fetch_sub(pages - i, Ordering::AcqRel);
                    return Err(e);
                }
            }
        }
        obj.sorted.extend_from_slice(&obj.frames);
        obj.sorted.sort_unstable();
        TryArc::new(obj).map_err(|_| CreateError::NoMemory)
    }

    /// Whether `lend` made it.
    pub fn is_lent(&self) -> bool {
        self.lent
    }

    /// An object over device memory: `pages` pages from `phys` (page-
    /// aligned), mapped with `cache`. Never freed, charged to nobody. Used
    /// once, for the screen (`display`). `None` without kernel memory.
    pub fn device(phys: u64, pages: u64, cache: super::CacheMode) -> Option<TryArc<MemObject>> {
        Self::device_with_lease(phys, pages, cache, None, None)
    }

    pub(crate) fn pci_device(
        phys: u64,
        pages: u64,
        lease: TryArc<crate::arch::pci::Device>,
    ) -> Option<TryArc<MemObject>> {
        Self::device_with_lease(phys, pages, super::CacheMode::Uncached, Some(lease), None)
    }

    pub(crate) fn pci_dma(backing: TryArc<crate::arch::pci_dma::Backing>) -> Option<TryArc<MemObject>> {
        Self::device_with_lease(backing.phys(), backing.pages(), crate::arch::dma_cache(), None, Some(backing))
    }

    fn device_with_lease(
        phys: u64, pages: u64, cache: super::CacheMode,
        pci_lease: Option<TryArc<crate::arch::pci::Device>>,
        dma: Option<TryArc<crate::arch::pci_dma::Backing>>,
    ) -> Option<TryArc<MemObject>> {
        if phys % super::PAGE_SIZE != 0 || pages == 0 {
            return None;
        }
        if crate::arch::pci::ecam_overlaps(phys, phys.checked_add(pages.checked_mul(super::PAGE_SIZE)?)?) {
            return None;
        }
        let mut frames = Vec::new();
        frames.try_reserve_exact(pages as usize).ok()?;
        let mut sorted = Vec::new();
        sorted.try_reserve_exact(pages as usize).ok()?;
        frames.extend((0..pages).map(|i| phys + i * super::PAGE_SIZE));
        sorted.extend_from_slice(&frames);
        LIVE.fetch_add(1, Ordering::Relaxed);
        let obj = MemObject { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), frames, sorted, charge: None, device: true, lent: false,
            pci_lease,
            _dma: dma,
            cache, records: Mutex::new(Vec::new()) };
        TryArc::new(obj).ok()
    }

    /// Made by [`Self::set_aside`]: its pages follow each other, and stay its own.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub fn is_set_aside(&self) -> bool {
        !self.device && self.charge.is_none()
    }

    /// An object of RAM that nobody else has, from [`frame::set_aside`]. Charged to nobody. The caller keeps it for
    /// ever: its pages cannot be given back one by one.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub fn set_aside(phys: u64, pages: u64) -> Option<TryArc<MemObject>> {
        let mut frames = Vec::new();
        frames.try_reserve_exact(pages as usize).ok()?;
        frames.extend((0..pages).map(|i| phys + i * super::PAGE_SIZE));
        let mut sorted = Vec::new();
        sorted.try_reserve_exact(pages as usize).ok()?;
        sorted.extend_from_slice(&frames);
        LIVE.fetch_add(1, Ordering::Relaxed);
        TryArc::new(MemObject { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), frames, sorted, charge: None, device: false, lent: false,
            pci_lease: None,
            _dma: None,
            cache: super::CacheMode::WriteBack, records: Mutex::new(Vec::new()) }).ok()
    }

    /// RAM of its own, which one program had made for it: no device's registers, DMA memory, pages shared with a program's own or
    /// memory set aside.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub fn is_ordinary(&self) -> bool {
        !self.device && !self.lent && self.charge.is_some()
    }

    pub fn pages(&self) -> u64 {
        self.frames.len() as u64
    }

    /// How mappings of the object cache its pages.
    /// Device memory (MMIO or the screen): not RAM, and reading it may
    /// have side effects, so the kernel never reads it as data.
    pub fn is_device(&self) -> bool {
        self.device
    }

    pub fn cache(&self) -> super::CacheMode {
        self.cache
    }

    /// Every page.
    pub fn whole(&self) -> Part {
        Part { first: 0, pages: self.pages() }
    }

    /// `pages` pages from `first`, if the object has them.
    pub fn part(&self, first: u64, pages: u64) -> Option<Part> {
        (pages > 0 && first.checked_add(pages)? <= self.pages()).then_some(Part { first, pages })
    }

    /// The physical page `i` of the object.
    pub fn frame(&self, i: u64) -> u64 {
        self.frames[i as usize]
    }

    /// How many pages from page `i` on follow each other in memory.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub fn row(&self, i: u64) -> u64 {
        let rest = &self.frames[i as usize..];
        1 + rest.windows(2).take_while(|pair| pair[1] == pair[0] + super::PAGE_SIZE).count() as u64
    }

    /// Is `phys` one of this object's pages?
    pub fn contains(&self, phys: u64) -> bool {
        self.sorted.binary_search(&phys).is_ok()
    }

    /// Map `part` of `obj` into `space` from `virt` under the capability node `node`
    /// (made by `Table::derive_mapping` for this object), on behalf of
    /// process `pid`. When the node is revoked the mapping is cut and
    /// `notify`'s bits are raised. On failure the node is freed.
    #[allow(clippy::too_many_arguments)]
    pub fn map_through(
        obj: &TryArc<MemObject>,
        part: Part,
        node: MappingNode,
        space: &Arc<AddressSpace>,
        virt: u64,
        writable: bool,
        pid: u64,
        notify: Option<(TryArc<Notification>, u64)>,
        limit: u64,
    ) -> Result<u64, MapThroughError> {
        {
            let left = PageSet::all(part.pages);
            let mut records = obj.records.lock();
            let room = records.len() < MAX_MAPPINGS && records.try_reserve_exact(1).is_ok();
            let Some(left) = left.filter(|_| room) else {
                drop(records);
                crate::cap::close_mapping_node(node);
                return Err(MapThroughError::NoMemory);
            };
            if let Some((n, _)) = &notify {
                n.holder_added(crate::cap::rights::SEND);
            }
            // Recorded before mapping: a revocation from now on finds the
            // record and cuts whatever the mapping got (it waits for the
            // space's lock if the mapping is under way).
            records.push(Record { node, space: Arc::downgrade(space), part, virt, writable, state: State::Pending, left, pid, notify });
        }
        // The node is checked under the space's lock after mapping, and the
        // record becomes `Mapped` under it: if the node was revoked before
        // that (or its record taken by `node_gone`), nothing stays mapped.
        let r = space.map_object(obj, part, virt, writable, limit, &|| crate::cap::mapping_node_alive(node) && obj.activate(node));
        match r {
            Ok(n) => Ok(n),
            Err(e) => {
                drop(obj.take_record(node));
                crate::cap::close_mapping_node(node);
                Err(match e {
                    MapObjectError::Revoked => MapThroughError::Revoked,
                    e => MapThroughError::Map(e),
                })
            }
        }
    }

    /// The mapping of `node` is in place (under the space's locks, from
    /// `map_object`'s `alive`). `false` if its record is gone: it was
    /// revoked meanwhile, and the mapping must be undone.
    fn activate(&self, node: MappingNode) -> bool {
        let mut records = self.records.lock();
        match records.iter_mut().find(|r| r.node == node && r.state == State::Pending) {
            Some(r) => {
                r.state = State::Mapped;
                true
            }
            None => false,
        }
    }

    /// `space` unmapped its page `phys` of this object at `virt` (under the
    /// space's locks, from `unmap_range`): count it off the one mapping it
    /// belonged to: the one that still has it (`PageSet`). `true` when that was the mapping's last page: call
    /// `reap` once the space's locks are released.
    pub fn unmapped(&self, space: *const AddressSpace, virt: u64, phys: u64) -> bool {
        let mut records = self.records.lock();
        let page_in = |r: &Record| virt.wrapping_sub(r.virt) / super::PAGE_SIZE;
        let found = records.iter_mut().find(|r| {
            let page = page_in(r);
            r.state == State::Mapped
                && core::ptr::eq(r.space.as_ptr(), space)
                && virt >= r.virt
                && page < r.part.pages
                && self.frame(r.part.first + page) == phys
                && r.left.has(page)
        });
        let Some(r) = found else { return false };
        let page = page_in(r);
        r.left.remove(page);
        if r.left.count == 0 {
            r.state = State::Unmapped;
        }
        r.left.count == 0
    }

    fn take_record(&self, node: MappingNode) -> Option<Record> {
        let mut records = self.records.lock();
        let k = records.iter().position(|r| r.node == node)?;
        let r = records.swap_remove(k);
        release_if_empty(&mut records);
        Some(r)
    }

    /// The capability node of a mapping was freed (`cap::Freed`). If it was
    /// revoked (its record is still here), cut the mapping, raise its
    /// notification and log `MEMORY_REVOKED`. A node freed because its
    /// mapping went away normally has no record left: nothing happens.
    pub fn node_gone(&self, node: MappingNode) {
        let Some(rec) = self.take_record(node) else { return };
        // Pending: its `activate` fails now and the mapping is undone.
        // Unmapped: the process let go of every page already.
        if rec.state != State::Mapped {
            return;
        }
        let Some(space) = rec.space.upgrade() else { return };
        // A BAR must disappear even when it was mapped read-only. The
        // memory object holds its PCI lease until all mappings and in-flight
        // removals (including their shootdowns) have finished.
        let unmap = rec.writable;
        let unmap = unmap || self.pci_lease.is_some();
        let cut = space.revoke_object(self, rec.part, &rec.left, rec.virt, unmap);
        if cut == 0 {
            // Already unmapped by the process itself: nothing happened to it.
            return;
        }
        if let Some((n, bits)) = &rec.notify {
            n.raise(*bits);
        }
        use crate::event::{Event, EventId, Key, Severity};
        Event::new(EventId::MemoryRevoked, Severity::Info)
            .with(Key::Pid, rec.pid)
            .with(Key::Object, self.id)
            .with(Key::Pages, cut)
            .with(Key::Reason, if unmap { "write_unmapped" } else { "read_zeroed" })
            .emit();
    }

    /// `space` no longer maps any page of this object: forget its records
    /// and free their nodes (a revocation has nothing left to cut there).
    /// A pending record belongs to a `map_through` still under way, which
    /// holds the space alive: it stays.
    pub fn forget(&self, space: *const AddressSpace) {
        self.drop_records(space, |s| s != State::Pending);
    }

    /// Drop `space`'s records whose mappings were unmapped completely
    /// (`unmapped` said so) and free their nodes. Called without the
    /// space's locks (closing a node takes the capability arena).
    pub fn reap(&self, space: *const AddressSpace) {
        self.drop_records(space, |s| s == State::Unmapped);
    }

    fn drop_records(&self, space: *const AddressSpace, which: impl Fn(State) -> bool) {
        loop {
            let rec = {
                let mut records = self.records.lock();
                let Some(k) = records.iter().position(|r| which(r.state) && core::ptr::eq(r.space.as_ptr(), space)) else { return };
                let r = records.swap_remove(k);
                release_if_empty(&mut records);
                r
            };
            // Without the record the node's `node_gone` does nothing. The
            // record (and its notification's count) goes outside the lock.
            crate::cap::close_mapping_node(rec.node);
            drop(rec);
        }
    }

    /// Mappings recorded now (self-tests).
    #[cfg(feature = "selftest")]
    pub fn mappings(&self) -> usize {
        self.records.lock().len()
    }
}

impl Drop for MemObject {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
        if self.device {
            // Not RAM of ours: nothing to free or charge back.
            return;
        }
        // Only when nothing maps the pages any more: every mapping holds a
        // reference, and drops it only after the TLB shootdown.
        for &p in &self.frames {
            // SAFETY: the pages were allocated in `create` with into_raw
            // and are owned by the object alone now.
            unsafe { frame::free_raw(p, 0) };
        }
        if let Some(charge) = &self.charge {
            charge.fetch_sub(self.frames.len() as u64, Ordering::AcqRel);
        }
    }
}

/// Self-test: one object in two address spaces, writable in one and
/// read-only in the other; what one writes the other reads (the same
/// physical pages). Overlapping and unaligned mappings are refused with
/// nothing mapped; at most `MAX_SHARED_OBJECTS` objects per space; the
/// creator's quota covers its objects; partial unmapping and dropping a
/// space keep the object alive for the other mapping and the capability;
/// when everything is gone every page and the charge are back.
#[cfg(feature = "selftest")]
pub fn test_mem_objects() -> bool {
    use super::addrspace::{AddressSpace, MAX_SHARED_OBJECTS, MapObjectError};
    use super::PAGE_SIZE;
    let kept = crate::selftest::kept_frames();
    let live0 = live();
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("mem_objects {}", name));
            ok = false;
        }
    };
    let (Ok(a), Ok(b)) = (AddressSpace::new(), AddressSpace::new()) else { return false };
    const LIMIT: u64 = 1 << 20;
    let (used, charge) = a.object_charge();
    let charge = charge.clone();
    let Ok(obj) = MemObject::create(crate::mm::frame::Account::Apps, 3, &charge, used, LIMIT) else { return false };
    check("charged", charge.load(Ordering::Acquire) == 3 && live() == live0 + 1);
    check("bad_size", MemObject::create(crate::mm::frame::Account::Apps, 0, &charge, 0, LIMIT).err() == Some(CreateError::BadSize));
    let near_max = Arc::new(AtomicU64::new(u64::MAX - 1));
    check("charge_overflow", MemObject::create(crate::mm::frame::Account::Apps, 2, &near_max, 0, u64::MAX).err() == Some(CreateError::Quota)
        && near_max.load(Ordering::Acquire) == u64::MAX - 1);
    check("total_overflow", MemObject::create(crate::mm::frame::Account::Apps, 1, &near_max, 1, u64::MAX).err() == Some(CreateError::Quota)
        && near_max.load(Ordering::Acquire) == u64::MAX - 1);
    check("too_big", MemObject::create(crate::mm::frame::Account::Apps, u64::MAX / 2, &charge, 0, u64::MAX).err() == Some(CreateError::NoMemory));
    check("quota", MemObject::create(crate::mm::frame::Account::Apps, 8, &charge, LIMIT - 10, LIMIT).err() == Some(CreateError::Quota) && charge.load(Ordering::Acquire) == 3);
    let (va, vb) = (0x40_0000, 0x80_0000);
    check("map_rw", a.map_object(&obj, obj.whole(), va, true, LIMIT, &|| true) == Ok(3));
    check("map_ro", b.map_object(&obj, obj.whole(), vb, false, LIMIT, &|| true) == Ok(3));
    // Borrowed pages are not the mapper's: `pages` counts only its own.
    check("not_counted", a.pages() == 0 && b.pages() == 0);
    let data = [0x5au8; 100];
    check("write_a", a.copy_to_user(va + 2 * PAGE_SIZE - 50, &data).is_ok());
    let mut got = [0u8; 100];
    check("read_b", b.copy_from_user(vb + 2 * PAGE_SIZE - 50, &mut got).is_ok() && got == data);
    check("b_read_only", b.copy_to_user(vb, &data).is_err());
    check("same_frames", a.translate(va).map(|t| t.0) == b.translate(vb).map(|t| t.0) && a.translate(va).is_some_and(|t| !t.1.exec));
    // Refusals leave nothing mapped.
    check("overlap", a.map_object(&obj, obj.whole(), va + PAGE_SIZE, false, LIMIT, &|| true) == Err(MapObjectError::Overlap) && a.translate(va + 3 * PAGE_SIZE).is_none());
    check("unaligned", a.map_object(&obj, obj.whole(), va + 1, false, LIMIT, &|| true) == Err(MapObjectError::BadRange));
    check("kernel_half", a.map_object(&obj, obj.whole(), crate::arch::paging::USER_END - PAGE_SIZE, false, LIMIT, &|| true) == Err(MapObjectError::BadRange));
    check("table_quota", a.map_object(&obj, obj.whole(), 0x4000_0000_0000, false, 0, &|| true) == Err(MapObjectError::NoMemory));
    // At most MAX_SHARED_OBJECTS different objects in one space.
    let mut many = alloc::vec::Vec::new();
    for i in 0..MAX_SHARED_OBJECTS {
        let Ok(o) = MemObject::create(crate::mm::frame::Account::Apps, 1, &charge, 0, LIMIT) else { return false };
        let r = a.map_object(&o, o.whole(), 0x100_0000 + i as u64 * PAGE_SIZE, false, LIMIT, &|| true);
        // `obj` is already one of them.
        check("many", if i + 1 < MAX_SHARED_OBJECTS { r == Ok(1) } else { r == Err(MapObjectError::NoMemory) });
        many.push(o);
    }
    drop(many);
    // Still mapped in `a`, so alive although our handles are gone.
    check("held_by_mapping", live() == live0 + MAX_SHARED_OBJECTS as u64);
    a.unmap_range(0x100_0000, MAX_SHARED_OBJECTS as u64);
    check("released", live() == live0 + 1);
    // Unmap part of `a`, then drop `a`: `b` still reads the data.
    check("unmap_part", a.unmap_range(va, 1) == 1 && a.translate(va).is_none());
    drop(a);
    check("b_after_a", b.copy_from_user(vb + 2 * PAGE_SIZE - 50, &mut got).is_ok() && got == data);
    // Same object twice in one space.
    check("twice", b.map_object(&obj, obj.whole(), vb + 16 * PAGE_SIZE, false, LIMIT, &|| true) == Ok(3));
    drop(obj);
    check("alive_while_mapped", live() == live0 + 1);
    check("unmap_all", b.unmap_range(vb, 3) == 3 && live() == live0 + 1 && b.unmap_range(vb + 16 * PAGE_SIZE, 3) == 3);
    check("freed", live() == live0 && charge.load(Ordering::Acquire) == 0);
    drop(b);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}

/// Self-test: revocation of mapped memory (John's option A plus a
/// notification). An object is mapped through a derived capability `c`:
/// writable in one space, read-only (with a notification) in another, and
/// through the root `h` itself in a third mapping. Revoking or closing at
/// or below `c` leaves the mappings alone; revoking `h` cuts the two made
/// through `c` before it returns: the reader sees zeros without a fault,
/// the writer's pages are gone, the notification has its bits, two
/// `MEMORY_REVOKED` events are logged; the mapping through `h` itself is
/// untouched. Mapping through a revoked capability or with `alive` false
/// maps nothing. Afterwards no node, record, object or page is left.
#[cfg(feature = "selftest")]
pub fn test_mem_revoke() -> bool {
    use super::PAGE_SIZE;
    use crate::cap::{Object, Table, flags, rights::*};
    use crate::event::EventId;
    let kept = crate::selftest::kept_frames();
    let base = (live(), crate::cap::live_nodes(), crate::ipc::live_notifications());
    let revoked0 = crate::event::count(EventId::MemoryRevoked).0;
    let never = || false;
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("mem_revoke {}", name));
            ok = false;
        }
    };
    {
        const LIMIT: u64 = 1 << 20;
        let (Ok(a), Ok(b)) = (AddressSpace::new(), AddressSpace::new()) else { return false };
        let Ok(t) = Table::new() else { return false };
        let (used, charge) = a.object_charge();
        let charge = charge.clone();
        let Ok(obj) = MemObject::create(crate::mm::frame::Account::Apps, 2, &charge, used, LIMIT) else { return false };
        let Ok(h) = t.insert_root(Object::Memory(obj.clone()), READ | WRITE | MAP | REVOKE, flags::TRANSFERABLE) else { return false };
        let Ok(c) = t.derive(h, READ | WRITE | MAP | REVOKE, 0) else { return false };
        let Some(n) = Notification::create() else { return false };
        let Ok(nh) = t.insert_root(Object::Notification(n.clone()), SEND | RECEIVE, 0) else { return false };
        let map = |via: u32, space: &Arc<AddressSpace>, virt: u64, writable: bool, notify: Option<(TryArc<Notification>, u64)>| {
            let need = MAP | READ | if writable { WRITE } else { 0 };
            match t.derive_mapping(via, need) {
                Ok((node, Object::Memory(m))) => MemObject::map_through(&m, m.whole(), node, space, virt, writable, 7, notify, LIMIT),
                Ok(_) => Err(MapThroughError::NoMemory),
                Err(_) => Err(MapThroughError::Revoked),
            }
        };
        let (va, vb, vh) = (0x40_0000, 0x80_0000, 0x100_0000);
        check("map_writer", map(c, &a, va, true, None) == Ok(2));
        check("map_reader", map(c, &b, vb, false, Some((n.clone(), 0x10))) == Ok(2));
        check("map_root", map(h, &a, vh, false, None) == Ok(2));
        check("records", obj.mappings() == 3);
        let data = [0xa5u8; 64];
        check("write", a.copy_to_user(va + PAGE_SIZE, &data).is_ok());
        let mut got = [0u8; 64];
        // The derived node needs its own rights: no write mapping without WRITE.
        let Ok(ro) = t.derive(c, READ | MAP, 0) else { return false };
        check("ro_cap", map(ro, &b, 0x200_0000, true, None) == Err(MapThroughError::Revoked) && b.translate(0x200_0000).is_none());
        // At or below `c`: the mappings stay.
        check("revoke_c", t.revoke(c).is_ok_and(|k| k == 1) && t.close(c).is_ok());
        check("intact", b.copy_from_user(vb + PAGE_SIZE, &mut got).is_ok() && got == data && a.translate(va).is_some());
        check("no_signal_yet", crate::ipc::wait(&t, nh, crate::ipc::Deadline::from_ns(0), &never) == Err(crate::syscall::WOULD_BLOCK));
        // `alive` false (revoked during the call): nothing stays mapped.
        check("alive_false", a.map_object(&obj, obj.whole(), 0x300_0000, false, LIMIT, &|| false) == Err(MapObjectError::Revoked) && a.translate(0x300_0000).is_none());
        // Revoke the root: the two mappings made through `c` are cut now.
        check("revoke_h", t.revoke(h).is_ok());
        check("reader_zeros", b.copy_from_user(vb + PAGE_SIZE, &mut got).is_ok() && got == [0u8; 64]);
        check("reader_ro", b.translate(vb).is_some_and(|(p, f)| p == zero_page() && !f.write && !f.exec) && b.copy_to_user(vb, &data).is_err());
        check("writer_gone", a.translate(va).is_none() && a.translate(va + PAGE_SIZE).is_none());
        check("root_kept", a.copy_from_user(vh + PAGE_SIZE, &mut got).is_ok() && got == data);
        check("signal", crate::ipc::wait(&t, nh, crate::ipc::Deadline::from_ns(0), &never) == Ok(0x10));
        check("events", crate::event::count(EventId::MemoryRevoked).0 == revoked0 + 2);
        check("records_after", obj.mappings() == 1);
        // `b` no longer maps the object: it let go of it.
        check("b_released", b.unmap_range(vb, 2) == 2 && b.translate(vb).is_none());
        // `a` still maps it through `h`; dropping `a` forgets the record.
        drop(a);
        check("forgotten", obj.mappings() == 0);
        drop((b, obj, n));
        let _ = t.close(nh);
        let _ = t.close(h);
    }
    check("leaks", (live(), crate::cap::live_nodes(), crate::ipc::live_notifications()) == base);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}

/// Self-test of mappings of a part of an object (ABI 0.61). Two mappings of one object take turns at the
/// same addresses with the same pages; unmapping and revoking must hit the right one, also when the
/// pages do not fit in one word of `PageSet`.
#[cfg(feature = "selftest")]
pub fn test_mem_parts() -> bool {
    use super::PAGE_SIZE;
    use crate::cap::{Object, Table, flags, rights::*};
    let kept = crate::selftest::kept_frames();
    let base = (live(), crate::cap::live_nodes());
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("mem_parts {}", name));
            ok = false;
        }
    };
    {
        const LIMIT: u64 = 1 << 20;
        const PAGES: u64 = 70;
        let Ok(a) = AddressSpace::new() else { return false };
        let Ok(t) = Table::new() else { return false };
        let (used, charge) = a.object_charge();
        let charge = charge.clone();
        let Ok(obj) = MemObject::create(crate::mm::frame::Account::Apps, PAGES, &charge, used, LIMIT) else { return false };
        let all = READ | WRITE | MAP | REVOKE;
        let Ok(h) = t.insert_root(Object::Memory(obj.clone()), all, flags::TRANSFERABLE) else { return false };
        let (Ok(s1), Ok(s2)) = (t.derive(h, all, 0), t.derive(h, all, 0)) else { return false };
        let (Ok(c1), Ok(c2)) = (t.derive(s1, all, 0), t.derive(s2, all, 0)) else { return false };
        let map = |via: u32, first: u64, pages: u64, virt: u64| {
            let part = obj.part(first, pages)?;
            let Ok((node, Object::Memory(m))) = t.derive_mapping(via, MAP | READ | WRITE) else { return None };
            MemObject::map_through(&m, part, node, &a, virt, true, 7, None, LIMIT).ok()
        };
        let shows = |virt: u64, page: u64| a.translate(virt).is_some_and(|(p, _)| p == obj.frame(page));
        for (first, pages) in [(0, 0), (0, PAGES + 1), (PAGES, 1), (u64::MAX, 2)] {
            check("outside", obj.part(first, pages).is_none());
        }
        let v = 0x40_0000;
        let at = |page: u64| v + (page - 1) * PAGE_SIZE;
        // Pages 1 to 68 of the object, with one page before and one after them.
        check("part", map(c1, 1, 68, v) == Some(68) && (1..69).all(|i| shows(at(i), i)));
        check("no_more", a.translate(v - PAGE_SIZE).is_none() && a.translate(at(69)).is_none());
        // A hole, which another mapping fills with the same pages: 65 and 66.
        check("hole", a.unmap_range(at(65), 2) == 2 && obj.mappings() == 1);
        check("filled", map(c2, 65, 2, at(65)) == Some(2) && obj.mappings() == 2);
        // Unmapped again, one page: it was the second mapping's, not the first's.
        check("one_less", a.unmap_range(at(65), 1) == 1 && obj.mappings() == 2);
        // All that the first one has left goes, and its record with it.
        check("rest", a.unmap_range(v, 64) == 64 && a.unmap_range(at(67), 2) == 2 && obj.mappings() == 1);
        check("still", shows(at(66), 66));
        check("again", map(c1, 60, 6, at(60)) == Some(6) && obj.mappings() == 2);
        // Revoked: only the pages that came through that capability.
        check("revoke_first", t.revoke(s1).is_ok() && a.translate(at(65)).is_none() && shows(at(66), 66));
        check("revoke_second", t.revoke(s2).is_ok() && a.translate(at(66)).is_none() && obj.mappings() == 0);
        drop(a);
        drop(obj);
        for handle in [s1, s2, h] {
            let _ = t.close(handle);
        }
    }
    check("leaks", (live(), crate::cap::live_nodes()) == base);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}

/// Self-test (DOS-056): a mapping's record follows exactly the pages it
/// still maps. A 2-page object is mapped writable through `c1` (under its
/// own subtree `s1`) and read-only through `c2` (under `s2`). Unmapping
/// `c1`'s mapping a page at a time drops its record when its last page
/// goes, although the space still maps the object through `c2`. `c2` is
/// then mapped read-only where `c1`'s mapping was: revoking `s1` must not
/// touch it (before, `c1`'s stale writable record unmapped it), revoking
/// `s2` turns both of `c2`'s mappings into zeros. A mapping that was partly
/// unmapped is cut only where it still maps. Nothing is left afterwards.
#[cfg(feature = "selftest")]
pub fn test_mem_stale_record() -> bool {
    use super::PAGE_SIZE;
    use crate::cap::{Object, Table, flags, rights::*};
    use crate::event::EventId;
    let kept = crate::selftest::kept_frames();
    let base = (live(), crate::cap::live_nodes());
    let revoked0 = crate::event::count(EventId::MemoryRevoked).0;
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("mem_stale_record {}", name));
            ok = false;
        }
    };
    {
        const LIMIT: u64 = 1 << 20;
        let Ok(a) = AddressSpace::new() else { return false };
        let Ok(t) = Table::new() else { return false };
        let (used, charge) = a.object_charge();
        let charge = charge.clone();
        let Ok(obj) = MemObject::create(crate::mm::frame::Account::Apps, 2, &charge, used, LIMIT) else { return false };
        let all = READ | WRITE | MAP | REVOKE;
        let Ok(h) = t.insert_root(Object::Memory(obj.clone()), all, flags::TRANSFERABLE) else { return false };
        let (Ok(s1), Ok(s2), Ok(s3)) = (t.derive(h, all, 0), t.derive(h, all, 0), t.derive(h, all, 0)) else { return false };
        let (Ok(c1), Ok(c2), Ok(c3)) = (t.derive(s1, READ | WRITE | MAP, 0), t.derive(s2, READ | MAP, 0), t.derive(s3, READ | WRITE | MAP, 0)) else { return false };
        let map = |via: u32, virt: u64, writable: bool| {
            let need = MAP | READ | if writable { WRITE } else { 0 };
            match t.derive_mapping(via, need) {
                Ok((node, Object::Memory(m))) => MemObject::map_through(&m, m.whole(), node, &a, virt, writable, 7, None, LIMIT),
                Ok(_) => Err(MapThroughError::NoMemory),
                Err(_) => Err(MapThroughError::Revoked),
            }
        };
        let (v1, v2, v3) = (0x40_0000, 0x80_0000, 0xc0_0000);
        check("map_c1", map(c1, v1, true) == Ok(2));
        check("map_c2", map(c2, v2, false) == Ok(2));
        let data = [0x3cu8; 32];
        check("write", a.copy_to_user(v1, &data).is_ok());
        // Partly unmapped: the record stays for the page still mapped.
        check("unmap_part", a.unmap_range(v1, 1) == 1 && obj.mappings() == 2);
        // Its last page: the record and its node go, `c2`'s stays.
        let nodes = crate::cap::live_nodes();
        check("unmap_rest", a.unmap_range(v1 + PAGE_SIZE, 1) == 1 && obj.mappings() == 1 && crate::cap::live_nodes() == nodes - 1);
        // `c2` read-only where `c1`'s writable mapping was.
        check("remap_c2", map(c2, v1, false) == Ok(2) && obj.mappings() == 2);
        check("revoke_s1", t.revoke(s1).is_ok());
        let mut got = [0u8; 32];
        check("c2_untouched", a.translate(v1).is_some_and(|(p, f)| p == obj.frame(0) && !f.write) && a.copy_from_user(v1, &mut got).is_ok() && got == data);
        check("no_event", crate::event::count(EventId::MemoryRevoked).0 == revoked0);
        check("revoke_s2", t.revoke(s2).is_ok());
        let zeros = |v: u64| a.translate(v).is_some_and(|(p, f)| p == zero_page() && !f.write) && a.translate(v + PAGE_SIZE).is_some_and(|(p, _)| p == zero_page());
        check("c2_zeroed", zeros(v1) && zeros(v2) && a.copy_from_user(v1, &mut got).is_ok() && got == [0u8; 32]);
        check("events", crate::event::count(EventId::MemoryRevoked).0 == revoked0 + 2);
        // Partly unmapped and then revoked: only the page still mapped is cut.
        check("map_c3", map(c3, v3, true) == Ok(2) && a.unmap_range(v3, 1) == 1);
        check("revoke_s3", t.revoke(s3).is_ok() && a.translate(v3 + PAGE_SIZE).is_none() && obj.mappings() == 0);
        check("unmap_zeros", a.unmap_range(v1, 2) == 2 && a.unmap_range(v2, 2) == 2);
        // DOS-058: the same, but revoked while the unmapping thread is
        // paused before it reaps the emptied record (state `Unmapped`): the
        // revocation must leave `c5`'s new mapping at that address alone.
        let (Ok(s4), Ok(s5)) = (t.derive(h, all, 0), t.derive(h, all, 0)) else { return false };
        let (Ok(c4), Ok(c5)) = (t.derive(s4, READ | WRITE | MAP, 0), t.derive(s5, READ | MAP, 0)) else { return false };
        let threads = crate::sched::list().len();
        check("map_c4", map(c4, v1, true) == Ok(2) && a.unmap_range(v1, 1) == 1);
        let unmapper = {
            let a = a.clone();
            crate::sched::spawn("mem-unmapper", move || {
                crate::testhook::arm_me(crate::testhook::Point::UnmapBeforeReap);
                a.unmap_range(v1 + PAGE_SIZE, 1);
            })
        };
        check("paused", unmapper.is_ok() && crate::testhook::wait_paused(3000));
        let events = crate::event::count(EventId::MemoryRevoked).0;
        check("map_c5", map(c5, v1, false) == Ok(2) && t.revoke(s4).is_ok());
        check("c5_untouched", a.translate(v1).is_some_and(|(p, f)| p == obj.frame(0) && !f.write) && crate::event::count(EventId::MemoryRevoked).0 == events);
        crate::testhook::release();
        check("unmapper_done", crate::sched::wait_threads(threads, 3000));
        check("unmap_c5", a.unmap_range(v1, 2) == 2 && obj.mappings() == 0);
        drop((a, obj));
        for x in [c2, c5, s1, s2, s3, s4, s5, h] {
            let _ = t.close(x);
        }
    }
    check("leaks", (live(), crate::cap::live_nodes()) == base);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}

/// What `test_many_objects` measured: unmapping four pages of as many objects from a space with one object, and
/// from one with as many as it can have; a mapping's node with an almost empty arena, and with one that is full
/// for programs.
#[cfg(feature = "selftest")]
pub static MANY_OBJECTS_NS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A program with as many mapped objects as it can have: one more is refused, and nothing changes; it can still
/// make capabilities, and everything is back when it has ended, each time. Then programs take every node that they
/// can: they get no more, while Toren's own services and the kernel do.
#[cfg(feature = "selftest")]
pub fn test_many_objects() -> bool {
    use super::PAGE_SIZE;
    use super::addrspace::MAX_SHARED_OBJECTS;
    use super::frame::Account;
    use crate::cap::{MAX_MAPPED, Object, Table, flags, rights::*};
    const LIMIT: u64 = 1 << 20;
    const BASE: u64 = 0x100_0000;
    const RIGHTS: u32 = READ | WRITE | MAP;
    let at = |i: u64| BASE + i * PAGE_SIZE;
    let left = || (live(), crate::cap::live_nodes(), crate::cap::chunks());
    let kept = crate::selftest::kept_frames();
    let base = left();
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("many_objects {}", name));
            ok = false;
        }
    };
    let least = |ns: &AtomicU64, f: &mut dyn FnMut()| {
        let start = crate::arch::monotonic_ns();
        f();
        ns.fetch_min(crate::arch::monotonic_ns() - start, Ordering::Relaxed);
    };
    MANY_OBJECTS_NS.iter().for_each(|ns| ns.store(u64::MAX, Ordering::Relaxed));
    let [few_unmap, many_unmap, few_node, many_node] = &MANY_OBJECTS_NS;

    for _ in 0..3 {
        let Ok(space) = AddressSpace::new() else { return false };
        let Ok(t) = Table::for_process(1, Account::Apps) else { return false };
        // A new object, mapped at `virt`, with no handle left to it, as a program has it.
        let add = |virt: u64| {
            let object = space.create_object(1, LIMIT).ok()?;
            let h = t.insert_root(Object::Memory(object.clone()), RIGHTS, flags::TRANSFERABLE).ok()?;
            let mapped = match t.derive_mapping(h, RIGHTS) {
                Ok((node, _)) => MemObject::map_through(&object, object.whole(), node, &space, virt, true, 1, None, LIMIT).ok(),
                Err(_) => None,
            };
            t.close(h).ok()?;
            mapped
        };
        let most = MAX_SHARED_OBJECTS as u64;
        check("first", (0..4).all(|i| add(at(i)) == Some(1)));
        least(few_unmap, &mut || {
            space.unmap_range(BASE, 4);
        });
        check("all", (0..most).all(|i| add(at(i)) == Some(1)));
        let full = left();
        check("one_more", add(at(most)).is_none() && left() == full && space.translate(at(most)).is_none());
        check("handles_left", t.budget_used() == 0 && t.insert_root(Object::NewCode, 0, 0).is_ok_and(|h| t.close(h).is_ok()));
        // The last ones in the list are what takes longest to find.
        least(many_unmap, &mut || {
            space.unmap_range(at(most - 4), 4);
        });
        check("room_again", left().0 == full.0 - 4 && add(at(most - 1)) == Some(1));
        // Pages of many objects in one call, then the end of the program with the rest.
        check("half", space.unmap_range(BASE, most / 2) == most / 2);
        drop(t);
        drop(space);
        check("ended", left() == base);
    }

    {
        let Ok(space) = AddressSpace::new() else { return false };
        let Ok(object) = space.create_object(1, LIMIT) else { return false };
        let Ok(ours) = Table::with_owner(0) else { return false };
        let Ok(h) = ours.insert_root(Object::Memory(object.clone()), RIGHTS | REVOKE, flags::TRANSFERABLE) else { return false };
        // Nodes without a mapping, like those of a call that is still under way.
        let one = |t: &Table, h: u32| t.derive_mapping(h, RIGHTS).ok().map(|(node, _)| node);
        let again = |ns: &AtomicU64| (0..10).for_each(|_| least(ns, &mut || {
            one(&ours, h).into_iter().for_each(crate::cap::close_mapping_node);
        }));
        again(few_node);
        let mut nodes = Vec::new();
        let mut programs = Vec::new();
        let refused = loop {
            let Ok(t) = Table::for_process(1, Account::Apps) else { break false };
            let Ok(theirs) = ours.derive_into(h, RIGHTS, 0, &t) else { break true };
            let before = nodes.len();
            if nodes.try_reserve(MAX_MAPPED as usize).is_err() || programs.try_reserve(1).is_err() {
                break false;
            }
            nodes.extend(core::iter::from_fn(|| one(&t, theirs)));
            let got = nodes.len() - before;
            programs.push(t);
            if got < MAX_MAPPED as usize {
                break true;
            }
        };
        check("programs_full", refused && Table::for_process(1, Account::Apps).is_ok_and(|t| ours.derive_into(h, RIGHTS, 0, &t).is_err()));
        // All that a service of Toren's own can have.
        check("for_toren", Table::for_process(1, Account::Trusted).is_ok_and(|t| {
            let theirs = ours.derive_into(h, RIGHTS, 0, &t);
            let more = theirs.is_ok_and(|theirs| {
                let before = nodes.len();
                nodes.extend((0..MAX_MAPPED).map_while(|_| one(&t, theirs)));
                nodes.len() - before == MAX_MAPPED as usize
            });
            (1..crate::cap::BUDGET).all(|_| t.insert_root(Object::NewCode, 0, 0).is_ok()) && more
        }));
        again(many_node);
        nodes.drain(..).for_each(crate::cap::close_mapping_node);
        check("programs_again", programs.pop().is_some_and(|t| t.insert_root(Object::NewCode, 0, 0).is_ok()));
    }
    check("leaks", left() == base);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}
