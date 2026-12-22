// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calls to the import worker, on a thread of their own: an import may
//! take seconds, and the window must go on drawing meanwhile.

use crate::appearance::{Answer, Job, Worker};
use alloc::boxed::Box;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use libtoren::{Deadline, Error, Handle, Notification, clock_get};
use toren_settings::import::{Importer, LIMIT_NS, Outcome, Trial};

/// Between the settings watcher's stack (0x2302_1000) and the heap, with
/// unmapped guard pages around it.
const STACK: u64 = 0x2310_1000;
const STACK_BYTES: u64 = 32 * 1024;
/// Another program's request may be running first.
const WAIT_NS: u64 = 2 * LIMIT_NS;

/// The next job, and the last answer: each a `Box`, taken with a swap.
static JOB: AtomicPtr<Job> = AtomicPtr::new(null_mut());
static ANSWER: AtomicPtr<Answer> = AtomicPtr::new(null_mut());
/// Wakes the thread for a job.
static WAKE: AtomicU32 = AtomicU32::new(0);

fn put<T>(slot: &AtomicPtr<T>, value: T) {
    drop(take_from(
        slot.swap(Box::into_raw(Box::new(value)), Ordering::AcqRel),
    ));
}

fn take<T>(slot: &AtomicPtr<T>) -> Option<Box<T>> {
    take_from(slot.swap(null_mut(), Ordering::AcqRel))
}

fn take_from<T>(raw: *mut T) -> Option<Box<T>> {
    // SAFETY: only `put` fills a slot, with `Box::into_raw`, and the swap
    // gives each pointer to one thread.
    (!raw.is_null()).then(|| unsafe { Box::from_raw(raw) })
}

pub struct Calls(Notification);

impl Calls {
    /// Start the thread. `importer` is the app's `theme-import` capability.
    pub fn new(importer: Handle) -> Option<Self> {
        let wake = Notification::create().ok()?;
        let handle = wake.handle();
        WAKE.store(handle.raw(), Ordering::Release);
        // SAFETY: a stack of its own for the one thread started here, once.
        // The trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1).ok()?;
            libtoren::thread_create(
                settings_worker_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                u64::from(importer.raw()),
            )
            .ok()?;
        }
        // The thread waits on it for as long as the app runs.
        core::mem::forget(wake);
        Some(Self(Notification(handle)))
    }
}

impl Worker for Calls {
    fn start(&mut self, job: Job) {
        put(&JOB, job);
        let _ = self.0.signal(1);
    }

    fn answer(&mut self) -> Option<Answer> {
        take(&ANSWER).map(|answer| *answer)
    }
}

fn run(importer: Importer, job: &Job) -> Answer {
    let deadline = clock_get().map_or(Deadline::Now, |now| {
        Deadline::At(now.saturating_add(WAIT_NS))
    });
    match job {
        Job::List => {
            let installed = importer.installed(deadline).ok().flatten();
            Answer::List(installed.map(|ids| ids.into_iter().flatten().collect()))
        }
        Job::Try(look) => {
            let trial = importer.try_look(*look, deadline);
            Answer::Try(*look, trial.unwrap_or(Trial::Failed))
        }
        Job::Import(file) => {
            let outcome = file
                .share()
                .ok_or(Error::InvalidArgument)
                .and_then(Handle::from_raw)
                .and_then(|file| importer.import(file, deadline));
            Answer::Import(outcome.unwrap_or(Outcome::Failed))
        }
    }
}

core::arch::global_asm!(
    ".global settings_worker_entry",
    "settings_worker_entry:",
    "call {main}",
    "ud2",
    main = sym worker_main,
);

unsafe extern "C" {
    fn settings_worker_entry();
}

extern "C" fn worker_main(importer: u64) -> ! {
    if let (Ok(importer), Ok(wake)) = (
        Handle::from_raw(importer as u32),
        Handle::from_raw(WAKE.load(Ordering::Acquire)),
    ) {
        let importer = Importer(libtoren::Endpoint(importer));
        while Notification(wake).wait(Deadline::Never).is_ok() {
            if let Some(job) = take(&JOB) {
                let answer = run(importer, &job);
                // The app's own reference to a picked file ends here too.
                drop(job);
                put(&ANSWER, answer);
            }
        }
    }
    libtoren::thread_exit()
}
