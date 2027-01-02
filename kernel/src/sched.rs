//! Kärntrådar och en enkel schemaläggare.
//!
//! - **Round robin med tidsdelning:** varje tråd får köra en timerperiod
//!   (10 ms) i taget. Timeravbrottet byter tråd (preemption), så en tråd som
//!   räknar utan att lämna ifrån sig CPU:n kan inte stoppa de andra.
//! - En tråd kan också lämna CPU:n själv (`yield_now`) eller sova
//!   (`sleep_ms`), och då väcks den av timern.
//! - **En gemensam kö för alla kärnor.** Varje kärna väljer nästa redo tråd
//!   som ingen annan kärna kör. Enkelt och rättvist, men allt går genom ett
//!   lås. Per-CPU-köer med lastbalansering är nästa steg när det behövs.
//! - **En tomgångstråd per kärna** kör bara när inget annat kan köra, och
//!   sover med `hlt` tills nästa avbrott. På BSP är det en egen tråd, på
//!   övriga kärnor är det stacken kärnan startade på.
//! - Tråden som startade kärnan (skalet) blir tråd 0, "main".
//! - Varje tråd har en egen stack med skyddssida (`mm::stack`). En tråd som
//!   avslutats städas bort senare (`reap`): en tråd kan inte frigöra stacken
//!   den själv står på.
//!
//! **Låsning mellan kärnor (DOS-003).** Schemaläggarens data skyddas av ett
//! spinnlås (`G.lock`) som bara tas med avbrott avstängda, alltså både lås
//! och lokalt avbrottsskydd: annars kunde timeravbrottet på samma kärna
//! försöka ta låset som den avbrutna tråden håller. Vid ett trådbyte hålls
//! låset *över* själva bytet och släpps av tråden som tar över
//! (`finish_switch`). Fram till dess är den gamla tråden markerad `on_cpu`,
//! så ingen annan kärna kan välja den innan dess register är sparade, och
//! `reap` kan inte frigöra dess stack.
//!
//! **Regler** (se också `sync` och ARCHITECTURE.md, Synkronisering):
//! - Låsordning: `G.lock` först. Med `G.lock` taget tas inga andra lås, och
//!   ingenting allokeras (DOS-011): trådtabellen har [`limit`] platser
//!   och allokeras en gång i `init`.
//! - Stackar (sidtabeller, sidallokatorn) frigörs aldrig inne i
//!   schemaläggningen, utan i `reap` med avbrott påslagna, och bara för en
//!   tråd som är död och inte körs på någon kärna (`on_cpu`), dubbelkollat
//!   mot alla kärnors `current` och `prev` (`stack_violations`).
//! - Frivilliga trådbyten (`yield_now`, `sleep_ms`, `exit`) med ett lås
//!   hållet stoppar kärnan (`sync::assert_may_schedule`, DOS-009).
//! - Avbrottsnästlingen (`sync`) sparas per tråd över ett trådbyte.
//!
//! **Urgent threads** ([`make_urgent`], ADR-0071). Sound is spoilt by one late turn, so its threads are chosen before all others
//! and take a busy core at once when they wake. For at most [`URGENT_NS`] of every [`WINDOW_NS`] each: beyond that they
//! are ordinary threads until the next window, so none of them can take a core from everybody else. Only the kernel makes a thread
//! urgent. The other classes of ADR-0018 (fixed priorities as a capability, inheritance) do not exist yet.
//!
//! **Light threads** have used less than [`LIGHT_NS`] of the last [`WINDOW_NS`]: they mostly wait for something. When one wakes and no core is
//! idle, it takes the core of a thread that has used more, instead of waiting for that core's next tick. A packet from the network, a key or a
//! file passes several programs on its way, and one program that computes would else hold up each step for a tick or more.
//! It is no privilege: every thread is light until it has used its part. One that a tick finds after half a tick without a pause computes, and one
//! that calls `yield_now` polls, so neither is light for a window: it would be chosen again before the thread that it waits for. And a core gives light threads at most
//! [`LIGHT_SHARE_NS`] of each window before others, so that many of them together cannot shut out one that computes.

//! **Two threads of one core** (SMT, DOS-267, ADR-0075) share its caches and predictors, so what runs on both at the same time must
//! belong together, as far as the user has chosen ([`Threads`]). Every thread has a [`Group`]: its process, or itself while it runs a guest. With
//! `Guard` all programs that have not locked themselves in are one group, and with at most [`FEW`] cores those that have are in it too. Under the scheduler's lock,
//! the threads that are `current` on CPUs of one core are always of one group, apart from kernel threads, which go with
//! any. A CPU that finds nothing of the group idles. So that nobody waits for ever, a group that has had the core for
//! [`TURN_NS`] gives way when a CPU's turn comes to a thread of another one: the CPU asks for the core (`Core::wanted`), and
//! the others leave it first. A CPU whose core has one thread never gets here.

use crate::arch::{self, context};
use crate::cpu::Threads;
use crate::mm;
use crate::sync;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicPtr, AtomicU16, AtomicU64, AtomicUsize, Ordering};

/// Stackstorlek för kärntrådar (sidor à 4 KiB).
pub const STACK_PAGES: u64 = 4;
const MAX_CPUS: usize = sync::MAX_CPUS;
/// How many threads there can be at once, on a computer with little and with much memory ([`limit`]).
const FEWEST: usize = 512;
pub const MOST: usize = 8192;
/// Places that ordinary programs cannot take, so that Toren's own services and the kernel can always start a
/// thread, whatever the programs do.
pub const RESERVED: usize = 64;
/// In `Sched::ids`: nobody is there.
const FREE: u64 = u64::MAX;
/// An urgent thread goes first for so long in each window. It is counted when it is switched and at each tick, so it can be a tick
/// more.
const URGENT_NS: u64 = 10_000_000;
const WINDOW_NS: u64 = 40_000_000;
/// A thread that has used less of the window is light. As urgent ones, it is counted when it is switched and at each tick.
const LIGHT_NS: u64 = 10_000_000;
/// The most of each window that a core gives to light threads before others.
const LIGHT_SHARE_NS: u64 = WINDOW_NS / 2;
const NONE: usize = usize::MAX;
/// How long a group has a core before another may ask for it: a little less than a tick, so that the first tick after a
/// change is not too early by a hair.
const TURN_NS: u64 = 8_000_000;

/// Whom a thread may share a core with: the same group, and [`ANYONE`].
type Group = u64;
/// A kernel thread, also an idle one.
const ANYONE: Group = 0;
/// All programs that need no guard, with [`Threads::Guard`].
const COMMON: Group = 1 << 61;
/// With a thread's id: no other thread is in it.
const ALONE: Group = 1 << 63;

/// What the CPUs of a core agree on. Kept at the lowest of them.
#[derive(Clone, Copy)]
struct Core {
    /// The last group other than [`ANYONE`] that ran, and since when.
    group: Group,
    since: u64,
    /// The CPU that waits for the others to leave, and the group that it waits with.
    wanted: Option<(usize, Group)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Running,
    Ready,
    /// Sleeps until this time in `monotonic_ns`.
    Sleeping(u64),
    /// Waits for `wake` (IPC), at most until this time in `monotonic_ns`
    /// (`u64::MAX` = no limit).
    Blocked(u64),
    /// Klar, väntar på att städas bort.
    Dead,
}

impl State {
    pub fn code(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Ready => "ready",
            State::Sleeping(_) => "sleeping",
            State::Blocked(_) => "blocked",
            State::Dead => "dead",
        }
    }
}

/// Varför en tråd inte kunde skapas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpawnError {
    /// Ingen stack (se `mm::stack::StackError`).
    Stack(mm::stack::StackError),
    /// Trådtabellen är full ([`limit`]).
    TooManyThreads,
    /// Heapen räckte inte till trådens closure (DOS-033).
    NoMemory,
}

struct Thread {
    id: u64,
    name: &'static str,
    state: State,
    /// Sparad stackpekare när tråden inte kör.
    rsp: u64,
    /// Trådens stack, eller None om den inte ägs av schemaläggaren (kärnans
    /// huvudstack och kärnornas startstackar, som aldrig frigörs). Lämnas
    /// till `mm::stack::free` först i `reap`.
    stack: Option<mm::stack::KernelStack>,
    stack_pages: u64,
    /// Timertick som tråden kört.
    ticks: u64,
    /// Kärnan tråden körde på senast.
    cpu: usize,
    /// Körs (eller håller på att bytas ut) på någon kärna.
    on_cpu: bool,
    /// Tomgångstråd för den här kärnan.
    idle_for: Option<usize>,
    /// Får bara köra på den här kärnan.
    pinned: Option<usize>,
    /// Adressrymden (användarhalvan) tråden kör i, eller `None` för en ren
    /// kärntråd (kärnans rot). Släpps i `reap`, utanför schemaläggarens lås.
    space: Option<alloc::sync::Arc<mm::addrspace::AddressSpace>>,
    /// Processen tråden tillhör (användarläge), eller `None`. Släpps i
    /// `reap`, utanför schemaläggarens lås.
    process: Option<alloc::sync::Arc<crate::process::Process>>,
    /// Var tråden börjar i användarläge: (ingång, stack, argument).
    user_start: Option<(u64, u64, u64)>,
    /// FS and GS base in user mode (ADR-0017 requirement 6). 0 for a new thread.
    tls: (u64, u64),
    /// The GS base of a Linux program's runtime (`enter_runtime`), or 0.
    #[cfg(target_arch = "x86_64")]
    runtime_gs: u64,
    /// For a thread of a Linux program that has asked for 32-bit code (`arch::compat`).
    #[cfg(target_arch = "x86_64")]
    compat: Option<arch::compat::Segments>,
    /// Where a Linux program's faults and interruptions go (`crate::upcall`).
    #[cfg(target_arch = "x86_64")]
    upcall: crate::upcall::Upcall,
    /// The user thread's x87 and SSE registers while it is not running (DOS-233). `None` for a
    /// kernel thread, which has none. Zeroed by the heap when the thread is reaped.
    fpu: Option<Box<arch::fpu::State>>,
    /// A `wake` came while the thread was not blocked: its next `block`
    /// returns at once (no lost wake-up).
    wake_pending: bool,
    urgent: Option<Urgent>,
    /// What it has used of the processor.
    used: Used,
    /// Its group when all are kept apart, and whether it keeps it with [`Threads::Guard`] ([`group_of`]).
    group: Group,
    guarded: bool,
}

/// What an urgent thread has used of its right to go first.
#[derive(Clone, Copy, Default)]
struct Urgent {
    window: u64,
    used: u64,
    /// When it was last counted, while it runs.
    since: u64,
}

impl Urgent {
    fn may(&self, now: u64) -> bool {
        self.used < URGENT_NS || now.saturating_sub(self.window) >= WINDOW_NS
    }

    /// It has run since it was last counted, or (`ran` false) begins to.
    fn count(&mut self, now: u64, ran: bool) {
        if now.saturating_sub(self.window) >= WINDOW_NS {
            (self.window, self.used) = (now, 0);
        }
        if ran {
            self.used += now.saturating_sub(self.since.max(self.window));
        }
        self.since = now;
    }
}

/// Time on a processor in the window.
#[derive(Clone, Copy)]
struct Used {
    window: u64,
    time: u64,
}

impl Used {
    const NOTHING: Self = Self { window: 0, time: 0 };

    fn less_than(&self, most: u64, now: u64) -> bool {
        self.time < most || now.saturating_sub(self.window) >= WINDOW_NS
    }

    fn add(&mut self, since: u64, now: u64) {
        if now.saturating_sub(self.window) >= WINDOW_NS {
            *self = Self { window: now, time: 0 };
        }
        self.time += now.saturating_sub(since.max(self.window));
    }

    /// Not light for a whole window from now.
    fn fill(&mut self, now: u64) {
        *self = Self { window: now, time: LIGHT_NS };
    }
}

impl Thread {
    fn new(name: &'static str, state: State) -> Thread {
        Thread {
            id: 0,
            name,
            state,
            rsp: 0,
            stack: None,
            stack_pages: 0,
            ticks: 0,
            cpu: arch::cpu_index(),
            on_cpu: state == State::Running,
            idle_for: None,
            pinned: None,
            space: None,
            process: None,
            user_start: None,
            tls: (0, 0),
            #[cfg(target_arch = "x86_64")]
            runtime_gs: 0,
            #[cfg(target_arch = "x86_64")]
            compat: None,
            #[cfg(target_arch = "x86_64")]
            upcall: crate::upcall::Upcall::NONE,
            fpu: None,
            wake_pending: false,
            urgent: None,
            used: Used::NOTHING,
            group: ANYONE,
            guarded: false,
        }
    }
}

/// One time for each place, `u64::MAX` for never. Above each two of them lies the earlier one, and so on up to the first of all in `0[1]`. So the first is
/// known at once and a change takes a step for each doubling, 13 at most, however many threads sleep and however often one of them does.
struct Ends(Vec<u64>);

impl Ends {
    fn first(&self) -> u64 {
        self.0[1]
    }

    /// Whose time that is.
    fn place(&self) -> usize {
        let places = self.0.len() / 2;
        let mut at = 1;
        while at < places {
            at = 2 * at + usize::from(self.0[2 * at] != self.0[at]);
        }
        at - places
    }

    fn set(&mut self, place: usize, end: u64) {
        let mut at = self.0.len() / 2 + place;
        self.0[at] = end;
        while at > 1 {
            at /= 2;
            let first = self.0[2 * at].min(self.0[2 * at + 1]);
            if self.0[at] == first {
                return;
            }
            self.0[at] = first;
        }
    }
}

struct Sched {
    /// [`limit`] places, allocated once in `init`. A thread is in a box of its own, so its `rsp` field
    /// stays where it is during a switch, and a place without a thread costs only a pointer.
    slots: Vec<Option<Box<Thread>>>,
    /// The places after the last used one are empty: the searches (with the lock, interrupts off) end here.
    used: usize,
    /// What the searches look at, each side by side in memory, so that a search does not have to touch every
    /// thread. The thread's id, or `FREE`:
    ids: Vec<u64>,
    /// When a sleeping or blocked thread goes on by itself.
    ends: Ends,
    /// The threads that are ready, without the idle threads. One can still be `on_cpu`.
    ready: Vec<u64>,
    /// How many threads are urgent: without any, nothing looks for them.
    urgent: usize,
    /// How many threads there are, and how many of them are dead.
    count: usize,
    dead: usize,
    next_id: u64,
    switches: u64,
}

/// Per kärna: platsen för tråden som kör och för tråden som just bytts ut.
#[derive(Clone, Copy)]
struct Cpu {
    current: usize,
    prev: usize,
    /// Platsen som den här kärnan valde senast: round robin går vidare
    /// därifrån. En markör per kärna, inte en gemensam: med en gemensam
    /// satte de andra kärnorna hela tiden markören till sina egna trådar, och
    /// en bunden tråd kunde svältas ut (se självtestet `pinned_fairness`).
    /// Med en egen markör når kärnan varje tråd som den får köra inom ett
    /// varv av sina egna val.
    cursor: usize,
    /// The place of the core's idle thread.
    idle: usize,
    /// When the time of the current thread was last counted, and when it got the core.
    since: u64,
    got: u64,
    /// What light threads have had here before others, and whether the current one was chosen as such a thread.
    light: Used,
    is_light: bool,
    /// The end of a wait that this CPU's timer is set to (`crate::alarm`), or `u64::MAX`. Some CPU's is never later than the first of all.
    wakes_at: u64,
    /// It rested and has been told to look for a thread, but has not done so yet. The next thread that wakes needs another CPU.
    is_called: bool,
}

struct Global {
    lock: AtomicBool,
    sched: core::cell::UnsafeCell<Sched>,
    cpus: core::cell::UnsafeCell<[Cpu; MAX_CPUS]>,
    cores: core::cell::UnsafeCell<[Core; MAX_CPUS]>,
}

// SAFETY: allt nås bara med `lock` tagen och avbrott avstängda.
unsafe impl Sync for Global {}

static G: Global = Global {
    lock: AtomicBool::new(false),
    sched: core::cell::UnsafeCell::new(Sched {
        slots: Vec::new(),
        used: 0,
        ids: Vec::new(),
        ends: Ends(Vec::new()),
        ready: Vec::new(),
        urgent: 0,
        count: 0,
        dead: 0,
        next_id: 0,
        switches: 0,
    }),
    cpus: core::cell::UnsafeCell::new([Cpu { current: NONE, prev: NONE, cursor: 0, idle: NONE, since: 0, got: 0, light: Used::NOTHING, is_light: false, wakes_at: u64::MAX, is_called: false }; MAX_CPUS]),
    cores: core::cell::UnsafeCell::new([Core { group: ANYONE, since: 0, wanted: None }; MAX_CPUS]),
};
static STARTED: AtomicBool = AtomicBool::new(false);
/// Trådar som tagits ur tabellen men vars stack inte frigjorts än (`reap`
/// på någon kärna håller på).
static REAPING: AtomicUsize = AtomicUsize::new(0);
/// Gånger `reap` hittade en död tråd som någon kärna fortfarande pekade på
/// fast `on_cpu` var av. Ska alltid vara 0 (självtestet kontrollerar).
static STACK_VIOLATIONS: AtomicU64 = AtomicU64::new(0);

fn lock() {
    debug_assert!(!arch::interrupts_enabled());
    while G.lock.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        // Svara på andra kärnors förfrågningar (TLB-shootdown) medan vi väntar.
        arch::smp_poll();
        core::hint::spin_loop();
    }
}

fn unlock() {
    G.lock.store(false, Ordering::Release);
}

/// Schemaläggarens data. Bara med låset taget.
#[allow(clippy::mut_from_ref)]
fn data() -> (&'static mut Sched, &'static mut [Cpu; MAX_CPUS]) {
    // SAFETY: anroparen håller låset med avbrott avstängda.
    unsafe { (&mut *G.sched.get(), &mut *G.cpus.get()) }
}

/// Kör `f` med låset taget och avbrott avstängda. `f` får inte allokera
/// eller ta andra lås.
fn with<R>(f: impl FnOnce(&mut Sched, &mut [Cpu; MAX_CPUS]) -> R) -> R {
    sync::without_interrupts(|| {
        lock();
        let (s, c) = data();
        let r = f(s, c);
        unlock();
        r
    })
}

impl Sched {
    /// Platserna som kan vara använda.
    fn live(&self) -> &[Option<Box<Thread>>] {
        &self.slots[..self.used]
    }

    /// The place of the thread `id`, if it has not ended.
    fn find(&self, id: u64) -> Option<usize> {
        let i = self.ids[..self.used].iter().position(|&other| other == id)?;
        self.slots[i].as_ref().is_some_and(|t| t.state != State::Dead).then_some(i)
    }

    /// The only way to change a thread's state: the lists above follow.
    fn set_state(&mut self, i: usize, state: State) {
        let t = self.slots[i].as_mut().expect("thread missing");
        self.dead += usize::from(state == State::Dead && t.state != State::Dead);
        t.state = state;
        let bit = 1 << (i % 64);
        if state == State::Ready && t.idle_for.is_none() {
            self.ready[i / 64] |= bit;
        } else {
            self.ready[i / 64] &= !bit;
        }
        self.ends.set(i, match state {
            State::Sleeping(until) | State::Blocked(until) => until,
            _ => u64::MAX,
        });
    }

    /// The first ready thread in the places `from..to` that `may` takes.
    fn first_ready(&self, from: usize, to: usize, may: impl Fn(&Thread) -> bool) -> Option<usize> {
        let mut at = from;
        while at < to {
            let word = self.ready[at / 64] >> (at % 64);
            if word == 0 {
                at = (at / 64 + 1) * 64;
                continue;
            }
            at += word.trailing_zeros() as usize;
            if at < to && self.slots[at].as_ref().is_some_and(|t| may(t)) {
                return Some(at);
            }
            at += 1;
        }
        None
    }

    /// Ta ut en tråd ur tabellen.
    fn take(&mut self, i: usize) -> Option<Box<Thread>> {
        let t = self.slots[i].take()?;
        self.dead -= usize::from(t.state == State::Dead);
        self.urgent -= usize::from(t.urgent.is_some());
        self.count -= 1;
        count_in_family(&t, -1);
        self.ids[i] = FREE;
        self.ends.set(i, u64::MAX);
        self.ready[i / 64] &= !(1 << (i % 64));
        while self.used > 0 && self.ids[self.used - 1] == FREE {
            self.used -= 1;
        }
        Some(t)
    }

    fn at(&mut self, i: usize) -> &mut Thread {
        self.slots[i].as_mut().expect("thread missing")
    }

    /// Lägg in en tråd på en ledig plats. Ingen allokering.
    fn insert(&mut self, mut t: Box<Thread>) -> Result<(u64, usize), Box<Thread>> {
        let ordinary = t.process.as_ref().is_some_and(|p| p.account() == mm::frame::Account::Apps);
        if ordinary && !has_room(self.slots.len(), self.count, family(&t)) {
            return Err(t);
        }
        let Some(i) = self.ids.iter().position(|&id| id == FREE) else { return Err(t) };
        self.used = self.used.max(i + 1);
        self.count += 1;
        count_in_family(&t, 1);
        t.id = self.next_id;
        self.next_id += 1;
        let (id, state) = (t.id, t.state);
        self.ids[i] = id;
        self.slots[i] = Some(t);
        self.set_state(i, state);
        Ok((id, i))
    }
}

/// How many threads there are in the process of `t` and its copies.
/// Whether a program can have one more thread, with `places` in the table and `count` of them used, `family` by itself and its copies.
/// One cannot take them all: with a quarter left the user can still start another, such as the one that ends it.
const fn has_room(places: usize, count: usize, family: usize) -> bool {
    let places = places - RESERVED;
    count < places && family < places * 3 / 4
}

const _: () = {
    assert!(has_room(FEWEST, 447, 335) && !has_room(FEWEST, 448, 0) && !has_room(FEWEST, 336, 336));
    assert!(has_room(MOST, 8127, 6095) && !has_room(MOST, 8128, 0) && !has_room(MOST, 6096, 6096));
};

fn family(t: &Thread) -> usize {
    t.process.as_ref().map_or(0, |p| p.family.load(Ordering::Relaxed) as usize)
}

/// Behind the scheduler's lock: a thread counts as long as it has its place.
fn count_in_family(t: &Thread, change: i32) {
    if let Some(p) = &t.process {
        p.family.fetch_add(change, Ordering::Relaxed);
    }
}

/// How many threads there can be at once: one for each MiB of memory, so that their stacks never take more than a
/// sixtieth of it, but between [`FEWEST`] and [`MOST`]. A web browser alone can have several hundred. It never changes after `init`.
pub fn limit() -> usize {
    with(|s, _| s.slots.len())
}

/// One `T` for each place in the table, by its number. Allocated in `init`, since how many there are depends on the computer.
pub struct PerPlace<T> {
    first: AtomicPtr<T>,
    /// 0 until `init`, and written after `first`.
    len: AtomicUsize,
}

impl<T: Sync> PerPlace<T> {
    pub const fn new() -> PerPlace<T> {
        PerPlace { first: AtomicPtr::new(core::ptr::null_mut()), len: AtomicUsize::new(0) }
    }

    /// Once, before the second thread.
    fn init(&self, places: usize, new: impl FnMut() -> T) {
        let mut all = Vec::with_capacity(places);
        all.resize_with(places, new);
        self.first.store(all.leak().as_mut_ptr(), Ordering::Relaxed);
        self.len.store(places, Ordering::Release);
    }

    pub fn at(&self, slot: u16) -> &T {
        assert!((slot as usize) < self.len.load(Ordering::Acquire), "no such place");
        // SAFETY: `init` stored a slice with `len` elements, which nothing frees or borrows for writing.
        unsafe { &*self.first.load(Ordering::Relaxed).add(slot as usize) }
    }
}

/// Starta schemaläggaren på BSP: den nuvarande tråden blir "main" (på
/// kärnans stack om `main_stack_pages` sidor), och en tomgångstråd skapas.
pub fn init(main_stack_pages: u64) {
    // Hela tabellen allokeras här, med avbrott påslagna.
    let mib = (mm::frame::stats().0 >> 8) as usize;
    let places = mib.clamp(FEWEST, MOST).next_multiple_of(64);
    let mut slots = Vec::with_capacity(places);
    slots.resize_with(places, || None);
    let (ids, ends, ready) = (alloc::vec![FREE; places], Ends(alloc::vec![u64::MAX; 2 * places]), alloc::vec![0; places / 64]);
    NEXT.init(places, || AtomicU16::new(0));
    crate::ipc::QUEUED.init(places, crate::ipc::Queued::none);
    let mut main = Box::new(Thread::new("main", State::Running));
    main.stack_pages = main_stack_pages;
    with(|s, c| {
        s.slots = slots;
        s.ids = ids;
        s.ends = ends;
        s.ready = ready;
        let (_, i) = s.insert(main).ok().expect("empty table");
        c[arch::cpu_index()].current = i;
    });
    let idle = spawn_inner("idle/0", Some(0), Some(0), || idle_loop()).expect("no slot for the idle thread");
    with(|s, c| c[0].idle = s.find(idle).unwrap_or(NONE));
    STARTED.store(true, Ordering::Release);
}

/// En AP går in i schemaläggaren: stacken den startade på blir kärnans
/// tomgångstråd. Kommer aldrig tillbaka.
pub fn ap_idle() -> ! {
    let cpu = arch::cpu_index();
    let mut t = Box::new(Thread::new(IDLE_NAMES[cpu.min(IDLE_NAMES.len() - 1)], State::Running));
    t.idle_for = Some(cpu);
    t.pinned = Some(cpu);
    t.stack_pages = STACK_PAGES;
    let placed = with(|s, c| match s.insert(t) {
        Ok((_, i)) => {
            c[cpu].current = i;
            c[cpu].idle = i;
            true
        }
        Err(_) => false,
    });
    if !placed {
        // Ingen plats i tabellen: kärnan stannar utan att schemalägga.
        arch::halt();
    }
    arch::smp::ap_in_scheduler();
    context::enable_interrupts();
    idle_loop()
}

const IDLE_NAMES: [&str; MAX_CPUS] = [
    "idle/0", "idle/1", "idle/2", "idle/3", "idle/4", "idle/5", "idle/6", "idle/7", "idle/8", "idle/9", "idle/10",
    "idle/11", "idle/12", "idle/13", "idle/14", "idle/15",
];

fn idle_loop() -> ! {
    loop {
        reap();
        arch::wait_for_interrupt();
    }
}

pub fn started() -> bool {
    STARTED.load(Ordering::Acquire)
}

/// Starta en ny kärntråd. Returnerar trådens id, eller fel om det inte finns
/// plats för en tråd eller stack till (då körs `f` aldrig och släpps direkt).
pub fn spawn(name: &'static str, f: impl FnOnce() + Send + 'static) -> Result<u64, SpawnError> {
    spawn_inner(name, None, None, f)
}

/// Som `spawn`, men tråden kör i adressrymden `space` (och, om `cpu` anges,
/// bara på den kärnan). Tråden håller rymden vid liv tills den städats bort.
pub fn spawn_in(
    space: alloc::sync::Arc<mm::addrspace::AddressSpace>,
    cpu: Option<usize>,
    name: &'static str,
    f: impl FnOnce() + Send + 'static,
) -> Result<u64, SpawnError> {
    spawn_full(name, None, cpu, Some(space), None, f)
}

/// Tråden för en process: kör i processens adressrymd och håller processen
/// vid liv tills den städats bort (`current_process`).
pub fn spawn_user(
    process: alloc::sync::Arc<crate::process::Process>,
    cpu: Option<usize>,
    name: &'static str,
    start: (u64, u64, u64),
    f: impl FnOnce() + Send + 'static,
) -> Result<u64, SpawnError> {
    let space = process.space().clone();
    spawn_full(name, None, cpu, Some(space), Some((process, start)), f)
}

/// Var den nuvarande tråden börjar i användarläge (`spawn_user`).
pub fn current_user_start() -> Option<(u64, u64, u64)> {
    if !started() {
        return None;
    }
    with(|s, c| s.at(c[arch::cpu_index()].current).user_start)
}

/// Set the current user thread's FS or GS base (`gs` = true for GS) and load
/// it at once. The value must already be checked (user half). Under the
/// scheduler lock, so no thread switch lands between the field and the
/// register.
pub fn set_current_tls(gs: bool, value: u64) {
    with(|s, c| {
        let t = s.at(c[arch::cpu_index()].current);
        #[cfg(target_arch = "x86_64")]
        if gs {
            t.tls.1 = value;
            return load_gs(t);
        } else if t.compat.is_some() {
            arch::compat::forget_fs();
        }
        let _ = gs;
        t.tls.0 = value;
        load_tls(t);
    })
}

/// The current thread may run 32-bit code from now on, with a data segment for it at `base`; or no
/// longer, with `None` (`arch::compat`).
#[cfg(target_arch = "x86_64")]
pub fn set_compat(base: Option<u32>) {
    with(|s, c| {
        let t = s.at(c[arch::cpu_index()].current);
        let mut before = t.compat.take();
        if let Some(segments) = &mut before {
            arch::compat::leave(segments);
            arch::user::set_user_fs(t.tls.0);
        }
        t.compat = base.map(|base| arch::compat::Segments::new(base, before));
        if let Some(segments) = &t.compat {
            arch::compat::enter(segments, t.tls.0);
        }
    })
}

/// The bases of `t`, which this CPU runs or is about to run. Under the scheduler's lock.
fn load_tls(t: &Thread) {
    #[cfg(target_arch = "x86_64")]
    crate::process::set_other_gs(t.runtime_gs != 0 && t.runtime_gs != t.tls.1);
    arch::set_user_tls(t.tls.0, t.tls.1);
}

/// Only the GS base of `t`: 32-bit code (`arch::compat`) can have FS from a selector, which stays.
#[cfg(target_arch = "x86_64")]
fn load_gs(t: &Thread) {
    crate::process::set_other_gs(t.runtime_gs != 0 && t.runtime_gs != t.tls.1);
    arch::user::set_user_gs(t.tls.1);
}

/// The GS base that the current thread gets whenever it goes from the program to the runtime
/// (`enter_runtime`); 0 for none. Checked as in `set_current_tls`.
#[cfg(target_arch = "x86_64")]
pub fn set_runtime_gs(value: u64) {
    with(|s, c| {
        let t = s.at(c[arch::cpu_index()].current);
        t.runtime_gs = value;
        load_gs(t);
    })
}

/// The current thread goes on in its runtime instead of in the program. The runtime sets the
/// program's own base again before it goes back (`set_current_tls`). Interrupts are off.
#[cfg(target_arch = "x86_64")]
pub fn enter_runtime() {
    // Hardly any program has a GS base of its own: then this is all.
    if crate::process::other_gs() {
        with(|s, c| {
            let t = s.at(c[arch::cpu_index()].current);
            t.tls.1 = t.runtime_gs;
            load_gs(t);
        })
    }
}

/// The current thread's upcall state.
#[cfg(target_arch = "x86_64")]
pub fn with_upcall<R>(f: impl FnOnce(&mut crate::upcall::Upcall) -> R) -> R {
    with(|s, c| f(&mut s.at(c[arch::cpu_index()].current).upcall))
}

/// Interrupt the program in thread `id` of `process` when the clock shows `at` (nanoseconds since
/// boot). Returns whether there is such a thread.
#[cfg(target_arch = "x86_64")]
pub fn interrupt_thread(process: &crate::process::Process, id: u64, at: u64) -> bool {
    let now = arch::monotonic_ns();
    let runs_on = with(|s, _| {
        let i = s.find(id)?;
        let t = s.at(i);
        if !t.process.as_ref().is_some_and(|p| core::ptr::eq(&**p, process)) {
            return None;
        }
        t.upcall.interrupt_at(at);
        Some((t.on_cpu && at <= now).then_some(t.cpu))
    });
    // The interrupt that delivers it, instead of the next tick. A thread that does not run gets it
    // on its way back to the program, which goes through one as well.
    if let Some(Some(cpu)) = runs_on {
        arch::smp::kick(cpu);
    }
    runs_on.is_some()
}

/// The process of the thread that each CPU runs, null for a kernel thread. Written under the scheduler's lock by the switch on that CPU, and read by
/// that CPU only. Every system call asks at least twice, and the lock is one for all CPUs.
///
/// A thread's process never changes, and the thread holds it until somebody has taken the dead thread's slot, which takes another thread to have been
/// switched to here. So what a CPU finds in its own slot, with interrupts off, is alive.
static PROCESS: [AtomicPtr<crate::process::Process>; MAX_CPUS] = [const { AtomicPtr::new(core::ptr::null_mut()) }; MAX_CPUS];

/// The process that the current thread belongs to.
pub fn current_process() -> Option<alloc::sync::Arc<crate::process::Process>> {
    sync::without_interrupts(|| {
        let p = PROCESS[arch::cpu_index()].load(Ordering::Relaxed);
        // SAFETY: from `Arc::as_ptr`, and alive (see `PROCESS`): the thread has a reference, so the count is not 0.
        (!p.is_null()).then(|| unsafe {
            alloc::sync::Arc::increment_strong_count(p);
            alloc::sync::Arc::from_raw(p)
        })
    })
}

/// Whether the process that the current thread belongs to has ended, so that the thread should as well. `false` for a kernel thread.
pub fn current_has_ended() -> bool {
    sync::without_interrupts(|| {
        let p = PROCESS[arch::cpu_index()].load(Ordering::Relaxed);
        // SAFETY: as in `current_process`, and the thread cannot be switched away from before the answer.
        unsafe { p.as_ref() }.is_some_and(|p| p.status().is_some())
    })
}

/// Som `spawn`, men tråden kör bara på kärna `cpu`.
pub fn spawn_on(cpu: usize, name: &'static str, f: impl FnOnce() + Send + 'static) -> Result<u64, SpawnError> {
    spawn_inner(name, None, Some(cpu), f)
}

fn spawn_inner(
    name: &'static str,
    idle_for: Option<usize>,
    pinned: Option<usize>,
    f: impl FnOnce() + Send + 'static,
) -> Result<u64, SpawnError> {
    spawn_full(name, idle_for, pinned, None, None, f)
}

fn spawn_full(
    name: &'static str,
    idle_for: Option<usize>,
    pinned: Option<usize>,
    space: Option<alloc::sync::Arc<mm::addrspace::AddressSpace>>,
    process: Option<(alloc::sync::Arc<crate::process::Process>, (u64, u64, u64))>,
    f: impl FnOnce() + Send + 'static,
) -> Result<u64, SpawnError> {
    reap();
    // Closure och stack allokeras här, med avbrott påslagna, och fallibelt
    // (DOS-033): `thread_create` ska kunna svara NO_MEMORY i stället för att
    // kärnan stannar. Misslyckas något har inget annat ändrats.
    let f: Box<dyn FnOnce() + Send> = mm::try_box(f).map_err(|_| SpawnError::NoMemory)?;
    spawn_boxed(name, idle_for, pinned, space, process, f)
}

/// The non-generic part of `spawn_full`: one copy for every closure type
/// (the generic part only boxes the closure). Same allocations and error
/// paths as before; kept apart only so the code is not duplicated per caller.
#[inline(never)]
fn spawn_boxed(
    name: &'static str,
    idle_for: Option<usize>,
    pinned: Option<usize>,
    space: Option<alloc::sync::Arc<mm::addrspace::AddressSpace>>,
    process: Option<(alloc::sync::Arc<crate::process::Process>, (u64, u64, u64))>,
    f: Box<dyn FnOnce() + Send>,
) -> Result<u64, SpawnError> {
    // The registers a user thread starts with: never those of the thread before it (DOS-233).
    let fpu = match &process {
        Some(_) => Some(mm::try_box(arch::fpu::State::initial()).map_err(|_| SpawnError::NoMemory)?),
        None => None,
    };
    let mut t = mm::try_box(Thread::new(name, State::Ready)).map_err(|_| SpawnError::NoMemory)?;
    // Dubbel Box: `dyn FnOnce` är en fet pekare, men vi har bara ett register.
    let arg = Box::into_raw(mm::try_box(f).map_err(|_| SpawnError::NoMemory)?);
    let stack = match mm::stack::alloc(STACK_PAGES) {
        Ok(stack) => stack,
        Err(e) => {
            // SAFETY: arg kommer från Box::into_raw ovan och har inte använts.
            drop(unsafe { Box::from_raw(arg) });
            return Err(SpawnError::Stack(e));
        }
    };
    // SAFETY: stacken är nyss allokerad och mappad, och ingen annan använder den.
    let rsp = unsafe { context::init_stack(stack.top(), arg as u64) };
    t.rsp = rsp;
    t.stack = Some(stack);
    t.stack_pages = STACK_PAGES;
    t.idle_for = idle_for;
    t.pinned = pinned;
    t.space = space;
    t.fpu = fpu;
    if let Some((p, start)) = process {
        t.group = p.id;
        t.guarded = p.locked_in();
        t.process = Some(p);
        t.user_start = Some(start);
    }
    let inserted = with(|s, c| {
        let (id, i) = s.insert(t)?;
        // A CPU's idle thread runs only when nothing else does.
        let kick = if idle_for.is_none() { call_idle_cpu(s, c, i) } else { None };
        Ok::<_, Box<Thread>>((id, kick))
    });
    match inserted {
        Ok((id, kick)) => {
            if let Some(cpu) = kick {
                arch::smp::kick(cpu);
            }
            Ok(id)
        }
        Err(mut t) => {
            // Tabellen full: lämna tillbaka det vi tog.
            if let Some(stack) = t.stack.take() {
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
    // En ny tråd har inga avbrottsskydd (den gamla trådens läge är sparat på
    // dess egen stack).
    // SAFETY: det första en ny tråd gör, med avbrott avstängda (init_stack);
    // tråden som körde innan sparade sitt läge i `schedule_locked`.
    unsafe { sync::reset_for_new_thread() };
    finish_switch();
    context::enable_interrupts();
    // SAFETY: arg kommer från Box::into_raw i spawn_inner och används en gång.
    // Den yttre lådan släpps direkt (värdet flyttas ut): en tråd som aldrig
    // återvänder från `f` (användarläge) får inte lämna den kvar.
    let f = *unsafe { Box::from_raw(arg as *mut Box<dyn FnOnce() + Send>) };
    f();
    exit()
}

/// Avsluta den nuvarande tråden.
pub fn exit() -> ! {
    sync::assert_may_schedule();
    sync::without_interrupts(|| {
        lock();
        let (s, c) = data();
        let cur = c[arch::cpu_index()].current;
        s.set_state(cur, State::Dead);
        schedule_locked();
    });
    unreachable!("dead thread ran again")
}

/// Self-test: the current thread runs on any CPU again.
#[cfg(feature = "selftest")]
pub fn roam() {
    with(|s, c| s.at(c[arch::cpu_index()].current).pinned = None);
}

/// From now on the current thread runs on `cpu` alone, which has to be on. It runs there when this returns.
#[cfg(any(feature = "selftest", all(feature = "hypervisor", target_arch = "x86_64")))]
pub fn stay_on(cpu: usize) {
    with(|s, c| {
        let current = c[arch::cpu_index()].current;
        s.at(current).pinned = Some(cpu);
    });
    while arch::cpu_index() != cpu {
        yield_now();
    }
}

/// From now on the current thread shares its core with no other: a guest runs in it. When this returns, none does.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub fn stay_alone() {
    let changed = with(|s, c| {
        let t = s.at(c[arch::cpu_index()].current);
        let group = ALONE | t.id;
        t.guarded = true;
        core::mem::replace(&mut t.group, group) != group
    });
    if changed {
        // The next one to run is chosen by the new rule, so this thread goes on only when it has the core.
        yield_now();
    }
}

/// Lämna CPU:n till nästa tråd som kan köra. Får inte anropas med ett lås
/// hållet (stoppar kärnan).
pub fn yield_now() {
    if started() {
        sync::assert_may_schedule();
        sync::without_interrupts(|| {
            lock();
            // Whoever polls does not wait, and must not be chosen again before those that it gives way to.
            let (s, c) = data();
            s.at(c[arch::cpu_index()].current).used.fill(arch::monotonic_ns());
            schedule_locked();
        });
    }
}

/// The first tick at which at least `ms` milliseconds have passed from now (DOS-010).
///
/// Ticks come from the monotonic clock (DOS-222), so the deadline is rounded up from
/// the exact time: it lies at least `ms` and less than `ms` + 10 ms away. For loops that
/// look again and again, and compare it with `time::ticks`. [`block`] takes nanoseconds.
pub fn deadline_after_ms(ms: u64) -> u64 {
    crate::time::tick_after_ns(ms.saturating_mul(1_000_000))
}

/// Sov minst `ms` millisekunder (upplösning 10 ms, se `deadline_after_ms`).
/// Utan schemaläggare: vänta med `hlt`. Inte med ett lås hållet.
pub fn sleep_ms(ms: u64) {
    sync::assert_may_schedule();
    // The next tick is early enough for those that call this: they look whether some hardware or program is ready.
    let until = crate::time::start_of_tick(deadline_after_ms(ms));
    if !started() {
        while arch::monotonic_ns() < until {
            arch::wait_for_interrupt();
        }
        return;
    }
    with(|s, c| {
        let cur = c[arch::cpu_index()].current;
        s.set_state(cur, State::Sleeping(until));
        wake_here(c, until);
    });
    yield_now();
}

/// The current thread's id (0 before the scheduler runs).
pub fn current_id() -> u64 {
    if !started() {
        return 0;
    }
    with(|s, c| s.at(c[arch::cpu_index()].current).id)
}

/// Block the current thread until `wake` or the time `until` in `monotonic_ns`
/// (`u64::MAX` = no limit), which can be up to `alarm::GAP_NS` late. Returns at once if a `wake` came since the last
/// `block`. Callers re-check their condition afterwards: a return is a hint,
/// not a promise (a wake meant for an earlier wait can end this one). Not
/// with a lock held.
pub fn block(until: u64) {
    sync::assert_may_schedule();
    if !started() {
        return;
    }
    sync::without_interrupts(|| {
        lock();
        let (s, c) = data();
        let cur = c[arch::cpu_index()].current;
        let t = s.at(cur);
        if t.wake_pending || arch::monotonic_ns() >= until {
            t.wake_pending = false;
            unlock();
            return;
        }
        s.set_state(cur, State::Blocked(until));
        wake_here(c, until);
        schedule_locked();
    });
}

/// The wait of a thread on this CPU ends at `until`. Under the scheduler's lock.
fn wake_here(c: &mut [Cpu; MAX_CPUS], until: u64) {
    let cpu = &mut c[arch::cpu_index()];
    cpu.wakes_at = cpu.wakes_at.min(until);
    if until != u64::MAX {
        crate::alarm::at(until);
    }
}

/// Make thread `id` runnable if it is blocked, otherwise make its next
/// `block` return at once. Unknown or ended threads are ignored. Safe with
/// interrupts off; not with the scheduler lock held.
pub fn wake(id: u64) {
    wake_found(|s| s.find(id));
}

/// `wake` without a search, for the thread that had place `slot`.
pub fn wake_at(id: u64, slot: u16) {
    wake_found(|s| {
        let i = slot as usize;
        s.slots[i].as_ref().is_some_and(|t| t.id == id && t.state != State::Dead).then_some(i)
    });
}

/// `wake` for the thread in place `slot`, which must be there and stay (`Waiters`).
fn wake_slot(slot: usize) {
    wake_found(|_| Some(slot));
}

fn wake_found(find: impl FnOnce(&Sched) -> Option<usize>) {
    let kick = with(|s, c| {
        let i = find(s)?;
        wake_thread(s, i).then(|| cpu_for(s, c, i)).flatten()
    });
    if let Some(cpu) = kick {
        arch::smp::kick(cpu);
    }
}

/// Threads that wait for the same thing, woken all at once or one at a time: they check again what they wait for. A thread waits
/// for one thing at a time, so its place in the table is enough to link it to the next one, and the list has a
/// fixed size however many wait. Whoever has the list keeps it behind a lock of its own, and a thread that has
/// added itself must remove itself with it before it waits for anything else or ends.
pub struct Waiters {
    first: u16,
}

/// The place after this one in the list that it is in, or `END`. Behind that list's lock.
static NEXT: PerPlace<AtomicU16> = PerPlace::new();
const END: u16 = u16::MAX;

impl Waiters {
    pub const fn new() -> Waiters {
        Waiters { first: END }
    }

    pub fn is_empty(&self) -> bool {
        self.first == END
    }

    /// The link that leads to `slot`: `None` for the first one, which is `self.first`.
    fn before(&self, slot: u16) -> Option<Option<u16>> {
        let (mut before, mut at) = (None, self.first);
        while at != END {
            if at == slot {
                return Some(before);
            }
            before = Some(at);
            at = NEXT.at(at).load(Ordering::Relaxed);
        }
        None
    }

    /// The current thread waits, if it does not already.
    pub fn add_current(&mut self) {
        let slot = current_slot();
        if self.before(slot).is_none() {
            NEXT.at(slot).store(self.first, Ordering::Relaxed);
            self.first = slot;
        }
    }

    pub fn remove_current(&mut self) {
        let slot = current_slot();
        if let Some(before) = self.before(slot) {
            let next = NEXT.at(slot).load(Ordering::Relaxed);
            match before {
                Some(before) => NEXT.at(before).store(next, Ordering::Relaxed),
                None => self.first = next,
            }
        }
    }

    /// Wake them all. The list is empty then.
    pub fn wake_all(&mut self) {
        let mut at = core::mem::replace(&mut self.first, END);
        while at != END {
            let slot = at;
            // Before the wake: a thread that is awake may add itself again, but only once this lock is free.
            at = NEXT.at(slot).load(Ordering::Relaxed);
            wake_slot(slot as usize);
        }
    }

    /// Wake the one that has waited the longest, if any waits. It is not in the list then.
    pub fn wake_one(&mut self) {
        let (mut before, mut at) = (None, self.first);
        if at == END {
            return;
        }
        while let next = NEXT.at(at).load(Ordering::Relaxed)
            && next != END
        {
            (before, at) = (Some(at), next);
        }
        match before {
            Some(before) => NEXT.at(before).store(END, Ordering::Relaxed),
            None => self.first = END,
        }
        wake_slot(at as usize);
    }
}

/// The current thread's place, which it has until it ends.
pub fn current_slot() -> u16 {
    with(|_, c| c[arch::cpu_index()].current as u16)
}

/// `wake` for every thread of `process` (it is ending: threads blocked in
/// the kernel must notice).
pub fn wake_process(process: &crate::process::Process) {
    // A process ends rarely; its threads are picked up at the next tick at
    // the latest. No IPIs here.
    with(|s, _| {
        for i in 0..s.used {
            let own = |t: &Thread| t.process.as_ref().is_some_and(|p| core::ptr::eq(&**p, process));
            if s.slots[i].as_ref().is_some_and(|t| t.state != State::Dead && own(t)) {
                wake_thread(s, i);
            }
        }
    });
}

/// `true` if the thread went from blocked to ready (so a core may have to be
/// told), `false` if only its next `block` returns at once.
fn wake_thread(s: &mut Sched, i: usize) -> bool {
    if let State::Blocked(_) = s.at(i).state {
        s.set_state(i, State::Ready);
        true
    } else {
        s.at(i).wake_pending = true;
        false
    }
}

/// An idle core, other than this one, that may run a thread pinned to
/// `pinned` (any core if `None`): it would otherwise only notice the thread
/// at its next timer tick, up to 10 ms later (found by the IPC round-trip
/// measurement, 0.5 step 5). A busy core picks the thread at its next tick
/// as before (round robin). Under the scheduler lock.
///
/// First one whose core has room for `group`. Otherwise one that can ask for its core, but not one that shares it with this CPU:
/// whoever wakes a thread mostly waits for it next, and leaves the core by itself.
fn idle_cpu_for(s: &Sched, c: &[Cpu; MAX_CPUS], pinned: Option<usize>, group: Group) -> Option<usize> {
    let me = arch::cpu_index();
    let idle = |i: usize| i != me && !c[i].is_called && c[i].current != NONE && s.live()[c[i].current].as_ref().is_some_and(|t| t.idle_for == Some(i));
    match pinned {
        Some(p) => (p < MAX_CPUS && idle(p)).then_some(p),
        None => {
            let idle = |i: usize| idle(i) && !rests(i);
            let room = |&i: &usize| idle(i) && (group == ANYONE || matches!(held(s, c, i), ANYONE) || held(s, c, i) == group);
            let other_core = |&i: &usize| idle(i) && siblings_apart(me) >> i & 1 == 0;
            (0..MAX_CPUS).find(room).or_else(|| (0..MAX_CPUS).find(other_core))
        }
    }
}

/// What the user has chosen. Changed under the scheduler's lock.
static SHARING: AtomicU8 = AtomicU8::new(Threads::Guard as u8);

pub fn sharing() -> Threads {
    Threads::from_number(SHARING.load(Ordering::Relaxed).into()).unwrap_or(Threads::One)
}

/// Before the other CPUs start.
pub fn start_sharing(how: Threads) {
    SHARING.store(how as u8, Ordering::Relaxed);
}

/// From now on the threads of a core share it like this. When it returns true, that holds on every core.
pub fn set_sharing(how: Threads) -> bool {
    with(|_, c| {
        SHARING.store(how as u8, Ordering::Relaxed);
        for cpu in 0..MAX_CPUS {
            // SAFETY: under the lock with interrupts off, one at a time.
            unsafe { (*G.cores.get())[cpu] = Core { group: ANYONE, since: 0, wanted: None } };
            #[cfg(target_arch = "x86_64")]
            arch::smp::forget_user_domain(cpu);
            if cpu != arch::cpu_index() && c[cpu].current != NONE {
                arch::smp::kick(cpu);
            }
        }
    });
    let deadline = arch::monotonic_ns() + 1_000_000_000;
    loop {
        yield_now();
        let holds = with(|s, c| {
            (0..MAX_CPUS).filter(|&i| c[i].current != NONE).all(|i| {
                let Some(t) = s.live()[c[i].current].as_ref() else { return true };
                let (group, held) = (group_of(t), held(s, c, i));
                let fits = group == ANYONE || held == ANYONE || group == held;
                fits && (!rests(i) || t.pinned == Some(i) || t.idle_for.is_some())
            })
        });
        if holds || arch::monotonic_ns() > deadline {
            return holds;
        }
        sleep_ms(1);
    }
}

/// The barrier between programs (IBPB) from now on: every switch to another program comes after this, or saw it.
pub fn set_barrier(on: bool) {
    with(|_, _| {
        arch::smp::want_barrier(on);
        // No CPU knows who ran there while it was off.
        #[cfg(target_arch = "x86_64")]
        (0..MAX_CPUS).for_each(arch::smp::forget_user_domain);
    });
    #[cfg(target_arch = "x86_64")]
    arch::smp::refresh_all_branches();
}

/// `cpu` is not the first thread of its core, and only one works. It still takes interrupts, and runs what is pinned to it: no program.
fn rests(cpu: usize) -> bool {
    sharing() == Threads::One && arch::smp::siblings(cpu) & ((1 << cpu) - 1) != 0
}

/// How many CPUs rest because of the choice.
pub fn resting_count() -> usize {
    (0..MAX_CPUS).filter(|&cpu| rests(cpu)).count()
}

/// The CPUs that share a core with `cpu`, where it matters what runs on them.
fn siblings_apart(cpu: usize) -> u16 {
    if matches!(sharing(), Threads::Apart | Threads::Guard) { arch::smp::siblings(cpu) } else { 0 }
}

fn group_of(t: &Thread) -> Group {
    let guarded = t.guarded && (t.group & ALONE != 0 || !FEW_CORES.load(Ordering::Relaxed));
    if t.group == ANYONE || guarded || sharing() != Threads::Guard { t.group } else { COMMON }
}

/// With [`Threads::Guard`]: this many cores or fewer are too few to give one to each web page (ADR-0075). Virtual machines have one even so.
const FEW: usize = 2;
static FEW_CORES: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Count the cores, once all CPUs have started.
pub fn count_cores() {
    let first_of_its_core = |cpu: usize| arch::smp::siblings(cpu) & ((1 << cpu) - 1) == 0;
    let cores = arch::smp::cpus().filter(|&(cpu, _)| first_of_its_core(cpu)).count();
    give_pages_cores(cores > FEW);
}

/// Whether a program that has locked itself in has a core for itself with [`Threads::Guard`].
pub fn pages_have_cores() -> bool {
    !FEW_CORES.load(Ordering::Relaxed)
}

/// Returns what was so before.
pub fn give_pages_cores(give: bool) -> bool {
    // Under the lock: one decision of the scheduler sees one rule.
    with(|_, _| !FEW_CORES.swap(!give, Ordering::Relaxed))
}

/// The current process has locked itself in, with this thread as its only one.
pub fn guard_current() {
    with(|s, c| s.at(c[arch::cpu_index()].current).guarded = true);
    // Its core may have others on it.
    yield_now();
}

/// The CPUs in `mask`.
fn each(mask: u16) -> impl Iterator<Item = usize> {
    (0..MAX_CPUS).filter(move |i| mask >> i & 1 != 0)
}

/// The group that runs on the other CPUs of `cpu`'s core. They never have two.
fn held(s: &Sched, c: &[Cpu; MAX_CPUS], cpu: usize) -> Group {
    each(siblings_apart(cpu))
        .filter(|&i| c[i].current != NONE)
        .filter_map(|i| s.live()[c[i].current].as_ref())
        .map(|t| group_of(t))
        .find(|&group| group != ANYONE)
        .unwrap_or(ANYONE)
}

/// The CPU to tell that the thread `i` is ready, if there is one that should not wait for its next tick.
fn cpu_for(s: &mut Sched, c: &mut [Cpu; MAX_CPUS], i: usize) -> Option<usize> {
    call_idle_cpu(s, c, i).or_else(|| cpu_to_take(s, c, i))
}

/// An idle CPU to tell that the thread `i` is ready. Until it has looked, it is not chosen for another.
fn call_idle_cpu(s: &mut Sched, c: &mut [Cpu; MAX_CPUS], i: usize) -> Option<usize> {
    let (pinned, group) = (s.at(i).pinned, group_of(s.at(i)));
    let idle = idle_cpu_for(s, c, pinned, group)?;
    c[idle].is_called = true;
    Some(idle)
}

/// The core that a thread that wakes takes from another, when none is idle: an urgent one from an ordinary one, a light one from one that is not. The
/// one where it ran last, if it can. This core too: its interrupt comes when it may be switched.
fn cpu_to_take(s: &Sched, c: &[Cpu; MAX_CPUS], i: usize) -> Option<usize> {
    let thread = s.live()[i].as_ref()?;
    let now = arch::monotonic_ns();
    let urgent = thread.urgent.is_some_and(|urgent| urgent.may(now));
    if !urgent && !thread.used.less_than(LIGHT_NS, now) {
        return None;
    }
    let gives_way = |cpu: &Cpu, current: &Thread| {
        let mut used = current.used;
        used.add(cpu.since, now);
        urgent || !used.less_than(LIGHT_NS, now) && cpu.light.less_than(LIGHT_SHARE_NS, now)
    };
    let takes = |&cpu: &usize| {
        let current = c[cpu].current;
        current != NONE && s.live()[current].as_ref().is_some_and(|t| t.urgent.is_none() && gives_way(&c[cpu], t))
    };
    // Every wake with no idle core comes here, so a thread that can run on one core only looks at that one.
    if thread.pinned.is_some() {
        return thread.pinned.filter(takes);
    }
    let takes = |cpu: &usize| !rests(*cpu) && takes(cpu);
    Some(thread.cpu).filter(takes).or_else(|| (0..MAX_CPUS).find(takes))
}

/// The threads of `process` are urgent from now on, but not those that it starts later.
pub fn make_urgent(process: &crate::process::Process) {
    make_urgent_if(|t| t.process.as_ref().is_some_and(|p| core::ptr::eq(&**p, process)));
}

fn make_urgent_if(which: impl Fn(&Thread) -> bool) {
    with(|s, _| {
        for t in s.slots[..s.used].iter_mut().flatten() {
            if t.urgent.is_none() && which(t) {
                t.urgent = Some(Urgent { since: arch::monotonic_ns(), ..Urgent::default() });
                s.urgent += 1;
            }
        }
    });
}

/// The current thread is urgent from now on.
#[cfg(feature = "selftest")]
pub fn make_current_urgent() {
    let id = current_id();
    make_urgent_if(|t| t.id == id);
}

/// Called from the reschedule IPI (after EOI), with interrupts off.
pub fn on_resched() {
    if !started() {
        return;
    }
    lock();
    let (_, c) = data();
    if c[arch::cpu_index()].current == NONE {
        unlock();
        return;
    }
    schedule_locked();
}

/// Called after a device's interrupt (after EOI), with interrupts off. It may
/// have woken a thread. A core that has nothing to do runs it now, not at
/// its next tick: `wake` only tells the other cores (DOS-243).
pub fn on_device_interrupt() {
    if !started() {
        return;
    }
    lock();
    let (s, c) = data();
    let me = arch::cpu_index();
    let current = c[me].current;
    if current == NONE || s.at(current).idle_for != Some(me) {
        unlock();
        return;
    }
    schedule_locked();
}

/// Anropas från timeravbrottet (efter EOI), med avbrott avstängda.
pub fn on_timer() {
    if !started() {
        return;
    }
    lock();
    let (s, c) = data();
    let me = arch::cpu_index();
    let cur = c[me].current;
    if cur == NONE {
        // Kärnan har inte gått in i schemaläggaren än.
        unlock();
        return;
    }
    let now = arch::monotonic_ns();
    let takes = wake_expired(s, c, now);
    if !crate::alarm::take_tick() {
        // Between two ticks: whoever runs goes on, unless one of those that woke takes the CPU.
        if takes { schedule_locked() } else { unlock() }
        return;
    }
    // Nearly a whole tick without a pause: it computes, though it had a little less than its part as a light one.
    if now.saturating_sub(c[me].got) >= LIGHT_NS / 2 {
        s.at(cur).used.fill(now);
    }
    s.at(cur).ticks += 1;
    schedule_locked();
}

/// Make ready who has waited long enough, on any CPU: one with interrupts off for long must not keep the others' threads asleep (DOS-222).
/// As in [`wake`], a CPU that is idle or may be taken is told. `true` if that is this one.
fn wake_expired(s: &mut Sched, c: &mut [Cpu; MAX_CPUS], now: u64) -> bool {
    let me = arch::cpu_index();
    let is_idle = s.at(c[me].current).idle_for == Some(me);
    let mut takes = false;
    while s.ends.first() <= now {
        let i = s.ends.place();
        s.set_state(i, State::Ready);
        if is_idle && !takes && s.at(i).pinned.map_or(!rests(me), |cpu| cpu == me) {
            takes = true;
            continue;
        }
        match cpu_for(s, c, i) {
            Some(cpu) if cpu == me => takes = true,
            // It waits for the lock until this CPU has chosen.
            Some(cpu) => arch::smp::kick(cpu),
            None => {}
        }
    }
    // The next one is for this CPU, unless another has it already: then this one is not interrupted for nothing.
    let next = s.ends.first();
    if now >= c[me].wakes_at {
        c[me].wakes_at = u64::MAX;
    }
    if !c.iter().any(|cpu| cpu.wakes_at <= next) {
        c[me].wakes_at = next;
    }
    crate::alarm::at(c[me].wakes_at);
    takes
}

/// Välj nästa tråd och byt till den. Låset ska vara taget (med avbrott
/// avstängda). Släpps här, eller av tråden vi byter till (`finish_switch`).
fn schedule_locked() {
    let me = arch::cpu_index();
    let (s, c) = data();
    c[me].is_called = false;
    let cur = c[me].current;
    if s.at(cur).state == State::Running {
        s.set_state(cur, State::Ready);
    }
    let current_id = s.at(cur).id;
    let rests = rests(me);
    let runnable = |t: &Thread| (!t.on_cpu || t.id == current_id) && t.pinned.map_or(!rests, |p| p == me);
    // Round robin: nästa redo tråd efter den som den här kärnan valde
    // senast (egen markör per kärna), den egna
    // tomgångstråden sist.
    let after = c[me].cursor + 1;
    let now = arch::monotonic_ns();
    let since = core::mem::replace(&mut c[me].since, now);
    s.at(cur).used.add(since, now);
    if c[me].is_light {
        c[me].light.add(since, now);
    }
    if let Some(urgent) = &mut s.at(cur).urgent {
        urgent.count(now, true);
    }
    let first = if s.urgent > 0 {
        s.first_ready(0, s.used, |t| t.urgent.is_some_and(|urgent| urgent.may(now)) && runnable(t))
    } else {
        None
    };
    let in_order = |may: &dyn Fn(&Thread) -> bool| s.first_ready(after, s.used, may).or_else(|| s.first_ready(0, after.min(s.used), may));
    let light = if first.is_none() && c[me].light.less_than(LIGHT_SHARE_NS, now) {
        in_order(&|t| t.used.less_than(LIGHT_NS, now) && runnable(t))
    } else {
        None
    };
    let next = light.or_else(|| in_order(&runnable));
    let siblings = siblings_apart(me);
    let (first, next) = if siblings == 0 { (first, next) } else { share_core(s, c, me, siblings, current_id, first, next) };
    let next = match next {
        // The others go on in their order afterwards.
        _ if let Some(i) = first => i,
        Some(i) if light == next => i,
        Some(i) => {
            c[me].cursor = i;
            i
        }
        None if c[me].idle != NONE => c[me].idle,
        None => cur,
    };
    if siblings != 0 {
        take_core(s, c, me, siblings, cur, next);
    }
    s.set_state(next, State::Running);
    c[me].is_light = light == Some(next);
    let next_t = s.at(next);
    next_t.on_cpu = true;
    next_t.cpu = me;
    if let Some(urgent) = &mut next_t.urgent {
        urgent.count(now, false);
    }
    if next == cur {
        unlock();
        return;
    }
    s.switches += 1;
    c[me].got = now;
    c[me].prev = cur;
    c[me].current = next;
    switch_address_space(s, cur, next, me);
    // Stacken som avbrott och systemanrop i användarläge byter till.
    if let Some(st) = &s.at(next).stack {
        arch::set_kernel_stack(st.top());
    }
    // The programs' floating-point and SIMD registers, at every switch and never on demand
    // (LazyFP, see `arch::fpu`). Between here and user mode only kernel code runs, and it uses none
    // of them. Saved before the next thread's base below: on aarch64 that is part of the state.
    if s.at(cur).state != State::Dead
        && let Some(fpu) = &mut s.at(cur).fpu
    {
        fpu.save();
    }
    // 32-bit code's segments go before the next thread's bases, of which they are one.
    #[cfg(target_arch = "x86_64")]
    if let Some(segments) = &mut s.at(cur).compat {
        arch::compat::leave(segments);
    }
    let process = s.at(next).process.as_ref().map_or(core::ptr::null(), alloc::sync::Arc::as_ptr);
    PROCESS[me].store(process.cast_mut(), Ordering::Relaxed);
    // The user process's syscall redirection and the thread's FS/GS base. A kernel thread uses
    // neither, so they are left as they are.
    if let Some(p) = &s.at(next).process {
        crate::process::set_current_redirect(me, p);
        load_tls(s.at(next));
    }
    #[cfg(target_arch = "x86_64")]
    {
        let next = s.at(next);
        if let Some(segments) = &next.compat {
            arch::compat::enter(segments, next.tls.0);
        }
    }
    if let Some(fpu) = &s.at(next).fpu {
        fpu.load();
    }
    let old = &mut s.at(cur).rsp as *mut u64;
    let new = s.at(next).rsp;
    // Avbrottsnästlingen hör till tråden: spara den på vår egen stack.
    // SAFETY: schemaläggaren, avbrott avstängda, omedelbart före bytet;
    // återställs nedan när tråden körs igen.
    let irq = unsafe { sync::save_for_switch() };
    // SAFETY: `old` pekar in i en plats som ligger kvar (on_cpu skyddar den
    // mot reap), och `new` är sparad av switch/init_stack.
    unsafe { context::switch(old, new) };
    // Här fortsätter `cur` när någon kärna byter tillbaka till den.
    // SAFETY: direkt efter bytet tillbaka, med värdet tråden själv sparade.
    unsafe { sync::restore_after_switch(irq) };
    finish_switch();
}

/// The state of the core that `cpu` belongs to. Under the scheduler's lock.
#[allow(clippy::mut_from_ref)]
fn core_of(cpu: usize, siblings: u16) -> &'static mut Core {
    let lowest = cpu.min(siblings.trailing_zeros() as usize);
    // SAFETY: the caller holds the lock with interrupts off, and keeps one at a time.
    unsafe { &mut (*G.cores.get())[lowest] }
}

/// `first` (an urgent thread) and `next` (the one whose turn it is) were chosen for CPU `me` without looking at its core.
/// Returns what may run beside the others: the same, or something that goes with them. A thread that is passed over
/// keeps its place in the order, since only the one whose turn it is moves the cursor. Either it is the next one here when
/// the core may change hands, or another CPU has taken it.
#[inline(never)]
fn share_core(
    s: &Sched, c: &mut [Cpu; MAX_CPUS], me: usize, siblings: u16, current: u64, first: Option<usize>, next: Option<usize>,
) -> (Option<usize>, Option<usize>) {
    let core = core_of(me, siblings);
    if core.wanted.is_some_and(|(cpu, _)| cpu == me) {
        core.wanted = None;
    }
    let held = held(s, c, me);
    let group = |i: usize| s.live()[i].as_ref().map_or(ANYONE, |t| group_of(t));
    let fits = |core: &Core, g: Group| {
        g == ANYONE
            || match core.wanted {
                Some((_, wanted)) => held == ANYONE && g == wanted,
                None => held == ANYONE || held == g,
            }
    };
    let Some(choice) = first.or(next) else { return (None, None) };
    if fits(core, group(choice)) {
        return (first, next);
    }
    if core.wanted.is_none() {
        let now = arch::monotonic_ns();
        let urgent = each(siblings)
            .filter(|&i| c[i].current != NONE)
            .any(|i| s.live()[c[i].current].as_ref().is_some_and(|t| t.urgent.is_some_and(|u| u.may(now))));
        if !urgent && (first.is_some() || now.saturating_sub(core.since) >= TURN_NS) {
            core.wanted = Some((me, group(choice)));
            each(siblings).filter(|&i| c[i].current != c[i].idle).for_each(arch::smp::kick);
        }
    }
    let after = (c[me].cursor + 1).min(s.used);
    let may = |t: &Thread| (!t.on_cpu || t.id == current) && t.pinned.is_none_or(|p| p == me) && fits(core, group_of(t));
    // As `first`, so that the cursor stays.
    (s.first_ready(after, s.used, may).or_else(|| s.first_ready(0, after, may)), None)
}

/// How often a thread came to a core beside another of its group, and beside one of another group: never.
#[cfg(feature = "selftest")]
static SHARED: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "selftest")]
static SHARED_WRONGLY: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "selftest")]
static HANDED_OVER: AtomicU64 = AtomicU64::new(0);

/// Threads that came to a core beside one of their group, beside one of another, and changes of a core's group.
#[cfg(feature = "selftest")]
pub fn core_counts() -> [u64; 3] {
    [&SHARED, &SHARED_WRONGLY, &HANDED_OVER].map(|n| n.load(Ordering::Relaxed))
}

/// The current thread belongs to `group` from now on, which is no process's.
#[cfg(feature = "selftest")]
pub fn join_test_group(group: u32, guarded: bool) {
    join(1 << 60 | u64::from(group), guarded);
}

/// The current thread counts as one that runs a virtual machine.
#[cfg(feature = "selftest")]
pub fn join_as_guest() {
    join(ALONE | 1 << 60, true);
}

#[cfg(feature = "selftest")]
fn join(group: Group, guarded: bool) {
    with(|s, c| {
        let t = s.at(c[arch::cpu_index()].current);
        (t.group, t.guarded) = (group, guarded);
    });
    yield_now();
}

/// CPU `me` is about to switch from `cur` to `next`, which `share_core` has let through.
#[inline(never)]
fn take_core(s: &Sched, c: &[Cpu; MAX_CPUS], me: usize, siblings: u16, cur: usize, next: usize) {
    let group = |i: usize| s.live()[i].as_ref().map_or(ANYONE, |t| group_of(t));
    let (old, new) = (group(cur), group(next));
    #[cfg(feature = "selftest")]
    {
        let held = held(s, c, me);
        if new != ANYONE && held != ANYONE {
            (if new == held { &SHARED } else { &SHARED_WRONGLY }).fetch_add(1, Ordering::Relaxed);
        }
    }
    let core = core_of(me, siblings);
    if new != ANYONE {
        if core.wanted.is_some_and(|(_, wanted)| wanted == new) {
            core.wanted = None;
        }
        if core.group != new {
            (core.group, core.since) = (new, arch::monotonic_ns());
            #[cfg(feature = "selftest")]
            HANDED_OVER.fetch_add(1, Ordering::Relaxed);
            // The core's CPUs may share their branch predictors: what the last group left in them is there for each.
            #[cfg(target_arch = "x86_64")]
            each(siblings | 1 << me).for_each(arch::smp::forget_user_domain);
        }
    }
    match core.wanted {
        // It waits for this CPU, perhaps as the last one.
        Some((cpu, _)) if cpu != me && new == ANYONE => arch::smp::kick(cpu),
        Some(_) => {}
        // The others may have idled only because of what ran here.
        None if old != new => {
            let core = if new != ANYONE { new } else { held(s, c, me) };
            let (cur, next) = (s.ids[cur], s.ids[next]);
            for i in each(siblings).filter(|&i| c[i].current != NONE && c[i].current == c[i].idle) {
                let may = |t: &Thread| {
                    t.id != next && (!t.on_cpu || t.id == cur) && t.pinned.is_none_or(|p| p == i)
                        && (group_of(t) == ANYONE || core == ANYONE || group_of(t) == core)
                };
                if s.first_ready(0, s.used, may).is_some() {
                    arch::smp::kick(i);
                }
            }
        }
        None => {}
    }
}

/// Byt sidtabellsrot om den nya tråden kör i en annan adressrymd. Under
/// schemaläggarens lås, före registerbytet. Den nya rymden markeras aktiv på
/// den här kärnan innan CR3 byts, och den gamla som lämnad efteråt, så att
/// `AddressSpace::drop` aldrig ser en rymd som inaktiv medan den är laddad.
/// Allokerar inget och släpper ingen `Arc`.
fn switch_address_space(s: &mut Sched, cur: usize, next: usize, me: usize) {
    let ptr = |t: &Thread| t.space.as_ref().map(alloc::sync::Arc::as_ptr);
    if ptr(s.at(cur)) == ptr(s.at(next)) {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if let Some(process) = &s.at(next).process {
        arch::smp::switch_user_domain(process.id, process.foreign());
    }
    let root = match &s.at(next).space {
        Some(sp) => {
            sp.mark_active(me);
            sp.root()
        }
        None => arch::paging::root_phys(),
    };
    // SAFETY: kärnans rot, eller roten i en rymd som hålls vid liv av tråden
    // (som inte kan städas bort medan den är `on_cpu`).
    unsafe { arch::paging::load_root(root) };
    if let Some(sp) = &s.at(cur).space {
        sp.mark_inactive(me);
    }
}

/// Efter ett trådbyte: den gamla tråden är sparad och får väljas igen (eller
/// städas om den är död). Släpper låset.
fn finish_switch() {
    let (s, c) = data();
    let me = arch::cpu_index();
    let prev = c[me].prev;
    if prev != NONE {
        s.at(prev).on_cpu = false;
        c[me].prev = NONE;
    }
    unlock();
}

/// Ta bort döda trådar och frigör deras stackar. Körs med avbrott påslagna
/// (se reglerna överst).
///
/// Ägarskapet för en stack lämnas till `mm::stack::free` bara när tråden är
/// död *och* inte körs på någon kärna: en tråd som just satt sig som död står
/// kvar på sin stack tills `finish_switch` på dess kärna nollställt `on_cpu`.
/// Som extra kontroll får ingen kärna ha tråden som `current` eller `prev`.
pub fn reap() {
    loop {
        let dead = with(|s, c| {
            if s.dead == 0 {
                return None;
            }
            let i = s.live().iter().position(|t| t.as_ref().is_some_and(|t| t.state == State::Dead && !t.on_cpu))?;
            if c.iter().any(|c| c.current == i || c.prev == i) {
                // Ska inte kunna hända: on_cpu och kärnornas pekare är oense.
                // Frigör inte, räkna i stället (testet kräver 0).
                STACK_VIOLATIONS.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            REAPING.fetch_add(1, Ordering::AcqRel);
            s.take(i)
        });
        let Some(mut t) = dead else { return };
        if let Some(stack) = t.stack.take() {
            mm::stack::free(stack);
        }
        // Hela tråden släpps innan räknaren går ned: den kan hålla den sista
        // `Arc<Process>`, och då frigörs adressrymden (sidor och sidtabeller)
        // här. Släpptes den efter `fetch_sub` kunde `wait_threads` på en annan
        // kärna se allt städat medan minnet ännu inte var tillbaka.
        drop(t);
        REAPING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Se `STACK_VIOLATIONS`.
#[cfg(feature = "selftest")]
pub fn stack_violations() -> u64 {
    STACK_VIOLATIONS.load(Ordering::Relaxed)
}

/// Står den nuvarande tråden på en stack som någon kärna kör? (Självtest:
/// kontrollen i `reap` ska svara ja för den egna tråden.)
#[cfg(feature = "selftest")]
pub fn current_is_in_use() -> bool {
    with(|_, c| {
        let me = c[arch::cpu_index()].current;
        c.iter().any(|c| c.current == me)
    })
}

/// Wait (at most `ms` milliseconds) until there are no more than `threads`
/// threads and every ended thread is fully reaped, also those another core
/// is reaping. For tests that measure memory afterwards.
///
/// `threads` is a count taken before the test (`list().len()`), which also
/// holds threads that had ended but were not reaped yet. Reaping those here
/// lowers the count below it, so "no more than" and "none left to reap" is
/// the condition, not an exact count: with an exact count such a test waited
/// out its whole deadline (DOS-195, `caps_smp`). A thread the test leaked is
/// still live, so it still keeps the count above `threads`.
pub fn wait_threads(threads: usize, ms: u64) -> bool {
    let deadline = crate::time::ticks() + ms.div_ceil(1000 / crate::time::HZ);
    loop {
        reap();
        let (n, dead) = with(|s, _| {
            let live = s.live().iter().flatten();
            (live.clone().count(), live.filter(|t| t.state == State::Dead).count())
        });
        if n <= threads && dead == 0 && REAPING.load(Ordering::Acquire) == 0 {
            return true;
        }
        if crate::time::ticks() >= deadline {
            return false;
        }
        // Sov i stället för yield_now: en tomgångstråd som avbröts mitt i
        // `reap` får bara köra igen när den här kärnan inte har annat att
        // göra. Med yield_now skulle vi välja oss själva igen och vänta på den
        // för evigt.
        sleep_ms(10);
    }
}

/// Information om en tråd, för `ps`.
#[derive(Clone, Copy)]
pub struct Info {
    pub id: u64,
    /// The process the thread belongs to; 0 for a kernel thread.
    pub pid: u64,
    pub name: &'static str,
    pub state: State,
    pub ticks: u64,
    pub stack_kib: u64,
    pub cpu: usize,
}

pub fn list() -> Vec<Info> {
    // Allokera före den låsta delen, plats för alla (DOS-011).
    let mut out = Vec::with_capacity(limit());
    with(|s, _| {
        for t in s.live().iter().flatten() {
            out.push(Info { id: t.id, pid: t.process.as_ref().map_or(0, |p| p.id), name: t.name, state: t.state, ticks: t.ticks, stack_kib: t.stack_pages * 4, cpu: t.cpu });
        }
    });
    out
}

/// The processes that have at least one live thread, sorted by id. The
/// references are taken under the scheduler lock (no allocation there: room
/// is reserved first, DOS-011) and deduplicated outside it; dropping the
/// last one, if the process ends meanwhile, also happens outside it.
pub fn processes() -> Vec<alloc::sync::Arc<crate::process::Process>> {
    let mut out = Vec::with_capacity(limit());
    with(|s, _| {
        for t in s.live().iter().flatten() {
            if let Some(p) = &t.process {
                out.push(p.clone());
            }
        }
    });
    out.sort_by_key(|p| p.id);
    out.dedup_by_key(|p| p.id);
    out
}

/// The process with the lowest id above `after` that has a live thread. Without allocating, for who makes memory free.
pub fn next_process(after: u64) -> Option<alloc::sync::Arc<crate::process::Process>> {
    with(|s, _| {
        let processes = s.live().iter().flatten().filter_map(|t| t.process.as_ref());
        processes.filter(|p| p.id > after).min_by_key(|p| p.id).cloned()
    })
}

/// Namnet på tråden som kör på kärna `cpu` just nu.
pub fn current_on(cpu: usize) -> Option<&'static str> {
    with(|s, c| {
        let i = c.get(cpu)?.current;
        if i == NONE { None } else { s.slots[i].as_ref().map(|t| t.name) }
    })
}

/// How many cores run threads, and the ticks that all of them together had nothing to do.
pub fn idle_ticks() -> (u32, u64) {
    with(|s, c| {
        let idle = c.iter().filter(|cpu| cpu.idle != NONE).filter_map(|cpu| s.live()[cpu.idle].as_ref());
        idle.fold((0, 0), |(cores, ticks), t| (cores + 1, ticks + t.ticks))
    })
}

/// Antal trådbyten sedan start.
pub fn switches() -> u64 {
    with(|s, _| s.switches)
}
