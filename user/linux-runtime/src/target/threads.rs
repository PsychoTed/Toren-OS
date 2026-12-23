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
use super::{Runtime, STACK, STACK_SIZE, fail, heap};
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use libtoren::{Deadline, Error, Handle, Notification, window};
use linux_image::PAGE;
use toren_linux::{Bases, Exception, HostError, Outcome, Registers};

/// What a process can have (docs/ABI.md, `thread_create`).
const THREADS: usize = 16;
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
struct Place {
    area: UnsafeCell<Area>,
    state: AtomicU32,
    /// The thread runs the program, or is about to.
    in_program: AtomicBool,
}

// SAFETY: a free place belongs to whoever holds the lock, one that is taken to its thread.
unsafe impl Sync for Place {}

static PLACES: [Place; THREADS] = [const {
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
    /// It sleeps, and nobody has woken it.
    sleeps: bool,
    /// It waits for what the user types, among other things.
    reads: bool,
}

pub struct Threads {
    known: [Known; THREADS],
    /// The number of the newest thread.
    last: u32,
    /// Raised when there is new input, or the end of it.
    keyboard: Notification,
    /// The thread that sleeps on `keyboard` instead of its own notification.
    reader: Option<usize>,
    /// The thread that has the lock.
    current: usize,
}

impl Threads {
    /// With the first thread, which has the number `key`.
    pub fn new(key: u32, keyboard: Notification) -> Result<Threads, Error> {
        let wake = Notification::create()?;
        let nobody = Known {
            key: 0,
            number: 0,
            asked: NEVER,
            wake: None,
            sleeps: false,
            reads: false,
        };
        let mut threads = Threads {
            known: [nobody; THREADS],
            last: key,
            keyboard,
            reader: None,
            current: 0,
        };
        threads.known[0] = Known {
            key,
            wake: Some(Notification(wake.handle())),
            ..nobody
        };
        core::mem::forget(wake);
        Ok(threads)
    }

    /// Start a thread that is like the calling one but for these values. It runs when the lock is
    /// free.
    pub fn start(&mut self, registers: &Registers, bases: Bases) -> Result<u32, HostError> {
        let mut deadline = None;
        loop {
            let state = |place: &Place| place.state.load(Ordering::Acquire);
            if let Some(free) = PLACES.iter().position(|place| state(place) == FREE) {
                match self.start_in(free, registers, bases) {
                    Err(Error::NoMemory) => {}
                    result => return result.map_err(|_| HostError::NoMemory),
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

    fn start_in(&mut self, i: usize, registers: &Registers, bases: Bases) -> Result<u32, Error> {
        let (place, known) = (&PLACES[i], &mut self.known[i]);
        let stack = stack(i);
        if known.wake.is_none() {
            let wake = Notification::create()?;
            // SAFETY: nothing else uses this part of the window. It is mapped only here, and only
            // once: from now on the place has a notification.
            unsafe { libtoren::mem_map(stack, STACK_SIZE, heap::MAP_WRITE | heap::MAP_ON_DEMAND)? };
            known.wake = Some(Notification(wake.handle()));
            // It stays as long as the process.
            core::mem::forget(wake);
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
        self.last += 1;
        *known = Known {
            key: self.last,
            number,
            asked: NEVER,
            sleeps: false,
            ..*known
        };
        Ok(self.last)
    }

    /// End all threads but the current one. When this returns, none of them runs the program any
    /// more, and none will touch its memory: each leaves when it gets the lock.
    pub fn end_others(&mut self) {
        let others =
            |i: &usize| *i != self.current && PLACES[*i].state.load(Ordering::Relaxed) == TAKEN;
        let others: Vec<usize> = (0..THREADS).filter(others).collect();
        for &i in &others {
            PLACES[i].state.store(ENDING, Ordering::Relaxed);
            if self.known[i].sleeps {
                self.wake(i);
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

    fn wake(&mut self, place: usize) {
        self.known[place].sleeps = false;
        let wake = if self.reader == Some(place) {
            Some(self.keyboard)
        } else {
            self.known[place].wake
        };
        if let Some(wake) = wake {
            let _ = wake.signal(1);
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
    // This function does not return when the program has started, so the handle stays.
    let waiters = match Notification::create() {
        Ok(waiters) => waiters,
        Err(e) => return e,
    };
    LOCK.waiters
        .store(waiters.handle().raw(), Ordering::Relaxed);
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
        let Runtime { process, host } = &mut *runtime;
        let mut outcome = match event {
            Event::Syscall => process.syscall(host, key, registers),
            Event::Interrupt => process.interrupt(host, key, registers),
            Event::Fault(exception) => process.exception(host, key, registers, exception),
        };
        // There is only one process yet.
        if outcome == Outcome::Fork {
            outcome = process.forked(host, registers, Err(HostError::NotSupported));
        }
        match outcome {
            Outcome::Continue if process.must_stop(key) => event = Event::Interrupt,
            Outcome::Continue => break,
            Outcome::Wait => runtime = wait(runtime, place, key),
            Outcome::Exit(status) => runtime.end(status.into(), None),
            Outcome::Killed(signal) => {
                if let Event::Fault(_) = event {
                    // Reported like the fault of any other program. Nobody gets the lock any more.
                    runtime.finish();
                    libtoren::end_with_fault();
                }
                runtime.end(super::SIGNALLED + signal, Some(signal))
            }
            Outcome::Fork | Outcome::Spawn => fail("a second process"),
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
        if runtime.can_continue(place, key) {
            return runtime;
        }
        let deadline = runtime.process.wakes_at(key).min(runtime.host.deadline);
        let threads = &mut runtime.host.threads;
        threads.known[place].sleeps = true;
        let reads = threads.known[place].reads && threads.reader.is_none();
        let wake = if reads {
            threads.reader = Some(place);
            Some(threads.keyboard)
        } else {
            threads.known[place].wake
        };
        runtime.wake_others();
        drop(runtime);
        if let Some(wake) = wake {
            let _ = wake.wait(match deadline {
                u64::MAX => Deadline::Never,
                at => Deadline::At(at),
            });
        }
        runtime = LOCK.take();
        let threads = &mut runtime.host.threads;
        threads.known[place].sleeps = false;
        if reads {
            threads.reader = None;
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
        self.process.look(&mut self.host);
    }

    /// The thread in `place` goes on in the program when the lock is given back.
    fn go(&mut self, place: usize) {
        PLACES[place].in_program.store(true, Ordering::Release);
        self.wake_others();
    }

    /// Asks the library, and notes whether the thread waits for the keyboard.
    fn can_continue(&mut self, place: usize, key: u32) -> bool {
        self.host.asked_for_input = false;
        let can = self.process.can_continue(&mut self.host, key);
        self.host.threads.known[place].reads = self.host.asked_for_input;
        can
    }

    /// Wake every thread that has something to do now, and interrupt those that run the program and have to
    /// do something else. Before the lock is given back.
    fn wake_others(&mut self) {
        // A new time to look again is for all: each of them has to sleep shorter.
        let all = core::mem::take(&mut self.host.deadline_is_new);
        for place in 0..THREADS {
            let Known {
                key, sleeps, reads, ..
            } = self.host.threads.known[place];
            if PLACES[place].state.load(Ordering::Relaxed) != TAKEN {
                continue;
            }
            if PLACES[place].in_program.load(Ordering::Relaxed) {
                let now = self.process.must_stop(key);
                let time = if now { 0 } else { self.host.deadline };
                self.host.threads.interrupt(place, time);
            }
            if !sleeps {
                continue;
            }
            // Somebody has to wait for the keyboard when the one that did goes on.
            let is_next = reads && self.host.threads.reader.is_none();
            if !(all || is_next || self.can_continue(place, key)) {
                continue;
            }
            self.host.threads.wake(place);
        }
    }
}
