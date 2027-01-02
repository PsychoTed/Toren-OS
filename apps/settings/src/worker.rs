// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calls to the import worker and to the log worker, each on a thread of its own: an import may
//! take seconds and a save of the logs minutes, and the window must go on drawing meanwhile.

use crate::appearance::{Answer, Job, Worker};
use crate::drivers::{Asks, Told};
use alloc::boxed::Box;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, clock_get};
use toren_gui_proto::drivers::{MAX_ENCODED, Request, State};
use toren_settings::import::{Importer, LIMIT_NS, Outcome, Trial};
use toren_settings::logs::{self, Logs};

/// Between the settings watcher's stack (0x2302_1000) and the heap, with
/// unmapped guard pages around each.
const THEMES_STACK: u64 = 0x2310_1000;
const LOGS_STACK: u64 = 0x2312_1000;
const TIME_STACK: u64 = 0x2314_1000;
const LOCALE_STACK: u64 = 0x2316_1000;
const DISPLAY_STACK: u64 = 0x2318_1000;
const NETWORK_STACK: u64 = 0x231a_1000;
const SECURITY_STACK: u64 = 0x231c_1000;
// 0x231e_1000 is the page Drivers'.
const UPDATES_STACK: u64 = 0x2320_1000;
const DRIVERS_STACK: u64 = 0x231e_1000;
const STACK_BYTES: u64 = 32 * 1024;
/// Another program's request may be running first.
const WAIT_NS: u64 = 2 * LIMIT_NS;
/// It may write the user's choice to a slow disk.
const DRIVERS_NS: u64 = 30_000_000_000;

/// The next job, or the last answer: a `Box`, taken with a swap.
struct Slot<T>(AtomicPtr<T>);

impl<T> Slot<T> {
    fn put(&self, value: T) {
        self.swap(Box::into_raw(Box::new(value)));
    }

    fn take(&self) -> Option<T> {
        self.swap(null_mut())
    }

    fn swap(&self, new: *mut T) -> Option<T> {
        let old = self.0.swap(new, Ordering::AcqRel);
        // SAFETY: only `put` fills a slot, with `Box::into_raw`, and the swap
        // gives each pointer to one thread.
        (!old.is_null()).then(|| *unsafe { Box::from_raw(old) })
    }
}

/// What the app and one of its threads share.
struct Shared<J, A> {
    job: Slot<J>,
    answer: Slot<A>,
    /// Wakes the thread for a job.
    wake: Notification,
    /// The worker's endpoint.
    to: Endpoint,
    run: fn(Endpoint, J) -> A,
}

/// A thread that does one job at a time.
pub struct Calls<J: 'static, A: 'static>(&'static Shared<J, A>);

pub fn themes(importer: Handle) -> Option<Calls<Job, Answer>> {
    // SAFETY: nothing else uses the stack, and the app calls this once.
    unsafe { start(importer, THEMES_STACK, settings_themes_entry, ask_importer) }
}

/// For the page Display: the same worker, on a thread of its own, since each page has one question
/// at a time. The worker takes them in turn.
pub fn display(importer: Handle) -> Option<Calls<Job, Answer>> {
    // SAFETY: as above.
    unsafe { start(importer, DISPLAY_STACK, settings_themes_entry, ask_importer) }
}

type LogCalls = Calls<logs::Request, Option<logs::Answer>>;

/// For the page Logs.
pub fn logs(worker: Handle) -> Option<LogCalls> {
    // SAFETY: as above.
    unsafe { start(worker, LOGS_STACK, settings_logs_entry, ask_log_worker) }
}

/// For the page about the time, on a thread of its own likewise.
pub fn time(worker: Handle) -> Option<LogCalls> {
    // SAFETY: as above.
    unsafe { start(worker, TIME_STACK, settings_logs_entry, ask_log_worker) }
}

/// For the page about the language and the keyboard, likewise.
pub fn locale(worker: Handle) -> Option<LogCalls> {
    // SAFETY: as above.
    unsafe { start(worker, LOCALE_STACK, settings_logs_entry, ask_log_worker) }
}

/// For the page about the network, likewise.
pub fn network(worker: Handle) -> Option<LogCalls> {
    // SAFETY: as above.
    unsafe { start(worker, NETWORK_STACK, settings_logs_entry, ask_log_worker) }
}

/// For the page about the protections, likewise.
pub fn security(worker: Handle) -> Option<LogCalls> {
    // SAFETY: as above.
    unsafe { start(worker, SECURITY_STACK, settings_logs_entry, ask_log_worker) }
}

/// For the page about updates, likewise.
pub fn updates(worker: Handle) -> Option<LogCalls> {
    // SAFETY: as above.
    unsafe { start(worker, UPDATES_STACK, settings_logs_entry, ask_log_worker) }
}

/// For the page about drivers. The service that fetches them answers at once.
pub fn drivers(service: Handle) -> Option<Asks> {
    // SAFETY: as above.
    let calls: Calls<Request, Option<Told>> = unsafe {
        start(
            service,
            DRIVERS_STACK,
            settings_drivers_entry,
            ask_driver_service,
        )?
    };
    Some(Box::new(calls))
}

fn ask_driver_service(to: Endpoint, request: Request) -> Option<Told> {
    let mut bytes = [0; MAX_ENCODED];
    let len = request.encode(&mut bytes).ok()?;
    let mut message = Message::new(&mut bytes).ok()?;
    message.set_len(len).ok()?;
    let deadline = Deadline::At(clock_get().ok()?.saturating_add(DRIVERS_NS));
    to.call(&mut message, deadline).ok()?;
    match request {
        Request::State => {
            let state = State::decode(message.bytes()).ok()?;
            Some(Told::State(State { name: "", ..state }))
        }
        _ => request.decode_yes(message.bytes()).ok().map(Told::Yes),
    }
}

fn ask_log_worker(to: Endpoint, request: logs::Request) -> Option<logs::Answer> {
    Logs(to).ask(request).ok()
}

/// Start the thread.
///
/// # Safety
/// `stack` is for this thread alone, and `entry` leads to [`serve`] with the same `J` and `A`.
unsafe fn start<J, A>(
    to: Handle,
    stack: u64,
    entry: unsafe extern "C" fn(),
    run: fn(Endpoint, J) -> A,
) -> Option<Calls<J, A>> {
    let wake = Notification::create().ok()?;
    // SAFETY: the caller's promise.
    unsafe { libtoren::mem_map(libtoren::window(stack), STACK_BYTES, 1).ok()? };
    // For as long as the app runs, as the thread.
    let shared: &'static Shared<J, A> = Box::leak(Box::new(Shared {
        job: Slot(AtomicPtr::new(null_mut())),
        answer: Slot(AtomicPtr::new(null_mut())),
        wake: Notification(wake.handle()),
        to: Endpoint(to),
        run,
    }));
    core::mem::forget(wake);
    // SAFETY: a mapped stack for the one thread started on it. The trampoline follows the native
    // entry convention, and its argument lives for good.
    unsafe {
        libtoren::thread_create(
            entry as *const () as u64,
            libtoren::window(stack) + STACK_BYTES,
            core::ptr::from_ref(shared) as u64,
        )
        .ok()?;
    }
    Some(Calls(shared))
}

impl<J, A> Worker<J, A> for Calls<J, A> {
    fn start(&mut self, job: J) {
        self.0.job.put(job);
        let _ = self.0.wake.signal(1);
    }

    fn answer(&mut self) -> Option<A> {
        self.0.answer.take()
    }
}

fn ask_importer(to: Endpoint, job: Job) -> Answer {
    let importer = Importer(to);
    let deadline = clock_get().map_or(Deadline::Now, |now| {
        Deadline::At(now.saturating_add(WAIT_NS))
    });
    match job {
        Job::List => {
            let installed = importer.installed(deadline).ok().flatten();
            Answer::List(installed.map(|ids| ids.into_iter().flatten().collect()))
        }
        Job::Try(look) => {
            let trial = importer.try_look(look, deadline);
            Answer::Try(look, trial.unwrap_or(Trial::Failed))
        }
        Job::Display(value) => {
            Answer::Display(importer.try_display(value, deadline).unwrap_or(false))
        }
        // The app's own reference to the picked file ends here too.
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

libtoren::thread_entry!("settings_themes_entry", themes_main);
libtoren::thread_entry!("settings_logs_entry", logs_main);
libtoren::thread_entry!("settings_drivers_entry", drivers_main);

unsafe extern "C" {
    fn settings_themes_entry();
    fn settings_logs_entry();
    fn settings_drivers_entry();
}

extern "C" fn themes_main(shared: u64) -> ! {
    // SAFETY: `themes` or `display` started this thread with a `Shared` of these types.
    serve(unsafe { &*(shared as *const Shared<Job, Answer>) })
}

extern "C" fn logs_main(shared: u64) -> ! {
    // SAFETY: `logs`, `time`, `locale`, `network` or `security` started this thread with a `Shared` of these types.
    serve(unsafe { &*(shared as *const Shared<logs::Request, Option<logs::Answer>>) })
}

extern "C" fn drivers_main(shared: u64) -> ! {
    // SAFETY: `drivers` started this thread with a `Shared` of these types.
    serve(unsafe { &*(shared as *const Shared<Request, Option<Told>>) })
}

fn serve<J, A>(shared: &Shared<J, A>) -> ! {
    while shared.wake.wait(Deadline::Never).is_ok() {
        if let Some(job) = shared.job.take() {
            shared.answer.put((shared.run)(shared.to, job));
        }
    }
    libtoren::thread_exit()
}
