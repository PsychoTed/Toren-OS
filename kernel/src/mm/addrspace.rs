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
//!   (till alla kärnor tills vidare, riktad efter `active` senare), och först
//!   därefter lämnas sidan tillbaka.
//!
//! Låsordning: `tables` → `mm::frame`. Aldrig schemaläggarens lås samtidigt.
//!
//! Användarminne nås från kärnan bara via HHDM i 0.4 PR 1 (självtester).
//! Kopiering till och från användarläge med SMAP (`stac`/`clac`) och
//! kontrollerade pekare kommer med systemanropen.

use super::frame::{self, PhysicalBlock};
use super::{MapError, MapFlags, PAGE_SIZE};
use crate::arch::paging::{USER_END, UserTables};
use crate::sync::Mutex;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};

/// Lägsta adress som får mappas i användarhalvan (64 KiB, som Linux
/// `mmap_min_addr`): en nollpekare plus en liten förskjutning hamnar aldrig
/// på en mappad sida.
pub const USER_MIN: u64 = 0x1_0000;

pub struct AddressSpace {
    tables: Mutex<UserTables>,
    /// Rotens fysiska adress (ändras aldrig), för CR3 utan lås.
    root: u64,
    /// Kärnor som har rymden laddad (bit = kärnindex).
    active: AtomicU64,
    /// Sidor som rymden äger (bara för statistik och tester).
    pages: AtomicU64,
}

impl AddressSpace {
    pub fn new() -> Result<Arc<AddressSpace>, MapError> {
        let tables = UserTables::new()?;
        let root = tables.root();
        Ok(Arc::new(AddressSpace { tables: Mutex::new(tables), root, active: AtomicU64::new(0), pages: AtomicU64::new(0) }))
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

    /// Ta bort mappningen på `virt` och lämna tillbaka sidan, efter att alla
    /// kärnor glömt den. `false` om inget var mappat.
    pub fn unmap(&self, virt: u64) -> bool {
        let Some(phys) = self.tables.lock().unmap(virt) else { return false };
        crate::arch::smp::tlb_shootdown(virt & !(PAGE_SIZE - 1), 1);
        self.pages.fetch_sub(1, Ordering::Relaxed);
        // SAFETY: sidan lämnades till tabellerna i `map` (into_raw), posten är
        // borta och ingen kärna har den kvar i sin TLB (shootdown ovan).
        unsafe { frame::free_raw(phys, 0) };
        true
    }

    /// Slå upp `virt` under låset: (fysisk adress, egenskaper).
    pub fn translate(&self, virt: u64) -> Option<(u64, MapFlags)> {
        let t = self.tables.lock();
        let (phys, e) = t.translate(virt)?;
        Some((phys, crate::arch::paging::decode(e)))
    }

    /// Sidtabellsroten (för CR3).
    pub fn root(&self) -> u64 {
        self.root
    }

    /// Kärnor som har rymden laddad just nu (bitmask).
    pub fn active_cpus(&self) -> u64 {
        self.active.load(Ordering::Acquire)
    }

    /// Antal sidor som är mappade.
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
        // `UserTables::drop` lämnar tillbaka sidor, tabeller och rot.
    }
}
