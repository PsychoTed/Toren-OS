// SPDX-License-Identifier: MIT OR Apache-2.0

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get};

use crate::connections::LAUNCH_READY;
const STACK_BASE: u64 = 0x2300_1000;
const STACK_SIZE: u64 = 4 * 4096;
/// An app is there within milliseconds, but with the installer's window the kernel also copies the installer, which holds
/// the whole system (over 100 MB): seconds on a slow computer. Only this thread waits.
const CALL_NS: u64 = 30_000_000_000;
/// Longer than the pause that the launcher wants.
const PATIENCE_NS: u64 = 2_000_000_000;
const ASK_AGAIN_NS: u64 = 50_000_000;

static REQUEST: AtomicU32 = AtomicU32::new(0);
/// In `REQUEST`, beside the app: it begins without the internet.
const WITHOUT_INTERNET: u32 = 1 << 31;
static RESULT: AtomicU32 = AtomicU32::new(0);
/// The numbers by which the network and the sound service know the app, with `RESULT`.
static BADGES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The launched app's `process` handle (ABI 0.40, DOS-202), with `RESULT`.
static PROCESS: AtomicU32 = AtomicU32::new(0);
/// Without a `RESULT`: there was no memory for the app.
static NO_MEMORY: AtomicBool = AtomicBool::new(false);
static COMPLETION_NOTIFY: AtomicU32 = AtomicU32::new(0);

pub struct Worker {
    wake: OwnedHandle,
    pending: bool,
    /// The app that was asked for last begins without the internet.
    pub without_internet: bool,
}

/// An app that has started.
pub struct Launched {
    /// Its GUI endpoint.
    pub gui: OwnedHandle,
    /// Its `process` handle (READ only, since ABI 0.40), when the kernel had memory for one. It tells how the app ended.
    pub process: Option<OwnedHandle>,
    /// The numbers by which the network and the sound service know it, or 0 (ABI `app-switches`).
    pub badges: [u64; 2],
}

impl Worker {
    pub fn start(launcher: Endpoint, completion: Notification) -> Result<Self, Error> {
        let wake = Notification::create()?;
        COMPLETION_NOTIFY.store(completion.0.raw(), Ordering::Release);
        let arg = u64::from(launcher.0.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: this fixed RW/NX range is outside the display and pixel
        // arenas, follows an unmapped guard page, and belongs to this worker.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK_BASE), STACK_SIZE, 1)?;
            let stack_top = if cfg!(feature = "test-launcher-start-failure") {
                0 // The kernel rejects an invalid stack before creating a thread.
            } else {
                libtoren::window(STACK_BASE) + STACK_SIZE
            };
            if let Err(error) =
                libtoren::thread_create(worker_entry as *const () as u64, stack_top, arg)
            {
                let _ = libtoren::mem_unmap(libtoren::window(STACK_BASE), STACK_SIZE);
                return Err(error);
            }
        }
        Ok(Self {
            wake,
            pending: false,
            without_internet: false,
        })
    }

    /// `without_internet`: the app gets the internet when the network service is told so.
    pub fn submit(&mut self, index: u32, without_internet: bool) -> Result<(), Error> {
        if self.pending {
            return Err(Error::WouldBlock);
        }
        let off = if without_internet {
            WITHOUT_INTERNET
        } else {
            0
        };
        REQUEST.store(index | off, Ordering::Release);
        self.without_internet = without_internet;
        Notification(self.wake.handle()).signal(1)?;
        self.pending = true;
        Ok(())
    }

    /// The new app. `NoMemory` if there was none for it, and `NotSupported` for anything else that went wrong.
    pub fn complete(&mut self) -> Result<Launched, Error> {
        self.pending = false;
        let process = Handle::from_raw(PROCESS.swap(0, Ordering::AcqRel))
            .ok()
            .map(OwnedHandle::from_received);
        Handle::from_raw(RESULT.swap(0, Ordering::AcqRel))
            .ok()
            .map(|gui| Launched {
                gui: OwnedHandle::from_received(gui),
                process,
                badges: [0, 1].map(|at: usize| BADGES[at].load(Ordering::Acquire)),
            })
            .ok_or(if NO_MEMORY.load(Ordering::Acquire) {
                Error::NoMemory
            } else {
                Error::NotSupported
            })
    }
}

libtoren::thread_entry!("gui_launch_worker_entry", worker_main);

unsafe extern "C" {
    #[link_name = "gui_launch_worker_entry"]
    fn worker_entry();
}

extern "C" fn worker_main(arg: u64) -> ! {
    if let (Ok(launcher), Ok(wake), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
        Handle::from_raw(COMPLETION_NOTIFY.load(Ordering::Acquire)),
    ) {
        while Notification(wake).wait(Deadline::Never).is_ok() {
            let index = REQUEST.load(Ordering::Acquire);
            #[cfg(feature = "test-trace")]
            {
                let _ = libtoren::debug_write("gui-launcher: worker delayed\n");
                if let Ok(now) = clock_get() {
                    let _ =
                        Notification(wake).wait(Deadline::At(now.saturating_add(1_500_000_000)));
                }
            }
            let result = patient_request(Endpoint(launcher), Notification(wake), index);
            #[cfg(feature = "test-trace")]
            let _ = libtoren::debug_write("gui-launcher: worker finished\n");
            let handle = result.as_ref().map_or(0, |app| app.gui.handle().raw());
            let process = result
                .as_ref()
                .ok()
                .and_then(|app| app.process.as_ref())
                .map_or(0, |p| p.handle().raw());
            let no_memory = matches!(result, Err(Error::NoMemory));
            NO_MEMORY.store(no_memory, Ordering::Release);
            // Hand the live handles to the compositor via the single-result
            // mailbox. Only it can submit another request, after consuming this.
            if let Ok(app) = result {
                for (place, badge) in BADGES.iter().zip(app.badges) {
                    place.store(badge, Ordering::Release);
                }
                core::mem::forget(app);
            }
            PROCESS.store(process, Ordering::Release);
            RESULT.store(handle, Ordering::Release);
            if Notification(completion).signal(LAUNCH_READY).is_err() {
                for slot in [&RESULT, &PROCESS] {
                    if let Ok(handle) = Handle::from_raw(slot.swap(0, Ordering::AcqRel)) {
                        let _ = handle.close();
                    }
                }
                break;
            }
        }
    }
    libtoren::thread_exit()
}

/// The launcher starts one app at a time, with a pause after each. What the user starts just after another one waits for
/// that.
fn patient_request(launcher: Endpoint, wake: Notification, index: u32) -> Result<Launched, Error> {
    let until = clock_get()?.saturating_add(PATIENCE_NS);
    loop {
        let result = request(launcher, index);
        let now = clock_get()?;
        if !matches!(result, Err(Error::WouldBlock)) || now >= until {
            return result;
        }
        // Nothing wakes it before: there is one request at a time.
        let _ = wake.wait(Deadline::At(now.saturating_add(ASK_AGAIN_NS)));
    }
}

fn request(launcher: Endpoint, request: u32) -> Result<Launched, Error> {
    let (index, off) = (request & !WITHOUT_INTERNET, request & WITHOUT_INTERNET != 0);
    // The app's module name and the grants its manifest asks for (ADR-0036).
    let mut storage = [0; 28];
    let len =
        crate::apps::request(index as usize, off, &mut storage).ok_or(Error::InvalidArgument)?;
    let mut message = Message::new(&mut storage)?;
    message.set_len(len)?;
    launcher.call(
        &mut message,
        Deadline::At(clock_get()?.saturating_add(CALL_NS)),
    )?;
    let mut caps = message.caps().map(OwnedHandle::from_received);
    let gui = caps.next().ok_or(Error::InvalidArgument)?;
    let process = caps.next();
    let badges = match *message.bytes() {
        [] => Some([0; 2]),
        ref bytes => match bytes.as_chunks() {
            (&[net, sound], []) => Some([net, sound].map(u64::from_le_bytes)),
            _ => None,
        },
    };
    let (Some(badges), None) = (badges, caps.next()) else {
        for _ in caps {}
        return Err(Error::InvalidArgument);
    };
    Ok(Launched {
        gui,
        process,
        badges,
    })
}
