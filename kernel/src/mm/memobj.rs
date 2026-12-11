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

use super::frame;
use super::tryarc::TryArc;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// At most this many pages per object (16 MiB, like `mem_map`).
pub const MAX_OBJECT_PAGES: u64 = 4096;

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
    charge: Arc<AtomicU64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateError {
    /// 0 pages or more than `MAX_OBJECT_PAGES`.
    BadSize,
    /// The creator's quota would be exceeded.
    Quota,
    /// No physical pages or kernel memory.
    NoMemory,
}

impl MemObject {
    /// A new object of `pages` zeroed pages, charged to `charge` (checked
    /// against `limit` together with `used`, the creator's other pages).
    pub fn create(pages: u64, charge: &Arc<AtomicU64>, used: u64, limit: u64) -> Result<TryArc<MemObject>, CreateError> {
        if pages == 0 || pages > MAX_OBJECT_PAGES {
            return Err(CreateError::BadSize);
        }
        // Reserve the charge first, so two calls at once cannot both pass.
        let before = charge.fetch_add(pages, Ordering::AcqRel);
        if used.saturating_add(before).saturating_add(pages) > limit {
            charge.fetch_sub(pages, Ordering::AcqRel);
            return Err(CreateError::Quota);
        }
        let mut frames = Vec::new();
        let mut sorted = Vec::new();
        if frames.try_reserve_exact(pages as usize).is_err() || sorted.try_reserve_exact(pages as usize).is_err() {
            charge.fetch_sub(pages, Ordering::AcqRel);
            return Err(CreateError::NoMemory);
        }
        for _ in 0..pages {
            match frame::alloc() {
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
        let obj = MemObject { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), frames, sorted, charge: charge.clone() };
        // On failure the object is dropped, which frees the pages and the
        // charge and counts it out of `LIVE` again.
        TryArc::new(obj).map_err(|_| CreateError::NoMemory)
    }

    pub fn pages(&self) -> u64 {
        self.frames.len() as u64
    }

    /// The physical page `i` of the object.
    pub fn frame(&self, i: u64) -> u64 {
        self.frames[i as usize]
    }

    /// Is `phys` one of this object's pages?
    pub fn contains(&self, phys: u64) -> bool {
        self.sorted.binary_search(&phys).is_ok()
    }
}

impl Drop for MemObject {
    fn drop(&mut self) {
        // Only when nothing maps the pages any more: every mapping holds a
        // reference, and drops it only after the TLB shootdown.
        for &p in &self.frames {
            // SAFETY: the pages were allocated in `create` with into_raw
            // and are owned by the object alone now.
            unsafe { frame::free_raw(p, 0) };
        }
        self.charge.fetch_sub(self.frames.len() as u64, Ordering::AcqRel);
        LIVE.fetch_sub(1, Ordering::Relaxed);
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
    let Ok(obj) = MemObject::create(3, &charge, used, LIMIT) else { return false };
    check("charged", charge.load(Ordering::Acquire) == 3 && live() == live0 + 1);
    check("bad_size", MemObject::create(0, &charge, 0, LIMIT).err() == Some(CreateError::BadSize));
    check("too_big", MemObject::create(MAX_OBJECT_PAGES + 1, &charge, 0, LIMIT).err() == Some(CreateError::BadSize));
    check("quota", MemObject::create(8, &charge, LIMIT - 10, LIMIT).err() == Some(CreateError::Quota) && charge.load(Ordering::Acquire) == 3);
    let (va, vb) = (0x40_0000, 0x80_0000);
    check("map_rw", a.map_object(&obj, va, true, LIMIT) == Ok(3));
    check("map_ro", b.map_object(&obj, vb, false, LIMIT) == Ok(3));
    // Borrowed pages are not the mapper's: `pages` counts only its own.
    check("not_counted", a.pages() == 0 && b.pages() == 0);
    let data = [0x5au8; 100];
    check("write_a", a.copy_to_user(va + 2 * PAGE_SIZE - 50, &data).is_ok());
    let mut got = [0u8; 100];
    check("read_b", b.copy_from_user(vb + 2 * PAGE_SIZE - 50, &mut got).is_ok() && got == data);
    check("b_read_only", b.copy_to_user(vb, &data).is_err());
    check("same_frames", a.translate(va).map(|t| t.0) == b.translate(vb).map(|t| t.0) && a.translate(va).is_some_and(|t| !t.1.exec));
    // Refusals leave nothing mapped.
    check("overlap", a.map_object(&obj, va + PAGE_SIZE, false, LIMIT) == Err(MapObjectError::Overlap) && a.translate(va + 3 * PAGE_SIZE).is_none());
    check("unaligned", a.map_object(&obj, va + 1, false, LIMIT) == Err(MapObjectError::BadRange));
    check("kernel_half", a.map_object(&obj, crate::arch::paging::USER_END - PAGE_SIZE, false, LIMIT) == Err(MapObjectError::BadRange));
    check("table_quota", a.map_object(&obj, 0x4000_0000_0000, false, 0) == Err(MapObjectError::NoMemory));
    // At most MAX_SHARED_OBJECTS different objects in one space.
    let mut many = alloc::vec::Vec::new();
    for i in 0..MAX_SHARED_OBJECTS {
        let Ok(o) = MemObject::create(1, &charge, 0, LIMIT) else { return false };
        let r = a.map_object(&o, 0x100_0000 + i as u64 * PAGE_SIZE, false, LIMIT);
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
    check("twice", b.map_object(&obj, vb + 16 * PAGE_SIZE, false, LIMIT) == Ok(3));
    drop(obj);
    check("alive_while_mapped", live() == live0 + 1);
    check("unmap_all", b.unmap_range(vb, 3) == 3 && live() == live0 + 1 && b.unmap_range(vb + 16 * PAGE_SIZE, 3) == 3);
    check("freed", live() == live0 && charge.load(Ordering::Acquire) == 0);
    drop(b);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}
