// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program's threads. Each is a thread of this process, with its own stack for the runtime.
//!
//! The library has one state for all of them, so one lock goes around it, and a thread that waits
//! gives the lock back first. The library says which threads can go on: whoever has changed
//! something asks it for all that sleep, and wakes those. A wake-up between the question and the
//! sleep is not lost, because a notification stays raised until somebody has waited for it.
//!
//! A thread that runs the program is interrupted instead. It is known to be in the runtime as soon as it has
//! cleared `in_program`, and from then on it touches the program's memory only with the lock.

use super::enter::{self, Area};
use super::host::{Start, at_the_service};
use super::later::Running;
use super::link::{self, CHANGED, GO_ON};
use super::lock::{self, Lock, new_notification};
use super::{Runtime, STACK, STACK_SIZE, fail, heap};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use libtoren::{CopyStart, Deadline, Error, Notification, window};
use linux_image::PAGE;
use toren_linux::{
    Bases, Clock, Exception, Host, HostError, Network, Outcome, Registers, Source, Status,
};

/// What a process can have (docs/ABI.md, `thread_create`).
pub const THREADS: usize = 1024;
/// Between two stacks is a page without memory.
const STRIDE: u64 = STACK_SIZE + PAGE;
const _: () = assert!(STACK + THREADS as u64 * STRIDE <= super::WINDOW.end);
/// `thread_exit` (docs/ABI.md).
pub const LAST_CALL: u32 = 8;

/// The states of a place.
pub const FREE: u32 = 0;
const TAKEN: u32 = 1;
/// The program knows that the thread has ended, and it is on its way out: at the latest when it gets the
/// lock the next time.
const ENDING: u32 = 2;
const SIGKILL: u32 = 9;
/// How soon a thread that runs the program without system calls sees what other programs sent, in
/// nanoseconds. Threads that wait or make calls see it at once.
const POLL: u64 = 20_000_000;
/// For [`Known::asked`]: no interruption is on its way.
const NEVER: u64 = u64::MAX;
/// The flag for one step of a debugger. With it set not even the way back would come to its end.
const SINGLE_STEP: u64 = 1 << 8;

/// Why a thread comes to the runtime.
#[derive(Clone, Copy)]
pub enum Event {
    Syscall,
    /// Because of [`libtoren::thread_interrupt`].
    Interrupt,
    Fault(Exception),
}

/// Room for one thread. Its stack stays mapped for the next one, with its [`Area`] at the end.
#[repr(C)]
pub struct Place {
    /// The program's `rsp` and `rip`, for `last_jump`.
    pub jump: UnsafeCell<[u64; 2]>,
    state: AtomicU32,
    /// The thread runs the program, or is about to.
    in_program: AtomicBool,
}

// SAFETY: a free place belongs to whoever holds the lock, one that is taken to its thread.
unsafe impl Sync for Place {}

pub static PLACES: [Place; THREADS] = [const {
    Place {
        jump: UnsafeCell::new([0; 2]),
        state: AtomicU32::new(FREE),
        in_program: AtomicBool::new(false),
    }
}; THREADS];

/// What the others have to know about a thread. All of it is behind the lock.
#[derive(Clone, Copy)]
struct Known {
    /// The library's number for it.
    key: u32,
    /// The kernel's number for it.
    number: u64,
    /// When the kernel will interrupt it.
    asked: u64,
    /// Raised to wake it. Made for the first thread in this place.
    wake: Option<Notification>,
    /// The place has a stack.
    has_stack: bool,
    /// It sleeps, and nobody has woken it.
    sleeps: bool,
    /// The program has locked itself in, and what the runtime left on the stack of this thread before that has to go.
    must_wipe: bool,
}

const NOBODY: Known = Known {
    key: 0,
    number: 0,
    asked: NEVER,
    wake: None,
    has_stack: false,
    sleeps: false,
    must_wipe: false,
};

pub struct Threads {
    known: Box<[Known]>,
    /// No place from here on is taken.
    used: usize,
    /// The thread that sleeps on the process's notification (`Shared::wake`) instead of its own. One does as
    /// long as any sleeps.
    listener: Option<usize>,
    /// The thread that has the lock.
    current: usize,
    /// For [`Runtime::look_for_all`].
    sources: Vec<Source>,
}

impl Threads {
    /// With the first thread, which has the number `key`.
    pub fn new(key: u32) -> Result<Threads, Error> {
        let mut threads = Threads {
            known: alloc::vec![NOBODY; THREADS].into(),
            used: 1,
            listener: None,
            current: 0,
            sources: Vec::new(),
        };
        threads.known[0] = Known {
            key,
            wake: Some(new_notification()?),
            has_stack: true,
            ..NOBODY
        };
        Ok(threads)
    }

    /// In a copy of the process, where only the current thread went along, and no capabilities.
    pub fn become_copy(&mut self) -> Result<(), Error> {
        LOCK.renew()?;
        link::renew()?;
        self.listener = None;
        for (i, known) in self.known.iter_mut().enumerate() {
            let Known { has_stack, .. } = *known;
            *known = Known {
                has_stack,
                ..NOBODY
            };
            if i == self.current {
                known.wake = Some(new_notification()?);
            } else {
                PLACES[i].state.store(FREE, Ordering::Relaxed);
                PLACES[i].in_program.store(false, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// Where a copy of this process starts. It goes on as the current thread.
    pub fn copy_start(&self) -> CopyStart {
        let area = area(self.current);
        // SAFETY: the area is this thread's, and nothing has a reference to this part of it.
        unsafe { (*area).save_vectors() };
        CopyStart {
            entry: enter::copy_entry as *const () as u64,
            stack: stack_end(self.current),
            arg: area as u64,
        }
    }

    /// The current thread's base addresses were changed.
    pub fn set_bases(&self, bases: Bases) {
        // SAFETY: the area is this thread's, and nothing has a reference to this part of it.
        unsafe { (*area(self.current)).bases = bases };
    }

    /// Start a thread that is like the calling one but for these values, and has the number `key` for the
    /// library. It runs when the lock is free.
    pub fn start(
        &mut self,
        key: u32,
        registers: &Registers,
        bases: Bases,
    ) -> Result<u32, HostError> {
        loop {
            let state = |i: usize| PLACES[i].state.load(Ordering::Acquire);
            // A thread that has left its place still counts for the kernel until it is gone.
            let is_gone =
                |i: usize| libtoren::thread_interrupt(self.known[i].number, NEVER).is_err();
            if let Some(free) = (0..THREADS).find(|&i| state(i) == FREE && is_gone(i)) {
                let started = self.start_in(free, key, registers, bases);
                return started.map(|()| key).map_err(|_| HostError::NoMemory);
            }
            if (0..THREADS).all(|i| state(i) == TAKEN) {
                return Err(HostError::NoMemory);
            }
            let _ = libtoren::yield_now();
        }
    }

    fn start_in(
        &mut self,
        i: usize,
        key: u32,
        registers: &Registers,
        bases: Bases,
    ) -> Result<(), Error> {
        let (place, known) = (&PLACES[i], &mut self.known[i]);
        let stack = stack(i);
        if !known.has_stack {
            // SAFETY: nothing else uses this part of the window. It is mapped only here, and only once.
            unsafe { libtoren::mem_map(stack, STACK_SIZE, heap::MAP_WRITE | heap::MAP_ON_DEMAND)? };
            known.has_stack = true;
        }
        if known.wake.is_none() {
            known.wake = Some(new_notification()?);
        }
        let area = area(i);
        // SAFETY: the place is free and the lock is held.
        unsafe {
            prepare(area, i, *registers, bases);
            (*area).save_vectors();
        }
        place.state.store(TAKEN, Ordering::Release);
        let entry = enter::thread_entry as *const () as u64;
        // SAFETY: the area is ready, and the stack belongs to this place.
        let new = unsafe { libtoren::thread_create(entry, stack_end(i), area as u64) };
        let number = match new {
            Ok(number) => number,
            Err(e) => {
                place.state.store(FREE, Ordering::Release);
                return Err(e);
            }
        };
        self.used = self.used.max(i + 1);
        *known = Known {
            key,
            number,
            asked: NEVER,
            sleeps: false,
            must_wipe: false,
            ..*known
        };
        Ok(())
    }

    /// End all threads but the current one. When this returns, none of them runs the program any
    /// more, and none will touch its memory: each leaves when it gets the lock.
    pub fn end_others(&mut self, all: Notification) {
        let others =
            |i: &usize| *i != self.current && PLACES[*i].state.load(Ordering::Relaxed) == TAKEN;
        let others: Vec<usize> = (0..THREADS).filter(others).collect();
        for &i in &others {
            PLACES[i].state.store(ENDING, Ordering::Relaxed);
            if self.known[i].sleeps {
                self.wake(i, all);
            }
        }
        for &i in &others {
            while PLACES[i].in_program.load(Ordering::Acquire) {
                // Until it gets there: it can have been on its way to the program the last time.
                let _ = libtoren::thread_interrupt(self.known[i].number, 0);
                let _ = libtoren::yield_now();
            }
        }
    }

    /// The place of the thread that has the lock.
    pub fn current(&self) -> usize {
        self.current
    }

    /// Whether the program has no other thread than the current one.
    pub fn has_one(&self) -> bool {
        let mut others = (0..self.used).filter(|place| *place != self.current);
        others.all(|place| PLACES[place].state.load(Ordering::Acquire) == FREE)
    }

    /// Whether no thread but the current one is left, also for the kernel. Waits for those that have left their place.
    pub fn are_others_gone(&self) -> bool {
        if !self.has_one() {
            return false;
        }
        for i in (0..THREADS).filter(|i| *i != self.current) {
            while !self.is_gone(i) {
                let _ = libtoren::yield_now();
            }
        }
        true
    }

    /// Whether the last thread in this place is gone, also for the kernel.
    fn is_gone(&self, i: usize) -> bool {
        // Most places never had a thread. The kernel gives none of ours the number 0.
        let number = self.known[i].number;
        PLACES[i].state.load(Ordering::Acquire) == FREE
            && (number == 0 || libtoren::thread_interrupt(number, NEVER).is_err())
    }

    /// Let every other thread wipe its stack the next time that it has the lock ([`Threads::wipe_own_stack`]), and see to it
    /// that this is soon.
    fn ask_to_wipe(&mut self, all: Notification) {
        for i in 0..THREADS {
            if i == self.current || PLACES[i].state.load(Ordering::Relaxed) != TAKEN {
                continue;
            }
            self.known[i].must_wipe = true;
            if self.known[i].sleeps {
                self.wake(i, all);
            }
        }
    }

    /// Whether every other thread has done that or is gone. Drops the stacks of those that are gone.
    fn all_are_wiped(&mut self) -> Result<bool, Error> {
        let mut all = true;
        for i in (0..THREADS).filter(|i| *i != self.current) {
            if PLACES[i].state.load(Ordering::Acquire) == TAKEN {
                all &= !self.known[i].must_wipe;
                if self.known[i].must_wipe && PLACES[i].in_program.load(Ordering::Acquire) {
                    // Until it gets there: it can have been on its way to the program the last time.
                    let _ = libtoren::thread_interrupt(self.known[i].number, 0);
                    self.known[i].asked = 0;
                }
            } else if !self.is_gone(i) {
                all = false;
            } else if core::mem::take(&mut self.known[i].has_stack) {
                // SAFETY: mapped by `start_in`, and nobody runs on it any more.
                unsafe { libtoren::mem_unmap(stack(i), STACK_SIZE)? };
            }
        }
        Ok(all)
    }

    /// Drop what is on the current thread's stack below here, from calls that are over.
    #[inline(never)]
    fn wipe_own_stack(&mut self) -> Result<(), Error> {
        self.known[self.current].must_wipe = false;
        let start = stack(self.current);
        let here: u64;
        // SAFETY: reads a register.
        unsafe { core::arch::asm!("mov {}, rsp", out(reg) here, options(nomem, nostack)) };
        // What the calls below need, which only have numbers on it.
        let end = (here - here % PAGE).saturating_sub(PAGE).max(start);
        if end > start {
            let flags = heap::MAP_WRITE | heap::MAP_ON_DEMAND;
            // SAFETY: nothing is there that is still used: this function and what it calls are above `end`.
            unsafe {
                libtoren::mem_unmap(start, end - start)?;
                libtoren::mem_map(start, end - start, flags)?;
            }
        }
        // SAFETY: from there to below what this function can have there itself, which is nothing now.
        unsafe {
            core::arch::asm!(
                "mov rcx, rsp",
                "sub rcx, 128",
                "sub rcx, rdi",
                "cld",
                "rep stosb",
                inout("rdi") end => _,
                in("al") 0u8,
                out("rcx") _,
            );
        }
        Ok(())
    }

    /// `all` is the process's notification.
    fn wake(&mut self, place: usize, all: Notification) {
        self.known[place].sleeps = false;
        let wake = if self.listener == Some(place) {
            Some(all)
        } else {
            self.known[place].wake
        };
        if let Some(wake) = wake {
            let _ = wake.signal(GO_ON);
        }
    }

    /// The kernel shall interrupt the thread in `place` at `time`.
    fn interrupt(&mut self, place: usize, time: u64) {
        let Known { number, asked, .. } = &mut self.known[place];
        if *asked != time && libtoren::thread_interrupt(*number, time).is_ok() {
            *asked = time;
        }
    }
}

pub fn stack(place: usize) -> u64 {
    window(STACK) + place as u64 * STRIDE
}

/// Where the stack of `place` begins, below the area.
pub fn stack_end(place: usize) -> u64 {
    stack(place) + STACK_SIZE - size_of::<Area>() as u64
}

fn area(place: usize) -> *mut Area {
    stack_end(place) as *mut Area
}

// The memory above it is mapped, and both are aligned to 16 bytes.
const _: () = assert!(size_of::<Area>().is_multiple_of(64) && align_of::<Area>() == 64);

/// # Safety
/// Nothing else uses `area`, which belongs to `place`.
unsafe fn prepare(area: *mut Area, place: usize, registers: Registers, bases: Bases) {
    // SAFETY: from the contract. The memory is mapped, and its first use is here.
    unsafe {
        area.write(Area::EMPTY);
        (*area).registers = registers;
        (*area).stack = stack_end(place);
        (*area).itself = area as u64;
        (*area).place = place;
        (*area).last_jump = enter::last_jump(place);
        (*area).jump = PLACES[place].jump.get() as u64;
        (*area).bases = bases;
    }
}

/// The library's state, for one thread at a time.
static LOCK: Lock<Runtime> = Lock::empty();
type Guard = lock::Guard<'static, Runtime>;

/// Start the program in this process's first thread, which runs on the stack of the first place.
pub fn run(runtime: Runtime, registers: Registers) -> Error {
    // SAFETY: there is no other thread yet.
    if let Err(e) = link::renew().and_then(|()| unsafe { LOCK.fill(runtime) }) {
        return e;
    }
    PLACES[0].state.store(TAKEN, Ordering::Relaxed);
    let area = area(0);
    // SAFETY: there is no other thread yet, and this one takes the first place.
    let Err(e) = unsafe {
        prepare(area, 0, registers, Bases::default());
        enter::program(area)
    };
    e
}

/// The first thread is about to run the program. The kernel's number for it is `number`.
pub fn first_starts(number: u64) {
    let mut runtime = LOCK.take();
    runtime.host.threads.known[0].number = number;
    runtime.go(0);
}

/// In a copy of the process: go on for the thread in `place`, which had the lock and asked for the copy
/// ([`super::host::Toren::copy`]). `registers` are the program's.
pub fn go_on(place: usize, number: u64, registers: &mut Registers) {
    // SAFETY: it is taken in the copy too, and the guard of it is on the stack that was left.
    let mut runtime = unsafe { LOCK.taken() };
    let Runtime {
        host,
        process,
        reported,
    } = &mut *runtime;
    let Some(start) = host.start.take() else {
        fail("a copy of the program has nothing to do");
    };
    let pid = start.pid();
    let sockets = match &start {
        Start::Child { .. } => process.sockets(),
        Start::Program(_, spawn) => spawn.sockets(),
    };
    if let Err(e) = host.become_copy(&start, &sockets) {
        fail(&alloc::format!(
            "a copy of the program cannot start ({e:?})"
        ));
    }
    *reported = process.unsupported().collect();
    let known = &mut host.threads.known[place];
    (known.key, known.number) = (pid, number);
    // SAFETY: the area is this thread's, and nothing has a reference to this part of it.
    let fs = unsafe { (*area(place)).bases.fs };
    let mut outcome = Outcome::Continue;
    match start {
        Start::Child { .. } => {
            // SAFETY: the runtime does not use FS.
            if unsafe { libtoren::thread_set_base(0, fs) }.is_err() {
                fail("a copy of the program cannot start");
            }
            if host.map_files().is_err() {
                fail("a copy of the program cannot have the files that it maps");
            }
            host.will_lock |= process.new_namespaces().users;
            *process = process.child(host, pid, registers);
        }
        Start::Program(_, spawn) => {
            host.clear();
            (*process, *registers, outcome) = spawn.start(host);
        }
    }
    if let Outcome::Killed(signal) = outcome {
        runtime.killed(signal);
    }
    registers.rflags &= !SINGLE_STEP;
    runtime.go(place);
}

/// A new thread must not run before the call that started it is over.
pub fn wait_for_start(place: usize) {
    let mut runtime = take(place);
    runtime.go(place);
}

/// The lock, for the thread in `place`. Does not return if the thread has ended meanwhile.
fn take(place: usize) -> Guard {
    arrive(LOCK.take(), place)
}

/// The thread in `place` has just got the lock.
fn arrive(mut runtime: Guard, place: usize) -> Guard {
    if PLACES[place].state.load(Ordering::Relaxed) == ENDING {
        leave(runtime, place);
    }
    runtime.host.threads.current = place;
    if runtime.host.threads.known[place].must_wipe {
        wipe_own_stack(&mut runtime);
    }
    runtime
}

fn leave(mut runtime: Guard, place: usize) -> ! {
    runtime.host.jobs.forget(place);
    runtime.wake_others();
    drop(runtime);
    // SAFETY: the library does not know the thread any more, and nothing here has a destructor that
    // matters.
    unsafe { enter::leave(&PLACES[place].state) }
}

/// The thread in `place` has left the program. Returns when it can go on.
pub fn answer(place: usize, registers: &mut Registers, mut event: Event) {
    PLACES[place].in_program.store(false, Ordering::Release);
    let mut runtime = take(place);
    let key = runtime.host.threads.known[place].key;
    if let Event::Interrupt = event {
        runtime.host.threads.known[place].asked = NEVER;
    }
    runtime.look();
    loop {
        let Runtime { process, host, .. } = &mut *runtime;
        let mut outcome = match event {
            Event::Syscall => process.syscall(host, key, registers),
            Event::Interrupt => process.interrupt(host, key, registers),
            Event::Fault(exception) if host.restore(&exception) => Outcome::Continue,
            Event::Fault(exception) => process.exception(host, key, registers, exception),
        };
        if outcome == Outcome::Fork {
            outcome = runtime.fork(registers);
        } else if outcome == Outcome::Spawn {
            outcome = runtime.spawn(registers);
        }
        match outcome {
            Outcome::Continue if runtime.process.must_stop(key) => event = Event::Interrupt,
            Outcome::Continue => break,
            Outcome::Wait => {
                runtime = if let Some(job) = runtime.host.jobs.take(place) {
                    run_outside(runtime, place, job)
                } else if core::mem::take(&mut runtime.host.jobs.is_busy) {
                    // For no longer than one question. The other thread needs the lock to go on.
                    runtime.host.shared.flush();
                    drop(runtime);
                    let _ = libtoren::yield_now();
                    take(place)
                } else {
                    wait(runtime, place, key)
                }
            }
            Outcome::Stop => {
                event = Event::Interrupt;
                runtime = wait(runtime, place, key);
            }
            Outcome::Exit(status) => runtime.exit(status),
            Outcome::Killed(signal) => {
                if runtime.is_first()
                    && let Event::Fault(_) = event
                {
                    // Reported like the fault of any other program. Nobody gets the lock any more.
                    runtime.finish(Status::Killed(signal));
                    libtoren::end_with_fault();
                }
                runtime.killed(signal)
            }
            // The library makes no second one before the program went on.
            Outcome::Fork | Outcome::Spawn => fail("two copies in one system call"),
            Outcome::EndThread => {
                PLACES[place].state.store(ENDING, Ordering::Relaxed);
                leave(runtime, place)
            }
        }
    }
    runtime.host.jobs.forget(place);
    let yields = core::mem::take(&mut runtime.host.yields);
    if core::mem::take(&mut runtime.host.must_wipe) {
        runtime = wipe_stacks(runtime, place);
    } else {
        runtime = arrive(ask_outside(runtime, false), place);
    }
    registers.rflags &= !SINGLE_STEP;
    runtime.go(place);
    drop(runtime);
    if yields {
        let _ = libtoren::yield_now();
    }
}

/// The program goes on as one that is not trusted with what the runtime did for it before. So nothing of that stays on the
/// stacks when the thread in `place` returns to it. All else that the runtime has is wiped when it is given back.
///
/// Other threads still run the program meanwhile, each until it is interrupted. That is no gap: the lock counts from when
/// the call returns, and by then all of them have wiped their stacks.
fn wipe_stacks(mut runtime: Guard, place: usize) -> Guard {
    let all = runtime.host.shared.wake();
    runtime.host.threads.ask_to_wipe(all);
    loop {
        match runtime.host.threads.all_are_wiped() {
            Ok(true) => break,
            Ok(false) => {}
            Err(_) => fail("a program that wanted to lock itself in could not"),
        }
        // They need the lock, also those that the program knows to be gone, on their way out.
        drop(runtime);
        let _ = libtoren::yield_now();
        runtime = take(place);
    }
    wipe_own_stack(&mut runtime);
    runtime
}

fn wipe_own_stack(runtime: &mut Guard) {
    if runtime.host.threads.wipe_own_stack().is_err() {
        fail("a program that wanted to lock itself in could not");
    }
}

/// Let the others go on while `job` runs. What has changed until now they hear as soon as anybody gives the lock back at the
/// end of a call: this thread soon does.
fn run_outside(mut runtime: Guard, place: usize, mut job: Running) -> Guard {
    // What this thread did must not wait for what another one asks: nobody would know that it is not done yet.
    runtime.host.shared.flush();
    drop(runtime);
    job.run();
    let mut runtime = LOCK.take();
    runtime.host.jobs.done(place, job);
    arrive(runtime, place)
}

/// What [`Runtime::wake_others`] would ask the service, asked while the others go on. It has to be called after this, or
/// [`Runtime::look_for_all`]: until then whoever needs to know whether a thread can go on leaves that to this one. `all`: also
/// tell the service what can wait.
fn ask_outside(mut runtime: Guard, all: bool) -> Guard {
    let host = &mut runtime.host;
    if host.threads.has_one() || host.shared.is_alone() {
        return runtime;
    }
    if host.shared.member.is_away() {
        if !all && !host.shared.member.has_to_tell() {
            // That one looks for all when it has its answer.
            return runtime;
        }
        // It has, but maybe the lock only after this one's question. So the threads that it is about are woken here.
        host.shared.member.settle();
        runtime.wake_known();
    }
    let member = &runtime.host.shared.member;
    if !all && !member.has_to_tell() && !member.has_news_to_ask() {
        // Only a thread that goes to sleep waits for something new.
        return runtime;
    }
    let Some((asking, turn)) = runtime.start_look(all) else {
        return runtime;
    };
    drop(runtime);
    asking.run();
    runtime = LOCK.take();
    runtime.host.shared.member.settle_turn(turn);
    runtime
}

/// Sleep, without the lock, until the thread can go on. The library has just said that it cannot now.
fn wait(mut runtime: Guard, place: usize, key: u32) -> Guard {
    loop {
        let deadline = runtime.process.wakes_at(key).min(runtime.host.deadline);
        runtime.process.set_sleeps(key, true);
        let threads = &mut runtime.host.threads;
        threads.known[place].sleeps = true;
        let listens = threads.listener.is_none();
        if listens {
            threads.listener = Some(place);
        }
        // Then it can take long until the next question. The answer can say what this thread waits for.
        runtime = ask_outside(runtime, true);
        runtime.host.shared.member.flush();
        runtime.wake_others();
        let wake = if listens {
            Some(runtime.host.shared.wake())
        } else {
            runtime.host.threads.known[place].wake
        };
        drop(runtime);
        let mut bits = 0;
        if let Some(wake) = wake {
            let woken = wake.wait(match deadline {
                u64::MAX => Deadline::Never,
                at => Deadline::At(at),
            });
            bits = woken.unwrap_or(0);
        }
        runtime = LOCK.take();
        if listens {
            runtime.host.shared.note(bits);
            runtime.host.net.note(bits);
            let mut known = runtime.host.threads.known.iter().enumerate();
            if bits & CHANGED != 0 && known.any(|(i, known)| i != place && known.sleeps) {
                // It counts as one that sleeps and listens until this is over, so that no other one is woken to listen.
                runtime.host.threads.current = place;
                runtime = ask_outside(runtime, false);
            }
        }
        runtime.process.set_sleeps(key, false);
        let threads = &mut runtime.host.threads;
        threads.known[place].sleeps = false;
        if listens {
            threads.listener = None;
        }
        if PLACES[place].state.load(Ordering::Relaxed) == ENDING {
            leave(runtime, place);
        }
        threads.current = place;
        if threads.known[place].must_wipe {
            wipe_own_stack(&mut runtime);
        }
        runtime.look();
        // If it is the only one that sleeps, its call asks what is new. So one question less.
        let is_for_it = bits & CHANGED != 0 && !runtime.process.waits_for(key).is_empty();
        let mut known = runtime.host.threads.known.iter();
        if is_for_it && !known.any(|known| known.sleeps) {
            return runtime;
        }
        runtime.look_for_all(Some(key));
        if runtime.can_continue(key) {
            return runtime;
        }
    }
}

impl Runtime {
    fn look(&mut self) {
        // A thread that listens hears it itself, and must not miss what it is woken with.
        if self.host.threads.listener.is_none() {
            let bits = self.host.shared.look();
            self.host.net.note(bits);
        }
        self.process.look(&mut self.host);
    }

    /// A copy of the process for the program's new child.
    fn fork(&mut self, registers: &mut Registers) -> Outcome {
        let Runtime { process, host, .. } = self;
        let new = process.new_namespaces();
        let child = host
            .shared
            .fork(process.holds(), new, process.shares_folder())
            .and_then(|(pid, place)| {
                let network = !new.network;
                host.copy(place, Start::Child { pid, network }, process.sockets())
                    .inspect_err(|_| host.shared.undo_fork(pid, place))
                    .map(|()| pid)
            });
        process.forked(host, registers, child)
    }

    /// The child that borrowed the memory gets a process of its own: a copy of this one, in which
    /// the other program replaces everything. It is too late to tell it if that fails, so it ends then.
    fn spawn(&mut self, registers: &mut Registers) -> Outcome {
        let Runtime { process, host, .. } = self;
        let Some(spawn) = process.take_spawn() else {
            fail("no program to start");
        };
        let pid = host.shared.member.pid();
        let sockets = spawn.kept_sockets();
        match host.shared.member.move_out(spawn.holds()) {
            Ok(place) => {
                let held = spawn.sockets();
                let start = Start::Program(pid, Box::new(spawn));
                if host.copy(place, start, sockets).is_err() {
                    host.shared.lost(place);
                }
                held.into_iter().for_each(|id| host.net.release(id));
            }
            Err(_) => {
                spawn.give_up(host);
                host.shared.member.end(Status::Killed(SIGKILL));
            }
        }
        process.resume(host, registers)
    }

    /// The thread in `place` goes on in the program when the lock is given back.
    fn go(&mut self, place: usize) {
        PLACES[place].in_program.store(true, Ordering::Release);
        self.wake_others();
    }

    fn can_continue(&mut self, key: u32) -> bool {
        self.process.can_continue(&mut self.host, key)
    }

    /// Wake every thread that has something to do now, and interrupt those that run the program and have to
    /// do something else. Before the lock is given back.
    fn wake_others(&mut self) {
        let member = &self.host.shared.member;
        if member.is_away() && !member.has_to_tell() {
            // The thread that asks does this again when it has the answer.
            self.wake_known();
            return;
        }
        loop {
            self.look_for_all(None);
            let some_sleep = self.wake_ready();
            self.host.shared.flush();
            // What other programs did meanwhile can be what one of them waits for.
            if !some_sleep || !self.host.shared.member.has_news() {
                return;
            }
        }
    }

    /// Ask the service about everything that the threads that sleep wait for, and the thread `also`. It says when
    /// something changes, so usually there is nothing to ask.
    fn look_for_all(&mut self, also: Option<u32>) {
        let sources = self.sources(also);
        self.host.shared.member.look(&sources);
        self.host.threads.sources = sources;
    }

    /// What the service knows of it. To be put back in `threads.sources`: it is made after every call, so its memory stays.
    fn sources(&mut self, also: Option<u32>) -> Vec<Source> {
        let also = also.map_or(&[][..], |key| self.process.waits_for(key));
        let sources = self.process.sleepers_wait_for().chain(also).copied();
        let mut kept = core::mem::take(&mut self.host.threads.sources);
        kept.clear();
        kept.extend(sources.filter(at_the_service));
        kept
    }

    /// The first question of [`Runtime::look_for_all`], for [`ask_outside`].
    fn start_look(&mut self, all: bool) -> Option<(link::Asking, u64)> {
        let sources = self.sources(None);
        let asking = self.host.shared.member.start(&sources, all);
        self.host.threads.sources = sources;
        asking
    }

    /// As [`Runtime::wake_others`], without a question: what the service says only counts if it is here.
    fn wake_known(&mut self) {
        self.host.shared.member.only_known(true);
        self.wake_ready();
        self.host.shared.member.only_known(false);
    }

    /// Returns whether some still sleep.
    fn wake_ready(&mut self) -> bool {
        // A new time to look again is for all: each of them has to sleep shorter.
        let all = core::mem::take(&mut self.host.deadline_is_new);
        let notification = self.host.shared.wake();
        let mut listened = self.host.threads.listener.is_some();
        let mut some_sleep = false;
        let deadline = self.host.deadline;
        // A thread that listens hears of signals at once.
        let polls = !listened && !self.host.shared.is_alone();
        let now = if polls {
            self.host.now(Clock::Monotonic)
        } else {
            0
        };
        let ready = self.process.who_can_continue(&mut self.host);
        let mut used = 0;
        for place in 0..self.host.threads.used {
            let Known {
                key, sleeps, asked, ..
            } = self.host.threads.known[place];
            if PLACES[place].state.load(Ordering::Relaxed) != TAKEN {
                continue;
            }
            used = place + 1;
            if PLACES[place].in_program.load(Ordering::Relaxed) {
                let time = if self.process.must_stop(key) {
                    0
                } else if polls && (asked == NEVER || asked <= now) {
                    deadline.min(now.saturating_add(POLL))
                } else if polls {
                    deadline.min(asked)
                } else {
                    deadline
                };
                self.host.threads.interrupt(place, time);
            }
            if !sleeps {
                continue;
            }
            // Somebody has to listen when the one that did goes on.
            let is_next = !listened;
            if all || is_next || ready.contains(&key) {
                listened = true;
                self.process.set_sleeps(key, false);
                self.host.threads.wake(place, notification);
            } else {
                some_sleep = true;
            }
        }
        self.host.threads.used = used;
        some_sleep
    }
}
