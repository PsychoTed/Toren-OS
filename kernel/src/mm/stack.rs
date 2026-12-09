//! Kärnstackar med skyddssidor.
//!
//! Varje stack får en omappad sida under sig. Växer stacken för långt
//! (oändlig rekursion, för stor lokal array) blir det ett sidfel på
//! skyddssidan i stället för att tyst skriva över annat minne.

use super::{MapFlags, PAGE_SIZE, SLOT_STACKS, frame, slot_base};
use crate::arch;
use crate::sync::Mutex;

/// Högst så många stackar samtidigt (deras skyddssidor listas för felhanteraren).
const MAX_STACKS: usize = 64;

struct Stacks {
    next: u64,
    guards: [u64; MAX_STACKS],
    count: usize,
}

static STACKS: Mutex<Stacks> = Mutex::new(Stacks { next: 0, guards: [0; MAX_STACKS], count: 0 });

/// Skapa en ny stack med `pages` sidor. Returnerar adressen till toppen.
pub fn alloc(pages: u64) -> u64 {
    let mut s = STACKS.lock();
    if s.next == 0 {
        // Slumpad start inom platsen (upp till 64 GiB in).
        s.next = slot_base(SLOT_STACKS) + super::random_pages(1 << 24) * PAGE_SIZE;
    }
    let guard = s.next;
    let bottom = guard + PAGE_SIZE;
    for i in 0..pages {
        let phys = frame::alloc().expect("slut på minne för stack");
        arch::paging::map(bottom + i * PAGE_SIZE, phys, PAGE_SIZE, MapFlags::RW).expect("kunde inte mappa stack");
    }
    let top = bottom + pages * PAGE_SIZE;
    // Lämna en sida mellan stackarna också (nästa stacks skyddssida).
    // Virtuella adresser återanvänds aldrig: platsen rymmer 512 GiB.
    s.next = top;
    assert!(s.count < MAX_STACKS, "för många stackar");
    let c = s.count;
    s.guards[c] = guard;
    s.count += 1;
    top
}

/// Frigör en stack från `alloc` (sidorna avmappas och lämnas tillbaka).
/// Får inte vara stacken som körs.
pub fn free(top: u64, pages: u64) {
    let bottom = top - pages * PAGE_SIZE;
    for i in 0..pages {
        if let Some(phys) = arch::paging::unmap(bottom + i * PAGE_SIZE) {
            frame::free(phys);
        }
    }
    let mut s = STACKS.lock();
    let guard = bottom - PAGE_SIZE;
    let n = s.count;
    if let Some(i) = s.guards[..n].iter().position(|&g| g == guard) {
        s.guards[i] = s.guards[n - 1];
        s.count -= 1;
    }
}

/// Antal stackar som finns just nu.
pub fn count() -> usize {
    STACKS.lock().count
}

/// Är adressen inne i någon stacks skyddssida?
pub fn is_guard(addr: u64) -> bool {
    // Felhanteraren kan köras medan låset hålls: läs utan lås.
    let s = STACKS.peek();
    s.guards[..s.count].iter().any(|&g| addr >= g && addr < g + PAGE_SIZE)
}

/// Första stackens skyddssida (för självtestet). Kärnans huvudstack frigörs
/// aldrig, så den ligger alltid först.
pub fn first_guard() -> Option<u64> {
    let s = STACKS.lock();
    (s.count > 0).then(|| s.guards[0])
}
