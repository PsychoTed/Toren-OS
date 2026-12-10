//! Spinnlås och avbrottsskydd.
//!
//! **Avbrottsskydd med nästling (`IrqGuard`).** Varje CPU har en räknare för
//! hur många avbrottsskydd som är aktiva. Det första sparar om avbrotten var
//! påslagna och stänger av dem, ytterligare skydd ökar bara räknaren, och
//! avbrotten slås på igen först när räknaren når noll. Ordningen skydden
//! släpps i spelar alltså ingen roll: så länge något lås hålls är avbrotten
//! avstängda (DOS-006).
//!
//! **Spinnlås (`Mutex`).** Tar ett avbrottsskydd och snurrar sedan på en
//! atomisk flagga. Avbrotten är avstängda från att låset tas tills det
//! släpps. Det gör två saker:
//! - En tråd som håller ett lås kan inte avbrytas av schemaläggaren. Annars
//!   kunde en annan tråd snurra på låset med avbrott avstängda för evigt
//!   (dödläge), eftersom ägaren aldrig fick köra igen.
//! - En avbrottshanterare kan aldrig komma in mitt i kod som håller ett lås
//!   som hanteraren också behöver.
//!
//! Avbrottsläget hör till CPU:n, inte till låset. Därför är `Guard` och
//! `IrqGuard` inte `Send`: de kan inte flyttas till en annan tråd (som kunde
//! släppa dem på en annan CPU) (DOS-005). Det kontrolleras vid kompilering
//! längst ner i filen.
//!
//! **Schemaläggning med lås hållet är en bugg** (DOS-009): `sched::yield_now`
//! och `sleep_ms` stoppar kärnan med panik om räknaren inte är noll
//! (`assert_may_schedule`). Ett trådbyte från timeravbrottet sker bara när
//! avbrotten var påslagna, alltså när inget lås hölls.
//!
//! Vid ett trådbyte sparar den gamla tråden CPU:ns räknare på sin egen stack
//! och läser tillbaka den när den körs igen (`save_for_switch`/`restore_after_switch`, `unsafe` och bara för
//! schemaläggaren, DOS-019), så varje tråd
//! har sitt eget läge.
//!
//! Priset: avbrott väntar medan ett lås hålls, så lås ska hållas kort.

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Högst så många CPU:er har egna räknare.
pub const MAX_CPUS: usize = 16;

/// En egen cache-rad per kärna: annars skriver alla kärnor i samma rad vid
/// varje lås (falsk delning), vilket i QEMU gjorde stresstestet 25 gånger
/// långsammare.
#[repr(align(64))]
struct IrqState {
    /// Antal aktiva avbrottsskydd på CPU:n.
    depth: AtomicU32,
    /// Var avbrotten påslagna när det första skyddet togs?
    was_on: AtomicBool,
}

static IRQ: [IrqState; MAX_CPUS] = [const { IrqState { depth: AtomicU32::new(0), was_on: AtomicBool::new(false) } }; MAX_CPUS];

/// Kontrollera ett kärnindex för per-CPU-tillstånd (DOS-012). Indexet ska
/// vara unikt per kärna och mindre än `MAX_CPUS`. Ingen modulo: två kärnor
/// får aldrig dela tillstånd. Arkitekturlagrets SMP-start får därför aldrig
/// starta fler än `MAX_CPUS` kärnor.
pub fn check_cpu_index(i: usize) -> Result<usize, crate::panic::Bug> {
    if i < MAX_CPUS { Ok(i) } else { Err(crate::panic::Bug::CpuIndexOutOfRange) }
}

fn this_cpu() -> &'static IrqState {
    // Anropas bara med avbrott avstängda, så tråden kan inte flyttas mellan
    // kontrollen och användningen.
    match check_cpu_index(crate::arch::cpu_index()) {
        Ok(i) => &IRQ[i],
        Err(bug) => crate::panic::bug(bug),
    }
}

/// Ett aktivt avbrottsskydd. Avbrotten är avstängda så länge minst ett finns
/// på CPU:n. Inte `Send`.
pub struct IrqGuard {
    _not_send: PhantomData<*mut ()>,
}

impl IrqGuard {
    pub fn new() -> Self {
        let was_on = crate::arch::interrupts_disable();
        let c = this_cpu();
        if c.depth.load(Ordering::Relaxed) == 0 {
            c.was_on.store(was_on, Ordering::Relaxed);
        }
        // Bara den egna kärnan skriver sin post (med avbrott avstängda), så
        // läs + skriv räcker. Ingen låst RMW-instruktion behövs.
        c.depth.store(c.depth.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        IrqGuard { _not_send: PhantomData }
    }
}

impl Default for IrqGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for IrqGuard {
    fn drop(&mut self) {
        let c = this_cpu();
        let depth = c.depth.load(Ordering::Relaxed);
        debug_assert!(depth > 0);
        c.depth.store(depth - 1, Ordering::Relaxed);
        if depth == 1 && c.was_on.load(Ordering::Relaxed) {
            crate::arch::interrupts_restore(true);
        }
    }
}

/// Kör `f` med avbrott avstängda.
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let _g = IrqGuard::new();
    f()
}

/// Antal aktiva avbrottsskydd (lås och `without_interrupts`) på CPU:n.
pub fn irq_depth() -> u32 {
    let _g = IrqGuard::new();
    this_cpu().depth.load(Ordering::Relaxed) - 1
}

/// Stoppa med panik om den nuvarande tråden håller ett lås eller ett annat
/// avbrottsskydd. Anropas av schemaläggaren före frivilliga trådbyten.
#[track_caller]
pub fn assert_may_schedule() {
    if irq_depth() != 0 {
        crate::panic::bug(crate::panic::Bug::ScheduleWithLock);
    }
}

/// CPU:ns avbrottsläge, sparat av en tråd som byts ut.
///
/// **Bara för kontextbytet (DOS-019).** Värdet går inte att skapa, kopiera
/// eller klona utanför den här modulen, och det finns ingen konstant för "inga
/// skydd". Att läsa och skriva CPU:ns räknare går bara via `unsafe`
/// funktioner med uttryckliga villkor, så säker kod kan inte nollställa
/// räknaren medan ett lås hålls (vilket skulle bryta DOS-005, -006 och -009).
#[must_use = "the state must be restored after the thread switch"]
pub struct IrqSaved {
    depth: u32,
    was_on: bool,
}

/// Kontextbytet: läs CPU:ns läge innan den nuvarande tråden byts ut.
///
/// # Safety
/// Får bara anropas av schemaläggaren, med avbrott avstängda, omedelbart
/// före `arch::context::switch`, och värdet måste lämnas till
/// `restore_after_switch` på samma tråd när den körs igen. Ingen annan kod får
/// ändra räknaren mellan anropet och bytet.
pub unsafe fn save_for_switch() -> IrqSaved {
    assert_irqs_off();
    let c = this_cpu();
    IrqSaved { depth: c.depth.load(Ordering::Relaxed), was_on: c.was_on.load(Ordering::Relaxed) }
}

/// Kontextbytet: återställ läget som den här tråden sparade när den byttes ut.
///
/// # Safety
/// Får bara anropas av schemaläggaren, med avbrott avstängda, direkt efter
/// att `arch::context::switch` kommit tillbaka till tråden, med värdet som
/// samma tråd fick av `save_for_switch`. CPU:ns räknare hör då till den
/// tråd som körde innan, och den tråden har redan sparat sitt läge.
pub unsafe fn restore_after_switch(s: IrqSaved) {
    assert_irqs_off();
    let c = this_cpu();
    c.depth.store(s.depth, Ordering::Relaxed);
    c.was_on.store(s.was_on, Ordering::Relaxed);
}

/// Kontextbytet: en ny tråds första instruktioner. Den har inga skydd, och
/// slår själv på avbrotten.
///
/// # Safety
/// Får bara anropas som det första en ny tråd gör (`sched::thread_entry`),
/// med avbrott avstängda. Tråden som körde innan har sparat sitt läge med
/// `save_for_switch`, så räknaren som skrivs över hör inte till någon.
pub unsafe fn reset_for_new_thread() {
    assert_irqs_off();
    let c = this_cpu();
    c.depth.store(0, Ordering::Relaxed);
    c.was_on.store(false, Ordering::Relaxed);
}

/// Kontextbytets funktioner körs alltid med avbrott avstängda; annat är en
/// bugg i anroparen.
fn assert_irqs_off() {
    if crate::arch::interrupts_enabled() {
        crate::panic::bug(crate::panic::Bug::SwitchStateMisuse);
    }
}

pub struct Mutex<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for Mutex<T> {}

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self { locked: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn lock(&self) -> Guard<'_, T> {
        let irq = IrqGuard::new();
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            // Med avbrott avstängda: svara på andra kärnors förfrågningar
            // medan vi väntar, annars kan de vänta på oss (TLB-shootdown).
            crate::arch::smp_poll();
            core::hint::spin_loop();
        }
        Guard { mutex: self, _irq: irq }
    }

    /// Ta låset om det är ledigt, annars `None`. För kod som inte får vänta,
    /// t.ex. avbrott och undantag (som kan ha avbrutit den som håller låset).
    pub fn try_lock(&self) -> Option<Guard<'_, T>> {
        let irq = IrqGuard::new();
        if self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return None;
        }
        Some(Guard { mutex: self, _irq: irq })
    }

    /// Bara för felhanteraren: släpp låset om vi kraschade medan det hölls.
    pub unsafe fn force_unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }
}

/// Låset hålls så länge det här objektet finns. Släpper först låset och
/// sedan sitt avbrottsskydd. Inte `Send` (se modulens text).
pub struct Guard<'a, T> {
    mutex: &'a Mutex<T>,
    _irq: IrqGuard,
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        self.mutex.locked.store(false, Ordering::Release);
        // `_irq` släpps efter den här funktionen.
    }
}

// Kontroll vid kompilering: `Guard` och `IrqGuard` får inte vara `Send`.
// Om de vore det skulle båda impl-blocken nedan passa och anropet bli
// tvetydigt (samma knep som `static_assertions::assert_not_impl_any`).
#[allow(dead_code)]
trait AmbiguousIfSend<A> {
    fn check() {}
}
impl<T: ?Sized> AmbiguousIfSend<()> for T {}
#[allow(dead_code)]
struct IsSend;
impl<T: ?Sized + Send> AmbiguousIfSend<IsSend> for T {}
const _: fn() = || {
    let _ = <Guard<'static, u8> as AmbiguousIfSend<_>>::check;
    let _ = <IrqGuard as AmbiguousIfSend<_>>::check;
};
