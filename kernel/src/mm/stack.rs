//! Kärnstackar med skyddssidor.
//!
//! Varje stack får en omappad sida under sig. Växer stacken för långt
//! (oändlig rekursion, för stor lokal array) blir det ett sidfel på
//! skyddssidan i stället för att tyst skriva över annat minne.

use super::{MapFlags, PAGE_SIZE, SLOT_STACKS, frame, slot_base};
use crate::arch;
use crate::sync::Mutex;

const MAX_STACKS: usize = 16;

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
    s.next = top;
    if s.count < MAX_STACKS {
        let c = s.count;
        s.guards[c] = guard;
        s.count += 1;
    }
    top
}

/// Är adressen inne i någon stacks skyddssida?
pub fn is_guard(addr: u64) -> bool {
    // Felhanteraren kan köras medan låset hålls: läs utan lås.
    let s = STACKS.peek();
    s.guards[..s.count].iter().any(|&g| addr >= g && addr < g + PAGE_SIZE)
}

/// Första stackens skyddssida (för självtestet).
pub fn first_guard() -> Option<u64> {
    let s = STACKS.lock();
    (s.count > 0).then(|| s.guards[0])
}
