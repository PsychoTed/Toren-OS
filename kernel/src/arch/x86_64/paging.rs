//! Egna sidtabeller för x86_64 (4 nivåer, 4 KiB- och 2 MiB-sidor).
//!
//! Här upprätthålls W^X för hela kärnan: `map` vägrar skapa en sida som är både
//! skrivbar och körbar, och `audit` går igenom alla tabeller och räknar efter.
//!
//! **Åtkomstmodell (DOS-014).** Sidtabellerna delas av alla kärnor, och
//! processorn själv skriver i dem (A- och D-bitarna) medan vi läser. Därför
//! nås en tabell aldrig som `&mut [u64; 512]` eller vanliga `u64`, utan som
//! `&[AtomicU64; 512]` (`entries`): delade referenser till atomiska poster, så
//! att Rusts regler om aliasering och datakapplöpning håller även när flera
//! kärnor och MMU:n läser och skriver samtidigt.
//!
//! - **Processorn** sätter A- och D-bitarna i närvarande poster med egna
//!   atomiska skrivningar, när som helst och på vilken kärna som helst. Därför
//!   skriver vi bara med `store` i poster som inte är närvarande (där rör
//!   processorn dem inte) och tar bort med `swap`. En framtida ändring av en
//!   närvarande post (t.ex. ändrade rättigheter) måste göras med
//!   `compare_exchange`/`fetch_and`/`fetch_or`, aldrig läs-och-skriv-tillbaka,
//!   som skulle kunna radera en A/D-bit som processorn satt emellan.
//! - **Skrivare** (`map`, `unmap`) tar `LOCK`. Låset gör kontrollera-och-sätt
//!   och allokering av nya mellantabeller till en enhet. En ny tabell är
//!   nollställd innan posten som pekar på den publiceras (`Release`).
//! - **`translate`** läser utan lås (`Acquire`), och **bara kärnans halva**
//!   (0.4). Det är sunt för att kärnhalvans tabeller **aldrig frigörs**: en
//!   pekare som en läsare följer pekar alltid på en sidtabell. Svaret är en
//!   ögonblicksbild, precis som med lås. Användarhalvan har egna tabeller per
//!   process (`UserTables`), som frigörs när processen försvinner. De nås
//!   därför bara med adressrymdens lås (`mm::addrspace`), aldrig härifrån.
//! - **Kärnhalvan är fryst efter uppstarten** (`freeze_kernel_half`, 0.4):
//!   alla PML4-poster för kärnhalvan som någonsin behövs skapas då, och
//!   sedan skapas inga nya. Varje process kopierar posterna 256–511 när den
//!   skapas, och kopian blir aldrig inaktuell, eftersom posterna inte ändras
//!   (tabellerna under dem delas och ändras som vanligt). En mappning som
//!   skulle behöva en ny PML4-post i kärnhalvan vägras (`KernelSlotMissing`).
//! - **`audit`** vill ha en konsekvent bild av alla tabeller, så den går
//!   igenom dem med `LOCK` taget. Den allokerar aldrig med låset taget
//!   (heapen kan själv behöva `map`, låsordningen är heap → sidtabeller):
//!   bufferten reserveras först, och räcker den inte släpps låset, bufferten
//!   växer och genomgången görs om.
//!
//! Bitarna i en sidtabellspost som vi använder:
//!   P (närvarande), W (skrivbar), U (användarläge), PWT/PCD (cache, via PAT),
//!   PS (stor sida), G (global), NX (får inte köras).

use super::cpu;
use super::isolation::USER_ROOT_OFFSET;
use crate::limine;
use crate::mm::frame::{self, Account};
use crate::mm::stow;
use crate::mm::{self, CacheMode, MapError, MapFlags, PAGE_SIZE, Search, align_down, align_up, phys_to_virt};
use crate::sync::Mutex;
use core::sync::atomic::{AtomicU64, Ordering};

const P: u64 = 1 << 0;
const W: u64 = 1 << 1;
const U: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
/// Accessed and dirty, which the CPU sets.
const A: u64 = 1 << 5;
const D: u64 = 1 << 6;
const PS: u64 = 1 << 7;
const G: u64 = 1 << 8;
const NX: u64 = 1 << 63;
/// Software bit (ignored by the hardware) in a user-half leaf: the page is
/// borrowed from a memory object (`mm::memobj`), not owned by the tables, so
/// `unmap` reports it and `Drop` never frees it.
const BORROWED: u64 = 1 << 9;
/// Software bit in a user-half leaf: the page came from `mem_map`, so
/// `mem_protect` may change its access (`UserTables::protect`). Without `P`
/// the program has no access, but the tables still own the page.
const CHANGEABLE: u64 = 1 << 10;
/// Software bit in a user-half leaf: the program has the page, but has not
/// touched it. There is no physical page and never was, only a promise of
/// one (`UserTables::promise`), so no TLB can hold the entry. Without `P`,
/// the access is in `READABLE` and `W`.
const UNTOUCHED: u64 = 1 << 11;
/// Software bit, only with `UNTOUCHED`: the program may read the page.
const READABLE: u64 = 1 << 52;
/// Software bit in a user-half leaf with a page: other processes may have the same page (`frame::share`),
/// so the entry never has `W`. `WRITABLE` says whether the program may write.
const SHARED: u64 = 1 << 53;
/// Software bit, only with `SHARED`: the program may write to the page, once it has its own copy.
const WRITABLE: u64 = 1 << 54;
const ADDR: u64 = 0x000f_ffff_ffff_f000;

/// The address field of an untouched entry whose page is stowed (`mm::stow`), under number `n`. It is never 0, which says that the page
/// reads as zeroes. The bits are inverted, as in Linux: a processor that is open to L1TF may look for an entry's address in its cache although the
/// entry is not present, and there is no memory so far up.
fn stowed_field(n: u64) -> u64 {
    !((n + 1) << 12) & ADDR
}

/// The number in such a field.
fn stowed_number(e: u64) -> Option<u64> {
    (e & UNTOUCHED != 0 && e & ADDR != 0).then(|| ((!e & ADDR) >> 12) - 1)
}
const HUGE: u64 = 2 * 1024 * 1024;

static ROOT: AtomicU64 = AtomicU64::new(0);
static TABLES: AtomicU64 = AtomicU64::new(0);
static HUGE_PAGES: AtomicU64 = AtomicU64::new(0);
static LOCK: Mutex<()> = Mutex::new(());
/// Satt av `freeze_kernel_half`: inga nya PML4-poster i kärnhalvan.
static FROZEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Första adressen ovanför användarhalvan (lägre kanoniska halvan).
pub const USER_END: u64 = 0x0000_8000_0000_0000;

unsafe extern "C" {
    static __requests_start: u8;
    static __requests_end: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __entry_text_start: u8;
    static __entry_text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __relro_start: u8;
    static __relro_end: u8;
    static __data_start: u8;
    static __data_end: u8;
}

/// Posterna i sidtabellen på `phys`, som delade atomiska värden (se
/// modulkommentaren). Ger aldrig `&mut`.
fn entries(phys: u64) -> &'static [AtomicU64; 512] {
    // SAFETY: `phys` är en sidtabell: en 4 KiB-justerad sida som tabellerna
    // äger, som aldrig frigörs och som nås skrivbart via HHDM. `AtomicU64` har
    // samma storlek och justering som `u64`, och all åtkomst till posterna går
    // via atomiska operationer.
    unsafe { &*(phys_to_virt(phys) as *const [AtomicU64; 512]) }
}

/// Läs post `i` i tabellen på `phys`.
fn entry(phys: u64, i: usize) -> u64 {
    entries(phys)[i].load(Ordering::Acquire)
}

/// PAT: 0=WB, 1=WC, 2=UC-, 3=UC (samma upplägg som Linux). Alla kärnor måste
/// ha samma värde.
pub const PAT_VALUE: u64 = 0x0007_0106_0007_0106;

/// Kärnans sidtabellsrot (fysisk adress), för övriga kärnor.
pub fn root_phys() -> u64 {
    root()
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

/// Felinjektion för självtestet `mem_map_table_oom` (DOS-034): nästa
/// mellantabell i en användarrymd kan inte skapas, en gång. Rör aldrig
/// kärnans tabeller.
static FAIL_USER_TABLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Låt nästa mellantabell i en användarrymd misslyckas (självtest).
#[cfg(feature = "selftest")]
pub fn fail_next_user_table(on: bool) {
    FAIL_USER_TABLE.store(on, Ordering::SeqCst);
}

/// Följ en post till nästa nivå och skapa tabellen om den saknas. Kräver
/// `LOCK` (eller att tabellerna ännu inte används, se `init`). The table is
/// for `account`, and is in the user half if that is not the kernel's.
fn next(e: &AtomicU64, account: Account) -> Result<u64, MapError> {
    let user = account != Account::Kernel;
    let mut v = e.load(Ordering::Acquire);
    if v & P == 0 {
        if user && FAIL_USER_TABLE.load(Ordering::Relaxed) && FAIL_USER_TABLE.swap(false, Ordering::SeqCst) {
            return Err(MapError::OutOfMemory);
        }
        // Sidtabellen äger sidan (tabeller frigörs aldrig, se ovan). Ramen
        // kommer nollställd; `Release` gör nollorna synliga för den som
        // följer posten med `Acquire`.
        let f = frame::alloc_for(account).ok_or(MapError::OutOfMemory)?.into_raw();
        TABLES.fetch_add(1, Ordering::Relaxed);
        v = f | P | W | if user { U } else { 0 };
        e.store(v, Ordering::Release);
    } else if v & PS != 0 {
        return Err(MapError::HugePageInTheWay);
    }
    Ok(v & ADDR)
}

/// Does the leaf entry `e` hold a page? Also one that nobody may access now
/// (`Access::None`), which is not present for the CPU. An untouched entry
/// holds none: taking it for one would free the page at address 0.
fn holds_page(e: u64) -> bool {
    e & UNTOUCHED == 0 && e & (P | CHANGEABLE) != 0
}

/// Is there anything at the leaf entry `e`: a page, or the promise of one?
fn in_use(e: u64) -> bool {
    e & (P | CHANGEABLE | UNTOUCHED) != 0
}

/// Sätt en lövpost om den är ledig. Kräver `LOCK` (eller `init`).
fn set_leaf(e: &AtomicU64, value: u64) -> Result<(), MapError> {
    if in_use(e.load(Ordering::Acquire)) {
        return Err(MapError::AlreadyMapped);
    }
    e.store(value, Ordering::Release);
    Ok(())
}

/// Map a page in the kernel half.
fn map_in(root: u64, virt: u64, phys: u64, size: u64, flags: MapFlags) -> Result<(), MapError> {
    if size != HUGE {
        return map_entry(root, virt, phys | leaf_bits(flags, false), Account::Kernel);
    }
    let l2 = directory(root, virt, Account::Kernel)?;
    set_leaf(&entries(l2)[index(virt, 1)], phys | leaf_bits(flags, true))?;
    HUGE_PAGES.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Set the leaf entry for one 4 KiB page, and make the tables on the way.
fn map_entry(root: u64, virt: u64, value: u64, account: Account) -> Result<(), MapError> {
    let l2 = directory(root, virt, account)?;
    let l1 = next(&entries(l2)[index(virt, 1)], account)?;
    set_leaf(&entries(l1)[index(virt, 0)], value)
}

/// The page directory for `virt`.
fn directory(root: u64, virt: u64, account: Account) -> Result<u64, MapError> {
    let top = &entries(root)[index(virt, 3)];
    if virt >= USER_END && FROZEN.load(Ordering::Acquire) && top.load(Ordering::Acquire) & P == 0 {
        return Err(MapError::KernelSlotMissing);
    }
    let l3 = next(top, account)?;
    next(&entries(l3)[index(virt, 2)], account)
}

/// Map a non-executable page (4 KiB or 2 MiB) in the kernel half.
/// The kernel image's executable mappings are established at boot.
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
    map_in(root(), virt, phys, size, flags)?;
    cpu::invlpg(virt);
    Ok(())
}

/// Ta bort en 4 KiB-mappning. Returnerar den fysiska sidan.
/// Ta bort mappningen av en sida och returnera den fysiska adressen. Övriga
/// kärnor glömmer den också ur sina TLB:er (`smp::tlb_shootdown`) innan
/// funktionen returnerar, så sidan kan frigöras direkt efteråt.
///
/// Borttagningen och shootdownen sker med avbrott avstängda, alltså på samma
/// kärna (DOS-020): annars kunde tråden flyttas mellan den egna `invlpg` och
/// shootdownen, och den första kärnan skulle varken ha invaliderat (den gör
/// det i shootdownen) eller fått ett IPI (den räknas som "jag"... av ingen).
pub fn unmap(virt: u64) -> Option<u64> {
    let _irq = crate::sync::IrqGuard::new();
    let phys = unmap_local(virt)?;
    super::smp::tlb_shootdown(virt, 1);
    Some(phys)
}

/// Ta bort mappningen av `pages` sidor från `virt` med en enda shootdown för
/// hela området, och lämna sedan varje borttagen fysisk sida till `freed`.
/// Samma garanti som `unmap`: när `freed` anropas har alla kärnor glömt
/// sidan. Sidor som inte var mappade hoppas över.
///
/// En shootdown per sida väntar på alla kärnor en gång per sida; med 16
/// kärnor i CI var det den största kostnaden när trådar startades och
/// städades bort (DOS-035). Högst `UNMAP_BATCH` sidor per shootdown.
pub fn unmap_range(virt: u64, pages: u64, mut freed: impl FnMut(u64)) {
    const UNMAP_BATCH: usize = 64;
    let _irq = crate::sync::IrqGuard::new();
    let mut done = 0;
    while done < pages {
        let n = (pages - done).min(UNMAP_BATCH as u64);
        let start = virt + done * 4096;
        let mut phys = [0u64; UNMAP_BATCH];
        let mut count = 0;
        for i in 0..n {
            if let Some(p) = unmap_local(start + i * 4096) {
                phys[count] = p;
                count += 1;
            }
        }
        if count > 0 {
            super::smp::tlb_shootdown(start, n);
        }
        for &p in &phys[..count] {
            freed(p);
        }
        done += n;
    }
}

fn unmap_local(virt: u64) -> Option<u64> {
    if virt < USER_END {
        return None;
    }
    let _g = LOCK.lock();
    let e4 = entry(root(), index(virt, 3));
    if e4 & P == 0 {
        return None;
    }
    let e3 = entry(e4 & ADDR, index(virt, 2));
    if e3 & P == 0 || e3 & PS != 0 {
        return None;
    }
    let e2 = entry(e3 & ADDR, index(virt, 1));
    if e2 & P == 0 || e2 & PS != 0 {
        return None;
    }
    // `swap`: processorn kan sätta A/D-bitarna i posten samtidigt.
    let old = entries(e2 & ADDR)[index(virt, 0)].swap(0, Ordering::AcqRel);
    if old & P == 0 {
        return None;
    }
    cpu::invlpg(virt);
    Some(old & ADDR)
}

/// Slå upp en virtuell adress: (fysisk adress, sidtabellspost). Utan lås:
/// sunt eftersom tabeller aldrig frigörs (se modulkommentaren), och användbart
/// i felhanterare där låset kan vara taget.
pub fn translate(virt: u64) -> Option<(u64, u64)> {
    // Användarhalvan: bara via adressrymdens lås (`mm::addrspace`).
    if virt < USER_END {
        return None;
    }
    translate_in(root(), virt)
}

/// Mappningen för en adress i kärnans halva: (fysisk adress, egenskaper).
/// Cacheläget avkodas ur PAT-indexet (se `PAT_VALUE`). Index som vi aldrig
/// använder (UC- och de övre fyra) rapporteras som körbara, så att
/// `mm::map_phys` aldrig godtar dem (DOS-017).
pub fn mapping(virt: u64) -> Option<(u64, MapFlags)> {
    let (phys, e) = translate(virt)?;
    Some((phys, decode(e)))
}

/// Is the leaf entry `e` a page borrowed from a memory object?
pub fn borrowed(e: u64) -> bool {
    e & BORROWED != 0
}

/// Egenskaperna i en lövpost (se `mapping`).
pub fn decode(e: u64) -> MapFlags {
    let pat = if e & PS != 0 { 1 << 12 } else { PS };
    let cache = match (e & pat != 0, e & (PWT | PCD)) {
        (false, 0) => CacheMode::WriteBack,
        (false, PWT) => CacheMode::WriteCombining,
        (false, b) if b == PWT | PCD => CacheMode::Uncached,
        _ => return MapFlags { exec: true, ..MapFlags::READ },
    };
    MapFlags { write: e & W != 0, exec: e & NX == 0, user: e & U != 0, cache }
}

/// The kernel's relocated read-only range (`.data.rel.ro`, `.got`,
/// `.dynamic`), page-aligned: `[start, end)` (DOS-188).
pub fn relro_range() -> (u64, u64) {
    // SAFETY: linker symbols; only their addresses are taken.
    unsafe { (addr(&__relro_start), addr(&__relro_end)) }
}

/// Är sidan på adressen skrivbar/körbar? (för självtest och felmeddelanden)
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn page_rights(virt: u64) -> Option<(bool, bool)> {
    translate(virt).map(|(_, e)| (e & W != 0, e & NX == 0))
}

/// Mappa ett område i HHDM under uppstarten, med 2 MiB-sidor där det går.
///
/// Skillnaden mellan tillåten överlappning och fel (DOS-018): två poster i
/// minneskartan kan dela en sida i kanten (de justeras ut till hela sidor), så
/// en sida som redan är mappad **till samma fysiska adress** är tillåten. Allt
/// annat (slut på minne för en sidtabell, en sida mappad till en annan fysisk
/// adress) är ett fel som returneras med adressen.
fn map_range(root: u64, virt: u64, phys: u64, len: u64, flags: MapFlags) -> Result<(), (u64, MapError)> {
    let mut off = 0;
    while off < len {
        let (v, p) = (virt + off, phys + off);
        if v % HUGE == 0 && p % HUGE == 0 && len - off >= HUGE && map_in(root, v, p, HUGE, flags).is_ok() {
            off += HUGE;
            continue;
        }
        // Gick inte en stor sida (delvis mappat redan): 4 KiB-sidor.
        match map_in(root, v, p, PAGE_SIZE, flags) {
            Ok(()) => {}
            Err(MapError::AlreadyMapped | MapError::HugePageInTheWay) if translate_in(root, v).map(|t| t.0) == Some(p) => {}
            Err(e) => return Err((v, e)),
        }
        off += PAGE_SIZE;
    }
    Ok(())
}

/// Som `translate`, men i en given rot (under uppstarten, innan den laddats).
fn translate_in(root: u64, virt: u64) -> Option<(u64, u64)> {
    let e4 = entry(root, index(virt, 3));
    if e4 & P == 0 {
        return None;
    }
    let e3 = entry(e4 & ADDR, index(virt, 2));
    if e3 & P == 0 {
        return None;
    }
    if e3 & PS != 0 {
        return Some(((e3 & ADDR & !0x3fff_ffff) + (virt & 0x3fff_ffff), e3));
    }
    let e2 = entry(e3 & ADDR, index(virt, 1));
    if e2 & P == 0 {
        return None;
    }
    if e2 & PS != 0 {
        return Some(((e2 & ADDR & !(HUGE - 1)) + (virt & (HUGE - 1)), e2));
    }
    let e1 = entry(e2 & ADDR, index(virt, 0));
    if e1 & P == 0 {
        return None;
    }
    Some(((e1 & ADDR) + (virt & 0xfff), e1))
}

/// Ett fel i en obligatorisk mappning under uppstarten (DOS-018). Stoppar
/// kärnan **innan** CR3 byts, med område, adress och fel, i stället för ett
/// obegripligt sidfel senare. Vi står fortfarande på Limines sidtabeller, så
/// panikhanteraren, serieporten och konsolen fungerar.
fn boot_map_failed(what: &str, virt: u64, err: MapError) -> ! {
    crate::panic::bug_with(crate::panic::Bug::BootMapFailed, format_args!("{} {:#x}: {:?}", what, virt, err))
}

fn addr(s: &u8) -> u64 {
    s as *const u8 as u64
}

const EARLY_PHYS_LIMIT: u64 = 4 << 30;

const fn direct_map_fits(offset: u64, phys_end: u64) -> bool {
    if offset < mm::slot_base(256) || offset % PAGE_SIZE != 0 {
        return false;
    }
    match offset.checked_add(phys_end) {
        Some(end) => end <= mm::slot_base(mm::SLOT_HEAP),
        None => false,
    }
}

#[cfg(feature = "selftest")]
const _: () = {
    let heap = mm::slot_base(mm::SLOT_HEAP);
    let offset = mm::slot_base(256);
    assert!(direct_map_fits(offset, heap - offset));
    assert!(!direct_map_fits(offset, heap - offset + PAGE_SIZE));
    assert!(!direct_map_fits(heap, EARLY_PHYS_LIMIT));
    assert!(!direct_map_fits(mm::slot_base(mm::SLOT_STACKS), EARLY_PHYS_LIMIT));
    assert!(!direct_map_fits(mm::slot_base(511), EARLY_PHYS_LIMIT));
    assert!(!direct_map_fits(offset + 1, EARLY_PHYS_LIMIT));
    assert!(!direct_map_fits(offset, u64::MAX));
    assert!(!direct_map_fits(0, EARLY_PHYS_LIMIT));
};

fn direct_map_entries(map: &limine::MemmapResponse) -> impl Iterator<Item = limine::MemmapEntry> + '_ {
    mm::allocator_boot_map(map).filter(|e| e.kind != limine::MEMMAP_BAD_MEMORY && e.kind != limine::MEMMAP_RESERVED)
}

/// Validate the full boot direct map before the frame allocator uses it.
pub fn validate_direct_map(offset: u64) {
    let map = limine::MEMMAP.response().expect("memory map missing");
    if !direct_map_fits(offset, EARLY_PHYS_LIMIT) {
        boot_map_failed("hhdm offset", offset, MapError::Conflict);
    }
    for entry in direct_map_entries(map) {
        let end = entry.base.checked_add(entry.length)
            .and_then(|end| end.checked_add(PAGE_SIZE - 1))
            .map(|end| align_down(end, PAGE_SIZE));
        if !end.is_some_and(|end| direct_map_fits(offset, end)) {
            boot_map_failed("hhdm physical range", entry.base, MapError::Conflict);
        }
    }
}

/// Bygg kärnans egna sidtabeller och byt till dem.
pub fn init() {
    let exe = limine::EXECUTABLE_ADDRESS.response().expect("kernel address missing");
    let hhdm = mm::hhdm_offset();

    // NX-biten måste vara på innan vi laddar tabeller som använder den.
    cpu::enable_nx();
    cpu::set_pat(PAT_VALUE);

    let Some(new_root) = frame::alloc() else { boot_map_failed("root", 0, MapError::OutOfMemory) };
    let new_root = new_root.into_raw();
    TABLES.fetch_add(1, Ordering::Relaxed);

    // 1. Kärnan, sektion för sektion, med exakt rätt rättigheter.
    let to_phys = |v: u64| v - exe.virtual_base + exe.physical_base;
    //    Obligatoriskt: varje fel stoppar uppstarten här (DOS-018). Sektionerna
    //    är sidjusterade i länkskriptet, så ingen sida delas och ingen
    //    överlappning är tillåten.
    //    `relro` (relocated pointer tables, vtables, GOT) was written by Limine
    //    before the kernel started and is never written again: read-only, so
    //    a kernel write primitive cannot redirect the ISR/IRQ tables or a
    //    vtable through it (DOS-188).
    let sections: [(&str, u64, u64, MapFlags); 5] = unsafe {
        [
            ("requests", addr(&__requests_start), addr(&__requests_end), MapFlags::RW),
            ("text", addr(&__text_start), addr(&__text_end), MapFlags::RX),
            ("rodata", addr(&__rodata_start), addr(&__rodata_end), MapFlags::READ),
            ("relro", addr(&__relro_start), addr(&__relro_end), MapFlags::READ),
            ("data", addr(&__data_start), addr(&__data_end), MapFlags::RW),
        ]
    };
    let inject = crate::test::boot_map_fault();
    for (name, start, end, flags) in sections {
        let (s, e) = (align_down(start, PAGE_SIZE), align_up(end, PAGE_SIZE));
        let mut v = s;
        while v < e {
            // Felinjektion för testfallet `boot-map-fail`: första kodsidan.
            let r = if inject && name == "text" { Err(MapError::OutOfMemory) } else { map_in(new_root, v, to_phys(v), PAGE_SIZE, flags) };
            if let Err(err) = r {
                boot_map_failed(name, v, err);
            }
            v += PAGE_SIZE;
        }
    }

    // 2. HHDM: allt RAM i minneskartan, läs/skriv men aldrig körbart.
    //    "Reserverat" (oftast enhetsregister och PCI-fönster) mappas INTE här:
    //    enhetsminne får inte mappas cachebart, och det behövs sällan. Det som
    //    behövs mappas vid behov med rätt cacheläge via `mm::map_phys`.
    let map = limine::MEMMAP.response().expect("memory map missing");
    // A conflicting firmware entry must not give the executable image a
    // writable HHDM alias. Install its read-only mappings before other RAM.
    #[cfg(feature = "selftest")]
    let before_hhdm = stats().0;
    let entries = || direct_map_entries(map);
    let executable = |e: &limine::MemmapEntry| e.kind == limine::MEMMAP_EXECUTABLE_AND_MODULES;
    let ram = entries().filter(|e| !executable(e));
    for e in entries().filter(executable).chain(ram) {
        let start = align_down(e.base, PAGE_SIZE);
        let end = align_up(e.base + e.length, PAGE_SIZE);
        let flags = match e.kind {
            limine::MEMMAP_FRAMEBUFFER => MapFlags { cache: CacheMode::WriteCombining, ..MapFlags::RW },
            // Kärnans egen fysiska avbild (kod, konstanter, data) speglas bara
            // läsbart. Annars vore kärnkoden skrivbar via HHDM-aliaset trots att
            // dess egen mappning är skrivskyddad: fysisk W^X. Kärnan skriver sina
            // data via sina vanliga adresser, aldrig via HHDM.
            limine::MEMMAP_EXECUTABLE_AND_MODULES => MapFlags::READ,
            _ => MapFlags::RW,
        };
        // Obligatoriskt: allokatorerna når allt RAM via HHDM.
        if let Err((v, err)) = map_range(new_root, hhdm + start, start, end - start, flags) {
            boot_map_failed("hhdm", v, err);
        }
    }

    frame::check_usable_mappings(new_root);
    #[cfg(feature = "selftest")]
    if crate::test::active() {
        crate::test::line(format_args!("boot_memory hhdm_table_bytes={}", (stats().0 - before_hhdm) * PAGE_SIZE));
    }

    // Kontroll innan bytet: varje sida i kärnans sektioner finns i de nya
    // tabellerna, på rätt fysisk adress och med exakt rätt rättigheter.
    for (name, start, end, flags) in sections {
        let mut v = align_down(start, PAGE_SIZE);
        while v < align_up(end, PAGE_SIZE) {
            let want = to_phys(v) | leaf_bits(flags, false);
            let mask = ADDR | P | W | U | PWT | PCD | PS | G | NX;
            if translate_in(new_root, v).map(|(_, e)| e & mask) != Some(want) {
                boot_map_failed(name, v, MapError::Conflict);
            }
            v += PAGE_SIZE;
        }
    }

    // 3. Byt. Stacken, konsolen och allt annat vi använder ligger i HHDM
    //    eller kärnan, så det fortsätter fungera.
    crate::console::check_boot_band(|v| {
        translate_in(new_root, v).is_some_and(|(phys, leaf)| {
            v.checked_sub(hhdm) == Some(phys)
                && decode(leaf) == (MapFlags { cache: CacheMode::WriteCombining, ..MapFlags::RW })
        })
    });
    cpu::write_cr3(new_root);
    ROOT.store(new_root, Ordering::Relaxed);
    super::isolation::decide();
    cpu::enable_protections();
}

/// Return the end and suitability of the current HHDM span. A missing
/// intermediate entry covers its entire subtree.
fn allocator_span(root: u64, phys: u64, end: u64, bootstrap: bool) -> (u64, bool) {
    let virt = mm::hhdm_offset() + phys;
    let mut table = root;
    for level in (0..=3).rev() {
        let leaf = entry(table, index(virt, level));
        let size = PAGE_SIZE << (9 * level);
        let offset = virt % size;
        let next = phys + (size - offset).min(end - phys);
        if leaf & (P | W) != P | W {
            return (next, false);
        }
        if level == 0 || (level < 3 && leaf & PS != 0) {
            let mapped = (leaf & ADDR & !(size - 1)) + offset;
            let valid = if bootstrap {
                let pat = if level == 0 { PS } else { 1 << 12 };
                leaf & (pat | PWT | PCD) == 0
            } else {
                decode(leaf) == MapFlags::RW
            };
            return (next, mapped == phys && valid);
        }
        table = leaf & ADDR;
    }
    unreachable!()
}

pub(crate) fn check_allocator_range(root: u64, mut phys: u64, end: u64) {
    while phys < end {
        let (next, valid) = allocator_span(root, phys, end, false);
        if !valid {
            boot_map_failed("allocator direct map", mm::hhdm_offset() + phys, MapError::Conflict);
        }
        phys = next;
    }
}

/// Partition a candidate range into mapped and unavailable runs before
/// the allocator touches it. Limine's permissions are independent of ours.
pub(crate) fn bootstrap_allocator_ranges(mut start: u64, end: u64, mut visit: impl FnMut(u64, u64, bool)) {
    let root = root();
    let mut run_start = start;
    let mut run_valid = None;
    while start < end {
        let (next, valid) = allocator_span(root, start, end, true);
        #[cfg(feature = "selftest")]
        let (next, valid) = if crate::test::sparse_memory_case() {
            let hole = frame::BOOTSTRAP_TEST_HOLE * PAGE_SIZE;
            if start < hole {
                (next.min(hole), valid)
            } else if start == hole {
                (next.min(hole + PAGE_SIZE), false)
            } else {
                (next, valid)
            }
        } else {
            (next, valid)
        };
        if let Some(previous) = run_valid
            && previous != valid
        {
            visit(run_start, start, previous);
            run_start = start;
        }
        run_valid = Some(valid);
        start = next;
    }
    if let Some(valid) = run_valid {
        visit(run_start, end, valid);
    }
}

/// Visit each kernel-half mapping with its physical interval and effective
/// permissions. Writable requires W at every level. NX at any level prevents
/// execution. The caller holds LOCK, so the visitor must not allocate.
fn walk(_locked: &crate::sync::Guard<'_, ()>, mut f: impl FnMut(u64, u64, bool, bool)) {
    let load = |phys: u64| entries(phys).iter().map(|e| e.load(Ordering::Acquire));
    for i4 in 256..512u64 {
        let e4 = entry(root(), i4 as usize);
        if e4 & P == 0 {
            continue;
        }
        for e3 in load(e4 & ADDR) {
            if e3 & P == 0 {
                continue;
            }
            // Låset hålls länge med avbrott avstängda: svara på andra kärnors
            // TLB-shootdowns under tiden, annars väntar alla `unmap` på oss.
            super::smp::poll();
            let rights = |e: &[u64]| {
                let all = e.iter().fold(!0u64, |a, &b| a & b);
                let any = e.iter().fold(0u64, |a, &b| a | b);
                (all & W != 0, any & NX == 0)
            };
            if e3 & PS != 0 {
                let (w, x) = rights(&[e4, e3]);
                f(e3 & ADDR & !0x3fff_ffff, 1 << 30, w, x);
                continue;
            }
            for e2 in load(e3 & ADDR) {
                if e2 & P == 0 {
                    continue;
                }
                if e2 & PS != 0 {
                    let (w, x) = rights(&[e4, e3, e2]);
                    f(e2 & ADDR & !(HUGE - 1), HUGE, w, x);
                    continue;
                }
                for e1 in load(e2 & ADDR) {
                    if e1 & P == 0 {
                        continue;
                    }
                    let (w, x) = rights(&[e4, e3, e2, e1]);
                    f(e1 & ADDR, PAGE_SIZE, w, x);
                }
            }
        }
    }
}

/// Check individual mappings for W+X and physical ranges for writable
/// aliases of executable mappings, including the direct map.
pub fn audit() -> mm::WxAudit {
    audit_with_capacity(64)
}

/// `audit` med en vald startstorlek på bufferten. Självtestet använder 1 för
/// att prova att genomgången görs om när bufferten inte räcker.
pub fn audit_with_capacity(initial: usize) -> mm::WxAudit {
    use alloc::vec::Vec;
    // Allocate before taking the lock. Retry with a larger buffer if needed.
    let mut exec: Vec<(u64, u64)> = Vec::new();
    let mut want = initial.max(1);
    loop {
        exec.clear();
        exec.reserve(want);
        let g = LOCK.lock();
        let mut a = mm::WxAudit::default();
        let mut overflow = false;
        // 1. Alla fysiska områden som är körbara någonstans.
        walk(&g, |pa, size, w, x| {
            a.mappings += 1;
            if w && x {
                a.virtual_wx += 1;
            }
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
        // 2. Varje skrivbar mappning som täcker någon av dem.
        walk(&g, |pa, size, w, _x| {
            if !w {
                return;
            }
            for &(start, end) in &exec {
                let (lo, hi) = (pa.max(start), (pa + size).min(end));
                if lo < hi {
                    a.physical_wx += (hi - lo) / PAGE_SIZE;
                }
            }
        });
        return a;
    }
}

/// Verify that the audit flags an executable alias of a writable direct-map
/// page. Only the self-test can install this temporary mapping, and it never
/// executes from it.
#[cfg(feature = "selftest")]
pub fn test_alias_detection() -> bool {
    use crate::mm::{TEST_MAPPING_BASE, frame};

    let Some(page) = frame::alloc() else { return false };
    let phys = page.phys();
    let alias = TEST_MAPPING_BASE;
    let mapped = {
        let _guard = LOCK.lock();
        map_in(root(), alias, phys, PAGE_SIZE, MapFlags::RX)
    };
    if mapped.is_err() {
        frame::free_block(page);
        return false;
    }
    let during = audit();
    assert_eq!(unmap(alias), Some(phys));
    frame::free_block(page);
    during.virtual_wx == 0 && during.physical_wx > 0 && !during.ok() && audit().ok()
}

/// (antal sidtabeller, antal stora sidor)
pub fn stats() -> (u64, u64) {
    (TABLES.load(Ordering::Relaxed), HUGE_PAGES.load(Ordering::Relaxed))
}

// ---- 0.4: fryst kärnhalva och användarhalvor per process ----

/// Devices mapped by `map_phys` may be below this. Firmware puts what does not fit below 4 GiB above the RAM, as high as 1 TiB on
/// some AMD computers. Each 512 GiB takes one page.
pub fn device_limit() -> u64 {
    cpu::physical_limit().min(4 << 40)
}

/// Reserve the kernel's heap, stack and direct-map PML4 entries before
/// processes copy the kernel half. The direct map covers RAM and the devices,
/// wherever in an entry it begins.
pub fn freeze_kernel_half() {
    use crate::mm::{SLOT_HEAP, SLOT_STACKS, slot_base};
    let _g = LOCK.lock();
    let root = root();
    let ensure = |virt: u64| {
        if next(&entries(root)[index(virt, 3)], Account::Kernel).is_err() {
            boot_map_failed("freeze", virt, MapError::OutOfMemory);
        }
    };
    for slot in [SLOT_HEAP, SLOT_STACKS] {
        ensure(slot_base(slot));
    }
    let end = crate::mm::frame::max_phys().max(device_limit());
    let end = (mm::hhdm_offset() + end).min(slot_base(SLOT_HEAP));
    let (first, last) = (mm::hhdm_offset(), end - 1);
    for slot in index(first, 3)..=index(last, 3) {
        ensure(slot_base(slot as u64));
    }
    FROZEN.store(true, Ordering::Release);
}

/// The kernel half of every program's own root (`isolation`): a root whose
/// upper entries `UserTables::new` copies. 0 without isolation. Built by the
/// boot CPU before the first process, from tables that are never freed.
static ENTRY_ROOT: AtomicU64 = AtomicU64::new(0);

/// Give programs' page tables `[start, end)` of the kernel, as it is mapped
/// for the kernel and with the same rights. Not for programs to use (no U).
fn expose(start: u64, end: u64) {
    let _g = LOCK.lock();
    let to = ENTRY_ROOT.load(Ordering::Relaxed);
    for virt in (start..end).step_by(PAGE_SIZE as usize) {
        let r = match mapping(virt) {
            // The slot itself: `map_in` makes none once the kernel half is frozen.
            Some((phys, flags)) => next(&entries(to)[index(virt, 3)], Account::Kernel)
                .and_then(|_| map_in(to, virt, phys, PAGE_SIZE, flags)),
            None => Err(MapError::InvalidRange),
        };
        if let Err(e) = r {
            boot_map_failed("entry", virt, e);
        }
    }
}

/// The entry code's pages.
pub(super) fn entry_text() -> (u64, u64) {
    // SAFETY: linker symbols; only their addresses are taken.
    unsafe { (addr(&__entry_text_start), addr(&__entry_text_end)) }
}

/// Start `ENTRY_ROOT` with what all CPUs share: the entry code, the IDT and
/// the per-CPU table. The boot CPU, once.
pub(super) fn expose_entry() {
    if !super::isolation::on() {
        return;
    }
    let Some(root) = frame::alloc() else { boot_map_failed("entry root", 0, MapError::OutOfMemory) };
    TABLES.fetch_add(1, Ordering::Relaxed);
    ENTRY_ROOT.store(root.into_raw(), Ordering::Relaxed);
    let (start, end) = entry_text();
    expose(start, end);
    let idt = super::idt::page();
    expose(idt, idt + PAGE_SIZE);
    let (start, end) = super::smp::percpu_range();
    expose(start, end);
}

/// Expose the top page of a permanent stack: a CPU's entry page, or an IST
/// stack, of which the CPU and the stub use the top before the root switch.
pub(super) fn expose_stack(top: u64) {
    if super::isolation::on() {
        expose(top - PAGE_SIZE, top);
    }
}

/// Self-test: the kernel pages that a program with the kernel root `root` has
/// in its own page tables, as (virtual address, writable, executable).
#[cfg(feature = "selftest")]
pub fn exposed(root: u64) -> alloc::vec::Vec<(u64, bool, bool)> {
    let mut pages = alloc::vec::Vec::new();
    let mut tables = alloc::vec![(root + super::isolation::USER_ROOT_OFFSET, 3u32, 0u64)];
    while let Some((table, level, base)) = tables.pop() {
        let first = if level == 3 { 256 } else { 0 };
        for i in first..512u64 {
            let e = entry(table, i as usize);
            let virt = base | i << (12 + 9 * level);
            if e & P == 0 {
                continue;
            }
            if level > 0 && e & PS == 0 {
                tables.push((e & ADDR, level - 1, virt));
            } else {
                // A large page never belongs here: its address will not match.
                pages.push((virt | 0xffff << 48, e & W != 0, e & NX == 0));
            }
        }
    }
    pages
}

/// Self-test: does this root's user half run no code (`isolation`)?
#[cfg(feature = "selftest")]
pub fn user_half_nx(root: u64) -> bool {
    entries(root).iter().take(256).map(|e| e.load(Ordering::Acquire)).all(|e| e & P == 0 || e & NX != 0)
}

/// Läs CR3 (sidtabellsroten som den här kärnan använder just nu).
pub fn active_root() -> u64 {
    cpu::read_cr3() & ADDR
}

/// Byt sidtabellsrot på den här kärnan. Bytet tömmer alla
/// icke-globala TLB-poster och sidtabellscacher, så den gamla adressrymden
/// finns inte kvar någonstans på den här kärnan efteråt.
/// With PCID (`isolation`) it does so for the kernel's PCID, and the program's
/// is flushed before the next program runs. Until then nothing uses it.
///
/// # Safety
/// `root` är kärnans rot eller roten i en levande `UserTables` vars
/// kärnhalva kopierats från kärnans (`UserTables::new`).
pub unsafe fn load_root(root: u64) {
    if active_root() != root {
        super::isolation::prepare(root);
        cpu::write_cr3(root);
    }
}

/// En process egen användarhalva: PML4-rot (med kärnhalvan kopierad) och
/// alla tabeller och sidor under posterna 0–255. Äger allt: sidorna som
/// mappats in (ägarskapet lämnades med `PhysicalBlock::into_raw` i `map`),
/// tabellerna och roten. Allt lämnas tillbaka i `Drop`.
///
/// Nås bara via `mm::addrspace::AddressSpace`, som håller ett lås runt den
/// och ser till att ingen kärna har roten laddad när den släpps.
pub struct UserTables {
    root: u64,
    /// Table pages this half owns, the root included (DOS-038): counted
    /// against the process's memory quota like mapped pages. Tables are
    /// only freed with the whole half (`Drop`).
    tables: u64,
    /// One page for each untouched entry. What is left goes back when this
    /// is dropped.
    promise: frame::Promise,
}

/// What `UserTables::unmap` took away.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use = "an owned page leaks, and an untouched one stays promised"]
pub enum Removed {
    /// The page belongs to the caller again, after a TLB shootdown.
    Owned(u64),
    /// The page is still its memory object's.
    Borrowed(u64),
    /// There was no page, and no TLB has the entry. The caller gives the
    /// promise back (`give_back`).
    Untouched,
}

/// Pages in a process's root: with isolation the program's own is beside it.
pub fn root_pages() -> u64 {
    if super::isolation::on() { 2 } else { 1 }
}

fn root_order() -> usize {
    usize::from(super::isolation::on())
}

/// How many tables exist below `root` on the path to `virt` (0-3: page
/// directory pointer table, page directory, page table). The user half has
/// no huge pages.
fn path_tables(root: u64, virt: u64) -> u64 {
    let mut t = root;
    for (n, level) in (1..=3).rev().enumerate() {
        let e = entry(t, index(virt, level));
        if e & P == 0 {
            return n as u64;
        }
        if e & PS != 0 {
            return 3;
        }
        t = e & ADDR;
    }
    3
}

/// What a program may do with a page of its own (`mem_protect`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    None,
    Read,
    ReadWrite,
    ReadExecute,
}

/// What the program has at an address that it may use (`UserTables::page`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UserPage {
    /// It has not touched the page, which reads as zeroes.
    Untouched,
    /// The physical page.
    At(u64),
    /// Asked for writing: the physical page, which others may have too. `AddressSpace::own` first.
    Shared(u64),
    /// It is stowed (`mm::stow`). `UserTables::bring` first.
    Stowed,
}

/// What `UserTables::share` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Share {
    /// Nothing there that is shared this way.
    Nothing,
    /// The copy has it too. With `flush`, a TLB may still have the right to write to the page.
    Done { flush: bool },
    /// The page is stowed (`mm::stow`). `UserTables::bring` first.
    Stowed,
}

/// Whether a page can be stowed (`UserTables::cold`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cold {
    /// Not a page of the program's own, or not there.
    Never,
    /// The program has used it since the last time somebody asked.
    NotNow,
    /// It is here.
    At(u64),
}

/// A program's own copy of a page that was shared, not yet mapped (`UserTables::own`).
#[must_use = "the page leaks, and the program has none"]
pub struct OwnPage {
    entry: u64,
}

impl UserTables {
    /// Ny, tom användarhalva. Kärnhalvan kopieras från kärnans rot, som är
    /// fryst (`freeze_kernel_half`), så kopian gäller för alltid.
    /// Its pages and tables are for `account`, which is not the kernel's.
    pub fn new(account: Account) -> Result<UserTables, MapError> {
        if !FROZEN.load(Ordering::Acquire) {
            return Err(MapError::KernelSlotMissing);
        }
        let new_root = frame::alloc_block_for(account, root_order()).ok_or(MapError::OutOfMemory)?.into_raw();
        let copy_kernel_half = |from: u64, to: u64| {
            for (from, to) in entries(from).iter().zip(entries(to)).skip(256) {
                to.store(from.load(Ordering::Acquire), Ordering::Release);
            }
        };
        copy_kernel_half(root(), new_root);
        if super::isolation::on() {
            copy_kernel_half(ENTRY_ROOT.load(Ordering::Relaxed), new_root + USER_ROOT_OFFSET);
        }
        TABLES.fetch_add(root_pages(), Ordering::Relaxed);
        Ok(UserTables { root: new_root, tables: root_pages(), promise: frame::Promise::of_program(account) })
    }

    /// With isolation: a top-level entry `map` made for `virt` goes into the
    /// program's root as well, where it never changes again, and turns NX in
    /// the kernel's. The caller has the space's lock.
    fn share_top(&self, virt: u64) {
        if !super::isolation::on() {
            return;
        }
        let i = index(virt, 3);
        let ours = &entries(self.root)[i];
        let theirs = &entries(self.root + USER_ROOT_OFFSET)[i];
        if theirs.load(Ordering::Acquire) & P == 0 && ours.load(Ordering::Acquire) & P != 0 {
            // Atomic: the CPU may set the A bit at the same time (DOS-014).
            theirs.store(ours.fetch_or(NX, Ordering::AcqRel), Ordering::Release);
        }
    }

    /// Whom its pages and tables are for.
    pub fn account(&self) -> Account {
        self.promise.account()
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// Whether the page of the entry `e`, here or not, can be stowed: an ordinary program's own, which nobody else has.
    fn can_stow(&self, e: u64) -> bool {
        self.account() == Account::Apps && in_use(e) && e & (BORROWED | SHARED) == 0
    }

    /// The new entry for `virt` counts.
    fn count_new(&mut self, virt: u64) {
        if self.leaf(virt).is_some_and(|l| self.can_stow(l.load(Ordering::Acquire))) && !self.promise.arrived() {
            frame::can_be_stowed(1);
        }
    }

    /// Mappa en sida i användarhalvan. `phys` ägs av tabellerna efteråt
    /// (lämnas tillbaka av `unmap` eller `Drop`). Vägrar W+X, adresser
    /// utanför användarhalvan och okänt cacheläge.
    pub fn map(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        if flags.cache != CacheMode::WriteBack {
            return Err(MapError::InvalidRange);
        }
        self.map_cached(virt, phys, flags)?;
        self.count_new(virt);
        Ok(())
    }

    /// `map` with any cache mode: only for memory objects (`map_borrowed`),
    /// whose cache mode the kernel chose (write-combining for the screen).
    fn map_cached(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        if flags.write && flags.exec {
            return Err(MapError::WriteAndExecute);
        }
        let (entry, account) = (phys | leaf_bits(MapFlags { user: true, ..flags }, false), self.account());
        self.add_leaf(virt, |root| map_entry(root, virt, entry, account))
    }

    /// The only way to a new entry in the user half: `set` puts the leaf for
    /// `virt` under the root it gets, with the tables on the way.
    fn add_leaf(&mut self, virt: u64, set: impl FnOnce(u64) -> Result<(), MapError>) -> Result<(), MapError> {
        if virt >= USER_END || !virt.is_multiple_of(PAGE_SIZE) {
            return Err(MapError::InvalidRange);
        }
        // `&mut self`: anroparen har rymdens lås, så `next` kan skapa
        // mellantabeller utan det globala låset (de hör bara till rymden).
        let before = path_tables(self.root, virt);
        let r = set(self.root);
        // Tables made on the way stay even if the leaf failed: count them.
        self.tables += path_tables(self.root, virt) - before;
        self.share_top(virt);
        r
    }

    /// Like `map`, but the page stays owned by its memory object: the entry
    /// is marked borrowed, and neither `unmap`'s caller nor `Drop` frees it.
    pub fn map_borrowed(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        self.map_cached(virt, phys, flags)?;
        let leaf = self.leaf(virt).expect("paging: leaf just mapped");
        // A present entry: changed with fetch_or (the CPU may set A/D bits
        // at the same time, DOS-014). No core can use the page before this
        // call returns and the caller releases the space's lock.
        leaf.fetch_or(BORROWED, Ordering::AcqRel);
        Ok(())
    }

    /// Point the present, borrowed leaf at `virt` to `phys` instead,
    /// read-only and not executable, in one atomic store: a thread reading
    /// the page sees the old page or the new one, never a hole (no page
    /// fault). Returns the old physical page, or `None` (nothing changed)
    /// if the entry is not a present borrowed page. The caller shoots the
    /// old translation down.
    pub fn swap_borrowed_readonly(&mut self, virt: u64, phys: u64) -> Option<u64> {
        let leaf = self.leaf(virt)?;
        let old = leaf.load(Ordering::Acquire);
        if old & P == 0 || old & BORROWED == 0 {
            return None;
        }
        // Write-back cache (no PWT/PCD/PAT), user, present, no write, NX.
        let new = (phys & ADDR) | P | U | NX | BORROWED;
        // The CPU may set A/D bits meanwhile (DOS-014): retry until the
        // exchange sees the entry as loaded.
        let mut cur = old;
        loop {
            match leaf.compare_exchange(cur, new, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(cur & ADDR),
                Err(now) if now & P != 0 && now & ADDR == old & ADDR => cur = now,
                Err(_) => return None,
            }
        }
    }

    /// Whether a page of this process's own (not borrowed from a memory
    /// object) is mapped at `virt`.
    pub fn owned(&self, virt: u64) -> bool {
        self.leaf(virt).map(|l| l.load(Ordering::Acquire)).is_some_and(|e| {
            if e & UNTOUCHED != 0 { e & READABLE != 0 } else { e & P != 0 && e & BORROWED == 0 }
        })
    }

    /// Promise `pages` more pages, for as many `map_untouched`. False, and
    /// nothing changed, if there are not that many.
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

    /// Give back the promise of pages that `unmap` found untouched, or that
    /// were never mapped.
    pub fn give_back(&mut self, pages: u64) {
        self.promise.give_back(pages);
    }

    /// Like `map_changeable`, but without a page: the first touch gets one
    /// of those promised before (`promise`). Not executable.
    pub fn map_untouched(&mut self, virt: u64, write: bool) -> Result<(), MapError> {
        let flags = if write { MapFlags::RW } else { MapFlags::READ };
        let entry = UNTOUCHED | CHANGEABLE | READABLE | (leaf_bits(MapFlags { user: true, ..flags }, false) & !P);
        // The tables on the way are made now, so that a fault never needs one.
        let account = self.account();
        self.add_leaf(virt, |root| map_entry(root, virt, entry, account))?;
        self.count_new(virt);
        Ok(())
    }

    /// Whether the page at `virt` is untouched, or stowed.
    pub fn untouched(&self, virt: u64) -> bool {
        self.leaf(virt).is_some_and(|l| l.load(Ordering::Acquire) & UNTOUCHED != 0)
    }

    /// Whether the program may read (or write) at `virt`, also when it never
    /// has.
    pub fn allows(&self, virt: u64, write: bool) -> bool {
        self.page(virt, write).is_some()
    }

    /// The page at `virt`, if the program may read (or write) it.
    pub fn page(&self, virt: u64, write: bool) -> Option<UserPage> {
        let e = self.leaf(virt)?.load(Ordering::Acquire);
        let (untouched, shared) = (e & UNTOUCHED != 0, e & SHARED != 0);
        let writable = if shared { WRITABLE } else { W };
        let needed = if untouched { READABLE } else { P } | U | if write { writable } else { 0 };
        (e & needed == needed).then_some(match e & ADDR {
            0 if untouched => UserPage::Untouched,
            _ if untouched => UserPage::Stowed,
            phys if shared && write => UserPage::Shared(phys),
            phys => UserPage::At(phys),
        })
    }

    /// Whether the program may run code at `virt`.
    pub fn executable(&self, virt: u64) -> bool {
        self.allows(virt, false) && self.leaf(virt).is_some_and(|l| l.load(Ordering::Acquire) & NX == 0)
    }

    /// Put a zeroed page at the untouched `virt`, with the access that the
    /// program has there (`allows` said yes). Returns it. No shootdown is
    /// needed: no TLB keeps an entry that is not present.
    pub fn touch(&mut self, virt: u64) -> Option<u64> {
        let leaf = self.leaf(virt)?;
        let e = leaf.load(Ordering::Acquire);
        if e & (UNTOUCHED | READABLE) != UNTOUCHED | READABLE || e & ADDR != 0 {
            return None;
        }
        // One promise for each untouched entry, so there is one, and the caller has asked `frame::plenty`.
        let phys = self.promise.take().expect("paging: untouched page without a promise").into_raw();
        // The page's zeroes are written before it can be seen.
        leaf.store(e & !(UNTOUCHED | READABLE) | phys | P | A, Ordering::Release);
        Some(phys)
    }

    /// The number of the stowed page at `virt`, if there is one.
    pub fn stowed_number(&self, virt: u64) -> Option<u64> {
        stowed_number(self.leaf(virt)?.load(Ordering::Acquire))
    }

    /// Put back the stowed page at `virt`. Where it is now. An error says what to wait for.
    /// The caller has asked `frame::plenty`.
    pub fn bring(&mut self, virt: u64) -> Result<u64, stow::NotHere> {
        let leaf = self.leaf(virt).expect("paging: the table of a stowed page");
        let e = leaf.load(Ordering::Acquire);
        let number = stowed_number(e).expect("paging: a stowed page");
        // Before a page is taken, which has to be zeroed.
        stow::is_here(number)?;
        // One promise for each, as in `touch`.
        let page = self.promise.take().expect("paging: stowed page without a promise");
        // It can leave for the disk only now and then, and was here a moment ago.
        if let Err(not_here) = stow::take_out(number, page.phys()) {
            self.promise.stow(page.into_raw());
            return Err(not_here);
        }
        let phys = page.into_raw();
        // Also one that the program may not use now (`Access::None`) can come back, for a copy of the program.
        let there = if e & READABLE != 0 { P | A } else { 0 };
        leaf.store(e & !(UNTOUCHED | READABLE | ADDR) | phys | there, Ordering::Release);
        Ok(phys)
    }

    /// Whether the page at `virt` can be stowed now. Asking is what makes it cold: if it says `NotNow`, and the program does not
    /// use the page until the next time, it is.
    pub fn cold(&self, virt: u64) -> Cold {
        let Some(leaf) = self.leaf(virt) else { return Cold::Never };
        let mut e = leaf.load(Ordering::Acquire);
        if holds_page(e) && self.can_stow(e & !SHARED) && e & SHARED != 0 && !frame::is_shared(e & ADDR) {
            // The others have let go of it, so it is this program's own again, as in `own`.
            leaf.update(Ordering::AcqRel, Ordering::Acquire, |e| e & !(SHARED | WRITABLE) | if e & WRITABLE != 0 { W } else { 0 });
            frame::can_be_stowed(1);
            e = leaf.load(Ordering::Acquire);
        }
        if !holds_page(e) || !self.can_stow(e) {
            return Cold::Never;
        }
        // No TLB is told. A CPU that still has the entry does not set the bit again, and then a page that is used can be
        // stowed: that costs time, and nothing else. Linux does the same.
        if leaf.fetch_and(!A, Ordering::AcqRel) & A != 0 { Cold::NotNow } else { Cold::At(e & ADDR) }
    }

    /// Nobody can use the cold page at `virt` until `put_back` or `stowed`. The caller holds the space's lock meanwhile and does a
    /// TLB shootdown first of all.
    pub fn close(&mut self, virt: u64) -> u64 {
        let leaf = self.leaf(virt).expect("paging: the table of a cold page");
        leaf.fetch_and(!P, Ordering::AcqRel)
    }

    /// The closed page stays after all. `e` is what `close` said.
    pub fn put_back(&mut self, virt: u64, e: u64) {
        self.leaf(virt).expect("paging: the table of a cold page").store(e, Ordering::Release);
    }

    /// The closed page at `virt` is stowed under this number, or held nothing but zeroes. `kept`: the store has the page itself.
    /// `e` is what `close` said.
    pub fn stowed(&mut self, virt: u64, e: u64, number: Option<u64>, kept: bool) {
        let readable = if e & P != 0 { READABLE } else { 0 };
        let entry = e & !(P | A | D | ADDR) | UNTOUCHED | readable | number.map_or(0, stowed_field);
        self.leaf(virt).expect("paging: the table of a cold page").store(entry, Ordering::Release);
        if kept { self.promise.keep_in_pool(e & ADDR) } else { self.promise.stow(e & ADDR) }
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
            let mut t = self.root;
            for level in (1..=3).rev() {
                let e = entry(t, index(virt, level));
                if e & P == 0 {
                    let size = PAGE_SIZE << (9 * level);
                    virt = (virt & !(size - 1)) + size;
                    continue 'next;
                }
                t = e & ADDR;
            }
            if in_use(entry(t, index(virt, 0))) {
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
        let account = copy.account();
        let e = leaf.load(Ordering::Acquire);
        if e & UNTOUCHED != 0 && e & ADDR != 0 {
            return Ok(Share::Stowed);
        }
        if e & UNTOUCHED != 0 {
            if !copy.promise(1) {
                return Err(MapError::OutOfMemory);
            }
            return match copy.add_leaf(virt, |root| map_entry(root, virt, e, account)) {
                Ok(()) => {
                    copy.count_new(virt);
                    Ok(Share::Done { flush: false })
                }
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
        let writes = e & (W | WRITABLE) != 0;
        let fixes = self.can_stow(e);
        if fixes && !frame::may_fix(1) {
            return Err(MapError::OutOfMemory);
        }
        let shared = |e: u64| if e & W != 0 { e & !W | WRITABLE | SHARED } else { e | SHARED };
        let answer = frame::share(phys, writes);
        let (page, entry) = match answer {
            frame::Shared::Yes => (phys, shared(e)),
            // Its other owners do not write to it, and this program lets go of it only with the lock that the caller has.
            frame::Shared::Full => {
                let page = frame::copy_of(phys).ok_or(MapError::OutOfMemory)?.into_raw();
                (page, e & !(ADDR | SHARED | WRITABLE) | page | if writes { W } else { 0 })
            }
            frame::Shared::NoMemory => return Err(MapError::OutOfMemory),
        };
        // Without the CPU's accessed and dirty bits, which nothing reads.
        let entry = entry & !(A | D);
        if let Err(error) = copy.add_leaf(virt, |root| map_entry(root, virt, entry, account)) {
            // SAFETY: the new page, or the owner that `frame::share` added. No table names it.
            unsafe { frame::free_raw(page, 0) };
            return Err(error);
        }
        copy.count_new(virt);
        if answer == frame::Shared::Full {
            return Ok(Share::Done { flush: false });
        }
        // The CPU may set A/D bits meanwhile (DOS-014).
        leaf.update(Ordering::AcqRel, Ordering::Acquire, shared);
        frame::cannot_be_stowed(fixes.into());
        Ok(Share::Done { flush: e & W != 0 })
    }

    /// The page at `virt`, for one more owner (`frame::share`): one of the program's own that it can read, and neither
    /// write nor run, and that is of the memory for ordinary programs. From now on this program only writes to it as to
    /// any other page that it shares.
    pub fn lend(&mut self, virt: u64) -> Option<u64> {
        let leaf = self.leaf(virt)?;
        let e = leaf.load(Ordering::Acquire);
        if e & (P | U | NX) != P | U | NX || e & (W | WRITABLE | BORROWED | UNTOUCHED) != 0 || !frame::is_for_apps(e & ADDR) {
            return None;
        }
        if self.can_stow(e) {
            if !frame::may_fix(1) {
                return None;
            }
            frame::cannot_be_stowed(1);
        }
        // The CPU may set A/D bits meanwhile (DOS-014).
        leaf.fetch_or(SHARED, Ordering::AcqRel);
        Some(e & ADDR)
    }

    /// Before the program's first write to the shared page at `virt` (`page` said so). If no other
    /// process has it any more, the program may write to it now. Else its entry is empty afterwards,
    /// and what `put` needs comes back, for after a TLB shootdown. The program is an owner of the page
    /// until then: a CPU that still reads it must not find what the next owner puts there.
    pub fn own(&mut self, virt: u64) -> Option<OwnPage> {
        let leaf = self.leaf(virt)?;
        let e = leaf.load(Ordering::Acquire);
        let entry = e & !(SHARED | WRITABLE | A | D) | W;
        let shared = frame::is_shared(e & ADDR);
        leaf.store(if shared { 0 } else { entry }, Ordering::Release);
        // It is the program's own from now on. If `put` has to copy it first, the copy counts already (`frame::share`).
        if !shared && self.can_stow(entry) {
            frame::can_be_stowed(1);
        }
        shared.then_some(OwnPage { entry })
    }

    /// Put a copy where the shared page was, or the page itself if the others have let go of it
    /// meanwhile, and return where it is in memory. The caller has held the space's lock since `own`, and no
    /// TLB has the old entry.
    pub fn put(&mut self, virt: u64, page: OwnPage) -> u64 {
        let leaf = self.leaf(virt).expect("paging: the table of a shared page");
        let old = page.entry & ADDR;
        let stows = self.can_stow(page.entry);
        let phys = match frame::own(old) {
            Some(copy) => {
                // It was counted when the page was shared, also if it is one of Toren's own programs that has it now.
                frame::cannot_be_stowed((!stows).into());
                copy.into_raw()
            }
            None => {
                frame::can_be_stowed(stows.into());
                old
            }
        };
        // The copy is written before it can be seen.
        leaf.store(page.entry & !ADDR | phys, Ordering::Release);
        phys
    }

    /// Take write access away from the page at `virt` for good: `protect`
    /// refuses it from now on. The caller does the TLB shootdown.
    pub fn remove_write(&mut self, virt: u64) {
        if let Some(leaf) = self.leaf(virt) {
            // Atomic: the CPU may set A/D bits at the same time (DOS-014).
            leaf.fetch_and(!(W | WRITABLE | CHANGEABLE), Ordering::AcqRel);
        }
    }

    /// Like `map`, for a page whose access the program may change later
    /// (`protect`). Not for code: a page that starts executable stays so.
    pub fn map_changeable(&mut self, virt: u64, phys: u64, flags: MapFlags) -> Result<(), MapError> {
        self.map(virt, phys, flags)?;
        if !flags.exec
            && let Some(leaf) = self.leaf(virt)
        {
            leaf.fetch_or(CHANGEABLE, Ordering::AcqRel);
        }
        Ok(())
    }

    /// Whether `protect` may change the page at `virt`.
    pub fn changeable(&self, virt: u64) -> bool {
        self.leaf(virt).is_some_and(|l| l.load(Ordering::Acquire) & (CHANGEABLE | BORROWED) == CHANGEABLE)
    }

    /// Change what the program may do with the `changeable` page at `virt`.
    /// The page stays where it is. The caller does the TLB shootdown, and for
    /// a page that is executable before or after this, `AddressSpace::protect`
    /// says in which order.
    pub fn protect(&mut self, virt: u64, access: Access) {
        let bits = match access {
            // Not present, rather than present without `U`: SMAP stops the
            // kernel only at pages with `U`.
            Access::None => 0,
            Access::Read => P,
            Access::ReadWrite => P | W,
            Access::ReadExecute => P,
        };
        let nx = if access == Access::ReadExecute { 0 } else { NX };
        if let Some(leaf) = self.leaf(virt) {
            // The CPU may set A/D bits meanwhile (DOS-014).
            leaf.update(Ordering::AcqRel, Ordering::Acquire, |e| {
                if e & UNTOUCHED != 0 {
                    let readable = if bits & P != 0 { READABLE } else { 0 };
                    e & !(READABLE | W | NX) | readable | bits & W | nx
                } else if e & SHARED != 0 {
                    let writable = if bits & W != 0 { WRITABLE } else { 0 };
                    e & !(P | WRITABLE | NX) | bits & !W | writable | nx
                } else {
                    e & !(P | W | NX) | bits | nx
                }
            });
        }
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
        let mut t = self.root;
        for level in (1..=3).rev() {
            let e = entry(t, index(virt, level));
            if e & P == 0 || e & PS != 0 {
                return None;
            }
            t = e & ADDR;
        }
        Some(&entries(t)[index(virt, 0)])
    }

    /// Table pages this half owns, the root included (DOS-038).
    pub fn table_pages(&self) -> u64 {
        self.tables
    }

    /// Exactly how many new tables mapping `pages` pages from `virt` would
    /// create (DOS-038): one per 2 MiB, 1 GiB and 512 GiB region of the
    /// range whose table does not exist yet.
    pub fn tables_needed(&self, virt: u64, pages: u64) -> u64 {
        let end = virt.saturating_add(pages.saturating_mul(PAGE_SIZE));
        let mut needed = 0;
        // (region size, tables that must exist on the path for this level's
        // table to exist).
        for (size, have) in [(PAGE_SIZE << 27, 1), (PAGE_SIZE << 18, 2), (PAGE_SIZE << 9, 3)] {
            let mut r = virt & !(size - 1);
            while r < end {
                if path_tables(self.root, r) < have {
                    needed += 1;
                }
                r += size;
            }
        }
        needed
    }

    /// Remove a mapping and return what was there. No TLB flush here: the
    /// caller does a shootdown before the page is used for anything else.
    pub fn unmap(&mut self, virt: u64) -> Option<Removed> {
        let old = self.leaf(virt)?.swap(0, Ordering::AcqRel);
        if self.can_stow(old) {
            frame::cannot_be_stowed(1);
        }
        if old & UNTOUCHED != 0 {
            if let Some(number) = stowed_number(old) {
                stow::forget(number);
            }
            return Some(Removed::Untouched);
        }
        holds_page(old).then_some(if old & BORROWED != 0 { Removed::Borrowed(old & ADDR) } else { Removed::Owned(old & ADDR) })
    }

    /// Slå upp en adress i användarhalvan: (fysisk adress, post).
    pub fn translate(&self, virt: u64) -> Option<(u64, u64)> {
        if virt >= USER_END {
            return None;
        }
        translate_in(self.root, virt)
    }
}

impl Drop for UserTables {
    /// Lämna tillbaka varje mappad sida, varje tabell i användarhalvan och
    /// roten. Kärnhalvans poster är lånade och rörs inte.
    fn drop(&mut self) {
        fn free_table(t: u64, level: u32, stows: bool) {
            for e in entries(t).iter() {
                let v = e.swap(0, Ordering::AcqRel);
                if level > 0 {
                    if v & P != 0 {
                        free_table(v & ADDR, level - 1, stows);
                    }
                    continue;
                }
                if stows && in_use(v) && v & (BORROWED | SHARED) == 0 {
                    frame::cannot_be_stowed(1);
                }
                if let Some(number) = stowed_number(v) {
                    stow::forget(number);
                }
                if holds_page(v) && v & BORROWED == 0 {
                    // SAFETY: lövet lämnades till tabellerna med into_raw i `map`.
                    unsafe { frame::free_raw(v & ADDR, 0) };
                }
                // A borrowed page is its memory object's: the address space
                // drops its reference to the object after these tables.
            }
            // SAFETY: tabellen skapades av `next` med into_raw.
            unsafe { frame::free_raw(t, 0) };
            TABLES.fetch_sub(1, Ordering::Relaxed);
        }
        let u = entries(self.root);
        for e in u.iter().take(256) {
            let v = e.swap(0, Ordering::AcqRel);
            if v & P != 0 {
                free_table(v & ADDR, 2, self.account() == Account::Apps);
            }
        }
        // SAFETY: roten skapades i `new` med into_raw; kärnhalvans poster
        // pekar på kärnans tabeller, som inte frigörs här.
        // The program's root goes with it: its entries were the same.
        unsafe { frame::free_raw(self.root, root_order()) };
        TABLES.fetch_sub(root_pages(), Ordering::Relaxed);
    }
}
