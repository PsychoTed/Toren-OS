// SPDX-License-Identifier: MIT OR Apache-2.0
//! The thread that asks the weather service: it can take half a minute, and the window must go on drawing.

use crate::weather::{Answer, System};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};
use libtoren::{Deadline, Endpoint, Notification};
use toren_weather::{Town, Trouble};

/// Between the settings watcher's stack (0x2302_1000) and the heap, with unmapped guard pages around it.
const STACK: u64 = 0x2310_1000;
/// For TLS (`toren_weather::fetch`).
const STACK_BYTES: u64 = 256 * 1024;
const MAP_WRITE: u64 = 1;
/// The file in the app's folder.
const TOWN: &str = "town";

struct Shared {
    /// The next question.
    town: AtomicPtr<Town>,
    /// The last answer: a `Box`, taken with a swap.
    answer: AtomicPtr<Answer>,
    wake: Notification,
    net: Endpoint,
}

/// `None` without a network or without memory for the thread.
pub struct Worker(Option<&'static Shared>);

/// Starts the thread. Called once.
pub fn start(net: Option<Endpoint>) -> Worker {
    Worker(net.and_then(thread))
}

fn thread(net: Endpoint) -> Option<&'static Shared> {
    let wake = Notification::create().ok()?;
    let stack = libtoren::window(STACK);
    // SAFETY: nothing else uses these addresses, and this runs once.
    unsafe { libtoren::mem_map(stack, STACK_BYTES, MAP_WRITE).ok()? };
    // For as long as the app runs, as the thread.
    let shared: &'static Shared = Box::leak(Box::new(Shared {
        town: AtomicPtr::new(null_mut()),
        answer: AtomicPtr::new(null_mut()),
        wake: Notification(wake.handle()),
        net,
    }));
    core::mem::forget(wake);
    // SAFETY: a mapped stack for the one thread started on it. The trampoline follows the native entry convention, and its
    // argument lives for good.
    unsafe {
        let entry = weather_worker_entry as *const () as u64;
        let argument = core::ptr::from_ref(shared) as u64;
        libtoren::thread_create(entry, stack + STACK_BYTES, argument).ok()?;
    }
    Some(shared)
}

impl System for Worker {
    fn ask(&mut self, town: &'static Town) {
        if let Some(shared) = self.0 {
            let town = core::ptr::from_ref(town).cast_mut();
            shared.town.store(town, Ordering::Release);
            let _ = shared.wake.signal(1);
        }
    }

    fn answer(&mut self) -> Option<Answer> {
        let Some(shared) = self.0 else {
            return Some(Err(Trouble::Offline));
        };
        let answer = shared.answer.swap(null_mut(), Ordering::AcqRel);
        // SAFETY: only `worker_main` fills it, with `Box::into_raw`, and the swap gives each pointer to one thread.
        (!answer.is_null()).then(|| *unsafe { Box::from_raw(answer) })
    }

    fn kept(&self) -> Option<Vec<u8>> {
        toren_app::data::read(TOWN).ok().flatten()
    }

    fn keep(&mut self, name: &str) {
        // Without a folder the app asks again next time.
        let _ = toren_app::data::write(TOWN, name.as_bytes());
    }
}

libtoren::thread_entry!("weather_worker_entry", worker_main);

unsafe extern "C" {
    fn weather_worker_entry();
}

extern "C" fn worker_main(shared: u64) -> ! {
    // SAFETY: `thread` started this thread with a `Shared` that lives for good.
    let shared = unsafe { &*(shared as *const Shared) };
    while shared.wake.wait(Deadline::Never).is_ok() {
        let town = shared.town.swap(null_mut(), Ordering::AcqRel);
        // SAFETY: only `ask` fills it, with a `&'static Town`.
        if let Some(town) = unsafe { town.as_ref() } {
            let answer = Box::new(toren_weather::fetch(shared.net, town));
            // The window asks one question at a time, so the last answer has been taken.
            shared
                .answer
                .store(Box::into_raw(answer), Ordering::Release);
        }
    }
    libtoren::thread_exit()
}
