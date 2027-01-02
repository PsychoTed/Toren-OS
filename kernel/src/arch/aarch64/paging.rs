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
use crate::mm::frame::{self, Account};
use crate::mm::{self, CacheMode, MapError, MapFlags, PAGE_SIZE, Search, align_down, align_up, phys_to_virt};
use crate::sync::Mutex;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
/// Set by `freeze_kernel_half`.
static FROZEN: AtomicBool = AtomicBool::new(false);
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
    use_early_root()
}

/// Let this core's lower half be the early tables.
fn use_early_root() -> Option<()> {
    let root = image_phys(EARLY_ROOT.0.as_ptr() as u64)?;
    // Our lower half (size, granule, walk attributes), Limine's upper half.
    let tcr = read_reg!("tcr_el1") & !(0xffff | TCR_EPD0) | TCR & 0xffff;
    // SAFETY: nothing uses the lower half yet on this core, and the table is complete.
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

/// Follow an entry to the next level, making the table for `account` if it is missing. Needs `LOCK`.
fn next(e: &AtomicU64, account: Account) -> Result<u64, MapError> {
    let mut v = e.load(Ordering::Acquire);
    if v & VALID == 0 {
        // The page comes zeroed; the tables own it from now on.
        v = frame::alloc_for(account).ok_or(MapError::OutOfMemory)?.into_raw() | TABLE | VALID;
        TABLES.fetch_add(1, Ordering::Relaxed);
        e.store(v, Ordering::Release);
    } else if v & TABLE == 0 {
        return Err(MapError::HugePageInTheWay);
    }
    Ok(v & ADDR)
}

fn map_in(root: u64, virt: u64, phys: u64, size: u64, flags: MapFlags) -> Result<(), MapError> {
    let next = |e| next(e, Account::Kernel);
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
    let root = ROOT.load(Ordering::Relaxed);
    if FROZEN.load(Ordering::Relaxed) && entry(root, index(virt, 3)) & VALID == 0 {
        return Err(MapError::KernelSlotMissing);
    }
    map_in(root, virt, phys, size, flags)?;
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

/// Are the kernel's own tables in use, and not the boot loader's?
pub fn own_tables() -> bool {
    ROOT.load(Ordering::Relaxed) != 0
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
    if early_map(1, switch, ATTR_RAM | INNER_SHAREABLE | AP_READONLY | UXN).is_none() {
        boot_map_failed("table switch", switch, MapError::InvalidRange);
    }
    // SAFETY: just mapped, and the new tables map the kernel half as the old ones did.
    unsafe { switch_tables(switch, root) };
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

/// Replace this core's kernel half with the tables at `root`.
///
/// # Safety
/// Interrupts are masked, TTBR0 maps `toren_switch_tables` at its physical address `switch`, and
/// `root` maps everything in use as the current tables do.
unsafe fn switch_tables(switch: u64, root: u64) {
    let address_size = (read_reg!("id_aa64mmfr0_el1") & 0xf).min(5);
    // SAFETY: the caller's promise. The code uses no stack.
    unsafe {
        asm!(
            "dsb ish", "isb", "blr {f}",
            f = in(reg) switch,
            inout("x0") root => _, inout("x1") MAIR => _, inout("x2") TCR | address_size << 32 => _,
            out("x3") _, out("lr") _,
            options(nostack),
        );
    }
}

/// Another core goes from the boot loader's tables to the kernel's, which `init` made. The early
/// tables still map the code that does it.
pub fn init_ap() {
    let switch = image_phys(toren_switch_tables as *const () as u64);
    if let (Some(switch), Some(())) = (switch, use_early_root()) {
        // SAFETY: as in `init`: the stack is in the HHDM, which both sets of tables have.
        unsafe { switch_tables(switch, ROOT.load(Ordering::Acquire)) };
    } else {
        // Without the kernel's address nothing would have started.
        super::halt();
    }
    // SAFETY: an empty table.
    unsafe { load_root(NO_USER.load(Ordering::Acquire)) };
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

/// Verify that the audit finds an executable alias of a writable direct-map page. Only this test
/// can install such a mapping, and nothing runs from it.
#[cfg(feature = "selftest")]
pub fn test_alias_detection() -> bool {
    use crate::mm::TEST_MAPPING_BASE;
    let Some(page) = frame::alloc() else { return false };
    let phys = page.phys();
    let mapped = {
        let _g = LOCK.lock();
        let done = map_in(ROOT.load(Ordering::Relaxed), TEST_MAPPING_BASE, phys, PAGE_SIZE, MapFlags::RX);
        publish();
        done
    };
    let mut ok = false;
    if mapped.is_ok() {
        let during = audit();
        assert_eq!(unmap(TEST_MAPPING_BASE), Some(phys));
        ok = during.virtual_wx == 0 && during.physical_wx > 0 && !during.ok() && audit().ok();
    }
    frame::free_block(page);
    ok
}

/// (tables, 2 MiB pages)
pub fn stats() -> (u64, u64) {
    (TABLES.load(Ordering::Relaxed), HUGE_PAGES.load(Ordering::Relaxed))
}

/// Devices mapped by `map_phys` may be below this. QEMU's `virt` has them up to 1 TiB, a Raspberry Pi 5 below 128 GiB.
pub fn device_limit() -> u64 {
    1 << 40
}

/// Make the top-level entries for the heap, the stacks and the direct map of RAM and devices. After this the
/// kernel half gets no new ones (`KernelSlotMissing`). No process holds a copy of them, as on
/// x86_64, so this only catches a mapping that is far from where it should be.
pub fn freeze_kernel_half() {
    use crate::mm::{SLOT_HEAP, SLOT_STACKS, slot_base};
    let _g = LOCK.lock();
    let root = ROOT.load(Ordering::Relaxed);
    let end = (mm::hhdm_offset() + frame::max_phys().max(device_limit())).min(slot_base(SLOT_HEAP));
    let (first, last) = (mm::hhdm_offset(), end - 1);
    let direct = (index(first, 3)..=index(last, 3)).map(|slot| slot_base(slot as u64));
    for virt in [slot_base(SLOT_HEAP), slot_base(SLOT_STACKS)].into_iter().chain(direct) {
        if let Err(e) = next(&entries(root)[index(virt, 3)], Account::Kernel) {
            boot_map_failed("freeze", virt, e);
        }
    }
    FROZEN.store(true, Ordering::Release);
}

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

/// Is the leaf entry `e` a page borrowed from a memory object?
pub fn borrowed(e: u64) -> bool {
    e & BORROWED != 0
}

/// A process's lower half (TTBR0_EL1). Owns its tables and the pages in it that are not
/// borrowed. All changes need `&mut self`, that is the address space's lock.
pub struct UserTables {
    root: u64,
    /// Table pages, the root included: counted against the process's quota (DOS-038).
    tables: u64,
    /// One page for each untouched entry. What is left goes back when this is dropped.
    promise: frame::Promise,
}

// The bits that the CPU ignores in an entry (58:55).
/// The page belongs to a memory object, not to these tables.
const BORROWED: u64 = 1 << 55;
/// `protect` may change the access. Without `VALID` as well: `Access::None`.
const CHANGEABLE: u64 = 1 << 56;
/// The program has the page, but has not touched it: no physical page, only a promise of one
/// (`UserTables::promise`). Without `VALID`; the access is in `READABLE` and `AP_READONLY`.
const UNTOUCHED: u64 = 1 << 57;
/// Only with `UNTOUCHED`: the program may read the page.
const READABLE: u64 = 1 << 58;
// The CPU ignores 62:59 too, as long as the HWU bits in TCR_EL1 are 0, as in `TCR`.
/// Other processes may have the same page (`frame::share`), so the entry always has `AP_READONLY`.
/// `WRITABLE` says whether the program may write.
const SHARED: u64 = 1 << 59;
/// Only with `SHARED`: the program may write to the page, once it has its own copy.
const WRITABLE: u64 = 1 << 60;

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
    /// Asked for writing: the physical page, which others may have too. `AddressSpace::own` first.
    Shared(u64),
    /// Never here: there is no disk to swap to.
    Stowed,
}

/// What `UserTables::share` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Share {
    /// Nothing there that is shared this way.
    Nothing,
    /// The copy has it too. With `flush`, a TLB may still have the right to write to the page.
    Done { flush: bool },
    /// Never here.
    Stowed,
}

/// Whether a page can be stowed (`mm::stow`). On aarch64 none is: `swap-service` is not built for it, and without a disk to swap to nothing is stowed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)] // so that the code for both is one
pub enum Cold {
    Never,
    NotNow,
    At(u64),
}

/// A program's own copy of a page that was shared, not yet mapped (`UserTables::own`).
#[must_use = "the page leaks, and the program has none"]
pub struct OwnPage {
    entry: u64,
}

/// Let the next new table in a process's half fail (self-test).
#[cfg(feature = "selftest")]
pub fn fail_next_user_table(on: bool) {
    FAIL_USER_TABLE.store(on, Ordering::SeqCst);
}

#[cfg(feature = "selftest")]
static FAIL_USER_TABLE: AtomicBool = AtomicBool::new(false);

/// What `UserTables::unmap` took away.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use = "an owned page leaks, and an untouched one stays promised"]
pub enum Removed {
    /// The page belongs to the caller again, after a TLB shootdown.
    Owned(u64),
    /// The page is still its memory object's.
    Borrowed(u64),
    /// There was no page, and no TLB has the entry. The caller gives the promise back
    /// (`give_back`).
    Untouched,
}

/// Does the leaf entry hold a page? Also one that nobody may access now. An untouched entry
/// holds none.
fn holds_page(e: u64) -> bool {
    e & UNTOUCHED == 0 && e & (VALID | CHANGEABLE) != 0
}

/// Is there anything at the leaf entry: a page, or the promise of one?
fn in_use(e: u64) -> bool {
    e & (VALID | CHANGEABLE | UNTOUCHED) != 0
}

/// How many tables exist below `root` on the path to `virt` (0-3).
fn path_tables(root: u64, virt: u64) -> u64 {
    let mut table = root;
    for (n, level) in (1..=3).rev().enumerate() {
        let e = entry(table, index(virt, level));
        if !is_table(e) {
            return n as u64;
        }
        table = e & ADDR;
    }
    3
}

/// Make the instructions just written to the page at `phys` visible to instruction fetch:
/// the instruction cache does not follow writes on its own, as it does on x86.
fn sync_instructions(phys: u64) {
    let start = phys_to_virt(phys) as u64;
    // CTR_EL0.DminLine: log2 of the words in the smallest data cache line.
    let line = 4 << (read_reg!("ctr_el0") >> 16 & 0xf);
    // SAFETY: cache maintenance on a page of ours; memory keeps its contents.
    unsafe {
        for at in (start..start + PAGE_SIZE).step_by(line) {
            asm!("dc cvau, {}", in(reg) at, options(nostack, preserves_flags));
        }
        asm!("dsb ish", "ic ialluis", "dsb ish", "isb", options(nostack, preserves_flags));
    }
}

impl UserTables {
    /// Its pages and tables are for `account`, which is not the kernel's.
    pub fn new(account: Account) -> Result<UserTables, MapError> {
        let root = frame::alloc_for(account).ok_or(MapError::OutOfMemory)?.into_raw();
        TABLES.fetch_add(1, Ordering::Relaxed);
        Ok(UserTables { root, tables: 1, promise: frame::Promise::new(account) })
    }

    /// Whom its pages and tables are for.
    pub fn account(&self) -> Account {
        self.promise.account()
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// Map a page, which the tables own from then on (`unmap` and `Drop` give it back). An
    /// executable page must have its contents already.
    pub fn map(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        if flags.cache != CacheMode::WriteBack {
            return Err(MapError::InvalidRange);
        }
        self.map_marked(virt, phys, flags, 0)
    }

    fn map_marked(&mut self, virt: u64, phys: u64, flags: MapFlags, mark: u64) -> Result<(), MapError> {
        if flags.write && flags.exec {
            return Err(MapError::WriteAndExecute);
        }
        let value = phys | leaf_bits(MapFlags { user: true, ..flags }, false) | mark;
        self.add_leaf(virt, value, || {
            if flags.exec {
                sync_instructions(phys);
            }
        })
    }

    /// The only way to a new entry in the user half: the tables on the way, then `value`.
    /// `prepare` runs when it is certain that the entry can be set, just before.
    fn add_leaf(&mut self, virt: u64, value: u64, prepare: impl FnOnce()) -> Result<(), MapError> {
        if virt >= USER_END || !virt.is_multiple_of(PAGE_SIZE) {
            return Err(MapError::InvalidRange);
        }
        let before = path_tables(self.root, virt);
        #[cfg(feature = "selftest")]
        if before < 3 && FAIL_USER_TABLE.swap(false, Ordering::SeqCst) {
            return Err(MapError::OutOfMemory);
        }
        let account = self.account();
        let next = |e| next(e, account);
        let table = next(&entries(self.root)[index(virt, 3)])
            .and_then(|t| next(&entries(t)[index(virt, 2)]))
            .and_then(|t| next(&entries(t)[index(virt, 1)]));
        // Tables made on the way stay even if a later one failed: count them.
        self.tables += path_tables(self.root, virt) - before;
        let leaf = &entries(table?)[index(virt, 0)];
        if in_use(leaf.load(Ordering::Acquire)) {
            return Err(MapError::AlreadyMapped);
        }
        prepare();
        leaf.store(value, Ordering::Release);
        publish();
        Ok(())
    }

    /// Like `map`, but the page stays its memory object's, which also chose the cache mode.
    pub fn map_borrowed(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        self.map_marked(virt, phys, flags, BORROWED)
    }

    /// Remove a mapping and return what was there. The caller flushes the TLBs before the page
    /// is used for anything else.
    pub fn unmap(&mut self, virt: u64) -> Option<Removed> {
        let old = self.leaf(virt)?.swap(0, Ordering::AcqRel);
        if old & UNTOUCHED != 0 {
            return Some(Removed::Untouched);
        }
        holds_page(old).then_some(if old & BORROWED != 0 { Removed::Borrowed(old & ADDR) } else { Removed::Owned(old & ADDR) })
    }

    /// Promise `pages` more pages, for as many `map_untouched`. False, and nothing changed, if
    /// there are not that many.
    #[must_use]
    pub fn promise(&mut self, pages: u64) -> bool {
        self.promise.add(pages)
    }

    /// Like `promise`, with one that the caller already has.
    pub fn add_promise(&mut self, promise: frame::Promise) {
        self.promise.join(promise);
    }

    /// All pages of `add_promise` have their entries.
    pub fn settle(&mut self) {
        self.promise.settle();
    }

    /// Give back the promise of pages that `unmap` found untouched, or that were never mapped.
    pub fn give_back(&mut self, pages: u64) {
        self.promise.give_back(pages);
    }

    /// Like `map_changeable`, but without a page: the first touch gets one of those promised
    /// before (`promise`). Not executable.
    pub fn map_untouched(&mut self, virt: u64, write: bool) -> Result<(), MapError> {
        let flags = if write { MapFlags::RW } else { MapFlags::READ };
        let access = leaf_bits(MapFlags { user: true, ..flags }, false) & !VALID;
        // The tables on the way are made now, so that a fault never needs one.
        self.add_leaf(virt, UNTOUCHED | CHANGEABLE | READABLE | access, || {})
    }

    /// Whether the page at `virt` is untouched.
    pub fn untouched(&self, virt: u64) -> bool {
        self.leaf(virt).is_some_and(|l| l.load(Ordering::Acquire) & UNTOUCHED != 0)
    }

    /// Whether the program may read (or write) at `virt`, also when it never has.
    pub fn allows(&self, virt: u64, write: bool) -> bool {
        self.page(virt, write).is_some()
    }

    /// The page at `virt`, if the program may read (or write) it.
    pub fn page(&self, virt: u64, write: bool) -> Option<UserPage> {
        let e = self.leaf(virt)?.load(Ordering::Acquire);
        let (untouched, shared) = (e & UNTOUCHED != 0, e & SHARED != 0);
        let there = if untouched { READABLE } else { VALID };
        let writable = if shared { e & WRITABLE != 0 } else { e & AP_READONLY == 0 };
        (e & there != 0 && (writable || !write)).then_some(match e & ADDR {
            _ if untouched => UserPage::Untouched,
            phys if shared && write => UserPage::Shared(phys),
            phys => UserPage::At(phys),
        })
    }

    /// Whether the program may run code at `virt`.
    pub fn executable(&self, virt: u64) -> bool {
        self.allows(virt, false) && self.leaf(virt).is_some_and(|l| l.load(Ordering::Acquire) & UXN == 0)
    }

    /// Put a zeroed page at the untouched `virt`, with the access that the program has there
    /// (`allows` said yes). Returns it. No flush is needed: no TLB keeps an invalid entry.
    pub fn touch(&mut self, virt: u64) -> Option<u64> {
        let leaf = self.leaf(virt)?;
        let e = leaf.load(Ordering::Acquire);
        if e & (UNTOUCHED | READABLE) != UNTOUCHED | READABLE {
            return None;
        }
        // One promise for each untouched entry, so there is one.
        let phys = self.promise.take().expect("paging: untouched page without a promise").into_raw();
        if e & UXN == 0 {
            sync_instructions(phys);
        }
        // The page's zeroes are written before it can be seen.
        leaf.store(e & !(UNTOUCHED | READABLE) | phys | VALID, Ordering::Release);
        publish();
        Some(phys)
    }

    pub fn stowed_number(&self, _virt: u64) -> Option<u64> {
        None
    }

    pub fn cold(&self, _virt: u64) -> Cold {
        Cold::Never
    }

    /// Nobody calls this or the three below it: no page is stowed or cold.
    pub fn bring(&mut self, _virt: u64) -> Result<u64, crate::mm::stow::NotHere> {
        unreachable!("no page is stowed")
    }

    pub fn close(&mut self, _virt: u64) -> u64 {
        unreachable!("no page is cold")
    }

    pub fn put_back(&mut self, _virt: u64, _e: u64) {
        unreachable!("no page is cold")
    }

    pub fn stowed(&mut self, _virt: u64, _e: u64, _number: Option<u64>, _kept: bool) {
        unreachable!("no page is cold")
    }

    /// The first address from `virt` and before `end` where the program has something, if any. Looks at `STEPS`
    /// places at most, so that the caller does not hold the space's lock for long.
    pub fn next_used(&self, mut virt: u64, end: u64) -> Search {
        const STEPS: usize = 1 << 14;
        let mut steps = 0;
        'next: while virt < end {
            if steps == STEPS {
                return Search::GoOn(virt);
            }
            steps += 1;
            let mut table = self.root;
            for level in (1..=3).rev() {
                let e = entry(table, index(virt, level));
                if !is_table(e) {
                    let size = PAGE_SIZE << (9 * level);
                    virt = (virt & !(size - 1)) + size;
                    continue 'next;
                }
                table = e & ADDR;
            }
            if in_use(entry(table, index(virt, 0))) {
                return Search::Found(virt);
            }
            virt += PAGE_SIZE;
        }
        Search::Nothing
    }

    /// Give `copy` what this program has at `virt`, at the same address and with the same access: the
    /// same page, which from now on nobody writes to (`SHARED`), or the promise of one. If the page has
    /// all the owners that can be counted, `copy` gets a page of its own at once. Nothing for
    /// a page of a memory object. The answer says what the caller has to do.
    pub fn share(&mut self, virt: u64, copy: &mut UserTables) -> Result<Share, MapError> {
        let Some(leaf) = self.leaf(virt) else { return Ok(Share::Nothing) };
        let e = leaf.load(Ordering::Acquire);
        if e & UNTOUCHED != 0 {
            if !copy.promise(1) {
                return Err(MapError::OutOfMemory);
            }
            return match copy.add_leaf(virt, e, || {}) {
                Ok(()) => Ok(Share::Done { flush: false }),
                Err(error) => {
                    copy.give_back(1);
                    Err(error)
                }
            };
        }
        if !holds_page(e) || e & BORROWED != 0 {
            return Ok(Share::Nothing);
        }
        let phys = e & ADDR;
        let writes = e & AP_READONLY == 0;
        match frame::share(phys, writes || e & WRITABLE != 0) {
            frame::Shared::Yes => {}
            // Its other owners do not write to it, and this program lets go of it only with the lock that the caller has.
            frame::Shared::Full => {
                let page = frame::copy_of(phys).ok_or(MapError::OutOfMemory)?.into_raw();
                if e & UXN == 0 {
                    sync_instructions(page);
                }
                let readonly = if e & WRITABLE != 0 { AP_READONLY } else { 0 };
                let entry = e & !(ADDR | SHARED | WRITABLE | readonly) | page;
                if let Err(error) = copy.add_leaf(virt, entry, || {}) {
                    // SAFETY: the new page, which no table names.
                    unsafe { frame::free_raw(page, 0) };
                    return Err(error);
                }
                return Ok(Share::Done { flush: false });
            }
            frame::Shared::NoMemory => return Err(MapError::OutOfMemory),
        }
        let entry = e | SHARED | AP_READONLY | if writes { WRITABLE } else { 0 };
        // An executable page has its instructions already: nobody writes to it.
        if let Err(error) = copy.add_leaf(virt, entry, || {}) {
            // SAFETY: the owner that `frame::share` added, whom no table names.
            unsafe { frame::free_raw(phys, 0) };
            return Err(error);
        }
        leaf.store(entry, Ordering::Release);
        Ok(Share::Done { flush: writes })
    }

    /// The page at `virt`, for one more owner (`frame::share`): one of the program's own that it can read, and neither
    /// write nor run, and that is of the memory for ordinary programs. From now on this program only writes to it as to
    /// any other page that it shares.
    pub fn lend(&mut self, virt: u64) -> Option<u64> {
        let leaf = self.leaf(virt)?;
        let e = leaf.load(Ordering::Acquire);
        if !holds_page(e) || e & VALID == 0 || e & (UXN | AP_READONLY) != UXN | AP_READONLY || e & (WRITABLE | BORROWED | UNTOUCHED) != 0 || !frame::is_for_apps(e & ADDR) {
            return None;
        }
        leaf.store(e | SHARED, Ordering::Release);
        Some(e & ADDR)
    }

    /// Before the program's first write to the shared page at `virt` (`page` said so). If no other
    /// process has it any more, the program may write to it now. Else its entry is empty afterwards,
    /// and what `put` needs comes back, for after a TLB shootdown. The program is an owner of the page
    /// until then: a CPU that still reads it must not find what the next owner puts there.
    pub fn own(&mut self, virt: u64) -> Option<OwnPage> {
        let leaf = self.leaf(virt)?;
        let e = leaf.load(Ordering::Acquire);
        let entry = e & !(SHARED | WRITABLE | AP_READONLY);
        if frame::is_shared(e & ADDR) {
            leaf.store(0, Ordering::Release);
            return Some(OwnPage { entry });
        }
        leaf.store(entry, Ordering::Release);
        // Unlike x86, a fault does not make the CPU forget the read-only entry: without this it could
        // fault on it again and again.
        flush(virt, 1);
        None
    }

    /// Put a copy where the shared page was, or the page itself if the others have let go of it
    /// meanwhile, and return where it is in memory. The caller has held the space's lock since `own`, and no
    /// TLB has the old entry.
    pub fn put(&mut self, virt: u64, page: OwnPage) -> u64 {
        let leaf = self.leaf(virt).expect("paging: the table of a shared page");
        let old = page.entry & ADDR;
        let phys = frame::own(old).map_or(old, frame::PhysicalBlock::into_raw);
        // The copy is written before it can be seen. It is never executable: the program may write to it.
        leaf.store(page.entry & !ADDR | phys, Ordering::Release);
        publish();
        phys
    }

    /// Point the borrowed page at `virt` to `phys` instead, read-only. Returns the old physical
    /// page, or `None` if there was no borrowed page.
    ///
    /// The architecture wants the old entry gone from every TLB before a new address is
    /// written, so there is a moment without a mapping. A program that reads the page just then
    /// faults, waits for the address space's lock in `exceptions`, and tries again.
    pub fn swap_borrowed_readonly(&mut self, virt: u64, phys: u64) -> Option<u64> {
        let leaf = self.leaf(virt)?;
        let old = leaf.load(Ordering::Acquire);
        if old & VALID == 0 || old & BORROWED == 0 {
            return None;
        }
        leaf.store(0, Ordering::Release);
        flush(virt, 1);
        leaf.store(phys | leaf_bits(MapFlags { user: true, ..MapFlags::READ }, false) | BORROWED, Ordering::Release);
        publish();
        Some(old & ADDR)
    }

    /// Is a page of the process's own mapped at `virt`?
    pub fn owned(&self, virt: u64) -> bool {
        self.leaf(virt).map(|l| l.load(Ordering::Acquire)).is_some_and(|e| {
            if e & UNTOUCHED != 0 { e & READABLE != 0 } else { e & (VALID | BORROWED) == VALID }
        })
    }

    /// Take write access away for good. The caller flushes the TLBs.
    pub fn remove_write(&mut self, virt: u64) {
        if let Some(leaf) = self.leaf(virt) {
            let old = leaf.load(Ordering::Acquire);
            leaf.store((old | AP_READONLY) & !(CHANGEABLE | WRITABLE), Ordering::Release);
        }
    }

    /// Like `map`, for a page whose access the program may change later (`protect`). Never
    /// executable.
    pub fn map_changeable(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        self.map_marked(virt, phys, flags, if flags.exec { 0 } else { CHANGEABLE })
    }

    /// Whether `protect` may change the page at `virt`. That it cannot be executed is checked
    /// too: this is where W^X would break.
    pub fn changeable(&self, virt: u64) -> bool {
        self.leaf(virt).is_some_and(|l| l.load(Ordering::Acquire) & (CHANGEABLE | BORROWED) == CHANGEABLE)
    }

    /// Change what the program may do with the `changeable` page at `virt`. The page stays where
    /// it is. The caller flushes the TLBs, and for a page that is executable before or after this,
    /// `AddressSpace::protect` says in which order.
    pub fn protect(&mut self, virt: u64, access: Access) {
        let Some(leaf) = self.leaf(virt) else { return };
        let old = leaf.load(Ordering::Acquire);
        let there = if old & UNTOUCHED != 0 { READABLE } else { VALID };
        let page = old & !(there | AP_READONLY | WRITABLE) | UXN;
        let bits = match access {
            Access::ReadExecute => {
                // Written as data until now. The program can no longer write there: `protect_code`
                // took the page away from every core first.
                if old & UNTOUCHED == 0 {
                    sync_instructions(old & ADDR);
                }
                leaf.store(page & !UXN | there | AP_READONLY, Ordering::Release);
                publish();
                return;
            }
            Access::None => AP_READONLY,
            Access::Read => there | AP_READONLY,
            Access::ReadWrite if old & SHARED != 0 => there | AP_READONLY | WRITABLE,
            Access::ReadWrite => there,
        };
        leaf.store(page | bits, Ordering::Release);
        publish();
    }

    /// The physical page at `virt` that `frame::let_write` has to be asked about before the program may get the
    /// right to write to it: one that other processes may have too, and that this one may not write to.
    pub fn asks_to_write(&self, virt: u64) -> Option<u64> {
        let e = self.leaf(virt)?.load(Ordering::Acquire);
        (e & UNTOUCHED == 0 && e & (SHARED | WRITABLE) == SHARED).then_some(e & ADDR)
    }

    /// The leaf entry for `virt`, if every table on the way exists.
    fn leaf(&self, virt: u64) -> Option<&'static AtomicU64> {
        if virt >= USER_END {
            return None;
        }
        let mut table = self.root;
        for level in (1..=3).rev() {
            let e = entry(table, index(virt, level));
            if !is_table(e) {
                return None;
            }
            table = e & ADDR;
        }
        Some(&entries(table)[index(virt, 0)])
    }

    pub fn table_pages(&self) -> u64 {
        self.tables
    }

    /// How many new tables mapping `pages` pages from `virt` would make (DOS-038): one for each
    /// 2 MiB, 1 GiB and 512 GiB region of the range that has none yet.
    pub fn tables_needed(&self, virt: u64, pages: u64) -> u64 {
        let end = virt.saturating_add(pages.saturating_mul(PAGE_SIZE));
        let mut needed = 0;
        for (size, have) in [(PAGE_SIZE << 27, 1), (PAGE_SIZE << 18, 2), (PAGE_SIZE << 9, 3)] {
            let mut region = virt & !(size - 1);
            while region < end {
                needed += u64::from(path_tables(self.root, region) < have);
                region += size;
            }
        }
        needed
    }

    /// Look up an address in the user half: (physical address, leaf entry).
    pub fn translate(&self, virt: u64) -> Option<(u64, u64)> {
        if virt >= USER_END { None } else { translate_in(self.root, virt) }
    }
}

impl Drop for UserTables {
    /// Give back every page the tables own, every table and the root. No core uses them.
    fn drop(&mut self) {
        fn free_table(table: u64, level: u32) {
            for e in entries(table) {
                let e = e.swap(0, Ordering::AcqRel);
                if level > 0 {
                    if is_table(e) {
                        free_table(e & ADDR, level - 1);
                    }
                } else if holds_page(e) && e & BORROWED == 0 {
                    // SAFETY: the page was handed to the tables with into_raw (`map`).
                    unsafe { frame::free_raw(e & ADDR, 0) };
                }
            }
            // SAFETY: made by `next` or `new` with into_raw, and nothing points to it any more.
            unsafe { frame::free_raw(table, 0) };
            TABLES.fetch_sub(1, Ordering::Relaxed);
        }
        free_table(self.root, 3);
    }
}
