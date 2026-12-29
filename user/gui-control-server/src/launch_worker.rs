// SPDX-License-Identifier: MIT OR Apache-2.0

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get};

use crate::connections::LAUNCH_READY;
const STACK_BASE: u64 = 0x2300_1000;
const STACK_SIZE: u64 = 4 * 4096;
const CALL_NS: u64 = 250_000_000;

static REQUEST: AtomicU32 = AtomicU32::new(0);
static RESULT: AtomicU32 = AtomicU32::new(0);
/// The launched app's `process` handle (ABI 0.40, DOS-202), with `RESULT`.
static PROCESS: AtomicU32 = AtomicU32::new(0);
/// Without a `RESULT`: there was no memory for the app.
static NO_MEMORY: AtomicBool = AtomicBool::new(false);
static COMPLETION_NOTIFY: AtomicU32 = AtomicU32::new(0);

pub struct Worker {
    wake: OwnedHandle,
    pending: bool,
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
        })
    }

    pub fn submit(&mut self, index: u32) -> Result<(), Error> {
        if self.pending {
            return Err(Error::WouldBlock);
        }
        REQUEST.store(index, Ordering::Release);
        Notification(self.wake.handle()).signal(1)?;
        self.pending = true;
        Ok(())
    }

    /// The new app's GUI endpoint, and its `process` handle when the
    /// kernel had memory for one (it tells how the app ended). `NoMemory` if there was none for the app, and
    /// `NotSupported` for anything else that went wrong.
    pub fn complete(&mut self) -> Result<(OwnedHandle, Option<OwnedHandle>), Error> {
        self.pending = false;
        let process = Handle::from_raw(PROCESS.swap(0, Ordering::AcqRel))
            .ok()
            .map(OwnedHandle::from_received);
        Handle::from_raw(RESULT.swap(0, Ordering::AcqRel))
            .ok()
            .map(|gui| (OwnedHandle::from_received(gui), process))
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
            let result = request(Endpoint(launcher), index);
            #[cfg(feature = "test-trace")]
            let _ = libtoren::debug_write("gui-launcher: worker finished\n");
            let handle = result.as_ref().map_or(0, |(h, _)| h.handle().raw());
            let process = result
                .as_ref()
                .ok()
                .and_then(|(_, p)| p.as_ref())
                .map_or(0, |p| p.handle().raw());
            let no_memory = matches!(result, Err(Error::NoMemory));
            NO_MEMORY.store(no_memory, Ordering::Release);
            // Hand the live handles to the compositor via the single-result
            // mailbox. Only it can submit another request, after consuming this.
            if let Ok(owned) = result {
                core::mem::forget(owned);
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

/// The GUI endpoint and, since ABI 0.40, a READ-only `process` handle.
fn request(launcher: Endpoint, index: u32) -> Result<(OwnedHandle, Option<OwnedHandle>), Error> {
    // The app's module name and the grants its manifest asks for (ADR-0036).
    let mut storage = [0; 28];
    let len = crate::apps::request(index as usize, &mut storage).ok_or(Error::InvalidArgument)?;
    let mut message = Message::new(&mut storage)?;
    message.set_len(len)?;
    launcher.call(
        &mut message,
        Deadline::At(clock_get()?.saturating_add(CALL_NS)),
    )?;
    let mut caps = message.caps().map(OwnedHandle::from_received);
    let handle = caps.next().ok_or(Error::InvalidArgument)?;
    let process = caps.next();
    if !message.bytes().is_empty() || caps.next().is_some() {
        for _ in caps {}
        return Err(Error::InvalidArgument);
    }
    Ok((handle, process))
}
