//! Kärntrådar och en enkel schemaläggare.
//!
//! - **Round robin med tidsdelning:** varje tråd får köra en timerperiod
//!   (10 ms) i taget. Timeravbrottet byter tråd (preemption), så en tråd som
//!   räknar utan att lämna ifrån sig CPU:n kan inte stoppa de andra.
//! - En tråd kan också lämna CPU:n själv (`yield_now`) eller sova
//!   (`sleep_ms`), och då väcks den av timern.
//! - **Tomgångstråden** kör bara när ingen annan kan köra, och sover med
//!   `hlt` tills nästa avbrott.
//! - Tråden som startade kärnan (skalet) blir tråd 0, "main".
//! - Varje tråd har en egen stack med skyddssida (`mm::stack`). En tråd som
//!   avslutats städas bort senare av en annan tråd (`reap`, från tomgången
//!   eller `spawn`): en tråd kan inte frigöra stacken den själv står på.
//!
//! Låsning (en kärna): schemaläggarens data ändras bara med avbrott
//! avstängda (`sync::without_interrupts`), så timeravbrottet kan aldrig komma
//! mitt i en ändring. Med SMP (nästa steg) behövs ett riktigt lås också.
//!
//! **Regler** (se också `sync`):
//! - Kod som kör med avbrott avstängda får bara ta lås som också alltid tas
//!   med avbrott avstängda (`sync::Mutex` gör det). Därför frigörs stackar
//!   (sidtabeller, sidallokatorn) aldrig inne i schemaläggningen, utan i
//!   `reap` med avbrott påslagna.
//! - Frivilliga trådbyten (`yield_now`, `sleep_ms`, `exit`) med ett lås
//!   hållet stoppar kärnan (`sync::assert_may_schedule`, DOS-009).
//! - **Ingen allokering med avbrott avstängda** (DOS-011): trådtabellen har
//!   `MAX_THREADS` platser och allokeras en gång i `init`. Det som kan
//!   allokera (stacken, trådens closure, listan i `list`) görs före eller
//!   efter den avstängda delen.
//! - Avbrottsnästlingen (`sync`) sparas per tråd över ett trådbyte.
//!
//! Inga prioriteter än. Det kommer när det finns processer att prioritera.

use crate::arch::context;
use crate::mm;
use crate::sync;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

/// Stackstorlek för kärntrådar (sidor à 4 KiB).
const STACK_PAGES: u64 = 4;

/// Högst så många trådar samtidigt (samma som antalet stackar).
pub const MAX_THREADS: usize = mm::stack::MAX_STACKS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Running,
    Ready,
    /// Sover tills timern räknat till det här ticket.
    Sleeping(u64),
    /// Klar, väntar på att städas bort.
    Dead,
}

impl State {
    pub fn code(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Ready => "ready",
            State::Sleeping(_) => "sleeping",
            State::Dead => "dead",
        }
    }
}

/// Varför en tråd inte kunde skapas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnError {
    /// Ingen stack (se `mm::stack::StackError`).
    Stack(mm::stack::StackError),
    /// Trådtabellen är full (`MAX_THREADS`).
    TooManyThreads,
}

struct Thread {
    id: u64,
    name: &'static str,
    state: State,
    /// Sparad stackpekare när tråden inte kör.
    rsp: u64,
    /// Trådens stack, eller None för main (stacken som kärnan startade på,
    /// som aldrig frigörs). Ägs av tråden och lämnas till `mm::stack::free`
    /// först i `reap`, när tråden är död och inte kör.
    stack: Option<mm::stack::KernelStack>,
    stack_pages: u64,
    /// Timertick som tråden kört.
    ticks: u64,
    idle: bool,
}

struct Sched {
    /// `MAX_THREADS` platser, allokerade en gång i `init`. En tråd ligger
    /// kvar på sin plats tills den städas bort, så adressen till dess
    /// `rsp`-fält står still under ett trådbyte.
    slots: Vec<Option<Thread>>,
    current: usize,
    next_id: u64,
    switches: u64,
}

static mut SCHED: Sched = Sched { slots: Vec::new(), current: 0, next_id: 0, switches: 0 };
static STARTED: AtomicBool = AtomicBool::new(false);

/// Åtkomst till schemaläggarens data. Bara med avbrott avstängda. `f` får
/// inte allokera eller ta lås som kan vänta länge.
fn with<R>(f: impl FnOnce(&mut Sched) -> R) -> R {
    sync::without_interrupts(|| {
        // SAFETY: en kärna och avbrott avstängda: ingen annan kan komma åt
        // SCHED samtidigt (timeravbrottet är det enda andra stället).
        f(unsafe { &mut *core::ptr::addr_of_mut!(SCHED) })
    })
}

impl Sched {
    fn cur(&mut self) -> &mut Thread {
        self.slots[self.current].as_mut().expect("nuvarande tråd saknas")
    }
}

/// Starta schemaläggaren: den nuvarande tråden blir "main" (på kärnans
/// stack om `main_stack_pages` sidor), och en tomgångstråd skapas.
pub fn init(main_stack_pages: u64) {
    // Hela tabellen allokeras här, med avbrott påslagna.
    let mut slots = Vec::with_capacity(MAX_THREADS);
    slots.resize_with(MAX_THREADS, || None);
    slots[0] = Some(Thread {
        id: 0,
        name: "main",
        state: State::Running,
        rsp: 0,
        stack: None,
        stack_pages: main_stack_pages,
        ticks: 0,
        idle: false,
    });
    with(|s| {
        s.slots = slots;
        s.current = 0;
        s.next_id = 1;
    });
    spawn_inner("idle", true, Box::new(|| {
        loop {
            reap();
            crate::arch::wait_for_interrupt();
        }
    }))
    .expect("ingen plats för tomgångstråden");
    STARTED.store(true, Ordering::Release);
}

pub fn started() -> bool {
    STARTED.load(Ordering::Acquire)
}

/// Starta en ny kärntråd. Returnerar trådens id, eller fel om det inte finns
/// plats för en tråd eller stack till (då körs `f` aldrig och släpps direkt).
pub fn spawn(name: &'static str, f: impl FnOnce() + Send + 'static) -> Result<u64, SpawnError> {
    spawn_inner(name, false, Box::new(f))
}

fn spawn_inner(name: &'static str, idle: bool, f: Box<dyn FnOnce() + Send>) -> Result<u64, SpawnError> {
    reap();
    // Stack och closure allokeras här, med avbrott påslagna. Misslyckas
    // stacken har inget annat ändrats.
    let stack = mm::stack::alloc(STACK_PAGES).map_err(SpawnError::Stack)?;
    // Dubbel Box: `dyn FnOnce` är en fet pekare, men vi har bara ett register.
    let arg = Box::into_raw(Box::new(f));
    // SAFETY: stacken är nyss allokerad och mappad, och ingen annan använder den.
    let rsp = unsafe { context::init_stack(stack.top(), arg as u64) };
    let thread = Thread { id: 0, name, state: State::Ready, rsp, stack: Some(stack), stack_pages: STACK_PAGES, ticks: 0, idle };
    let placed = with(|s| {
        let Some(i) = s.slots.iter().position(Option::is_none) else { return Err(thread) };
        let id = s.next_id;
        s.next_id += 1;
        s.slots[i] = Some(Thread { id, ..thread });
        Ok(id)
    });
    match placed {
        Ok(id) => Ok(id),
        Err(mut thread) => {
            // Tabellen full: lämna tillbaka det vi tog.
            if let Some(stack) = thread.stack.take() {
                mm::stack::free(stack);
            }
            // SAFETY: arg kommer från Box::into_raw ovan och har inte använts.
            drop(unsafe { Box::from_raw(arg) });
            Err(SpawnError::TooManyThreads)
        }
    }
}

/// Där en ny tråd börjar (anropas från trampolinen i `arch::context`).
pub extern "C" fn thread_entry(arg: u64) -> ! {
    // En ny tråd har inga avbrottsskydd (det gamla tråden hade är sparat på
    // dess egen stack).
    sync::restore(sync::IrqSaved::FRESH);
    context::enable_interrupts();
    // SAFETY: arg kommer från Box::into_raw i spawn_inner och används en gång.
    let f = unsafe { Box::from_raw(arg as *mut Box<dyn FnOnce() + Send>) };
    f();
    exit()
}

/// Avsluta den nuvarande tråden.
pub fn exit() -> ! {
    sync::assert_may_schedule();
    with(|s| s.cur().state = State::Dead);
    loop {
        yield_now();
    }
}

/// Lämna CPU:n till nästa tråd som kan köra. Får inte anropas med ett lås
/// hållet (stoppar kärnan).
pub fn yield_now() {
    if started() {
        sync::assert_may_schedule();
        sync::without_interrupts(schedule);
    }
}

/// Första tick då minst `ms` millisekunder har gått, räknat från nu.
///
/// Timern ger ett tick var 10:e ms, och vi vet inte hur långt in i det
/// nuvarande intervallet vi är. Därför ett tick extra: väntan blir minst `ms`
/// och högst `ms` + 10 ms (plus tid innan tråden får köra) (DOS-010).
pub fn deadline_after_ms(ms: u64) -> u64 {
    crate::time::ticks() + ms.div_ceil(1000 / crate::time::HZ) + 1
}

/// Sov minst `ms` millisekunder (upplösning 10 ms, se `deadline_after_ms`).
/// Utan schemaläggare: vänta med `hlt`. Inte med ett lås hållet.
pub fn sleep_ms(ms: u64) {
    sync::assert_may_schedule();
    let until = deadline_after_ms(ms);
    if !started() {
        while crate::time::ticks() < until {
            crate::arch::wait_for_interrupt();
        }
        return;
    }
    with(|s| s.cur().state = State::Sleeping(until));
    yield_now();
}

/// Vänta en stund (högst två timertick) och låt andra trådar köra under
/// tiden. Används av skalet när det väntar på tangenter: då räknas väntan
/// som tomgång, inte som skalets CPU-tid. (Senare: väck tråden direkt från
/// tangentbordsavbrottet i stället för att titta varje tick.)
pub fn wait() {
    if started() {
        sleep_ms(1);
    } else {
        crate::arch::wait_for_interrupt();
    }
}

/// Anropas från timeravbrottet (efter EOI), med avbrott avstängda.
pub fn on_timer() {
    if !started() {
        return;
    }
    let now = crate::time::ticks();
    // SAFETY: i avbrottet, avbrott avstängda.
    let s = unsafe { &mut *core::ptr::addr_of_mut!(SCHED) };
    s.cur().ticks += 1;
    for t in s.slots.iter_mut().flatten() {
        if let State::Sleeping(until) = t.state
            && now >= until
        {
            t.state = State::Ready;
        }
    }
    schedule();
}

/// Välj nästa tråd och byt till den. Avbrott måste vara avstängda.
fn schedule() {
    // SAFETY: avbrott avstängda (se anroparna).
    let s = unsafe { &mut *core::ptr::addr_of_mut!(SCHED) };
    let n = s.slots.len();
    let cur = s.current;
    if s.cur().state == State::Running {
        s.cur().state = State::Ready;
    }
    let ready = |t: &Option<Thread>| t.as_ref().is_some_and(|t| t.state == State::Ready && !t.idle);
    // Round robin: nästa redo tråd efter den nuvarande, tomgång sist.
    let next = (1..=n)
        .map(|i| (cur + i) % n)
        .find(|&i| ready(&s.slots[i]))
        .or_else(|| s.slots.iter().position(|t| t.as_ref().is_some_and(|t| t.idle)))
        .unwrap_or(cur);
    s.slots[next].as_mut().expect("vald tråd saknas").state = State::Running;
    if next == cur {
        return;
    }
    s.current = next;
    s.switches += 1;
    let old = &mut s.cur_at(cur).rsp as *mut u64;
    let new = s.cur_at(next).rsp;
    // Avbrottsnästlingen hör till tråden: spara den här, på vår egen stack.
    let irq = sync::save();
    // SAFETY: `old` pekar in i en plats i tabellen som ligger kvar (döda
    // trådar städas bara när de inte är den nuvarande), och `new` är sparad
    // av switch/init_stack.
    unsafe { context::switch(old, new) };
    sync::restore(irq);
}

impl Sched {
    fn cur_at(&mut self, i: usize) -> &mut Thread {
        self.slots[i].as_mut().expect("tråd saknas")
    }
}

/// Ta bort döda trådar och frigör deras stackar. Körs med avbrott påslagna
/// (se reglerna överst).
///
/// Ägarskapet för en stack lämnas till `mm::stack::free` bara när tråden är
/// död *och* inte är den som kör: en tråd som just satt sig som död står
/// fortfarande på sin stack tills den bytt bort sig själv.
pub fn reap() {
    loop {
        let dead = with(|s| {
            let cur = s.current;
            let i = s.slots.iter().enumerate().position(|(i, t)| i != cur && t.as_ref().is_some_and(|t| t.state == State::Dead))?;
            s.slots[i].take()
        });
        let Some(mut t) = dead else { return };
        if let Some(stack) = t.stack.take() {
            mm::stack::free(stack);
        }
    }
}

/// Information om en tråd, för `ps`.
#[derive(Clone, Copy)]
pub struct Info {
    pub id: u64,
    pub name: &'static str,
    pub state: State,
    pub ticks: u64,
    pub stack_kib: u64,
}

pub fn list() -> Vec<Info> {
    // Allokera före den avstängda delen, plats för alla (DOS-011).
    let mut out = Vec::with_capacity(MAX_THREADS);
    with(|s| {
        for t in s.slots.iter().flatten() {
            out.push(Info {
                id: t.id,
                name: t.name,
                state: t.state,
                ticks: t.ticks,
                stack_kib: t.stack_pages * 4,
            });
        }
    });
    out
}

/// Antal trådbyten sedan start.
pub fn switches() -> u64 {
    with(|s| s.switches)
}
