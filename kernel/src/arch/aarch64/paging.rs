//! Our own page tables for aarch64: 4 KiB granule, 48-bit addresses, 4 levels.
//!
//! The architecture keeps the two halves apart: TTBR1_EL1 holds the kernel's
//! tables and TTBR0_EL1 a process's, so a process never needs a copy of the
//! kernel half. W^X is enforced as on x86_64: `map` refuses it, `audit` counts,
//! and SCTLR_EL1.WXN makes the CPU refuse to run writable memory as well.
//!
//! Entries are only reached as atomics (`entries`), as on x86_64 (DOS-014). The
//! CPU does not write to them: hardware access and dirty flags stay off.
//!
//! A valid entry is never changed to another valid one: the architecture wants
//! it removed and the TLBs flushed in between ("break-before-make").

use super::{platform, serial};
use crate::limine;
use crate::mm::{self, CacheMode, MapError, MapFlags, PAGE_SIZE, align_down, align_up, frame, phys_to_virt};
use crate::sync::Mutex;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU64, Ordering};

const VALID: u64 = 1 << 0;
/// A table (levels 0-2) or a page (level 3); a block has it clear.
const TABLE: u64 = 1 << 1;
const ATTR: u64 = 7 << 2;
const AP_USER: u64 = 1 << 6;
const AP_READONLY: u64 = 1 << 7;
const INNER_SHAREABLE: u64 = 3 << 8;
const ACCESSED: u64 = 1 << 10;
const NOT_GLOBAL: u64 = 1 << 11;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
const ADDR: u64 = 0x0000_ffff_ffff_f000;
const HUGE: u64 = 2 * 1024 * 1024;
const GIB: u64 = 1 << 30;

/// MAIR_EL1: 0 = write-back RAM (as Limine has it), 1 = write-combining,
/// 2 = device registers (nGnRE).
const MAIR: u64 = 0x04_44_ff;
const ATTR_RAM: u64 = 0 << 2;
const ATTR_COMBINING: u64 = 1 << 2;
const ATTR_DEVICE: u64 = 2 << 2;

/// TCR_EL1 without the physical address size: 48-bit halves, 4 KiB granules,
/// cacheable and inner-shareable table walks.
const TCR: u64 = 16 | 16 << 16 | 0b01_01 << 8 | 0b11 << 12 | 0b01_01 << 24 | 0b11 << 28 | 0b10 << 30;
const TCR_EPD0: u64 = 1 << 7;

static ROOT: AtomicU64 = AtomicU64::new(0);
/// An empty TTBR0 table, for threads without a process.
static NO_USER: AtomicU64 = AtomicU64::new(0);
static TABLES: AtomicU64 = AtomicU64::new(0);
static HUGE_PAGES: AtomicU64 = AtomicU64::new(0);
static LOCK: Mutex<()> = Mutex::new(());

/// The first address above the user half.
pub const USER_END: u64 = 0x0000_8000_0000_0000;

unsafe extern "C" {
    static __requests_start: u8;
    static __requests_end: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __relro_start: u8;
    static __relro_end: u8;
    static __data_start: u8;
    static __data_end: u8;
}

macro_rules! read_reg {
    ($name:literal) => {{
        let v: u64;
        // SAFETY: reads a register that has no side effect when read.
        unsafe { asm!(concat!("mrs {}, ", $name), out(reg) v, options(nomem, nostack, preserves_flags)) };
        v
    }};
}

// ---- Before our own tables ----

/// Tables for TTBR0, which is free from the start (Limine's protocol). First they show the serial port, so that a kernel that fails before
/// `init` can say so; then the code that switches TTBR1, at its physical address.
#[repr(C, align(4096))]
struct EarlyTable([AtomicU64; 512]);
static EARLY_ROOT: EarlyTable = EarlyTable([const { AtomicU64::new(0) }; 512]);
static EARLY: [EarlyTable; 2] = [const { EarlyTable([const { AtomicU64::new(0) }; 512]) }; 2];

/// The physical address of something in the kernel image.
fn image_phys(virt: u64) -> Option<u64> {
    let exe = limine::EXECUTABLE_ADDRESS.response()?;
    Some(virt - exe.virtual_base + exe.physical_base)
}

/// Map the GiB around `phys` at its own address, through EARLY table `slot`.
fn early_map(slot: usize, phys: u64, bits: u64) -> Option<()> {
    if phys >= 1 << 48 {
        return None;
    }
    let table = &EARLY[slot].0;
    let below = image_phys(table.as_ptr() as u64)?;
    table[(phys >> 30 & 511) as usize].store(align_down(phys, GIB) | bits | VALID | ACCESSED, Ordering::Release);
    EARLY_ROOT.0[(phys >> 39 & 511) as usize].store(below | TABLE | VALID, Ordering::Release);
    let root = image_phys(EARLY_ROOT.0.as_ptr() as u64)?;
    // Our lower half (size, granule, walk attributes), Limine's upper half.
    let tcr = read_reg!("tcr_el1") & !(0xffff | TCR_EPD0) | TCR & 0xffff;
    // SAFETY: nothing uses the lower half yet, and the table is complete.
    unsafe {
        asm!(
            "dsb ish", "msr ttbr0_el1, {root}", "msr tcr_el1, {tcr}", "isb", "tlbi vmalle1", "dsb nsh", "isb",
            root = in(reg) root,
            tcr = in(reg) tcr,
            options(nostack, preserves_flags),
        );
    }
    Some(())
}

/// The serial port at its physical address, until `init` maps it for good.
pub fn early_serial(base: u64) {
    // Limine leaves the attributes it does not use at 0: strongly ordered device memory.
    let mair = read_reg!("mair_el1");
    let Some(device) = (0..8u64).find(|i| mair >> (i * 8) & 0xff == 0) else { return };
    if early_map(0, base, device << 2 | PXN | UXN).is_some() {
        // SAFETY: just mapped as device memory; `init` moves it.
        unsafe { serial::set_base(base) };
    }
}

global_asm!(
    ".section .text",
    ".balign 64",
    ".global toren_switch_tables",
    ".hidden toren_switch_tables",
    // x0 = new TTBR1, x1 = MAIR, x2 = TCR. Called at its physical address, through
    // TTBR0: the kernel half is switched off while its tables are replaced, so no
    // TLB can ever hold entries from both the old and the new ones.
    "toren_switch_tables:",
    "mrs x3, tcr_el1",
    "orr x3, x3, #(1 << 23)", // EPD1: no walks in the kernel half
    "msr tcr_el1, x3",
    "isb",
    "tlbi vmalle1",
    "dsb nsh",
    "isb",
    "msr mair_el1, x1",
    "msr ttbr1_el1, x0",
    "isb",
    "msr tcr_el1, x2",
    "isb",
    "tlbi vmalle1",
    "dsb nsh",
    "isb",
    "ret",
);

unsafe extern "C" {
    fn toren_switch_tables();
}

// ---- Tables ----

/// The entries of the table at `phys`, as shared atomic values. Never `&mut`.
fn entries(phys: u64) -> &'static [AtomicU64; 512] {
    // SAFETY: `phys` is a page table: a page the tables own, never freed, and
    // reached writable through the HHDM. All access to the entries is atomic.
    unsafe { &*(phys_to_virt(phys) as *const [AtomicU64; 512]) }
}

fn entry(phys: u64, i: usize) -> u64 {
    entries(phys)[i].load(Ordering::Acquire)
}

fn index(virt: u64, level: u32) -> usize {
    ((virt >> (12 + 9 * level)) & 511) as usize
}

fn is_table(e: u64) -> bool {
    e & (VALID | TABLE) == VALID | TABLE
}

/// New entries can be used by the very next access.
fn publish() {
    // SAFETY: barriers only.
    unsafe { asm!("dsb ishst", "isb", options(nostack, preserves_flags)) };
}

/// Forget `pages` kernel or user pages from `virt`, on every core: the hardware
/// broadcasts it, so no core has to be interrupted.
pub fn flush(virt: u64, pages: u64) {
    // SAFETY: barriers and TLB maintenance, which never change what is mapped.
    unsafe {
        asm!("dsb ishst", options(nostack, preserves_flags));
        for i in 0..pages {
            asm!("tlbi vaae1is, {}", in(reg) (virt >> 12).wrapping_add(i) & ((1 << 44) - 1), options(nostack, preserves_flags));
        }
        asm!("dsb ish", "isb", options(nostack, preserves_flags));
    }
}

fn leaf_bits(f: MapFlags, huge: bool) -> u64 {
    let mut b = VALID | ACCESSED | INNER_SHAREABLE;
    if !huge {
        b |= TABLE;
    }
    if !f.write {
        b |= AP_READONLY;
    }
    if f.user {
        b |= AP_USER | NOT_GLOBAL;
    }
    // Never both: the kernel does not run user pages, nor a program the kernel's.
    if !f.exec || f.user {
        b |= PXN;
    }
    if !f.exec || !f.user {
        b |= UXN;
    }
    b | match f.cache {
        CacheMode::WriteBack => ATTR_RAM,
        CacheMode::WriteCombining => ATTR_COMBINING,
        CacheMode::Uncached => ATTR_DEVICE,
    }
}

/// Follow an entry to the next level, making the table if it is missing. Needs `LOCK`.
fn next(e: &AtomicU64) -> Result<u64, MapError> {
    let mut v = e.load(Ordering::Acquire);
    if v & VALID == 0 {
        // The page comes zeroed; the tables own it from now on.
        v = frame::alloc().ok_or(MapError::OutOfMemory)?.into_raw() | TABLE | VALID;
        TABLES.fetch_add(1, Ordering::Relaxed);
        e.store(v, Ordering::Release);
    } else if v & TABLE == 0 {
        return Err(MapError::HugePageInTheWay);
    }
    Ok(v & ADDR)
}

fn map_in(root: u64, virt: u64, phys: u64, size: u64, flags: MapFlags) -> Result<(), MapError> {
    let l2 = next(&entries(root)[index(virt, 3)])?;
    let l1 = next(&entries(l2)[index(virt, 2)])?;
    let huge = size == HUGE;
    let leaf = if huge { &entries(l1)[index(virt, 1)] } else { &entries(next(&entries(l1)[index(virt, 1)])?)[index(virt, 0)] };
    if leaf.load(Ordering::Acquire) & VALID != 0 {
        return Err(MapError::AlreadyMapped);
    }
    leaf.store(phys | leaf_bits(flags, huge), Ordering::Release);
    if huge {
        HUGE_PAGES.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

/// Look up `virt` below `root`: (physical address, leaf entry).
fn translate_in(root: u64, virt: u64) -> Option<(u64, u64)> {
    let mut table = root;
    for level in (0..=3).rev() {
        let e = entry(table, index(virt, level));
        if e & VALID == 0 {
            return None;
        }
        if level == 0 || !is_table(e) {
            let mask = (PAGE_SIZE << (9 * level)) - 1;
            return Some(((e & ADDR & !mask) + (virt & mask), e));
        }
        table = e & ADDR;
    }
    None
}

/// Map a non-executable page (4 KiB or 2 MiB) in the kernel half.
pub fn map(virt: u64, phys: u64, size: u64, flags: MapFlags) -> Result<(), MapError> {
    if flags.write && flags.exec {
        return Err(MapError::WriteAndExecute);
    }
    if flags.exec {
        return Err(MapError::InvalidFlags);
    }
    if virt < USER_END || flags.user {
        return Err(MapError::InvalidRange);
    }
    let _g = LOCK.lock();
    map_in(ROOT.load(Ordering::Relaxed), virt, phys, size, flags)?;
    publish();
    Ok(())
}

/// Remove a 4 KiB mapping and return the physical page. No core can reach it
/// any more when this returns.
pub fn unmap(virt: u64) -> Option<u64> {
    let phys = remove(virt)?;
    super::smp::tlb_shootdown(virt, 1);
    Some(phys)
}

/// Unmap `pages` pages from `virt` and hand each physical page to `freed` once
/// no core can reach it. Pages that were not mapped are skipped.
pub fn unmap_range(virt: u64, pages: u64, mut freed: impl FnMut(u64)) {
    const BATCH: usize = 64;
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(BATCH as u64);
        let start = virt + done * PAGE_SIZE;
        let mut phys = [0u64; BATCH];
        let mut count = 0;
        for p in (0..n).filter_map(|i| remove(start + i * PAGE_SIZE)) {
            phys[count] = p;
            count += 1;
        }
        if count > 0 {
            super::smp::tlb_shootdown(start, n);
        }
        phys[..count].iter().for_each(|&p| freed(p));
        done += n;
    }
}

fn remove(virt: u64) -> Option<u64> {
    if virt < USER_END {
        return None;
    }
    let _g = LOCK.lock();
    let mut table = ROOT.load(Ordering::Relaxed);
    for level in (1..=3).rev() {
        let e = entry(table, index(virt, level));
        if !is_table(e) {
            return None;
        }
        table = e & ADDR;
    }
    let old = entries(table)[index(virt, 0)].swap(0, Ordering::AcqRel);
    (old & VALID != 0).then_some(old & ADDR)
}

/// Look up an address in the kernel half, without a lock: its tables are never freed.
pub fn translate(virt: u64) -> Option<(u64, u64)> {
    match ROOT.load(Ordering::Relaxed) {
        0 => None,
        _ if virt < USER_END => None,
        root => translate_in(root, virt),
    }
}

pub fn mapping(virt: u64) -> Option<(u64, MapFlags)> {
    let (phys, e) = translate(virt)?;
    Some((phys, decode(e)))
}

/// What a leaf entry allows. A memory type we never use counts as executable,
/// so that `mm::map_phys` never accepts it (DOS-017).
pub fn decode(e: u64) -> MapFlags {
    let cache = match e & ATTR {
        ATTR_RAM => CacheMode::WriteBack,
        ATTR_COMBINING => CacheMode::WriteCombining,
        ATTR_DEVICE => CacheMode::Uncached,
        _ => return MapFlags { exec: true, ..MapFlags::READ },
    };
    MapFlags { write: e & AP_READONLY == 0, exec: e & (PXN | UXN) != PXN | UXN, user: e & AP_USER != 0, cache }
}

/// The kernel's relocated read-only range, `[start, end)` (DOS-188).
pub fn relro_range() -> (u64, u64) {
    (&raw const __relro_start as u64, &raw const __relro_end as u64)
}

/// Is the page at `virt` (writable, executable)?
pub fn page_rights(virt: u64) -> Option<(bool, bool)> {
    mapping(virt).map(|(_, f)| (f.write, f.exec))
}

// ---- Boot ----

/// A mandatory boot mapping failed (DOS-018): stop while the boot loader's
/// tables are still in use, so that the message can be written.
fn boot_map_failed(what: &str, virt: u64, err: MapError) -> ! {
    crate::panic::bug_with(crate::panic::Bug::BootMapFailed, format_args!("{} {:#x}: {:?}", what, virt, err))
}

/// Map a range of the HHDM, with 2 MiB pages where they fit. Two entries of the
/// memory map may share a page at the edge, so a page that is already mapped to
/// the same place is fine; anything else is an error.
fn map_range(root: u64, virt: u64, phys: u64, len: u64, flags: MapFlags) -> Result<(), (u64, MapError)> {
    let mut off = 0;
    while off < len {
        let (v, p) = (virt + off, phys + off);
        if v % HUGE == 0 && p % HUGE == 0 && len - off >= HUGE && map_in(root, v, p, HUGE, flags).is_ok() {
            off += HUGE;
            continue;
        }
        match map_in(root, v, p, PAGE_SIZE, flags) {
            Ok(()) => {}
            Err(MapError::AlreadyMapped | MapError::HugePageInTheWay) if translate_in(root, v).map(|t| t.0) == Some(p) => {}
            Err(e) => return Err((v, e)),
        }
        off += PAGE_SIZE;
    }
    Ok(())
}

fn new_table() -> u64 {
    let Some(table) = frame::alloc() else { boot_map_failed("root", 0, MapError::OutOfMemory) };
    TABLES.fetch_add(1, Ordering::Relaxed);
    table.into_raw()
}

/// Build the kernel's own page tables and switch to them.
pub fn init() {
    let exe = limine::EXECUTABLE_ADDRESS.response().expect("kernel address missing");
    let map = limine::MEMMAP.response().expect("memory map missing");
    let hhdm = mm::hhdm_offset();
    if read_reg!("mair_el1") & 0xff != MAIR & 0xff {
        // RAM must keep its memory type while the tables are switched.
        boot_map_failed("MAIR_EL1", read_reg!("mair_el1"), MapError::Conflict);
    }
    let root = new_table();
    let no_user = new_table();

    // 1. The kernel, section by section, with exactly the rights it needs.
    let to_phys = |v: u64| v - exe.virtual_base + exe.physical_base;
    let sections = [
        ("requests", &raw const __requests_start, &raw const __requests_end, MapFlags::RW),
        ("text", &raw const __text_start, &raw const __text_end, MapFlags::RX),
        ("rodata", &raw const __rodata_start, &raw const __rodata_end, MapFlags::READ),
        ("relro", &raw const __relro_start, &raw const __relro_end, MapFlags::READ),
        ("data", &raw const __data_start, &raw const __data_end, MapFlags::RW),
    ];
    let inject = crate::test::boot_map_fault();
    for (name, start, end, flags) in sections {
        let mut v = align_down(start as u64, PAGE_SIZE);
        while v < align_up(end as u64, PAGE_SIZE) {
            // Fault injection for the test case `boot-map-fail`: the first code page.
            let r = if inject && name == "text" { Err(MapError::OutOfMemory) } else { map_in(root, v, to_phys(v), PAGE_SIZE, flags) };
            if let Err(e) = r {
                boot_map_failed(name, v, e);
            }
            v += PAGE_SIZE;
        }
    }

    // 2. The HHDM: all RAM, never executable, and the kernel's own image only
    //    readable there (physical W^X). Device registers are mapped when needed.
    let entries = || mm::allocator_boot_map(map).filter(|e| !matches!(e.kind, limine::MEMMAP_BAD_MEMORY | limine::MEMMAP_RESERVED));
    let executable = |e: &limine::MemmapEntry| e.kind == limine::MEMMAP_EXECUTABLE_AND_MODULES;
    for e in entries().filter(executable).chain(entries().filter(|e| !executable(e))) {
        let start = align_down(e.base, PAGE_SIZE);
        let end = align_up(e.base + e.length, PAGE_SIZE);
        // The next slot is the heap's.
        if hhdm.checked_add(end).is_none_or(|v| v > mm::slot_base(mm::SLOT_HEAP)) {
            boot_map_failed("hhdm physical range", e.base, MapError::Conflict);
        }
        let flags = match e.kind {
            limine::MEMMAP_FRAMEBUFFER => MapFlags { cache: CacheMode::WriteCombining, ..MapFlags::RW },
            limine::MEMMAP_EXECUTABLE_AND_MODULES | limine::MEMMAP_RESERVED_MAPPED => MapFlags::READ,
            _ => MapFlags::RW,
        };
        if let Err((v, e)) = map_range(root, hhdm + start, start, end - start, flags) {
            boot_map_failed("hhdm", v, e);
        }
    }

    // 3. The serial port, so that it works right after the switch too.
    let uart = platform::get().uart.map(|u| u.base);
    if let Some(base) = uart
        && let Err(e) = map_in(root, hhdm + align_down(base, PAGE_SIZE), align_down(base, PAGE_SIZE), PAGE_SIZE, MapFlags::MMIO)
    {
        boot_map_failed("serial port", base, e);
    }

    // 4. Switch. Stack, console and everything else in use lies in the HHDM or
    //    the kernel, at the same addresses in both sets of tables.
    let switch = to_phys(toren_switch_tables as *const () as u64);
    let address_size = (read_reg!("id_aa64mmfr0_el1") & 0xf).min(5);

    if early_map(1, switch, ATTR_RAM | INNER_SHAREABLE | AP_READONLY | UXN).is_none() {
        boot_map_failed("table switch", switch, MapError::InvalidRange);
    }
    // SAFETY: interrupts are masked. `switch` is the code above, mapped at its
    // physical address in TTBR0; it uses no stack and returns to the kernel half,
    // which the new tables map as the old ones did.
    unsafe {
        asm!(
            "dsb ish", "isb", "blr {f}",
            f = in(reg) switch,
            inout("x0") root => _, inout("x1") MAIR => _, inout("x2") TCR | address_size << 32 => _,
            out("x3") _, out("lr") _,
            options(nostack),
        );
    }
    ROOT.store(root, Ordering::Release);
    NO_USER.store(no_user, Ordering::Release);
    if let Some(base) = uart {
        // SAFETY: mapped as device memory in step 3, for good.
        unsafe { serial::set_base(hhdm + base) };
    }
    // SAFETY: an empty table: the lower half is closed until a process has one.
    unsafe { load_root(no_user) };
    super::enable_protections();
}

/// Visit each kernel mapping: physical address, size, writable, executable. The
/// caller holds LOCK, so the visitor must not allocate.
fn walk(_locked: &crate::sync::Guard<'_, ()>, f: &mut impl FnMut(u64, u64, bool, bool)) {
    fn level_down(table: u64, level: u32, f: &mut impl FnMut(u64, u64, bool, bool)) {
        for e in entries(table) {
            let e = e.load(Ordering::Acquire);
            if e & VALID == 0 {
                continue;
            }
            if level > 0 && is_table(e) {
                level_down(e & ADDR, level - 1, f);
            } else {
                let d = decode(e);
                f(e & ADDR, PAGE_SIZE << (9 * level), d.write, d.exec);
            }
        }
    }
    level_down(ROOT.load(Ordering::Relaxed), 3, f);
}

/// Count mappings that are writable and executable, and executable physical
/// memory that is writable through another address.
pub fn audit() -> mm::WxAudit {
    audit_with_capacity(64)
}

/// `audit` with a chosen first buffer size (the self-test uses 1).
pub fn audit_with_capacity(initial: usize) -> mm::WxAudit {
    use alloc::vec::Vec;
    // Allocate before taking the lock; retry with more if it was not enough.
    let mut exec: Vec<(u64, u64)> = Vec::new();
    let mut want = initial.max(1);
    loop {
        exec.clear();
        exec.reserve(want);
        let g = LOCK.lock();
        let mut a = mm::WxAudit::default();
        let mut overflow = false;
        walk(&g, &mut |pa, size, w, x| {
            a.mappings += 1;
            a.virtual_wx += u64::from(w && x);
            if x {
                let room = exec.len() < exec.capacity();
                match exec.last_mut() {
                    Some(last) if last.1 == pa => last.1 = pa + size,
                    _ if room => exec.push((pa, pa + size)),
                    _ => overflow = true,
                }
            }
        });
        if overflow {
            drop(g);
            want = exec.capacity() * 2;
            continue;
        }
        a.exec_pages = exec.iter().map(|r| (r.1 - r.0) / PAGE_SIZE).sum();
        walk(&g, &mut |pa, size, w, _| {
            for &(start, end) in exec.iter().filter(|_| w) {
                a.physical_wx += (pa + size).min(end).saturating_sub(pa.max(start)) / PAGE_SIZE;
            }
        });
        return a;
    }
}

/// (tables, 2 MiB pages)
pub fn stats() -> (u64, u64) {
    (TABLES.load(Ordering::Relaxed), HUGE_PAGES.load(Ordering::Relaxed))
}

/// Nothing to freeze: the kernel half has a register of its own, so no process
/// holds a copy that could go stale.
pub fn freeze_kernel_half() {}

/// Pages in a process's root (two on x86_64 with page table isolation).
#[cfg(feature = "selftest")]
pub fn root_pages() -> u64 {
    1
}

/// The lower half of a thread without a process: empty.
pub fn root_phys() -> u64 {
    NO_USER.load(Ordering::Relaxed)
}

/// The lower half this core uses now.
pub fn active_root() -> u64 {
    read_reg!("ttbr0_el1") & ADDR
}

/// Change this core's lower half and forget the old one (no ASIDs yet).
///
/// # Safety
/// `root` is `root_phys()` or the root of a living `UserTables`.
pub unsafe fn load_root(root: u64) {
    if active_root() != root {
        // SAFETY: the caller's promise. ASID 0 is every user mapping there is.
        unsafe {
            asm!("dsb ishst", "msr ttbr0_el1, {}", "isb", "tlbi aside1, xzr", "dsb nsh", "isb", in(reg) root, options(nostack, preserves_flags));
        }
    }
}

pub fn borrowed(_e: u64) -> bool {
    false
}

/// Stub: a process's lower half (TTBR0_EL1) comes with user mode.
pub struct UserTables;

/// What a program may do with a page of its own (`mem_protect`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    None,
    Read,
    ReadWrite,
    ReadExecute,
}

/// What the program has at an address (`UserTables::page`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UserPage {
    Untouched,
    At(u64),
    Shared(u64),
}

/// What `UserTables::share` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Share {
    Nothing,
    Done { flush: bool },
}

/// A program's own copy of a page that was shared (`UserTables::own`).
pub struct OwnPage;

/// What `UserTables::unmap` took away.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Removed {
    Owned(u64),
    Borrowed(u64),
    Untouched,
}

impl UserTables {
    pub fn new() -> Result<UserTables, MapError> {
        Err(MapError::OutOfMemory)
    }
    pub fn root(&self) -> u64 {
        0
    }
    pub fn map(&mut self, _virt: u64, _phys: u64, _flags: MapFlags) -> Result<(), MapError> {
        Err(MapError::OutOfMemory)
    }
    pub fn map_borrowed(&mut self, _virt: u64, _phys: u64, _flags: MapFlags) -> Result<(), MapError> {
        Err(MapError::OutOfMemory)
    }
    pub fn unmap(&mut self, _virt: u64) -> Option<Removed> {
        None
    }
    pub fn promise(&mut self, _pages: u64) -> bool {
        false
    }
    pub fn give_back(&mut self, _pages: u64) {}
    pub fn map_untouched(&mut self, _virt: u64, _write: bool) -> Result<(), MapError> {
        Err(MapError::OutOfMemory)
    }
    pub fn untouched(&self, _virt: u64) -> bool {
        false
    }
    pub fn allows(&self, _virt: u64, _write: bool) -> bool {
        false
    }
    pub fn touch(&mut self, _virt: u64) -> Option<u64> {
        None
    }
    pub fn swap_borrowed_readonly(&mut self, _virt: u64, _phys: u64) -> Option<u64> {
        None
    }
    pub fn owned(&self, _virt: u64) -> bool {
        false
    }
    pub fn remove_write(&mut self, _virt: u64) {}
    pub fn map_changeable(&mut self, _virt: u64, _phys: u64, _flags: MapFlags) -> Result<(), MapError> {
        Err(MapError::OutOfMemory)
    }
    pub fn changeable(&self, _virt: u64) -> bool {
        false
    }
    pub fn executable(&self, _virt: u64) -> bool {
        false
    }
    pub fn page(&self, _virt: u64, _write: bool) -> Option<UserPage> {
        None
    }
    pub fn protect(&mut self, _virt: u64, _access: Access) {}
    pub fn next_used(&self, _virt: u64, _end: u64) -> Option<u64> {
        None
    }
    pub fn share(&mut self, _virt: u64, _copy: &mut UserTables) -> Result<Share, MapError> {
        Err(MapError::OutOfMemory)
    }
    pub fn own(&mut self, _virt: u64) -> Option<OwnPage> {
        None
    }
    pub fn put(&mut self, _virt: u64, _page: OwnPage) -> u64 {
        0
    }
    pub fn table_pages(&self) -> u64 {
        0
    }
    pub fn tables_needed(&self, _virt: u64, _pages: u64) -> u64 {
        0
    }
    pub fn translate(&self, _virt: u64) -> Option<(u64, u64)> {
        None
    }
}
