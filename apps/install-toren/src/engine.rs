// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calls to the installer and to the log worker, on a thread of their own: a disk can take seconds to answer, and
//! the window must go on drawing meanwhile.

use crate::setup::{Answer, Job, System};
use crate::wifi;
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};
use libtoren::sysinfo::{self, kind};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header};
use libtoren::{Deadline, Endpoint, Handle, Message, Notification, clock_get, sys_info};
use toren_gui::app::Layout;
use toren_settings::logs::{self, Logs};
use toren_setup::{Computer, Disk, Refusal, Request, Secrets, State};
use zeroize::Zeroizing;

/// Between the settings watcher's stack (0x2302_1000) and the powerbox's (0x2401_0000), where nothing else is.
const STACK: u64 = 0x2310_1000;
const STACK_BYTES: u64 = 64 * 1024;
const MAP_WRITE: u64 = 1;
/// The installer answers when it has found the disks, and a USB disk takes its time.
const TIME: u64 = 60_000_000_000;
/// The driver VM answers at once, or there is none on this computer.
const WIFI_TIME: u64 = 3_000_000_000;

/// The next job, or the last answer: a `Box`, taken with a swap.
struct Slot<T>(AtomicPtr<T>);

impl<T> Slot<T> {
    const fn new() -> Self {
        Self(AtomicPtr::new(null_mut()))
    }

    fn put(&self, value: T) {
        self.swap(Box::into_raw(Box::new(value)));
    }

    fn take(&self) -> Option<T> {
        self.swap(null_mut())
    }

    fn swap(&self, new: *mut T) -> Option<T> {
        let old = self.0.swap(new, Ordering::AcqRel);
        // SAFETY: only `put` fills a slot, with `Box::into_raw`, and the swap gives each pointer to one thread.
        (!old.is_null()).then(|| *unsafe { Box::from_raw(old) })
    }
}

struct Shared {
    job: Slot<Job>,
    answer: Slot<Answer>,
    /// Wakes the thread for a job.
    wake: Notification,
    installer: Option<Endpoint>,
    settings: Option<Endpoint>,
    /// The driver VM, for the network.
    wifi: Option<Endpoint>,
}

/// `None` if the thread could not be started.
pub struct Engine {
    shared: Option<&'static Shared>,
    /// Tells which devices the computer has, and nothing else.
    info: Option<Handle>,
}

impl Engine {
    /// Called once.
    pub fn new(
        installer: Option<Endpoint>,
        settings: Option<Endpoint>,
        wifi: Option<Endpoint>,
        info: Option<Handle>,
    ) -> Self {
        Self {
            shared: start(installer, settings, wifi),
            info,
        }
    }
}

fn start(
    installer: Option<Endpoint>,
    settings: Option<Endpoint>,
    wifi: Option<Endpoint>,
) -> Option<&'static Shared> {
    let stack = libtoren::window(STACK);
    let wake = Notification::create().ok()?;
    // SAFETY: nothing else uses the place, and `new` is called once.
    unsafe { libtoren::mem_map(stack, STACK_BYTES, MAP_WRITE).ok()? };
    // For as long as the app runs, as the thread.
    let shared: &'static Shared = Box::leak(Box::new(Shared {
        job: Slot::new(),
        answer: Slot::new(),
        wake: Notification(wake.handle()),
        installer,
        settings,
        wifi,
    }));
    core::mem::forget(wake);
    let entry = setup_engine_entry as *const () as u64;
    let argument = core::ptr::from_ref(shared) as u64;
    // SAFETY: a mapped stack for the one thread that is started on it, and `engine_main` takes this argument.
    unsafe { libtoren::thread_create(entry, stack + STACK_BYTES, argument).ok()? };
    Some(shared)
}

impl System for Engine {
    fn start(&mut self, job: Job) {
        if let Some(shared) = self.shared {
            shared.job.put(job);
            let _ = shared.wake.signal(1);
        }
    }

    fn answer(&mut self) -> Option<Answer> {
        self.shared
            .map_or(Some(Answer::None), |shared| shared.answer.take())
    }

    fn language(&self) -> &'static str {
        toren_app::language()
    }

    fn keyboard(&self) -> Layout {
        toren_app::keyboard()
    }

    fn devices(&self) -> Vec<u8> {
        let mut answer = vec![0; sysinfo::MAX];
        let length = (self.info).and_then(|info| sys_info(info, kind::PCI, &mut answer, 0).ok());
        // Cut or not, what is there are whole records.
        answer.truncate(length.unwrap_or(0));
        answer
    }

    fn numbers(&self) -> [u8; 4] {
        // The last digits of a clock that counts nanoseconds, spread out: nobody can choose them, and they need not be secret.
        let now = clock_get().unwrap_or(0) / 100;
        let spread = now.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let [a, b, c, d, ..] = spread.to_be_bytes();
        [a, b, c, d]
    }
}

libtoren::thread_entry!("setup_engine_entry", engine_main);

unsafe extern "C" {
    fn setup_engine_entry();
}

extern "C" fn engine_main(shared: u64) -> ! {
    // SAFETY: `start` started this thread with a `Shared` that is never freed.
    let shared = unsafe { &*(shared as *const Shared) };
    while shared.wake.wait(Deadline::Never).is_ok() {
        if let Some(job) = shared.job.take() {
            shared.answer.put(run(shared, job).unwrap_or(Answer::None));
        }
    }
    libtoren::thread_exit()
}

fn run(shared: &Shared, job: Job) -> Option<Answer> {
    let request = match job {
        Job::Setting(request) => {
            let answer = shared.settings.and_then(|to| Logs(to).ask(request).ok());
            let is_set = matches!(answer, Some(logs::Answer::Setting(true)));
            return Some(Answer::Setting(is_set));
        }
        Job::Wifi(op, payload) => {
            return Some(Answer::Wifi(
                shared.wifi.and_then(|to| ask_wifi(to, op, &payload)),
            ));
        }
        Job::Installer(request) => request,
    };
    let bytes = ask(shared.installer?, &request)?;
    Some(match request {
        Request::Computer => Answer::Computer(Computer::decode(&bytes).ok()?),
        Request::Disk(_) => Answer::Disk(Disk::decode(&bytes).ok()?),
        Request::Secrets => Answer::Secrets(Secrets::decode(&bytes).ok()?),
        Request::Start(_) | Request::Finish { .. } => Answer::Begun(Refusal::decode(&bytes).ok()?),
        Request::State | Request::Cancel => Answer::State(State::decode(&bytes).ok()?),
        Request::Restart => Answer::Restarts(Refusal::decode(&bytes).ok()? == Refusal::None),
    })
}

/// `None`: no answer, or the request made no sense to it.
fn ask_wifi(to: Endpoint, op: u32, payload: &[u8]) -> Option<Vec<u8>> {
    // With room for any answer from the start, so that a password leaves no copy behind.
    let mut buf = Zeroizing::new(vec![0; HEADER_SIZE + wifi::NEARBY_MAX]);
    buf.get_mut(HEADER_SIZE..HEADER_SIZE + payload.len())?
        .copy_from_slice(payload);
    let version = wifi::VERSION;
    let len = header(&mut buf, wifi::PROTOCOL, version, op, 0, payload.len()).ok()?;
    let mut message = Message::new(&mut buf).ok()?;
    message.set_len(len).ok()?;
    let until = clock_get().ok()?.saturating_add(WIFI_TIME);
    to.call(&mut message, Deadline::At(until)).ok()?;
    let packet = Packet::decode(message.bytes()).ok()?;
    let is_answer =
        (packet.protocol, packet.version, packet.op) == (wifi::PROTOCOL, version, wifi::OK);
    is_answer.then(|| packet.payload.into())
}

fn ask(installer: Endpoint, request: &Request) -> Option<Zeroizing<Vec<u8>>> {
    let mut buf = request.encode().ok()?;
    let len = buf.len();
    // Room for any answer; `encode` left it, so that the bytes stay where they are.
    buf.resize(MAX_MESSAGE, 0);
    let mut message = Message::new(&mut buf).ok()?;
    message.set_len(len).ok()?;
    let until = clock_get().ok()?.saturating_add(TIME);
    installer.call(&mut message, Deadline::At(until)).ok()?;
    let len = message.bytes().len();
    buf.truncate(len);
    Some(buf)
}
