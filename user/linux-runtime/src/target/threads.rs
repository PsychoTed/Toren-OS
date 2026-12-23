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
use super::host::Start;
use super::link::CHANGED;
use super::{Runtime, STACK, STACK_SIZE, fail, heap};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use libtoren::{CopyStart, Deadline, Error, Handle, Notification, window};
use linux_image::PAGE;
use toren_linux::{Bases, Exception, HostError, Outcome, Registers, Status};

/// What a process can have (docs/ABI.md, `thread_create`).
pub const THREADS: usize = 16;
/// A thread that has left its place still counts for the kernel for a moment. So long a new one tries
/// again, in nanoseconds.
const PATIENCE: u64 = 100_000_000;
/// Between two stacks is a page without memory.
const STRIDE: u64 = STACK_SIZE + PAGE;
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

/// Room for one thread. Its stack stays mapped for the next one.
#[repr(C)]
pub struct Place {
    pub area: UnsafeCell<Area>,
    state: AtomicU32,
    /// The thread runs the program, or is about to.
    in_program: AtomicBool,
}

// SAFETY: a free place belongs to whoever holds the lock, one that is taken to its thread.
unsafe impl Sync for Place {}

pub static PLACES: [Place; THREADS] = [const {
    Place {
        area: UnsafeCell::new(Area::EMPTY),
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
}

const NOBODY: Known = Known {
    key: 0,
    number: 0,
    asked: NEVER,
    wake: None,
    has_stack: false,
    sleeps: false,
};

/// One that stays as long as the process.
fn new_notification() -> Result<Notification, Error> {
    let new = Notification::create()?;
    let notification = Notification(new.handle());
    core::mem::forget(new);
    Ok(notification)
}

pub struct Threads {
    known: [Known; THREADS],
    /// The thread that sleeps on the process's notification (`Shared::wake`) instead of its own. One does as
    /// long as any sleeps.
    listener: Option<usize>,
    /// The thread that has the lock.
    current: usize,
}

impl Threads {
    /// With the first thread, which has the number `key`.
    pub fn new(key: u32) -> Result<Threads, Error> {
        let mut threads = Threads {
            known: [NOBODY; THREADS],
            listener: None,
            current: 0,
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
        LOCK.waiters
            .store(new_notification()?.0.raw(), Ordering::Relaxed);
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
        let area = PLACES[self.current].area.get();
        // SAFETY: the area is this thread's, and nothing has a reference to this part of it.
        unsafe { (*area).save_vectors() };
        CopyStart {
            entry: enter::copy_entry as *const () as u64,
            stack: stack(self.current) + STACK_SIZE,
            arg: area as u64,
        }
    }

    /// The current thread's base addresses were changed.
    pub fn set_bases(&self, bases: Bases) {
        // SAFETY: the area is this thread's, and nothing has a reference to this part of it.
        unsafe { (*PLACES[self.current].area.get()).bases = bases };
    }

    /// Start a thread that is like the calling one but for these values, and has the number `key` for the
    /// library. It runs when the lock is free.
    pub fn start(
        &mut self,
        key: u32,
        registers: &Registers,
        bases: Bases,
    ) -> Result<u32, HostError> {
        let mut deadline = None;
        loop {
            let state = |place: &Place| place.state.load(Ordering::Acquire);
            if let Some(free) = PLACES.iter().position(|place| state(place) == FREE) {
                match self.start_in(free, key, registers, bases) {
                    Err(Error::NoMemory) => {}
                    Err(_) => return Err(HostError::NoMemory),
                    Ok(()) => return Ok(key),
                }
                let now = libtoren::clock_get().unwrap_or(u64::MAX);
                if now >= *deadline.get_or_insert(now.saturating_add(PATIENCE)) {
                    return Err(HostError::NoMemory);
                }
            } else if !PLACES.iter().any(|place| state(place) == ENDING) {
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
        let area = place.area.get();
        // SAFETY: the place is free and the lock is held.
        unsafe {
            prepare(area, i, *registers, bases);
            (*area).save_vectors();
        }
        place.state.store(TAKEN, Ordering::Release);
        let entry = enter::thread_entry as *const () as u64;
        // SAFETY: the area is ready, and the stack belongs to this place.
        let new = unsafe { libtoren::thread_create(entry, stack + STACK_SIZE, area as u64) };
        let number = match new {
            Ok(number) => number,
            Err(e) => {
                place.state.store(FREE, Ordering::Release);
                return Err(e);
            }
        };
        *known = Known {
            key,
            number,
            asked: NEVER,
            sleeps: false,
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

    /// `all` is the process's notification.
    fn wake(&mut self, place: usize, all: Notification) {
        self.known[place].sleeps = false;
        let wake = if self.listener == Some(place) {
            Some(all)
        } else {
            self.known[place].wake
        };
        if let Some(wake) = wake {
            let _ = wake.signal(CHANGED);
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

fn stack(place: usize) -> u64 {
    window(STACK) + place as u64 * STRIDE
}

/// # Safety
/// Nothing else uses `area`, which belongs to `place`.
unsafe fn prepare(area: *mut Area, place: usize, registers: Registers, bases: Bases) {
    // SAFETY: from the contract.
    unsafe {
        (*area).registers = registers;
        (*area).stack = stack(place) + STACK_SIZE;
        (*area).itself = area as u64;
        (*area).place = place;
        (*area).last_jump = enter::last_jump(place);
        (*area).bases = bases;
    }
}

/// The library's state, for one thread at a time.
struct Lock {
    /// 0: free, 1: taken, 2: taken, and somebody may wait for it.
    busy: AtomicU32,
    /// The notification that they wait for.
    waiters: AtomicU32,
    runtime: UnsafeCell<Option<Runtime>>,
}

// SAFETY: `runtime` is only touched by the thread that has the lock.
unsafe impl Sync for Lock {}

static LOCK: Lock = Lock {
    busy: AtomicU32::new(0),
    waiters: AtomicU32::new(0),
    runtime: UnsafeCell::new(None),
};

impl Lock {
    fn waiters(&self) -> Option<Notification> {
        let handle = Handle::from_raw(self.waiters.load(Ordering::Relaxed));
        handle.ok().map(Notification)
    }

    fn take(&self) -> Guard {
        let free = self
            .busy
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed);
        if free.is_err() {
            // Whoever gives the lock back after this wakes one, which does the same for the next.
            while self.busy.swap(2, Ordering::Acquire) != 0 {
                if let Some(waiters) = self.waiters() {
                    let _ = waiters.wait(Deadline::Never);
                }
            }
        }
        Guard
    }
}

/// The lock is taken, and given back when this is dropped.
struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        if LOCK.busy.swap(0, Ordering::Release) == 2
            && let Some(waiters) = LOCK.waiters()
        {
            let _ = waiters.signal(1);
        }
    }
}

impl Deref for Guard {
    type Target = Runtime;

    fn deref(&self) -> &Runtime {
        // SAFETY: this thread has the lock.
        match unsafe { &*LOCK.runtime.get() } {
            Some(runtime) => runtime,
            None => fail("no program"),
        }
    }
}

impl DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut Runtime {
        // SAFETY: this thread has the lock.
        match unsafe { &mut *LOCK.runtime.get() } {
            Some(runtime) => runtime,
            None => fail("no program"),
        }
    }
}

/// Start the program in this process's first thread, which runs on the stack of the first place.
pub fn run(runtime: Runtime, registers: Registers) -> Error {
    let waiters = match new_notification() {
        Ok(waiters) => waiters,
        Err(e) => return e,
    };
    LOCK.waiters.store(waiters.0.raw(), Ordering::Relaxed);
    PLACES[0].state.store(TAKEN, Ordering::Relaxed);
    let area = PLACES[0].area.get();
    // SAFETY: there is no other thread yet, and this one takes the first place.
    let Err(e) = unsafe {
        *LOCK.runtime.get() = Some(runtime);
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
    // It is taken in the copy too.
    let mut runtime = Guard;
    let Runtime {
        host,
        process,
        reported,
    } = &mut *runtime;
    let Some(start) = host.start.take() else {
        fail("a copy of the program has nothing to do");
    };
    let pid = start.pid();
    if let Err(e) = host.become_copy(pid) {
        fail(&alloc::format!(
            "a copy of the program cannot start ({e:?})"
        ));
    }
    *reported = process.unsupported().collect();
    let known = &mut host.threads.known[place];
    (known.key, known.number) = (pid, number);
    // SAFETY: the area is this thread's, and nothing has a reference to this part of it.
    let fs = unsafe { (*PLACES[place].area.get()).bases.fs };
    let mut outcome = Outcome::Continue;
    match start {
        Start::Child(_) => {
            // SAFETY: the runtime does not use FS.
            if unsafe { libtoren::thread_set_base(0, fs) }.is_err() {
                fail("a copy of the program cannot start");
            }
            if host.map_files().is_err() {
                fail("a copy of the program cannot have the files that it maps");
            }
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
    let mut runtime = LOCK.take();
    if PLACES[place].state.load(Ordering::Relaxed) == ENDING {
        leave(runtime, place);
    }
    runtime.host.threads.current = place;
    runtime
}

fn leave(mut runtime: Guard, place: usize) -> ! {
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
            Outcome::Wait => runtime = wait(runtime, place, key),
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
    registers.rflags &= !SINGLE_STEP;
    let yields = core::mem::take(&mut runtime.host.yields);
    runtime.go(place);
    drop(runtime);
    if yields {
        let _ = libtoren::yield_now();
    }
}

/// Sleep, without the lock, until the thread can go on.
fn wait(mut runtime: Guard, place: usize, key: u32) -> Guard {
    loop {
        if runtime.can_continue(key) {
            return runtime;
        }
        let deadline = runtime.process.wakes_at(key).min(runtime.host.deadline);
        let threads = &mut runtime.host.threads;
        threads.known[place].sleeps = true;
        let listens = threads.listener.is_none();
        if listens {
            threads.listener = Some(place);
        }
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
        }
        let threads = &mut runtime.host.threads;
        threads.known[place].sleeps = false;
        if listens {
            threads.listener = None;
        }
        if PLACES[place].state.load(Ordering::Relaxed) == ENDING {
            leave(runtime, place);
        }
        threads.current = place;
        runtime.look();
    }
}

impl Runtime {
    fn look(&mut self) {
        // A thread that listens hears it itself, and must not miss what it is woken with.
        if self.host.threads.listener.is_none() {
            self.host.shared.look();
        }
        self.process.look(&mut self.host);
    }

    /// A copy of the process for the program's new child.
    fn fork(&mut self, registers: &mut Registers) -> Outcome {
        let Runtime { process, host, .. } = self;
        let child = host.shared.fork(process.holds()).and_then(|(pid, place)| {
            host.copy(place, Start::Child(pid))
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
        match host.shared.member.move_out(spawn.holds()) {
            Ok(place) => {
                if host
                    .copy(place, Start::Program(pid, Box::new(spawn)))
                    .is_err()
                {
                    host.shared.lost(place);
                }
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
        loop {
            let sleeps = self.wake_ready();
            if !sleeps {
                return self.host.shared.flush();
            }
            // What other programs did meanwhile can be what one of them waits for.
            if !self.host.shared.listen() {
                return;
            }
        }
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
            libtoren::clock_get().unwrap_or(0)
        } else {
            0
        };
        for place in 0..THREADS {
            let Known {
                key, sleeps, asked, ..
            } = self.host.threads.known[place];
            if PLACES[place].state.load(Ordering::Relaxed) != TAKEN {
                continue;
            }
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
            if all || is_next || self.can_continue(key) {
                listened = true;
                self.host.threads.wake(place, notification);
            } else {
                some_sleep = true;
            }
        }
        some_sleep
    }
}
