// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calls `vm-host` for the Wi-Fi panel (`wifi_view`), from a thread of its own: it may be busy with Linux, and the
//! desktop must read its input meanwhile.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, Ordering, fence};
use libtoren::wire::HEADER_SIZE;
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, OwnedHandle};

use crate::connections::WIFI_READY;
use crate::wifi_view::protocol::{JOIN_MAX, NEARBY_MAX, PROTOCOL, VERSION};
use crate::wifi_view::wipe;

const STACK: u64 = 0x2307_1000;
const STACK_BYTES: u64 = 16 * 1024;

/// The one request and its answer. It belongs to the desktop's thread while [`Worker::busy`] is false, and to the worker
/// from the signal on `wake` to the one on `WIFI_READY`.
struct Slot {
    op: u32,
    request: [u8; JOIN_MAX],
    length: usize,
    /// How much of `reply` there is; `None`: the call failed.
    answer: Option<usize>,
    reply: [u8; NEARBY_MAX],
    message: [u8; HEADER_SIZE + NEARBY_MAX],
}

struct Shared(UnsafeCell<Slot>);

// SAFETY: only one thread uses the slot at a time, see `Slot`.
unsafe impl Sync for Shared {}

static SLOT: Shared = Shared(UnsafeCell::new(Slot {
    op: 0,
    request: [0; JOIN_MAX],
    length: 0,
    answer: None,
    reply: [0; NEARBY_MAX],
    message: [0; HEADER_SIZE + NEARBY_MAX],
}));

/// The desktop's notification, for the worker.
static COMPLETION: AtomicU64 = AtomicU64::new(0);

pub struct Worker {
    wake: OwnedHandle,
    busy: bool,
}

impl Worker {
    /// `service`: the `wifi` capability.
    pub fn start(service: Handle, completion: Notification) -> Result<Self, Error> {
        let wake = Notification::create()?;
        COMPLETION.store(completion.0.raw().into(), Ordering::Release);
        let arg = u64::from(service.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: a reserved stack with unmapped pages around it, used only by this worker. The
        // trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                wifi_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                arg,
            ) {
                let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
                return Err(error);
            }
        }
        Ok(Self { wake, busy: false })
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// The caller wipes its own copy.
    pub fn submit(&mut self, op: u32, request: &[u8]) -> Result<(), Error> {
        if self.busy {
            return Err(Error::WouldBlock);
        }
        // SAFETY: the worker is idle, so the slot is this thread's.
        let slot = unsafe { &mut *SLOT.0.get() };
        slot.request
            .get_mut(..request.len())
            .ok_or(Error::InvalidArgument)?
            .copy_from_slice(request);
        slot.op = op;
        slot.length = request.len();
        slot.answer = None;
        fence(Ordering::Release);
        self.busy = true;
        Notification(self.wake.handle()).signal(1)
    }

    /// The operation and its answer, for `take`. Call it when `WIFI_READY` comes.
    pub fn complete(&mut self, take: impl FnOnce(u32, Option<&[u8]>)) {
        if !core::mem::take(&mut self.busy) {
            return;
        }
        fence(Ordering::Acquire);
        // SAFETY: the worker signalled that it is done with the slot.
        let slot = unsafe { &*SLOT.0.get() };
        take(slot.op, slot.answer.and_then(|n| slot.reply.get(..n)));
    }
}

libtoren::thread_entry!("wifi_entry", worker_main);

unsafe extern "C" {
    fn wifi_entry();
}

extern "C" fn worker_main(arg: u64) -> ! {
    if let (Ok(service), Ok(wake), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
        Handle::from_raw(COMPLETION.load(Ordering::Acquire) as u32),
    ) {
        while Notification(wake).wait(Deadline::Never).is_ok() {
            fence(Ordering::Acquire);
            // SAFETY: the desktop signalled a request, and leaves the slot alone until it hears.
            let slot = unsafe { &mut *SLOT.0.get() };
            let request = slot.request.get(..slot.length).unwrap_or(&[]);
            let kind = (PROTOCOL, VERSION, slot.op);
            let service = Endpoint(service);
            let answer =
                toren_net::call(service, kind, request, &mut slot.reply, &mut slot.message);
            // They may have held the password.
            wipe(&mut slot.request);
            wipe(&mut slot.message);
            slot.answer = answer.ok();
            fence(Ordering::Release);
            if Notification(completion).signal(WIFI_READY).is_err() {
                break;
            }
        }
    }
    libtoren::thread_exit()
}
