// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asks the file service whether an unlock is wanted, hands it the password (ADR-0064 section 3) and
//! says that the desktop works (section 5), from a thread of its own: the check takes seconds, and the desktop must read its
//! input meanwhile.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, Ordering, fence};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, wire::Packet,
};

use crate::connections::UNLOCK_READY;
use crate::unlock_view::{FAILED, GONE, MAX_PASSWORD, Needs, WAIT, WRONG, wipe};

#[allow(dead_code)] // The whole protocol; the desktop uses two operations.
#[path = "../../tfs-protocol.rs"]
mod protocol;

const _: () = assert!(MAX_PASSWORD == protocol::MAX_PASSWORD);

const STACK: u64 = 0x2303_1000;
const STACK_BYTES: u64 = 16 * 1024;
/// The view shows its other buttons meanwhile, but holds their keys.
const LOOK_NS: u64 = 1_000_000_000;
/// As the `unlock` program waits at startup.
const UNLOCK_NS: u64 = 600_000_000_000;

const LOOK: u64 = 1;
const UNLOCK: u64 = 2;
const RAN: u64 = 3;

/// What the worker found out.
pub enum Answer {
    Look {
        /// `None`: nobody asks.
        asks: Option<Needs>,
        /// Whether the system is unlocked now; `None` if the file service did not say.
        unlocked: Option<bool>,
        /// The user's own system files are left out: the desktop did not start with them.
        skipped: bool,
    },
    /// A message ID of `unlock_view` if the system stays locked.
    Unlock(Result<(), &'static str>),
    /// Whether the file service knows now that the desktop works.
    Ran(bool),
}

/// The one request or its answer. It belongs to the desktop's thread while [`Worker::busy`] is
/// `None`, and to the worker from the signal on `wake` to the one on `UNLOCK_READY`.
struct Slot {
    /// `LOOK`, `UNLOCK` or `RAN`.
    kind: u64,
    message: [u8; HEADER + MAX_PASSWORD],
    /// Of the password.
    len: usize,
    answer: Option<Answer>,
}

const HEADER: usize = libtoren::wire::HEADER_SIZE;

struct Shared(UnsafeCell<Slot>);

// SAFETY: only one thread uses the slot at a time, see `Slot`.
unsafe impl Sync for Shared {}

static SLOT: Shared = Shared(UnsafeCell::new(Slot {
    kind: 0,
    message: [0; HEADER + MAX_PASSWORD],
    len: 0,
    answer: None,
}));

/// The desktop's notification, for the worker.
static COMPLETION: AtomicU64 = AtomicU64::new(0);

pub struct Worker {
    wake: OwnedHandle,
    files: Handle,
    busy: Option<u64>,
}

impl Worker {
    /// `files`: the `tfs-unlock` capability.
    pub fn start(files: Handle, completion: Notification) -> Result<Self, Error> {
        let wake = Notification::create()?;
        COMPLETION.store(completion.0.raw().into(), Ordering::Release);
        let arg = u64::from(files.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: a reserved stack with unmapped pages around it, used only by this worker. The
        // trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                system_unlock_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                arg,
            ) {
                let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
                return Err(error);
            }
        }
        Ok(Self {
            wake,
            files,
            busy: None,
        })
    }

    pub fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Whether a password is being tried.
    pub fn checking(&self) -> bool {
        self.busy == Some(UNLOCK)
    }

    pub fn look(&mut self) -> Result<(), Error> {
        self.submit(LOOK, &[])
    }

    /// Say that the desktop has run for a while.
    pub fn ran(&mut self) -> Result<(), Error> {
        self.submit(RAN, &[])
    }

    /// The same without the worker: the computer goes off next. Waits a second at most.
    pub fn ran_now(&self) {
        let _ = ran(self.files);
    }

    /// The caller wipes its own copy.
    pub fn unlock(&mut self, password: &[u8]) -> Result<(), Error> {
        self.submit(UNLOCK, password)
    }

    fn submit(&mut self, kind: u64, password: &[u8]) -> Result<(), Error> {
        if self.busy() {
            return Err(Error::WouldBlock);
        }
        // SAFETY: the worker is idle, so the slot is this thread's.
        let slot = unsafe { &mut *SLOT.0.get() };
        slot.message
            .get_mut(HEADER..HEADER + password.len())
            .ok_or(Error::InvalidArgument)?
            .copy_from_slice(password);
        slot.kind = kind;
        slot.len = password.len();
        slot.answer = None;
        fence(Ordering::Release);
        self.busy = Some(kind);
        Notification(self.wake.handle()).signal(1)
    }

    /// Call it when `UNLOCK_READY` comes.
    pub fn complete(&mut self) -> Option<Answer> {
        self.busy.take()?;
        fence(Ordering::Acquire);
        // SAFETY: the worker signalled that it is done with the slot.
        unsafe { (*SLOT.0.get()).answer.take() }
    }
}

libtoren::thread_entry!("system_unlock_entry", worker_main);

unsafe extern "C" {
    fn system_unlock_entry();
}

extern "C" fn worker_main(arg: u64) -> ! {
    if let (Ok(files), Ok(wake), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
        Handle::from_raw(COMPLETION.load(Ordering::Acquire) as u32),
    ) {
        while Notification(wake).wait(Deadline::Never).is_ok() {
            fence(Ordering::Acquire);
            // SAFETY: the desktop signalled a request, and leaves the slot alone until it hears.
            let slot = unsafe { &mut *SLOT.0.get() };
            let answer = match slot.kind {
                LOOK => look(files),
                RAN => Answer::Ran(ran(files)),
                _ => Answer::Unlock(unlock(files, slot)),
            };
            wipe(&mut slot.message);
            slot.answer = Some(answer);
            fence(Ordering::Release);
            if Notification(completion).signal(UNLOCK_READY).is_err() {
                break;
            }
        }
    }
    libtoren::thread_exit()
}

fn look(files: Handle) -> Answer {
    let mut storage = [0; HEADER + 4];
    let packet = call(files, &mut storage, protocol::SYSTEM_ASKED, 0, LOOK_NS);
    match packet.as_ref().map(|packet| packet.payload) {
        Ok([asked, needs, open, skipped]) => Answer::Look {
            asks: (*asked == 1).then_some(match *needs {
                protocol::NEEDS_NOTHING => Needs::Yes,
                protocol::NEEDS_WORDS => Needs::Words,
                _ => Needs::Password,
            }),
            unlocked: Some(*open == 1),
            skipped: *skipped == 1,
        },
        _ => Answer::Look {
            asks: None,
            unlocked: None,
            skipped: false,
        },
    }
}

fn ran(files: Handle) -> bool {
    let mut storage = [0; HEADER + 4];
    call(files, &mut storage, protocol::SYSTEM_RAN, 0, LOOK_NS).is_ok()
}

fn unlock(files: Handle, slot: &mut Slot) -> Result<(), &'static str> {
    call(
        files,
        &mut slot.message,
        protocol::SYSTEM_UNLOCK,
        slot.len,
        UNLOCK_NS,
    )
    .map(|_| ())
    .map_err(|code| match code {
        protocol::ERR_WRONG_SECRET => WRONG,
        protocol::ERR_TRY_LATER => WAIT,
        protocol::ERR_NOT_FOUND => GONE,
        _ => FAILED,
    })
}

/// One request with the payload that lies behind the header; `Err` is a `protocol::ERR_*` code.
fn call(
    files: Handle,
    storage: &mut [u8],
    op: u32,
    len: usize,
    timeout: u64,
) -> Result<Packet<'_>, u32> {
    let ipc = protocol::ERR_INTERNAL;
    let size = protocol::encode(storage, op, len).map_err(|_| ipc)?;
    let now = clock_get().map_err(|_| ipc)?;
    let reply = {
        let mut message = Message::new(storage).map_err(|_| ipc)?;
        message.set_len(size).map_err(|_| ipc)?;
        Endpoint(files)
            .call(&mut message, Deadline::At(now.saturating_add(timeout)))
            .map_err(|_| ipc)?;
        // Nothing is given here; what comes anyway is closed.
        message.caps().for_each(|cap| {
            OwnedHandle::from_received(cap);
        });
        message.bytes().len()
    };
    let packet = protocol::decode(&storage[..reply]).map_err(|_| ipc)?;
    match packet.payload {
        [a, b, c, d, ..] if packet.op == protocol::FAILURE => {
            Err(u32::from_le_bytes([*a, *b, *c, *d]))
        }
        _ if packet.op == op => Ok(packet),
        _ => Err(ipc),
    }
}
