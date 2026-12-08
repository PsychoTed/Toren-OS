//! Egna sidtabeller för x86_64 (4 nivåer, 4 KiB- och 2 MiB-sidor).
//!
//! Här upprätthålls W^X för hela kärnan: `map` vägrar skapa en sida som är både
//! skrivbar och körbar, och `audit` går igenom alla tabeller och räknar efter.
//!
//! Bitarna i en sidtabellspost som vi använder:
//!   P (närvarande), W (skrivbar), U (användarläge), PWT/PCD (cache, via PAT),
//!   PS (stor sida), G (global), NX (får inte köras).

use super::cpu;
use crate::limine;
use crate::mm::{self, CacheMode, MapError, MapFlags, PAGE_SIZE, align_down, align_up, frame, phys_to_virt};
use crate::sync::Mutex;
use core::sync::atomic::{AtomicU64, Ordering};

const P: u64 = 1 << 0;
const W: u64 = 1 << 1;
const U: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
const PS: u64 = 1 << 7;
const G: u64 = 1 << 8;
const NX: u64 = 1 << 63;
const ADDR: u64 = 0x000f_ffff_ffff_f000;
const HUGE: u64 = 2 * 1024 * 1024;

static ROOT: AtomicU64 = AtomicU64::new(0);
static TABLES: AtomicU64 = AtomicU64::new(0);
static HUGE_PAGES: AtomicU64 = AtomicU64::new(0);
static LOCK: Mutex<()> = Mutex::new(());

unsafe extern "C" {
    static __requests_start: u8;
    static __requests_end: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __data_end: u8;
}

fn table(phys: u64) -> &'static mut [u64; 512] {
    unsafe { &mut *(phys_to_virt(phys) as *mut [u64; 512]) }
}

fn root() -> u64 {
    match ROOT.load(Ordering::Relaxed) {
        0 => cpu::read_cr3() & ADDR,
        r => r,
    }
}

fn index(virt: u64, level: u32) -> usize {
    ((virt >> (12 + 9 * level)) & 511) as usize
}

fn leaf_bits(f: MapFlags, huge: bool) -> u64 {
    let mut b = P;
    if f.write {
        b |= W;
    }
    if !f.exec {
        b |= NX;
    }
    if f.user {
        b |= U;
    } else {
        b |= G;
    }
    // PAT-tabellen (se `init`): index 0 = WB, 1 = WC, 3 = UC.
    b |= match f.cache {
        CacheMode::WriteBack => 0,
        CacheMode::WriteCombining => PWT,
        CacheMode::Uncached => PWT | PCD,
    };
    if huge {
        b |= PS;
    }
    b
}

fn next(entry: &mut u64, user: bool) -> Result<u64, MapError> {
    if *entry & P == 0 {
        let f = frame::alloc().ok_or(MapError::OutOfMemory)?;
        TABLES.fetch_add(1, Ordering::Relaxed);
        *entry = f | P | W | if user { U } else { 0 };
    } else if *entry & PS != 0 {
        return Err(MapError::HugePageInTheWay);
    }
    Ok(*entry & ADDR)
}

fn map_in(root: u64, virt: u64, phys: u64, size: u64, flags: MapFlags) -> Result<(), MapError> {
    let l4 = table(root);
    let l3 = table(next(&mut l4[index(virt, 3)], flags.user)?);
    let l2 = table(next(&mut l3[index(virt, 2)], flags.user)?);
    if size == HUGE {
        let e = &mut l2[index(virt, 1)];
        if *e & P != 0 {
            return Err(MapError::AlreadyMapped);
        }
        *e = phys | leaf_bits(flags, true);
        HUGE_PAGES.fetch_add(1, Ordering::Relaxed);
    } else {
        let l1 = table(next(&mut l2[index(virt, 1)], flags.user)?);
        let e = &mut l1[index(virt, 0)];
        if *e & P != 0 {
            return Err(MapError::AlreadyMapped);
        }
        *e = phys | leaf_bits(flags, false);
    }
    Ok(())
}

/// Mappa en sida (4 KiB eller 2 MiB). Vägrar W+X.
pub fn map(virt: u64, phys: u64, size: u64, flags: MapFlags) -> Result<(), MapError> {
    if flags.write && flags.exec {
        return Err(MapError::WriteAndExecute);
    }
    let _g = LOCK.lock();
    map_in(root(), virt, phys, size, flags)?;
    cpu::invlpg(virt);
    Ok(())
}

/// Ta bort en 4 KiB-mappning. Returnerar den fysiska sidan.
/// (Används när processer och fri-givning av virtuellt minne kommer i v0.4–0.5.)
#[allow(dead_code)]
pub fn unmap(virt: u64) -> Option<u64> {
    let _g = LOCK.lock();
    let l4 = table(root());
    let e4 = l4[index(virt, 3)];
    if e4 & P == 0 {
        return None;
    }
    let e3 = table(e4 & ADDR)[index(virt, 2)];
    if e3 & P == 0 || e3 & PS != 0 {
        return None;
    }
    let e2 = table(e3 & ADDR)[index(virt, 1)];
    if e2 & P == 0 || e2 & PS != 0 {
        return None;
    }
    let l1 = table(e2 & ADDR);
    let old = l1[index(virt, 0)];
    if old & P == 0 {
        return None;
    }
    l1[index(virt, 0)] = 0;
    cpu::invlpg(virt);
    Some(old & ADDR)
}

/// Slå upp en virtuell adress: (fysisk adress, sidtabellspost).
pub fn translate(virt: u64) -> Option<(u64, u64)> {
    let e4 = table(root())[index(virt, 3)];
    if e4 & P == 0 {
        return None;
    }
    let e3 = table(e4 & ADDR)[index(virt, 2)];
    if e3 & P == 0 {
        return None;
    }
    if e3 & PS != 0 {
        return Some(((e3 & ADDR & !0x3fff_ffff) + (virt & 0x3fff_ffff), e3));
    }
    let e2 = table(e3 & ADDR)[index(virt, 1)];
    if e2 & P == 0 {
        return None;
    }
    if e2 & PS != 0 {
        return Some(((e2 & ADDR & !(HUGE - 1)) + (virt & (HUGE - 1)), e2));
    }
    let e1 = table(e2 & ADDR)[index(virt, 0)];
    if e1 & P == 0 {
        return None;
    }
    Some(((e1 & ADDR) + (virt & 0xfff), e1))
}

/// Är sidan på adressen skrivbar/körbar? (för självtest och felmeddelanden)
pub fn page_rights(virt: u64) -> Option<(bool, bool)> {
    translate(virt).map(|(_, e)| (e & W != 0, e & NX == 0))
}

fn map_range(root: u64, virt: u64, phys: u64, len: u64, flags: MapFlags) {
    let mut off = 0;
    while off < len {
        let (v, p) = (virt + off, phys + off);
        if v % HUGE == 0 && p % HUGE == 0 && len - off >= HUGE {
            match map_in(root, v, p, HUGE, flags) {
                Ok(()) => {
                    off += HUGE;
                    continue;
                }
                Err(_) => {} // redan delvis mappat: ta 4 KiB-sidor i stället
            }
        }
        let _ = map_in(root, v, p, PAGE_SIZE, flags);
        off += PAGE_SIZE;
    }
}

fn addr(s: &u8) -> u64 {
    s as *const u8 as u64
}

/// Bygg kärnans egna sidtabeller och byt till dem.
pub fn init() {
    let exe = limine::EXECUTABLE_ADDRESS.response().expect("kärnans adress saknas");
    let hhdm = mm::hhdm_offset();

    // NX-biten måste vara på innan vi laddar tabeller som använder den.
    cpu::enable_nx();
    // PAT: 0=WB, 1=WC, 2=UC-, 3=UC (samma upplägg som Linux).
    cpu::set_pat(0x0007_0106_0007_0106);

    let new_root = frame::alloc().expect("slut på minne");
    TABLES.fetch_add(1, Ordering::Relaxed);

    // 1. Kärnan, sektion för sektion, med exakt rätt rättigheter.
    let to_phys = |v: u64| v - exe.virtual_base + exe.physical_base;
    let sections: [(u64, u64, MapFlags); 4] = unsafe {
        [
            (addr(&__requests_start), addr(&__requests_end), MapFlags::RW),
            (addr(&__text_start), addr(&__text_end), MapFlags::RX),
            (addr(&__rodata_start), addr(&__rodata_end), MapFlags::READ),
            (addr(&__data_start), addr(&__data_end), MapFlags::RW),
        ]
    };
    for (start, end, flags) in sections {
        let (s, e) = (align_down(start, PAGE_SIZE), align_up(end, PAGE_SIZE));
        let mut v = s;
        while v < e {
            let _ = map_in(new_root, v, to_phys(v), PAGE_SIZE, flags);
            v += PAGE_SIZE;
        }
    }

    // 2. HHDM: allt RAM i minneskartan, läs/skriv men aldrig körbart.
    //    "Reserverat" (oftast enhetsregister och PCI-fönster) mappas INTE här:
    //    enhetsminne får inte mappas cachebart, och det behövs sällan. Det som
    //    behövs mappas vid behov med rätt cacheläge via `mm::map_phys`.
    let map = limine::MEMMAP.response().expect("minneskarta saknas");
    for e in map.entries().filter(|e| e.kind != limine::MEMMAP_BAD_MEMORY && e.kind != limine::MEMMAP_RESERVED) {
        let start = align_down(e.base, PAGE_SIZE);
        let end = align_up(e.base + e.length, PAGE_SIZE);
        let flags = if e.kind == limine::MEMMAP_FRAMEBUFFER {
            MapFlags { cache: CacheMode::WriteCombining, ..MapFlags::RW }
        } else {
            MapFlags::RW
        };
        map_range(new_root, hhdm + start, start, end - start, flags);
    }

    // 3. Byt. Stacken, konsolen och allt annat vi använder ligger i HHDM
    //    eller kärnan, så det fortsätter fungera.
    cpu::write_cr3(new_root);
    ROOT.store(new_root, Ordering::Relaxed);
    cpu::enable_protections();
}

/// Gå igenom kärnans halva av adressrymden: (sidor som är W+X, mappade sidor totalt).
pub fn audit() -> (u64, u64) {
    let mut wx = 0;
    let mut total = 0;
    let l4 = table(root());
    for &e4 in &l4[256..] {
        if e4 & P == 0 {
            continue;
        }
        for &e3 in table(e4 & ADDR).iter() {
            if e3 & P == 0 {
                continue;
            }
            let leaves: &[u64] = if e3 & PS != 0 { core::slice::from_ref(&e3) } else { table(e3 & ADDR) };
            for &e2 in leaves {
                if e2 & P == 0 {
                    continue;
                }
                let leaves1: &[u64] = if e2 & PS != 0 { core::slice::from_ref(&e2) } else { table(e2 & ADDR) };
                for &e1 in leaves1 {
                    if e1 & P == 0 {
                        continue;
                    }
                    total += 1;
                    // Effektiv rättighet: W kräver W på alla nivåer, NX på någon nivå räcker.
                    let w = e4 & e3 & e2 & e1 & W != 0;
                    let nx = (e4 | e3 | e2 | e1) & NX != 0;
                    if w && !nx {
                        wx += 1;
                    }
                }
            }
        }
    }
    (wx, total)
}

/// (antal sidtabeller, antal stora sidor)
pub fn stats() -> (u64, u64) {
    (TABLES.load(Ordering::Relaxed), HUGE_PAGES.load(Ordering::Relaxed))
}
