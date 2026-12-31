//! Kärnstackar med skyddssidor.
//!
//! Varje stack ligger i en egen **plats** (slot) i ett fast, begränsat
//! område av adressrymden. Stacken ligger överst i platsen och resten av
//! platsen under den är omappad: växer stacken för långt (oändlig rekursion,
//! för stor lokal array) blir det ett sidfel i skyddsområdet i stället för att
//! tyst skriva över annat minne.
//!
//! - **Gräns:** högst `MAX_STACKS` stackar samtidigt, och en stack får vara
//!   högst `MAX_STACK_PAGES` sidor. Hela området är `MAX_STACKS * SLOT_SIZE`
//!   (160 MiB), med slumpad start inom adressrymdens stackplats.
//! - **Återanvändning:** en frigjord plats markeras ledig i en bitkarta och
//!   delas ut igen (lägsta lediga först). Skyddsområdet mappas aldrig.
//! - **Fel utan panik:** `alloc` kontrollerar kapaciteten innan något ändras
//!   och returnerar `Err`. Går en sidallokering eller mappning fel halvvägs
//!   rullas allt tillbaka (avmappas och lämnas tillbaka), så tillståndet är
//!   detsamma som före anropet.
//! - **Ägarskap:** `alloc` ger ett `KernelStack`, som inte går att kopiera
//!   eller klona. `free` tar det som värde, så en stack kan inte frigöras två
//!   gånger och ingen kan frigöra en godtycklig adress. Stackar som ska finnas
//!   så länge kärnan kör (kärnans huvudstack, IST-stacken) görs permanenta med
//!   `KernelStack::leak`.
//!
//! Rust vet däremot inte vilken stack processorn står på. Den som anropar
//! `free` måste veta att ingen CPU kör på stacken längre (schemaläggaren:
//! bara döda trådar som inte är den nuvarande, se `sched::reap`).
//!
//! Låsordning: `STACKS` tas först, sedan sidtabellerna och sidallokatorn
//! (inuti `alloc`/`free`). Ingen tar `STACKS` medan den håller de andra.

use super::{MapFlags, PAGE_SIZE, SLOT_STACKS, frame, slot_base};
use crate::arch;
use crate::sync::Mutex;
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

/// Högst så många stackar samtidigt.
/// One for every thread that any computer has, and those that a core has for exceptions and entries (4 per core on x86-64), so that the
/// threads kept for the kernel can always have theirs.
pub const MAX_STACKS: usize = (crate::sched::MOST + 8 * crate::sync::MAX_CPUS).next_multiple_of(64);
/// Största stacken (sidor à 4 KiB). Kärnans huvudstack är 32 sidor.
pub const MAX_STACK_PAGES: u64 = 32;
/// Varje plats är dubbelt så stor som största stacken, så skyddsområdet under
/// en stack är minst `MAX_STACK_PAGES` sidor.
const SLOT_PAGES: u64 = 2 * MAX_STACK_PAGES;
const SLOT_SIZE: u64 = SLOT_PAGES * PAGE_SIZE;
const WORDS: usize = MAX_STACKS / 64;

/// Varför en stack inte kunde skapas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StackError {
    /// Alla `MAX_STACKS` platser används.
    Full,
    /// 0 sidor eller fler än `MAX_STACK_PAGES`.
    BadSize,
    /// Slut på fysiska sidor (eller kunde inte mappa).
    OutOfMemory,
}

/// En kärnstack. Ägs av exakt en ägare och går inte att kopiera. Lämnas
/// tillbaka med `free` (som tar ägarskapet) eller görs permanent med `leak`.
#[must_use = "a stack dropped without free leaks its slot"]
pub struct KernelStack {
    slot: u16,
    pages: u16,
}

impl KernelStack {
    /// Adressen till stackens topp (där stackpekaren börjar).
    pub fn top(&self) -> u64 {
        slot_addr(self.slot as usize) + SLOT_SIZE
    }

    pub fn pages(&self) -> u64 {
        self.pages as u64
    }

    /// Lägsta mappade adressen. Sidan under är skyddsområde.
    pub fn bottom(&self) -> u64 {
        self.top() - self.pages() * PAGE_SIZE
    }

    /// Behåll stacken så länge kärnan kör. Platsen räknas fortfarande som
    /// använd och skyddsområdet känns igen av felhanteraren.
    pub fn leak(self) -> u64 {
        // Ingen Drop att hoppa över: värdet förbrukas, platsen förblir använd.
        let top = self.top();
        let KernelStack { .. } = self;
        top
    }
}

struct Stacks {
    /// Områdets början (slumpad vid första anropet), 0 = inte bestämt än.
    base: u64,
    /// Bit satt = platsen används.
    used: [u64; WORDS],
    count: usize,
}

static STACKS: Mutex<Stacks> = Mutex::new(Stacks { base: 0, used: [0; WORDS], count: 0 });

/// Antal sidor i varje plats som används, 0 = ledig. Skrivs med `STACKS`
/// taget men är atomiska, så felhanteraren kan läsa dem utan lås (låset kan
/// hållas av koden som kraschade).
static PAGES: [AtomicU8; MAX_STACKS] = [const { AtomicU8::new(0) }; MAX_STACKS];

/// Områdets början, läst utan lås (sätts en gång).
static BASE: AtomicU64 = AtomicU64::new(0);

fn slot_addr(slot: usize) -> u64 {
    BASE.load(Ordering::Relaxed) + slot as u64 * SLOT_SIZE
}

/// Felinjektion för självtestet: om satt till n > 0 misslyckas den n:te
/// sidallokeringen i nästa `alloc` (och injektionen nollställs).
static FAIL_AT: AtomicU64 = AtomicU64::new(0);

/// Bara för självtest: låt den `n`:te sidan i nästa `alloc` misslyckas.
#[cfg(feature = "selftest")]
pub fn inject_failure_at(n: u64) {
    FAIL_AT.store(n, Ordering::SeqCst);
}

/// Skapa en ny stack med `pages` sidor.
pub fn alloc(pages: u64) -> Result<KernelStack, StackError> {
    let fail_at = FAIL_AT.swap(0, Ordering::SeqCst);
    if pages == 0 || pages > MAX_STACK_PAGES {
        return Err(StackError::BadSize);
    }
    let mut s = STACKS.lock();
    // Kapaciteten kontrolleras innan något ändras.
    let slot = (0..WORDS)
        .find(|&w| s.used[w] != u64::MAX)
        .map(|w| w * 64 + (!s.used[w]).trailing_zeros() as usize)
        .ok_or(StackError::Full)?;
    if s.base == 0 {
        // Slumpad start inom platsen, justerad till en plats (upp till 64 GiB in).
        let max_slots = (64 << 30) / SLOT_SIZE;
        s.base = slot_base(SLOT_STACKS) + super::random_pages(max_slots) * SLOT_SIZE;
        BASE.store(s.base, Ordering::Relaxed);
    }
    let top = s.base + (slot as u64 + 1) * SLOT_SIZE;
    let bottom = top - pages * PAGE_SIZE;
    for i in 0..pages {
        let va = bottom + i * PAGE_SIZE;
        let page = if fail_at == i + 1 { None } else { frame::alloc() };
        let mapped = match page {
            Some(p) => match arch::paging::map(va, p.phys(), PAGE_SIZE, MapFlags::RW) {
                Ok(()) => {
                    // Mappningen äger sidan tills `unmap_range`.
                    let _ = p.into_raw();
                    true
                }
                Err(_) => {
                    frame::free_block(p);
                    false
                }
            },
            None => false,
        };
        if !mapped {
            // Rulla tillbaka sidorna som redan mappats. Platsen är inte markerad.
            unmap_range(bottom, i);
            return Err(StackError::OutOfMemory);
        }
    }
    s.used[slot / 64] |= 1 << (slot % 64);
    PAGES[slot].store(pages as u8, Ordering::Release);
    s.count += 1;
    Ok(KernelStack { slot: slot as u16, pages: pages as u16 })
}

fn unmap_range(bottom: u64, pages: u64) {
    // En shootdown för hela stacken, inte en per sida (DOS-035).
    arch::paging::unmap_range(bottom, pages, |phys| {
        // SAFETY: sidan lämnades till mappningen med into_raw i `alloc`,
        // mappningen är borta och alla kärnor har glömt den.
        unsafe { frame::free_raw(phys, 0) };
    });
}

/// Lämna tillbaka en stack: sidorna avmappas och lämnas tillbaka, och platsen
/// kan delas ut igen. Ingen CPU får köra på stacken (se modulens text).
pub fn free(stack: KernelStack) {
    let slot = stack.slot as usize;
    let mut s = STACKS.lock();
    debug_assert!(s.used[slot / 64] & (1 << (slot % 64)) != 0);
    unmap_range(stack.bottom(), stack.pages());
    // Avmappat först, sedan ledig: platsen kan inte delas ut medan den har sidor.
    s.used[slot / 64] &= !(1 << (slot % 64));
    PAGES[slot].store(0, Ordering::Release);
    s.count -= 1;
}

/// Antal stackar som finns just nu.
pub fn count() -> usize {
    STACKS.lock().count
}

/// Är adressen i skyddsområdet under en stack som används?
pub fn is_guard(addr: u64) -> bool {
    // Felhanteraren kan köras medan låset hålls: bara atomiska fält.
    let base = BASE.load(Ordering::Relaxed);
    if base == 0 || addr < base || addr >= base + MAX_STACKS as u64 * SLOT_SIZE {
        return false;
    }
    let slot = ((addr - base) / SLOT_SIZE) as usize;
    let pages = PAGES[slot].load(Ordering::Acquire) as u64;
    pages > 0 && addr < base + (slot as u64 + 1) * SLOT_SIZE - pages * PAGE_SIZE
}

/// Which stack's place the address is in: the same number for two addresses on one stack (self-tests).
#[cfg(feature = "selftest")]
pub fn slot_of(addr: u64) -> u64 {
    addr.wrapping_sub(BASE.load(Ordering::Relaxed)) / SLOT_SIZE
}

/// Sidan precis under en stack (för självtestet).
#[cfg(feature = "selftest")]
pub fn guard_of(stack: &KernelStack) -> u64 {
    stack.bottom() - PAGE_SIZE
}

/// Skyddssidan under den första platsen som används (för självtestet).
#[cfg(feature = "selftest")]
pub fn first_guard() -> Option<u64> {
    let _s = STACKS.lock();
    let slot = (0..MAX_STACKS).find(|&i| PAGES[i].load(Ordering::Relaxed) > 0)?;
    let pages = PAGES[slot].load(Ordering::Relaxed) as u64;
    Some(slot_addr(slot) + SLOT_SIZE - pages * PAGE_SIZE - PAGE_SIZE)
}
