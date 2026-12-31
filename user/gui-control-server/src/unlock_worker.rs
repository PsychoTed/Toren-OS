// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asks the file service whether an unlock is wanted, and the settings service whether somebody wants less protection
//! (ADR-0028). Hands the password to the file service (ADR-0064 section 3), which alone can check it, and
//! says that the desktop works (section 5). It also asks the disk manager for its plan, and says what was typed for it
//! (ADR-0078, `toren-ask`). All of this from a thread of its own: the check takes seconds, and the desktop must read its
//! input meanwhile.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU64, Ordering, fence};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, wire::Packet,
};

use toren_ask::{Question, Verdict};
use toren_settings::{Changes, Client};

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
/// The settings service writes the boot partition: three settings with a deadline of four seconds each.
const ALLOW_NS: u64 = 15_000_000_000;

const LOOK: u64 = 1;
const UNLOCK: u64 = 2;
const RAN: u64 = 3;
const PLAN: u64 = 4;

/// What the worker found out.
pub enum Answer {
    Look {
        /// `None`: nobody asks.
        asks: Option<Needs>,
        /// What they ask for, if it is less protection.
        changes: Changes,
        /// Whether the system is unlocked now; `None` if the file service did not say.
        unlocked: Option<bool>,
        /// The user's own system files are left out: the desktop did not start with them.
        skipped: bool,
    },
    /// A message ID of `unlock_view` if the system stays locked.
    Unlock(Result<(), &'static str>),
    /// The same for less protection.
    Allow(Result<(), &'static str>),
    /// The same for a plan.
    Plan(Result<(), &'static str>),
    /// Whether the file service knows now that the desktop works.
    Ran(bool),
}

/// The one request or its answer. It belongs to the desktop's thread while [`Worker::busy`] is
/// `None`, and to the worker from the signal on `wake` to the one on `UNLOCK_READY`.
struct Slot {
    /// `LOOK`, `UNLOCK`, `RAN` or `PLAN`.
    kind: u64,
    message: [u8; HEADER + MAX_PASSWORD],
    /// Of the password.
    len: usize,
    /// What the user allows with it; empty for an unlock.
    changes: Changes,
    /// The number of the plan that they allow.
    plan: u32,
    /// With the answer to `LOOK`: what the disk manager wants to change.
    asked: Option<Question>,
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
    changes: Changes::NONE,
    plan: 0,
    asked: None,
    answer: None,
}));

/// The desktop's notification, for the worker.
static COMPLETION: AtomicU64 = AtomicU64::new(0);
/// `settings-desktop`, or 0.
static SETTINGS: AtomicU64 = AtomicU64::new(0);
/// `disk-plan`, or 0.
static PLANS: AtomicU64 = AtomicU64::new(0);

pub struct Worker {
    wake: OwnedHandle,
    files: Handle,
    busy: Option<u64>,
}

impl Worker {
    /// `files`: the `tfs-unlock` capability. `settings`: `settings-desktop`. `plans`: `disk-plan`.
    pub fn start(
        files: Handle,
        [settings, plans]: [Option<Handle>; 2],
        completion: Notification,
    ) -> Result<Self, Error> {
        SETTINGS.store(settings.map_or(0, |s| s.raw().into()), Ordering::Release);
        PLANS.store(plans.map_or(0, |p| p.raw().into()), Ordering::Release);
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
        self.submit(LOOK, &[], Changes::NONE, 0)
    }

    /// Say that the desktop has run for a while.
    pub fn ran(&mut self) -> Result<(), Error> {
        self.submit(RAN, &[], Changes::NONE, 0)
    }

    /// The same without the worker: the computer goes off next. Waits a second at most.
    pub fn ran_now(&self) {
        let _ = ran(self.files);
    }

    /// Unlock the system, or allow `changes` if there are any. The caller wipes its own copy of the password.
    pub fn unlock(&mut self, password: &[u8], changes: Changes) -> Result<(), Error> {
        self.submit(UNLOCK, password, changes, 0)
    }

    /// The person typed this for the plan with this number.
    pub fn allow_plan(&mut self, number: u32, typed: &[u8]) -> Result<(), Error> {
        self.submit(PLAN, typed, Changes::NONE, number)
    }

    fn submit(
        &mut self,
        kind: u64,
        password: &[u8],
        changes: Changes,
        plan: u32,
    ) -> Result<(), Error> {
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
        slot.changes = changes;
        slot.plan = plan;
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

    /// The plan that waits for the user, right after an [`Answer::Look`]. They answer it before the rest.
    pub fn plan(&mut self) -> Option<Question> {
        if self.busy() {
            return None;
        }
        // SAFETY: the worker is idle, so the slot is this thread's.
        unsafe { (*SLOT.0.get()).asked.take() }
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
        let settings = Handle::from_raw(SETTINGS.load(Ordering::Acquire) as u32).ok();
        let settings = settings.map(Endpoint);
        let plans = Handle::from_raw(PLANS.load(Ordering::Acquire) as u32).ok();
        let plans = plans.map(Endpoint);
        while Notification(wake).wait(Deadline::Never).is_ok() {
            fence(Ordering::Acquire);
            // SAFETY: the desktop signalled a request, and leaves the slot alone until it hears.
            let slot = unsafe { &mut *SLOT.0.get() };
            let answer = match slot.kind {
                LOOK => look(files, settings, plans, &mut slot.asked),
                PLAN => Answer::Plan(allow_plan(plans, slot)),
                RAN => Answer::Ran(ran(files)),
                _ if slot.changes.is_empty() => {
                    Answer::Unlock(password(files, slot, protocol::SYSTEM_UNLOCK))
                }
                _ => Answer::Allow(allow(files, settings, slot)),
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

fn look(
    files: Handle,
    settings: Option<Endpoint>,
    plans: Option<Endpoint>,
    plan: &mut Option<Question>,
) -> Answer {
    *plan = plans.and_then(|plans| toren_ask::look(plans, within(LOOK_NS)?));
    let code = plan.as_ref().map(|_| Needs::Code);
    // Without an answer nobody asks.
    let changes = settings
        .and_then(|settings| toren_settings::asked(settings, within(LOOK_NS)?).ok())
        .unwrap_or_default();
    let mut storage = [0; HEADER + 4];
    let packet = call(files, &mut storage, protocol::SYSTEM_ASKED, 0, LOOK_NS);
    match packet.as_ref().map(|packet| packet.payload) {
        Ok([asked, needs, open, skipped]) => Answer::Look {
            asks: code.or(
                (*asked == 1 || !changes.is_empty()).then_some(match *needs {
                    protocol::NEEDS_NOTHING => Needs::Yes,
                    protocol::NEEDS_WORDS => Needs::Words,
                    _ => Needs::Password,
                }),
            ),
            changes,
            unlocked: Some(*open == 1),
            skipped: *skipped == 1,
        },
        _ => Answer::Look {
            asks: code,
            changes: Changes::NONE,
            unlocked: None,
            skipped: false,
        },
    }
}

/// Compares the code there, and hears when it has begun, not when it is done.
fn allow_plan(plans: Option<Endpoint>, slot: &Slot) -> Result<(), &'static str> {
    let typed = slot.message.get(HEADER..HEADER + slot.len).ok_or(FAILED)?;
    let (plans, deadline) = plans.zip(within(ALLOW_NS)).ok_or(FAILED)?;
    match toren_ask::allow(plans, slot.plan, typed, deadline) {
        Some(Verdict::Allowed) => Ok(()),
        Some(Verdict::WrongCode) => Err(WRONG),
        // The window has closed, and what it asked with it.
        Some(Verdict::Gone) | None => Err(GONE),
    }
}

fn ran(files: Handle) -> bool {
    let mut storage = [0; HEADER + 4];
    call(files, &mut storage, protocol::SYSTEM_RAN, 0, LOOK_NS).is_ok()
}

fn within(nanoseconds: u64) -> Option<Deadline> {
    let now = clock_get().ok()?;
    Some(Deadline::At(now.saturating_add(nanoseconds)))
}

/// The file service says whether it is the user, and only then the settings service hears that they allow it.
fn allow(files: Handle, settings: Option<Endpoint>, slot: &mut Slot) -> Result<(), &'static str> {
    use toren_settings::{ClientError, Status};
    let settings = Client(settings.ok_or(FAILED)?);
    password(files, slot, protocol::SYSTEM_CHECK)?;
    let deadline = within(ALLOW_NS).ok_or(FAILED)?;
    settings
        .allow(slot.changes, deadline)
        .map_err(|error| match error {
            ClientError::Service(Status::Expired) => GONE,
            _ => FAILED,
        })
}

/// `op`: `SYSTEM_UNLOCK` or `SYSTEM_CHECK`.
fn password(files: Handle, slot: &mut Slot, op: u32) -> Result<(), &'static str> {
    call(files, &mut slot.message, op, slot.len, UNLOCK_NS)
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
