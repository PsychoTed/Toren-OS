//! Minne för kod som skapas medan systemet kör (JIT): emulatorer, Wine,
//! JavaScript- och WebAssembly-motorer, skriptspråk med kompilator.
//!
//! Policy: W^X gäller utan undantag. Ingen sida är någonsin både skrivbar och
//! körbar på samma adress. I stället *dubbelmappas* samma fysiska minne:
//!
//! - en skrivbar vy (aldrig körbar) där JIT-kompilatorn skriver koden
//! - en körbar vy (aldrig skrivbar) som koden körs från
//!
//! Samma teknik används av bl.a. Firefox, V8 och .NET på system med strikt W^X.
//! (macOS gör det med MAP_JIT + per-tråd-växling, OpenBSD kräver det.)
//! Senare blir "skapa JIT-minne" en capability som ett program måste ha fått,
//! precis som MAP_JIT kräver ett tillstånd på macOS. Vanliga program får den inte.
//!
//! På ARM måste instruktionscachen dessutom synkas efter skrivning
//! (`arch::sync_icache`), på x86 sköter hårdvaran det.

use super::{MapFlags, PAGE_SIZE, SLOT_JIT_RW, SLOT_JIT_RX, frame, slot_base};
use crate::arch;
use crate::sync::Mutex;

/// Ett JIT-block: en skrivbar och en körbar vy av samma fysiska sidor.
///
/// **Ägarskap (DOS-016).** Fälten är privata och bara `alloc` skapar ett
/// block, så säker kod kan inte förfalska ett block med en godtycklig adress
/// eller längd och sedan få `write` eller `free` att röra minne som blocket
/// aldrig ägt. Blocket går inte att kopiera eller klona, och det frigörs när
/// det släpps (`Drop`): dubbel frigöring går inte att skriva. Råpekarna gör
/// det dessutom varken `Send` eller `Sync`, så bara tråden som äger blocket
/// kan skriva i det.
///
/// **Frigöring och körning.** Den körbara vyn tas bort först, och varje sida
/// glöms av alla kärnors TLB:er (`paging::unmap` gör TLB-shootdown och väntar
/// på bekräftelse) innan sidan lämnas tillbaka. Ingen kärna kan alltså hämta
/// instruktioner ur en sida som delats ut på nytt. Kod som fortfarande kör i
/// blocket när det frigörs får ett sidfel i stället: att anropa koden är
/// `unsafe`, och den som gör det lovar att blocket lever under anropet.
pub struct JitBlock {
    rw: u64,
    rx: u64,
    len: usize,
    _not_send: core::marker::PhantomData<*mut u8>,
}

static NEXT: Mutex<u64> = Mutex::new(0);

/// JIT-blocken ligger inom de första 256 GiB av JIT-platserna (av 512).
/// Resten används inte.
pub const REGION_END: u64 = 256 << 30;
/// Största blocket (sidor): 64 MiB.
pub const MAX_PAGES: u64 = 16384;

/// Skapa ett JIT-block om `pages` sidor. `None` om storleken är 0 eller för
/// stor, om området är fullt, eller om minnet tar slut. Vid fel är allt som
/// hunnit mappas borttaget, och adressutrymmet lämnas tillbaka om inget annat
/// block tagits efter (DOS-013).
/// Adressutrymmet för ett block om `pages` sidor, med skyddssidan efter.
/// `None` för 0 sidor eller fler än `MAX_PAGES`.
pub fn span(pages: u64) -> Option<u64> {
    if pages == 0 || pages > MAX_PAGES {
        return None;
    }
    pages.checked_add(1)?.checked_mul(PAGE_SIZE)
}

/// Slutet på ett block som börjar vid `offset`, om hela blocket ryms i
/// området. Kontrollerad aritmetik: ingen överströmning.
pub fn reserve(offset: u64, span: u64) -> Option<u64> {
    offset.checked_add(span).filter(|&end| end <= REGION_END)
}

pub fn alloc(pages: u64) -> Option<JitBlock> {
    let span = span(pages)?;
    let offset = {
        let mut n = NEXT.lock();
        if *n == 0 {
            *n = PAGE_SIZE + super::random_pages(1 << 24) * PAGE_SIZE;
        }
        let o = *n;
        *n = reserve(o, span)?;
        o
    };
    let give_back = || {
        let mut n = NEXT.lock();
        if *n == offset + span {
            *n = offset;
        }
    };
    let rw = slot_base(SLOT_JIT_RW) + offset;
    let rx = slot_base(SLOT_JIT_RX) + offset;
    // Blocket byggs upp sida för sida. `len` räknar bara sidor som har båda
    // vyerna; misslyckas något släpps blocket, och `Drop` tar bort det som
    // hunnit mappas (även en halvfärdig sida med bara den skrivbara vyn).
    let mut block = JitBlock { rw, rx, len: 0, _not_send: core::marker::PhantomData };
    for i in 0..pages {
        let Some(page) = frame::alloc() else {
            drop(block);
            give_back();
            return None;
        };
        if arch::paging::map(rw + i * PAGE_SIZE, page.phys(), PAGE_SIZE, MapFlags::RW).is_err() {
            frame::free_block(page);
            drop(block);
            give_back();
            return None;
        }
        // Vyerna äger sidan nu (tillbaka i `release`).
        let phys = page.into_raw();
        let rx_ok = arch::paging::map(rx + i * PAGE_SIZE, phys, PAGE_SIZE, MapFlags::RX).is_ok();
        // Sidan räknas med även om bara den skrivbara vyn finns: `release`
        // tar bort båda vyerna om de finns och lämnar tillbaka sidan.
        block.len = ((i + 1) * PAGE_SIZE) as usize;
        if !rx_ok {
            drop(block);
            give_back();
            return None;
        }
    }
    Some(block)
}

/// Ta bort båda vyerna och lämna tillbaka minnet (som nollställs vid nästa
/// allokering). Samma sak som att släppa blocket; finns för tydlighetens skull.
pub fn free(block: JitBlock) {
    drop(block)
}

impl Drop for JitBlock {
    /// Efter det finns inget alias kvar för granskningen att se.
    fn drop(&mut self) {
        let pages = self.len as u64 / PAGE_SIZE;
        for i in 0..pages {
            // Körbara vyn först: ingen kärna ska kunna köra koden medan sidan
            // fortfarande är skrivbar via den andra vyn och på väg tillbaka.
            // `unmap` väntar tills alla kärnor glömt sidan (TLB-shootdown).
            let rx = arch::paging::unmap(self.rx + i * PAGE_SIZE);
            let rw = arch::paging::unmap(self.rw + i * PAGE_SIZE);
            if let Some(p) = rw.or(rx) {
                // SAFETY: sidan lämnades ut med into_raw i `alloc` till just det
                // här blocket (fälten är privata, DOS-016), och båda vyerna är
                // borta ur alla kärnors TLB:er.
                unsafe { frame::free_raw(p, 0) };
            }
        }
        self.len = 0;
    }
}

impl JitBlock {
    /// Kopiera in maskinkod via den skrivbara vyn och gör den körbar.
    /// `Err(())` om koden inte ryms helt i blocket från `offset` (kontrollerad
    /// addition: ingen överströmning, ingen panik).
    ///
    /// **Kontrakt för samtidighet (DOS-026).** `&mut self`: medan en skrivning
    /// pågår finns ingen annan referens till blocket, så två skrivningar kan
    /// aldrig överlappa, oavsett om blocket är `Sync` eller inte. Det vilar
    /// alltså på lånereglerna, inte bara på att råpekaren gör blocket `!Sync`.
    /// Att köra kod i blocket samtidigt som det skrivs går bara via `rx_ptr`
    /// och ett `unsafe`-anrop: den som anropar lovar att ingen kärna kör i
    /// intervallet som skrivs om (som för all självmodifierande kod).
    pub fn write(&mut self, offset: usize, code: &[u8]) -> Result<(), ()> {
        let end = offset.checked_add(code.len()).ok_or(())?;
        if end > self.len {
            return Err(());
        }
        // SAFETY: [offset, end) ligger inom blockets skrivbara vy (ovan), som
        // bara det här blocket äger (privata fält, skapas bara av `alloc`).
        unsafe { core::ptr::copy_nonoverlapping(code.as_ptr(), (self.rw as *mut u8).add(offset), code.len()) };
        arch::sync_icache(self.rx + offset as u64, code.len());
        Ok(())
    }

    /// Den skrivbara vyns adress (bara för granskning och test: skriv med `write`).
    pub fn rw_addr(&self) -> u64 {
        self.rw
    }

    /// Den körbara vyns början. Att anropa kod där är `unsafe`: den som gör
    /// det lovar att blocket inte släpps under anropet.
    pub fn rx_ptr(&self) -> *const u8 {
        self.rx as *const u8
    }

    /// Blockets storlek i byte.
    pub fn len(&self) -> usize {
        self.len
    }
}
