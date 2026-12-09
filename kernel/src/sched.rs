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
//! Låsning: schemaläggarens data ändras bara med avbrott avstängda, så
//! timeravbrottet kan aldrig komma mitt i en ändring. Det räcker på en kärna.
//! Med SMP (nästa steg) behövs ett riktigt lås och per-CPU-köer.
//!
//! Regel för att undvika dödläge: kod som kör med avbrott avstängda får bara
//! ta lås som också alltid tas med avbrott avstängda (heapen gör det). Annars
//! kan låset hållas av en tråd som timern avbrutit, och den får aldrig köra
//! igen. Därför frigörs stackar (sidtabeller, sidallokatorn) aldrig inne i
//! schemaläggningen, utan i `reap` med avbrott påslagna.
//!
//! Inga prioriteter än. Det kommer när det finns processer att prioritera.

use crate::arch::context;
use crate::mm;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

/// Stackstorlek för kärntrådar (sidor à 4 KiB).
const STACK_PAGES: u64 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Running,
    Ready,
    /// Sover till och med det här timertick.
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

struct Thread {
    id: u64,
    name: &'static str,
    state: State,
    /// Sparad stackpekare när tråden inte kör.
    rsp: u64,
    /// Trådens stack, eller None för main (stacken som kärnan startade på,
    /// som aldrig frigörs). Ägs av tråden och lämnas till `mm::stack::free`
    /// först i `reap`, när tråden är död och inte kör på någon CPU.
    stack: Option<mm::stack::KernelStack>,
    stack_pages: u64,
    /// Timertick som tråden kört.
    ticks: u64,
    idle: bool,
}

struct Sched {
    /// `Box` så att varje tråds adress (och `rsp`-fält) står still.
    threads: Vec<Box<Thread>>,
    current: usize,
    next_id: u64,
    switches: u64,
}

static mut SCHED: Sched = Sched { threads: Vec::new(), current: 0, next_id: 0, switches: 0 };
static STARTED: AtomicBool = AtomicBool::new(false);

/// Åtkomst till schemaläggarens data. Bara med avbrott avstängda.
fn with<R>(f: impl FnOnce(&mut Sched) -> R) -> R {
    context::without_interrupts(|| {
        // SAFETY: en kärna och avbrott avstängda: ingen annan kan komma åt
        // SCHED samtidigt (timeravbrottet är det enda andra stället).
        f(unsafe { &mut *core::ptr::addr_of_mut!(SCHED) })
    })
}

/// Starta schemaläggaren: den nuvarande tråden blir "main" (på kärnans
/// stack om `main_stack_pages` sidor), och en tomgångstråd skapas.
pub fn init(main_stack_pages: u64) {
    with(|s| {
        s.threads.push(Box::new(Thread {
            id: 0,
            name: "main",
            state: State::Running,
            rsp: 0,
            stack: None,
            stack_pages: main_stack_pages,
            ticks: 0,
            idle: false,
        }));
        s.next_id = 1;
    });
    spawn_inner("idle", true, Box::new(|| {
        loop {
            reap();
            crate::arch::wait_for_interrupt();
        }
    }))
    .expect("ingen stack för tomgångstråden");
    STARTED.store(true, Ordering::Release);
}

pub fn started() -> bool {
    STARTED.load(Ordering::Acquire)
}

/// Starta en ny kärntråd. Returnerar trådens id, eller fel om det inte finns
/// plats för en stack till (då körs `f` aldrig och släpps direkt).
pub fn spawn(name: &'static str, f: impl FnOnce() + Send + 'static) -> Result<u64, mm::stack::StackError> {
    spawn_inner(name, false, Box::new(f))
}

fn spawn_inner(name: &'static str, idle: bool, f: Box<dyn FnOnce() + Send>) -> Result<u64, mm::stack::StackError> {
    reap();
    // Stacken först: misslyckas den har inget annat ändrats.
    let stack = mm::stack::alloc(STACK_PAGES)?;
    // Dubbel Box: `dyn FnOnce` är en fet pekare, men vi har bara ett register.
    let arg = Box::into_raw(Box::new(f)) as u64;
    // SAFETY: stacken är nyss allokerad och mappad, och ingen annan använder den.
    let rsp = unsafe { context::init_stack(stack.top(), arg) };
    let mut thread = Box::new(Thread { id: 0, name, state: State::Ready, rsp, stack: Some(stack), stack_pages: STACK_PAGES, ticks: 0, idle });
    Ok(with(|s| {
        let id = s.next_id;
        s.next_id += 1;
        thread.id = id;
        s.threads.push(thread);
        id
    }))
}

/// Där en ny tråd börjar (anropas från trampolinen i `arch::context`).
pub extern "C" fn thread_entry(arg: u64) -> ! {
    context::enable_interrupts();
    // SAFETY: arg kommer från Box::into_raw i spawn_inner och används en gång.
    let f = unsafe { Box::from_raw(arg as *mut Box<dyn FnOnce() + Send>) };
    f();
    exit()
}

/// Avsluta den nuvarande tråden.
pub fn exit() -> ! {
    with(|s| s.threads[s.current].state = State::Dead);
    loop {
        yield_now();
    }
}

/// Lämna CPU:n till nästa tråd som kan köra.
pub fn yield_now() {
    if started() {
        context::without_interrupts(schedule);
    }
}

/// Sov minst `ms` millisekunder. Utan schemaläggare: vänta med `hlt`.
pub fn sleep_ms(ms: u64) {
    let until = crate::time::ticks() + ms.div_ceil(1000 / crate::time::HZ);
    if !started() {
        while crate::time::ticks() < until {
            crate::arch::wait_for_interrupt();
        }
        return;
    }
    with(|s| s.threads[s.current].state = State::Sleeping(until));
    yield_now();
}

/// Vänta en stund (högst ett timertick) och låt andra trådar köra under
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
    s.threads[s.current].ticks += 1;
    for t in s.threads.iter_mut() {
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
    let n = s.threads.len();
    let cur = s.current;
    if s.threads[cur].state == State::Running {
        s.threads[cur].state = State::Ready;
    }
    // Round robin: nästa redo tråd efter den nuvarande, tomgång sist.
    let next = (1..=n)
        .map(|i| (cur + i) % n)
        .find(|&i| s.threads[i].state == State::Ready && !s.threads[i].idle)
        .or_else(|| s.threads.iter().position(|t| t.idle))
        .unwrap_or(cur);
    s.threads[next].state = State::Running;
    if next == cur {
        return;
    }
    s.current = next;
    s.switches += 1;
    let old = &mut s.threads[cur].rsp as *mut u64;
    let new = s.threads[next].rsp;
    // SAFETY: `old` pekar in i en Box som lever kvar (döda trådar städas bara
    // när de inte är den nuvarande), och `new` är sparad av switch/init_stack.
    unsafe { context::switch(old, new) };
}

/// Ta bort döda trådar och frigör deras stackar. Körs med avbrott påslagna
/// (se låsregeln överst).
///
/// Ägarskapet för en stack lämnas till `mm::stack::free` bara när tråden är
/// död *och* inte är den som kör: en tråd som just satt sig som död står
/// fortfarande på sin stack tills den bytt bort sig själv.
pub fn reap() {
    loop {
        let dead = with(|s| {
            let cur = s.current;
            let i = s.threads.iter().enumerate().position(|(i, t)| t.state == State::Dead && i != cur)?;
            let t = s.threads.remove(i);
            if s.current > i {
                s.current -= 1;
            }
            Some(t)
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
    // Kopiera först, med avbrott avstängda, och allokera inte där i onödan.
    let mut out = Vec::with_capacity(16);
    with(|s| {
        for t in s.threads.iter() {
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
