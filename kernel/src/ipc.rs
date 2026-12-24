//! Synchronous IPC over endpoints (0.5 step 2, ADR-0023, docs/IPC.md).
//!
//! `call` sends a message and waits for the reply; `recv` takes the oldest
//! waiting message; `reply` answers it. A message is at most `MAX_DATA`
//! bytes and `MAX_TRANSFER` capabilities.
//!
//! **No kernel buffering beyond the caller.** A message lives in its
//! caller's `Call` until a receiver takes it, and every caller is a blocked
//! thread, so an endpoint never holds more than one message per thread:
//! a fast sender can only block itself. The data is copied twice (caller →
//! kernel buffer → receiver), each time only under one address space's own
//! lock; a direct copy is decided by measurement later.
//!
//! **Capabilities move.** Sending a capability takes it out of the sender's
//! table (`Table::detach`). A message that is never delivered closes them.
//! A revoked capability still arrives, as a handle that answers
//! `CAP_REVOKED`. Receiving needs `MAX_TRANSFER` free table entries, set
//! aside before a message is taken, so delivery never fails half-way.
//!
//! **Peers.** When the last capability that can receive on an endpoint is
//! gone, every waiting and later caller gets `PEER_DEAD`; when the last one
//! that can send is gone, waiting receivers get it once the queue is empty.
//! When a process ends, the calls it had received but not answered fail
//! with `PEER_DEAD`. A caller that times out or dies abandons its call: a
//! late reply gets `PEER_DEAD` and its capabilities are closed.
//!
//! **Lock order:** endpoint queue → call → scheduler. Messages and detached
//! capabilities are dropped only after these locks are released (closing a
//! capability can lock an endpoint).

#[cfg(feature = "selftest")]
use crate::cap;
use crate::cap::{CapError, Detached, Endpoint, MAX_TRANSFER, Object, Table, rights};
use crate::mm::tryarc::TryArc;
use crate::sched::{MAX_THREADS, Waiters};
use crate::sync::Mutex;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// Largest message, in bytes.
pub const MAX_DATA: usize = 4096;
/// Calls a process may have received and not yet answered.
pub const MAX_PENDING: usize = 16;
/// The call that each thread has in a queue, and the thread whose call comes after it there. By the threads'
/// places in the scheduler's table. A thread waits for one call at a time, so it is in one queue at most, and a
/// queue has a fixed size however many calls wait. All of it is behind that queue's lock; those here only
/// satisfy the compiler, and are never waited for.
static QUEUED: [Mutex<Queued>; MAX_THREADS] = [const { Mutex::new(Queued { call: None, next: 0 }) }; MAX_THREADS];
const END: u16 = u16::MAX;

struct Queued {
    call: Option<TryArc<Call>>,
    next: u16,
}

/// Status codes (docs/ABI.md).
pub mod code {
    pub use crate::syscall::{CAP_DENIED, CAP_REVOKED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, PEER_DEAD, TIMED_OUT, WOULD_BLOCK};
}

pub fn cap_code(e: CapError) -> u64 {
    match e {
        CapError::InvalidHandle => code::INVALID_HANDLE,
        CapError::Denied => code::CAP_DENIED,
        CapError::Busy => code::WOULD_BLOCK,
        CapError::Revoked => code::CAP_REVOKED,
        CapError::NoMemory => code::NO_MEMORY,
        CapError::InvalidArgument => code::INVALID_ARGUMENT,
    }
}

/// A message in the kernel.
pub struct Message {
    pub data: Vec<u8>,
    pub caps: [Option<Detached>; MAX_TRANSFER],
}

impl Message {
    pub fn new(data: Vec<u8>) -> Message {
        Message { data, caps: [const { None }; MAX_TRANSFER] }
    }
}

enum State {
    /// Waiting in the endpoint's queue.
    Queued(Message),
    /// A receiver has it (the reply may be at most `Call::capacity`).
    Taken,
    Replied(Message),
    Failed(u64),
    /// The caller gave up (deadline or its process ended).
    Abandoned,
}

/// One `call`, shared by the caller, the endpoint queue and the receiver.
pub struct Call {
    caller: u64,
    /// The caller's place in the scheduler's table, which it has as long as it waits.
    slot: u16,
    capacity: u32,
    /// The badge of the capability the call came through (0 = none,
    /// ADR-0037): the receiver reads it with `ipc_badge`.
    badge: u64,
    state: Mutex<State>,
}

/// An endpoint's waiting calls and receivers (inside `cap::Endpoint`).
pub struct Queue {
    /// The callers, in `QUEUED`.
    first: u16,
    last: u16,
    /// Threads blocked in `recv` (woken all at once; they re-check).
    receivers: Waiters,
    /// Raised when a call is queued or the last sender goes
    /// (`endpoint_bind`, GUI-017): a server with many endpoints waits on
    /// one notification instead of polling each. Counted as a sender of
    /// the notification.
    pub(crate) bound: Option<(TryArc<Notification>, u64)>,
    /// Set by `close`: new calls fail with `PEER_DEAD` (shutdown).
    closed: bool,
}

impl Queue {
    pub const fn new() -> Queue {
        Queue { first: END, last: END, receivers: Waiters::new(), bound: None, closed: false }
    }

    /// Whether the server is ready for its first call: a thread is blocked
    /// in `recv` on this endpoint, or the endpoint is bound to a notification
    /// (a server that waits on several endpoints, such as a block driver with
    /// its read-only `block-ro` endpoint, binds them and waits there).
    pub(crate) fn has_receiver(&self) -> bool {
        !self.receivers.is_empty() || self.bound.is_some()
    }

    /// `c` must be the current thread's.
    fn push(&mut self, c: TryArc<Call>) {
        let slot = c.slot;
        *QUEUED[slot as usize].lock() = Queued { call: Some(c), next: END };
        match self.last {
            END => self.first = slot,
            last => QUEUED[last as usize].lock().next = slot,
        }
        self.last = slot;
    }

    fn pop(&mut self) -> Option<TryArc<Call>> {
        match self.first {
            END => None,
            first => self.unlink(END, first),
        }
    }

    /// Take `slot` out, which comes after `before` (`END`: it is the first).
    fn unlink(&mut self, before: u16, slot: u16) -> Option<TryArc<Call>> {
        let Queued { call, next } = core::mem::replace(&mut *QUEUED[slot as usize].lock(), Queued { call: None, next: END });
        match before {
            END => self.first = next,
            before => QUEUED[before as usize].lock().next = next,
        }
        if self.last == slot {
            self.last = before;
        }
        call
    }

    /// Take `c` out of the queue if it is still there (keeps the order).
    fn remove(&mut self, c: &TryArc<Call>) -> Option<TryArc<Call>> {
        let (mut before, mut at) = (END, self.first);
        while at != END {
            if at == c.slot {
                return self.unlink(before, at);
            }
            before = at;
            at = QUEUED[at as usize].lock().next;
        }
        None
    }

    fn is_empty(&self) -> bool {
        self.first == END
    }
}

/// Fail every waiting call with `PEER_DEAD` (no receiver can exist again).
pub fn receivers_gone(e: &Endpoint) {
    loop {
        let old = {
            let mut q = e.queue.lock();
            let Some(c) = q.pop() else { return };
            let mut st = c.state.lock();
            if !matches!(*st, State::Queued(_)) {
                continue;
            }
            crate::sched::wake_at(c.caller, c.slot);
            core::mem::replace(&mut *st, State::Failed(code::PEER_DEAD))
        };
        // The message (and the capabilities in it) after the locks.
        drop(old);
    }
}

/// Refuse new calls on `e` (`PEER_DEAD`) and fail the queued ones. A call
/// a receiver already took still gets its reply. Used at shutdown to stop
/// a service taking new work.
pub fn close(e: &Endpoint) {
    e.queue.lock().closed = true;
    receivers_gone(e);
}

/// After `close`: whether no call is queued and a receiver waits again, so
/// the call it last took is answered.
pub fn closed_and_idle(e: &Endpoint) -> bool {
    let q = e.queue.lock();
    q.closed && q.is_empty() && !q.receivers.is_empty()
}

/// Wake waiting receivers: no sender is left (they get `PEER_DEAD` once the
/// queue is empty).
pub fn senders_gone(e: &Endpoint) {
    let bound = {
        let mut q = e.queue.lock();
        q.receivers.wake_all();
        q.bound.clone()
    };
    if let Some((n, bits)) = bound {
        n.raise(bits);
    }
}

/// `endpoint_bind`: raise `bits` in `notify` whenever a call is queued on
/// the endpoint `h` (needs `RECEIVE`) or its last sender goes, at once if
/// calls are waiting; replaces an earlier binding; `None` removes it.
pub fn bind_endpoint(t: &Table, h: u32, notify: Option<(TryArc<Notification>, u64)>) -> Result<(), u64> {
    let Object::Endpoint(ep) = t.object(h, rights::RECEIVE).map_err(cap_code)? else {
        return Err(code::CAP_DENIED);
    };
    if let Some((n, _)) = &notify {
        n.holder_added(rights::SEND);
    }
    let (old, now) = {
        let mut q = ep.queue.lock();
        let now = !q.is_empty() || ep.senders() == 0;
        (core::mem::replace(&mut q.bound, notify.clone()), now)
    };
    if let Some((n, _)) = old {
        n.holder_gone(rights::SEND);
    }
    if let (Some((n, bits)), true) = (notify, now) {
        n.raise(bits);
    }
    Ok(())
}

/// Calls a process has received and not answered yet, by token.
pub struct Pending {
    calls: Mutex<[Option<(u64, TryArc<Call>)>; MAX_PENDING]>,
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

impl Pending {
    pub const fn new() -> Pending {
        Pending { calls: Mutex::new([const { None }; MAX_PENDING]) }
    }

    fn has_room(&self) -> bool {
        self.calls.lock().iter().any(|c| c.is_none())
    }

    fn put(&self, token: u64, c: TryArc<Call>) -> Result<(), TryArc<Call>> {
        let mut calls = self.calls.lock();
        match calls.iter_mut().find(|c| c.is_none()) {
            Some(slot) => {
                *slot = Some((token, c));
                Ok(())
            }
            None => Err(c),
        }
    }

    /// The badge of the open call `token` (`ipc_badge`, ADR-0037); `None`
    /// if this process has no such call.
    pub fn badge(&self, token: u64) -> Option<u64> {
        let calls = self.calls.lock();
        calls.iter().flatten().find(|(t, _)| *t == token).map(|(_, c)| c.badge)
    }

    fn take(&self, token: u64) -> Option<TryArc<Call>> {
        let mut calls = self.calls.lock();
        let slot = calls.iter_mut().find(|c| c.as_ref().is_some_and(|(t, _)| *t == token))?;
        slot.take().map(|(_, c)| c)
    }

    /// The process is ending: its callers get `PEER_DEAD`.
    pub fn fail_all(&self) {
        let calls = core::mem::replace(&mut *self.calls.lock(), [const { None }; MAX_PENDING]);
        for (_, c) in calls.into_iter().flatten() {
            fail(&c, code::PEER_DEAD);
        }
    }

    #[cfg(feature = "selftest")]
    pub fn len(&self) -> usize {
        self.calls.lock().iter().filter(|c| c.is_some()).count()
    }
}

/// Give up a received call without answering: its caller gets
/// `PEER_DEAD`.
pub fn abort(pending: &Pending, token: u64) {
    reject(pending, token, code::PEER_DEAD);
}

pub(crate) fn reject(pending: &Pending, token: u64, status: u64) {
    if let Some(c) = pending.take(token) {
        fail(&c, status);
    }
}

/// Fail a taken call (wakes its caller).
fn fail(c: &Call, status: u64) {
    let mut st = c.state.lock();
    if let State::Taken = *st {
        *st = State::Failed(status);
        crate::sched::wake_at(c.caller, c.slot);
    }
}

/// When a wait ends.
#[derive(Clone, Copy)]
pub struct Deadline {
    /// Timer tick (`u64::MAX` = never).
    until: u64,
    /// 0 was given: do not wait at all.
    now: bool,
}

impl Deadline {
    /// From an absolute `clock_get` time in nanoseconds: 0 = do not wait,
    /// `u64::MAX` = wait forever.
    pub fn from_ns(ns: u64) -> Deadline {
        if ns == u64::MAX {
            return Deadline { until: u64::MAX, now: false };
        }
        if ns == 0 {
            return Deadline { until: 0, now: true };
        }
        let left = ns.saturating_sub(crate::arch::monotonic_ns());
        let tick_ns = 1_000_000_000 / crate::time::HZ;
        // Rounded up plus one tick, like `sleep_ms`: never early.
        Deadline { until: crate::time::ticks().saturating_add(left.div_ceil(tick_ns)).saturating_add(1), now: false }
    }

    fn passed(&self) -> bool {
        self.now || crate::time::ticks() >= self.until
    }
}

/// What `call` gives back.
pub struct Reply {
    pub data: Vec<u8>,
    pub handles: [u32; MAX_TRANSFER],
    pub count: usize,
}

/// Send `msg` (data and the capabilities `send`) on the endpoint `h` (needs
/// `SEND`, and `GRANT` to carry capabilities) and wait for the reply, which
/// may be at most `capacity` bytes. `killed` says the caller's process is
/// ending.
pub fn call(t: &Table, h: u32, data: Vec<u8>, send: &[u32], capacity: usize, deadline: Deadline, killed: &dyn Fn() -> bool) -> Result<Reply, u64> {
    if data.len() > MAX_DATA || capacity > MAX_DATA || send.len() > MAX_TRANSFER {
        return Err(code::INVALID_ARGUMENT);
    }
    let need = if send.is_empty() { rights::SEND } else { rights::SEND | rights::GRANT };
    let (ep, _once, badge) = t.use_endpoint_badged(h, need).map_err(cap_code)?;
    if ep.receivers() == 0 {
        return Err(code::PEER_DEAD);
    }
    // Room for the reply's capabilities before anything moves.
    let slots = t.reserve(MAX_TRANSFER).map_err(cap_code)?;
    let call = TryArc::new(Call { caller: crate::sched::current_id(), slot: crate::sched::current_slot(), capacity: capacity as u32, badge, state: Mutex::new(State::Abandoned) })
        .map_err(|_| code::NO_MEMORY)?;
    let mut msg = Message::new(data);
    msg.caps = t.detach(send).map_err(cap_code)?;
    // The receiver runs on this core as soon as this thread sleeps.
    let mut handover = None;
    let bound = {
        let mut q = ep.queue.lock();
        // Checked under the queue lock: `receivers_gone` drains after the
        // count reached 0, so a call queued here is always seen.
        let refuse = if ep.receivers() == 0 || q.closed {
            Some(code::PEER_DEAD)
        } else if deadline.now && q.receivers.is_empty() {
            Some(code::WOULD_BLOCK)
        } else {
            None
        };
        if let Some(code) = refuse {
            drop(q);
            drop(msg);
            return Err(code);
        }
        *call.state.lock() = State::Queued(msg);
        q.push(call.clone());
        q.receivers.wake_all_for(&mut handover);
        q.bound.clone()
    };
    if let Some((n, bits)) = bound {
        n.raise_for(bits, &mut handover);
    }
    // A receiver was waiting: "do not wait" applied to the hand-over only.
    let deadline = if deadline.now { Deadline { until: u64::MAX, now: false } } else { deadline };
    let reply = loop {
        {
            let mut st = call.state.lock();
            match &*st {
                State::Replied(_) => {
                    let State::Replied(m) = core::mem::replace(&mut *st, State::Abandoned) else { unreachable!() };
                    break m;
                }
                State::Failed(c) => return Err(*c),
                _ => {}
            }
        }
        if deadline.passed() || killed() {
            break give_up(&ep, &call)?;
        }
        crate::sched::block_for(deadline.until, handover.take());
    };
    let (handles, count) = slots.attach(reply.caps);
    Ok(Reply { data: reply.data, handles, count })
}

/// The caller stops waiting: out of the queue if it is still there, and
/// marked abandoned so a late reply fails. A reply that already came wins.
fn give_up(ep: &Endpoint, call: &TryArc<Call>) -> Result<Message, u64> {
    let (removed, old) = {
        let mut q = ep.queue.lock();
        let removed = q.remove(call);
        let old = core::mem::replace(&mut *call.state.lock(), State::Abandoned);
        (removed, old)
    };
    drop(removed);
    match old {
        State::Replied(m) => Ok(m),
        State::Failed(c) => Err(c),
        // A queued message (and its capabilities) is dropped here, after
        // the locks.
        _ => Err(code::TIMED_OUT),
    }
}

/// What `recv` gives back.
pub struct Received {
    pub token: u64,
    pub data: Vec<u8>,
    pub handles: [u32; MAX_TRANSFER],
    pub count: usize,
    /// The longest reply the caller accepts.
    pub reply_capacity: u32,
}

/// Take the oldest message on endpoint `h` (needs `RECEIVE`), at most
/// `capacity` bytes. A message that is too long fails its caller with
/// `INVALID_ARGUMENT` and the next one is taken.
pub fn recv(t: &Table, pending: &Pending, h: u32, capacity: usize, deadline: Deadline, killed: &dyn Fn() -> bool) -> Result<Received, u64> {
    if capacity > MAX_DATA {
        return Err(code::INVALID_ARGUMENT);
    }
    let (ep, _once) = t.use_endpoint(h, rights::RECEIVE).map_err(cap_code)?;
    if !pending.has_room() {
        return Err(code::NO_MEMORY);
    }
    let slots = t.reserve(MAX_TRANSFER).map_err(cap_code)?;
    let (c, msg) = loop {
        let mut too_long: Option<Message> = None;
        let mut waiting = false;
        let got = {
            let mut q = ep.queue.lock();
            let got = match q.pop() {
                Some(c) => {
                    let mut st = c.state.lock();
                    if let State::Queued(m) = &*st {
                        if m.data.len() > capacity {
                            let State::Queued(m) = core::mem::replace(&mut *st, State::Failed(code::INVALID_ARGUMENT)) else { unreachable!() };
                            too_long = Some(m);
                            crate::sched::wake_at(c.caller, c.slot);
                            None
                        } else {
                            let State::Queued(m) = core::mem::replace(&mut *st, State::Taken) else { unreachable!() };
                            drop(st);
                            Some(Ok((c, m)))
                        }
                    } else {
                        None
                    }
                }
                None if ep.senders() == 0 => Some(Err(code::PEER_DEAD)),
                None if deadline.passed() || killed() => Some(Err(if deadline.now { code::WOULD_BLOCK } else { code::TIMED_OUT })),
                None => {
                    q.receivers.add_current();
                    waiting = true;
                    None
                }
            };
            // However `recv` ends, it stops waiting under this same lock
            // (DOS-058): a stale entry would make `call` with deadline 0
            // queue on a receiver that is gone, and wait forever.
            if got.is_some() {
                q.receivers.remove_current();
            }
            got
        };
        drop(too_long);
        match got {
            Some(Ok(x)) => break x,
            Some(Err(e)) => {
                crate::testhook::pause(crate::testhook::Point::IpcRecvExit);
                return Err(e);
            }
            // A message was refused (or its caller had gone): look at the
            // next one. Sleep only when registered as waiting, else no
            // `call` would wake us.
            None if !waiting => continue,
            None => {}
        }
        crate::sched::block(deadline.until);
    };
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    let reply_capacity = c.capacity;
    if let Err(c) = pending.put(token, c) {
        // Only this process's other threads can fill `pending` between the
        // check above and here: fail the call rather than lose it silently.
        fail(&c, code::PEER_DEAD);
        drop(msg);
        return Err(code::NO_MEMORY);
    }
    let (handles, count) = slots.attach(msg.caps);
    Ok(Received { token, data: msg.data, handles, count, reply_capacity })
}

/// Answer the call `token` (received by this process) with `data` and the
/// capabilities `send`. `PEER_DEAD` if the caller gave up; then nothing
/// moved. A reply longer than the caller accepts gives `INVALID_ARGUMENT`
/// and the call stays open.
pub fn reply(t: &Table, pending: &Pending, token: u64, data: Vec<u8>, send: &[u32]) -> Result<(), u64> {
    reply_with(pending, token, data, send, || t.detach(send))
}

pub(crate) fn reply_with_kernel_grant(t: &Table, pending: &Pending, token: u64, grant: u32) -> Result<(), u64> {
    reply_with_kernel_grants(t, pending, token, &[grant])
}

/// Answer with capabilities the kernel holds in `t` (not transferable
/// ones included); they move only if the reply is delivered.
pub(crate) fn reply_with_kernel_grants(t: &Table, pending: &Pending, token: u64, grants: &[u32]) -> Result<(), u64> {
    reply_with(pending, token, Vec::new(), grants, || t.detach_kernel_grants(grants))
}

fn reply_with(
    pending: &Pending, token: u64, data: Vec<u8>, send: &[u32],
    detach: impl FnOnce() -> Result<[Option<Detached>; MAX_TRANSFER], CapError>,
) -> Result<(), u64> {
    if data.len() > MAX_DATA || send.len() > MAX_TRANSFER {
        return Err(code::INVALID_ARGUMENT);
    }
    let c = pending.take(token).ok_or(code::INVALID_ARGUMENT)?;
    let open = matches!(*c.state.lock(), State::Taken);
    if !open {
        return Err(code::PEER_DEAD);
    }
    let back = |c: TryArc<Call>, e: u64| {
        // Keep the call open for another try; if `pending` is full now
        // (cannot happen: we just took its slot) the caller is failed.
        if let Err(c) = pending.put(token, c) {
            fail(&c, code::PEER_DEAD);
        }
        Err(e)
    };
    if data.len() > c.capacity as usize {
        return back(c, code::INVALID_ARGUMENT);
    }
    let caps = match detach() {
        Ok(caps) => caps,
        Err(e) => return back(c, cap_code(e)),
    };
    let mut msg = Message::new(data);
    msg.caps = caps;
    let mut st = c.state.lock();
    if let State::Taken = *st {
        *st = State::Replied(msg);
        crate::sched::wake_at(c.caller, c.slot);
        Ok(())
    } else {
        drop(st);
        drop(msg);
        Err(code::PEER_DEAD)
    }
}

// ---- Notifications (0.5 step 3) ----

/// A notification: one 64-bit word. `signal` ORs bits into it (needs
/// `SEND`), `wait` takes and clears them (needs `RECEIVE`), blocking while
/// it is 0. No data, no queue: signals before a wait are merged, never lost.
pub struct Notification {
    /// Unique number (`cap list`).
    pub id: u64,
    word: AtomicU64,
    senders: core::sync::atomic::AtomicUsize,
    waiters: Mutex<Waiters>,
}

static LIVE_NOTIFICATIONS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static NEXT_NOTIFICATION: AtomicU64 = AtomicU64::new(1);

/// Notifications that exist right now (for leak checks).
#[cfg(feature = "selftest")]
pub fn live_notifications() -> usize {
    LIVE_NOTIFICATIONS.load(Ordering::Relaxed)
}

const NO_WAITERS: Mutex<Waiters> = Mutex::new(Waiters::new());

impl Notification {
    /// A new notification on the heap. `None` if the heap is out of memory.
    pub fn create() -> Option<TryArc<Notification>> {
        // SAFETY: all four fields are written.
        let n = unsafe {
            TryArc::new_init(|p: *mut Notification| {
                core::ptr::addr_of_mut!((*p).id).write(NEXT_NOTIFICATION.fetch_add(1, Ordering::Relaxed));
                core::ptr::addr_of_mut!((*p).word).write(AtomicU64::new(0));
                core::ptr::addr_of_mut!((*p).senders).write(core::sync::atomic::AtomicUsize::new(0));
                core::ptr::addr_of_mut!((*p).waiters).write(NO_WAITERS);
            })
        }?;
        LIVE_NOTIFICATIONS.fetch_add(1, Ordering::Relaxed);
        Some(n)
    }

    pub(crate) fn holder_added(&self, r: u32) {
        if r & rights::SEND != 0 {
            self.senders.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// The kernel signals (a revoked memory mapping, `mm::memobj`): OR
    /// `bits` in and wake the waiters, as `notify_signal` does.
    pub(crate) fn raise(&self, bits: u64) {
        self.word.fetch_or(bits, Ordering::AcqRel);
        self.waiters.lock().wake_all();
    }

    /// `raise` by a thread that then sleeps until whoever waits has answered it.
    fn raise_for(&self, bits: u64, handover: &mut Option<crate::sched::Handover>) {
        self.word.fetch_or(bits, Ordering::AcqRel);
        self.waiters.lock().wake_all_for(handover);
    }

    /// Take and clear the bits (self-tests, `test=user_shell`).
    pub(crate) fn take_bits(&self) -> u64 {
        self.word.swap(0, Ordering::AcqRel)
    }

    pub(crate) fn holder_gone(&self, r: u32) {
        if r & rights::SEND != 0 && self.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Waiters learn that no signal can come.
            self.waiters.lock().wake_all();
        }
    }
}

impl Drop for Notification {
    fn drop(&mut self) {
        LIVE_NOTIFICATIONS.fetch_sub(1, Ordering::Relaxed);
    }
}

fn notification(t: &Table, h: u32, need: u32) -> Result<TryArc<Notification>, u64> {
    match t.object(h, need).map_err(cap_code)? {
        Object::Notification(n) => Ok(n),
        _ => Err(code::CAP_DENIED),
    }
}

/// OR `bits` (not 0) into the notification `h` (needs `SEND`) and wake
/// whoever waits.
pub fn signal(t: &Table, h: u32, bits: u64) -> Result<(), u64> {
    if bits == 0 {
        return Err(code::INVALID_ARGUMENT);
    }
    let n = notification(t, h, rights::SEND)?;
    n.word.fetch_or(bits, Ordering::AcqRel);
    // After the OR, under the lock a waiter registers under: a waiter that
    // saw 0 is in the list by now, or will see the bits.
    n.waiters.lock().wake_all();
    Ok(())
}

/// Take and clear the bits of notification `h` (needs `RECEIVE`), waiting
/// until some are set. `PEER_DEAD` when none are set and no capability that
/// can signal exists.
pub fn wait(t: &Table, h: u32, deadline: Deadline, killed: &dyn Fn() -> bool) -> Result<u64, u64> {
    let n = notification(t, h, rights::RECEIVE)?;
    let result = loop {
        let bits = n.word.swap(0, Ordering::AcqRel);
        if bits != 0 {
            break Ok(bits);
        }
        {
            let mut w = n.waiters.lock();
            if n.word.load(Ordering::Acquire) != 0 {
                continue;
            }
            if n.senders.load(Ordering::Acquire) == 0 {
                break Err(code::PEER_DEAD);
            }
            if deadline.passed() || killed() {
                break Err(if deadline.now { code::WOULD_BLOCK } else { code::TIMED_OUT });
            }
            w.add_current();
        }
        crate::sched::block(deadline.until);
    };
    n.waiters.lock().remove_current();
    result
}

/// Wait for a notification and check that signals from several cores are
/// never lost: each worker sets its own bit once per round and waits until
/// the round is over; the waiter collects bits until it has all of them.
#[cfg(feature = "selftest")]
pub fn test_notify() -> bool {
    use cap::flags::TRANSFERABLE;
    use rights::*;
    let threads = crate::sched::list().len();
    let base = (cap::live_nodes(), live_notifications());
    let never = || false;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("notify fail={}", what));
            ok = false;
        }
    };
    {
        let Ok(t) = Table::new() else { return false };
        let Ok(t) = TryArc::new(t) else { return false };
        let Some(n) = Notification::create() else { return false };
        let Ok(h) = t.insert_root(Object::Notification(n), SEND | RECEIVE | REVOKE, TRANSFERABLE) else { return false };
        let (sig, rcv) = (t.derive(h, SEND, 0).unwrap_or(0), t.derive(h, RECEIVE, 0).unwrap_or(0));
        check("kind", t.info(h).is_ok_and(|i| i.kind == cap::Kind::Notification));
        check("zero_bits", signal(&t, sig, 0) == Err(code::INVALID_ARGUMENT));
        check("signal_right", signal(&t, rcv, 1) == Err(code::CAP_DENIED));
        check("wait_right", wait(&t, sig, Deadline::from_ns(0), &never) == Err(code::CAP_DENIED));
        check("not_endpoint", call(&t, h, Vec::new(), &[], 0, Deadline::from_ns(0), &never).err() == Some(code::CAP_DENIED));
        check("empty_now", wait(&t, rcv, Deadline::from_ns(0), &never) == Err(code::WOULD_BLOCK));
        check("timeout", wait(&t, rcv, after_ms(20), &never) == Err(code::TIMED_OUT));
        check("merged", signal(&t, sig, 1).is_ok() && signal(&t, sig, 4).is_ok() && wait(&t, rcv, Deadline::from_ns(0), &never) == Ok(5));
        check("cleared", wait(&t, rcv, Deadline::from_ns(0), &never) == Err(code::WOULD_BLOCK));
        // Signals from several cores, many rounds.
        let online = crate::arch::smp::online_count().max(1);
        let workers = online.clamp(2, 8);
        let all = (1u64 << workers) - 1;
        ROUND.store(0, Ordering::Release);
        for w in 0..workers {
            let t = t.clone();
            let r = crate::sched::spawn_on(w % online, "notify-sig", move || {
                for round in 1..=ROUNDS {
                    while ROUND.load(Ordering::Acquire) < round - 1 {
                        crate::sched::yield_now();
                    }
                    let _ = signal(&t, sig, 1 << w);
                    while ROUND.load(Ordering::Acquire) < round {
                        crate::sched::yield_now();
                    }
                }
            });
            check("spawn", r.is_ok());
        }
        let mut rounds_ok = true;
        for round in 1..=ROUNDS {
            let mut got = 0;
            while got != all {
                // A signal must wake the waiter, not just be found when
                // the deadline ends the wait.
                let d = after_ms(1000);
                match wait(&t, rcv, d, &never) {
                    Ok(b) if crate::time::ticks() < d.until => got |= b,
                    _ => break,
                }
            }
            rounds_ok &= got == all;
            ROUND.store(round, Ordering::Release);
            if !rounds_ok {
                break;
            }
        }
        ROUND.store(ROUNDS, Ordering::Release);
        check("no_lost_signal", rounds_ok);
        check("workers_done", crate::sched::wait_threads(threads, 5000));
        // No sender left: a waiter gets PEER_DEAD.
        let _ = t.close(sig);
        let _ = t.revoke(h);
        let Ok(t2) = Table::new() else { return false };
        let Some(n2) = Notification::create() else { return false };
        let Ok(r2) = t2.insert_root(Object::Notification(n2), RECEIVE, 0) else { return false };
        check("no_senders", wait(&t2, r2, after_ms(2000), &never) == Err(code::PEER_DEAD));
    }
    check("leaks", (cap::live_nodes(), live_notifications()) == base);
    ok & crate::sched::wait_threads(threads, 3000)
}

#[cfg(feature = "selftest")]
const ROUNDS: u64 = 200;
#[cfg(feature = "selftest")]
static ROUND: AtomicU64 = AtomicU64::new(0);

// ---- Self-tests ----

/// Move capability `h` of table `from` into table `to` (as IPC would).
#[cfg(feature = "selftest")]
fn hand_over(from: &Table, h: u32, to: &Table) -> Option<u32> {
    let slots = to.reserve(1).ok()?;
    let caps = from.detach(&[h]).ok()?;
    let (handles, n) = slots.attach(caps);
    (n == 1).then_some(handles[0])
}

#[cfg(feature = "selftest")]
fn after_ms(ms: u64) -> Deadline {
    Deadline::from_ns(crate::arch::monotonic_ns() + ms * 1_000_000)
}

/// IPC between kernel threads with their own tables: errors for every
/// misuse, echo, capability transfer (move, revoked in flight, without
/// `GRANT`, not transferable), too long messages and replies, timeouts,
/// abandoned calls, `PEER_DEAD` both ways, and nothing left behind.
#[cfg(feature = "selftest")]
pub fn test_ipc() -> bool {
    use cap::flags::TRANSFERABLE;
    use rights::*;
    let threads = crate::sched::list().len();
    let base = (cap::live_nodes(), cap::live_endpoints());
    let never = || false;
    let forever = Deadline::from_ns(u64::MAX);
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("ipc fail={}", what));
            ok = false;
        }
    };
    stale_receiver(&mut check);
    {
        let (Ok(ts), Ok(tc)) = (Table::new(), Table::new()) else { return false };
        let (Ok(ts), Ok(tc)) = (TryArc::new(ts), TryArc::new(tc)) else { return false };
        let Ok(pending) = TryArc::new(Pending::new()) else { return false };
        let Some(ep) = Endpoint::create() else { return false };
        let Ok(e) = ts.insert_root(Object::Endpoint(ep), SEND | RECEIVE | GRANT | REVOKE, TRANSFERABLE) else { return false };
        let give = |r: u32, f: u32| ts.derive(e, r, f).ok().and_then(|h| hand_over(&ts, h, &tc));
        let (Some(c), Some(c_nogrant)) = (give(SEND | GRANT | REVOKE, TRANSFERABLE), give(SEND, TRANSFERABLE)) else { return false };
        // Without anyone waiting.
        check("recv_now", recv(&ts, &pending, e, 64, Deadline::from_ns(0), &never).err() == Some(code::WOULD_BLOCK));
        let t0 = crate::time::ticks();
        check("recv_timeout", recv(&ts, &pending, e, 64, after_ms(30), &never).err() == Some(code::TIMED_OUT));
        check("recv_waited", crate::time::ticks() - t0 >= 3);
        check("call_now", call(&tc, c, Vec::new(), &[], 64, Deadline::from_ns(0), &never).err() == Some(code::WOULD_BLOCK));
        check("call_rights", recv(&tc, &pending, c, 64, Deadline::from_ns(0), &never).err() == Some(code::CAP_DENIED));
        check("bad_token", reply(&ts, &pending, 999_999, Vec::new(), &[]) == Err(code::INVALID_ARGUMENT));
        check("too_big", call(&tc, c, alloc::vec![0; MAX_DATA + 1], &[], 64, forever, &never).err() == Some(code::INVALID_ARGUMENT));
        let Ok(receiver) = ts.derive(e, RECEIVE, cap::flags::ONCE) else { return false };
        check("once_bind_denied", bind_endpoint(&ts, receiver, None) == Err(code::CAP_DENIED));
        check("once_invalid_argument", recv(&ts, &pending, receiver, MAX_DATA + 1, forever, &never).err() == Some(code::INVALID_ARGUMENT));
        check("once_recv_timeout", recv(&ts, &pending, receiver, 64, after_ms(30), &never).err() == Some(code::TIMED_OUT));
        check("once_recv_consumed", ts.info(receiver).err() == Some(CapError::InvalidHandle));
        let Ok(sender) = tc.derive(c, SEND, cap::flags::ONCE) else { return false };
        check("once_call_now", call(&tc, sender, Vec::new(), &[], 64, Deadline::from_ns(0), &never).err() == Some(code::WOULD_BLOCK));
        check("once_call_consumed", tc.info(sender).err() == Some(CapError::InvalidHandle));
        // Capabilities the call may not carry stay where they were.
        let own = tc.derive(c, SEND, 0).unwrap_or(0);
        check("not_transferable", call(&tc, c, Vec::new(), &[own], 64, after_ms(10), &never).err() == Some(code::CAP_DENIED));
        check("no_grant", call(&tc, c_nogrant, Vec::new(), &[c], 64, after_ms(10), &never).err() == Some(code::CAP_DENIED));
        check("kept", tc.info(own).is_ok() && tc.info(c).is_ok());
        let _ = tc.close(own);
        // Echo server: every byte + 1; "big" asks for a 100-byte reply
        // first (too long for the caller), then a fitting one.
        let server = {
            let (ts, pending) = (ts.clone(), pending.clone());
            crate::sched::spawn("ipc-server", move || {
                let never = || false;
                while let Ok(m) = recv(&ts, &pending, e, 64, Deadline::from_ns(u64::MAX), &never) {
                    if m.data == b"quit" {
                        let _ = reply(&ts, &pending, m.token, Vec::new(), &[]);
                        break;
                    }
                    if m.data == b"big" && reply(&ts, &pending, m.token, alloc::vec![1; 100], &[]) != Err(code::INVALID_ARGUMENT) {
                        break;
                    }
                    // Capabilities go straight back.
                    let back: Vec<u8> = m.data.iter().map(|b| b.wrapping_add(1)).collect();
                    if reply(&ts, &pending, m.token, back, &m.handles[..m.count]).is_err() {
                        break;
                    }
                }
            })
        };
        check("server", server.is_ok());
        let mut echo = true;
        for n in 0..200usize {
            let data: Vec<u8> = (0..n % 64).map(|i| (i + n) as u8).collect();
            match call(&tc, c, data.clone(), &[], 64, after_ms(2000), &never) {
                Ok(r) => echo &= r.count == 0 && r.data.len() == data.len() && r.data.iter().zip(&data).all(|(a, b)| *a == b.wrapping_add(1)),
                Err(_) => echo = false,
            }
        }
        check("echo", echo);
        check("long_request", call(&tc, c, alloc::vec![0; 65], &[], 64, after_ms(2000), &never).err() == Some(code::INVALID_ARGUMENT));
        check("long_reply", call(&tc, c, b"big".to_vec(), &[], 64, after_ms(2000), &never).is_ok_and(|r| r.data == b"cjh"));
        // A capability travels there and back; the sender's handle is gone.
        let mine = tc.derive(c, SEND, TRANSFERABLE).unwrap_or(0);
        let moved = call(&tc, c, b"x".to_vec(), &[mine], 64, after_ms(2000), &never);
        check("moved_gone", tc.info(mine) == Err(CapError::InvalidHandle));
        check("moved_back", moved.is_ok_and(|r| r.count == 1 && tc.info(r.handles[0]).is_ok_and(|i| i.rights == SEND) && tc.close(r.handles[0]).is_ok()));
        check("quit", call(&tc, c, b"quit".to_vec(), &[], 64, after_ms(2000), &never).is_ok());
        check("server_done", crate::sched::wait_threads(threads, 3000));
        // Revoked in flight: arrives, but revoked.
        let parent = tc.derive(c, SEND | REVOKE, TRANSFERABLE).unwrap_or(0);
        let child = tc.derive(parent, SEND, TRANSFERABLE).unwrap_or(0);
        let caller = spawn_caller(&tc, c, b"r", Some(child), None, 0);
        let queued = (0..100).any(|_| {
            crate::sched::sleep_ms(1);
            tc.info(child) == Err(CapError::InvalidHandle)
        });
        check("in_flight", caller.is_ok() && queued && tc.revoke(parent) == Ok(1));
        match recv(&ts, &pending, e, 64, after_ms(2000), &never) {
            Ok(m) => {
                check("arrived_revoked", m.count == 1 && ts.info(m.handles[0]) == Err(CapError::Revoked));
                let _ = ts.close(m.handles[0]);
                check("reply_ok", reply(&ts, &pending, m.token, Vec::new(), &[]).is_ok());
            }
            Err(_) => check("arrived", false),
        }
        let _ = tc.close(parent);
        check("caller_done", crate::sched::wait_threads(threads, 3000));
        // An abandoned call: the late reply gets PEER_DEAD.
        let caller = spawn_caller(&tc, c, b"a", None, Some(30), code::TIMED_OUT);
        match recv(&ts, &pending, e, 64, after_ms(2000), &never) {
            Ok(m) => {
                check("abandon_wait", caller.is_ok() && crate::sched::wait_threads(threads, 3000) && ABANDONED.load(Ordering::Acquire));
                check("late_reply", reply(&ts, &pending, m.token, Vec::new(), &[]) == Err(code::PEER_DEAD));
            }
            Err(_) => check("abandon_recv", false),
        }
        // The receiving process ends with a call unanswered: PEER_DEAD.
        let caller = spawn_caller(&tc, c, b"d", None, None, code::PEER_DEAD);
        let got = recv(&ts, &pending, e, 64, after_ms(2000), &never).is_ok();
        pending.fail_all();
        check("receiver_died", caller.is_ok() && got && crate::sched::wait_threads(threads, 3000) && ABANDONED.load(Ordering::Acquire));
        check("pending_empty", pending.len() == 0);
        // No receiver left at all: waiting and new calls get PEER_DEAD.
        let caller = spawn_caller(&tc, c, b"z", None, None, code::PEER_DEAD);
        crate::sched::sleep_ms(20);
        drop(ts);
        check("no_receivers", caller.is_ok() && crate::sched::wait_threads(threads, 3000) && ABANDONED.load(Ordering::Acquire));
        check("dead_now", call(&tc, c, Vec::new(), &[], 64, forever, &never).err() == Some(code::PEER_DEAD));
    }
    check("leaks", (cap::live_nodes(), cap::live_endpoints()) == base);
    ok & crate::sched::wait_threads(threads, 3000)
}

/// The hand-over of the core in `call`: the receiver runs where the caller slept, a caller that does not
/// sleep leaves no receiver behind, several callers of one receiver all get their answers, and a pair that
/// keeps handing a core over does not keep it from a third thread.
#[cfg(feature = "selftest")]
pub fn test_ipc_handover() -> bool {
    use crate::sched::{sleep_ms, spawn, spawn_on, wait_threads};
    use core::sync::atomic::AtomicUsize;
    use rights::*;
    /// Calls that got the answer that belongs to them.
    static ANSWERED: AtomicUsize = AtomicUsize::new(0);
    static STOP: AtomicU64 = AtomicU64::new(0);
    static TURNS: AtomicU64 = AtomicU64::new(0);
    const CALLERS: usize = 6;
    const CALLS: usize = 100;
    let threads = crate::sched::list().len();
    let base = (cap::live_nodes(), cap::live_endpoints());
    let never = || false;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("ipc_handover fail={}", what));
            ok = false;
        }
    };
    {
        let Ok(t) = Table::new().map_err(|_| ()).and_then(|t| TryArc::new(t).map_err(|_| ())) else { return false };
        let Some(ep) = Endpoint::create() else { return false };
        let Ok(e) = t.insert_root(Object::Endpoint(ep), SEND | RECEIVE, 0) else { return false };
        // Answers with the core it runs on and the number it was sent.
        let serve = |t: TryArc<Table>| {
            move || {
                let never = || false;
                let Ok(pending) = TryArc::new(Pending::new()) else { return };
                while let Ok(m) = recv(&t, &pending, e, 8, Deadline::from_ns(u64::MAX), &never) {
                    let mut answer = alloc::vec![crate::arch::cpu_index() as u8];
                    answer.extend_from_slice(&m.data);
                    if reply(&t, &pending, m.token, answer, &[]).is_err() || m.data.is_empty() {
                        break;
                    }
                }
            }
        };
        let ask = |t: &Table, n: u8| call(t, e, alloc::vec![n], &[], 8, after_ms(5000), &never).ok().filter(|r| r.data.len() == 2 && r.data[1] == n).map(|r| r.data[0]);
        let stop = |t: &Table| call(t, e, Vec::new(), &[], 8, after_ms(5000), &never).is_ok();

        check("server", spawn("handover-server", serve(t.clone())).is_ok());
        let mut same = 0;
        for n in 0..10 {
            // The receiver sleeps by now, and no tick is near.
            sleep_ms(10);
            let me = crate::arch::cpu_index();
            same += usize::from(ask(&t, n) == Some(me as u8));
        }
        // A tick of another core may come between.
        check("same_core", same >= 7);
        // The next sleep of this thread ends at once: the receiver must run all the same.
        let mut awake = true;
        for n in 0..20 {
            crate::sched::wake(crate::sched::current_id());
            awake &= ask(&t, n).is_some();
        }
        check("caller_awake", awake);
        // The time is over before the caller sleeps.
        let mut late = true;
        for n in 0..20 {
            let over = Deadline { until: 0, now: false };
            late &= call(&t, e, alloc::vec![n], &[], 8, over, &never).is_ok() || ask(&t, n).is_some();
        }
        check("deadline_over", late);

        ANSWERED.store(0, Ordering::Release);
        let started = (0..CALLERS).all(|c| {
            let t = t.clone();
            spawn("handover-caller", move || {
                let never = || false;
                for n in 0..CALLS {
                    let n = (c * 40 + n % 40) as u8;
                    if call(&t, e, alloc::vec![n], &[], 8, after_ms(20_000), &never).is_ok_and(|r| r.data.get(1) == Some(&n)) {
                        ANSWERED.fetch_add(1, Ordering::AcqRel);
                    }
                }
            })
            .is_ok()
        });
        check("many_callers", started && wait_threads(threads + 1, 30_000) && ANSWERED.load(Ordering::Acquire) == CALLERS * CALLS);
        check("stop", stop(&t) && wait_threads(threads, 3000));

        // A pair and a third thread, all on the last core.
        let core = crate::arch::smp::online_count() - 1;
        STOP.store(0, Ordering::Release);
        TURNS.store(0, Ordering::Release);
        let pair = spawn_on(core, "handover-server", serve(t.clone())).is_ok() && {
            let t = t.clone();
            spawn_on(core, "handover-caller", move || {
                let never = || false;
                while STOP.load(Ordering::Acquire) == 0 {
                    let _ = call(&t, e, alloc::vec![1], &[], 8, after_ms(5000), &never);
                }
                let _ = call(&t, e, Vec::new(), &[], 8, after_ms(5000), &never);
            })
            .is_ok()
        };
        let third = spawn_on(core, "handover-third", || {
            while STOP.load(Ordering::Acquire) == 0 {
                TURNS.fetch_add(1, Ordering::AcqRel);
                crate::sched::yield_now();
            }
        });
        let turns = (0..100).any(|_| {
            sleep_ms(20);
            TURNS.load(Ordering::Acquire) >= 5
        });
        STOP.store(1, Ordering::Release);
        check("third_thread", pair && third.is_ok() && turns);
        check("pair_done", wait_threads(threads, 5000));
    }
    check("leaks", (cap::live_nodes(), cap::live_endpoints()) == base);
    ok & wait_threads(threads, 3000)
}

/// Endpoint badges (ADR-0037, ABI 0.39): only an unbadged capability with
/// `RECEIVE` mints, a badge is never 0 and never carries `RECEIVE`, children
/// keep it, the receiver sees the badge of the capability each call came
/// through (0 for an unbadged one) until it answers, revoking the server's
/// capability reaches the badged ones, and nothing is left behind.
#[cfg(feature = "selftest")]
pub fn test_ipc_badge() -> bool {
    use cap::flags::{ONCE, TRANSFERABLE};
    use rights::*;
    let threads = crate::sched::list().len();
    let base = (cap::live_nodes(), cap::live_endpoints());
    let never = || false;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("ipc_badge fail={}", what));
            ok = false;
        }
    };
    {
        let (Ok(ts), Ok(tc)) = (Table::new(), Table::new()) else { return false };
        let (Ok(ts), Ok(tc)) = (TryArc::new(ts), TryArc::new(tc)) else { return false };
        let Ok(pending) = TryArc::new(Pending::new()) else { return false };
        let Some(ep) = Endpoint::create() else { return false };
        let Ok(e) = ts.insert_root(Object::Endpoint(ep), SEND | RECEIVE | GRANT | REVOKE, TRANSFERABLE) else { return false };
        // Minting rules.
        check("zero", ts.mint_badge(e, SEND, TRANSFERABLE, 0) == Err(CapError::InvalidArgument));
        check("receive", ts.mint_badge(e, SEND | RECEIVE, TRANSFERABLE, 1) == Err(CapError::InvalidArgument));
        check("unknown_right", ts.mint_badge(e, 1 << 8, 0, 1) == Err(CapError::InvalidArgument));
        let send_only = ts.derive(e, SEND | GRANT, TRANSFERABLE).unwrap_or(0);
        check("needs_receive", ts.mint_badge(send_only, SEND, TRANSFERABLE, 1) == Err(CapError::Denied));
        let _ = ts.close(send_only);
        let Some(n) = Notification::create() else { return false };
        let Ok(nh) = ts.insert_root(Object::Notification(n), SEND | RECEIVE | REVOKE, TRANSFERABLE) else { return false };
        check("not_endpoint", ts.mint_badge(nh, SEND, 0, 1) == Err(CapError::Denied));
        let _ = ts.close(nh);
        let once = ts.derive(e, SEND | RECEIVE, ONCE).unwrap_or(0);
        check("from_once", ts.mint_badge(once, SEND, 0, 1) == Err(CapError::Denied));
        let _ = ts.close(once);
        let plain = ts.derive(e, SEND | RECEIVE, 0).unwrap_or(0);
        check("add_transferable", ts.mint_badge(plain, SEND, TRANSFERABLE, 1) == Err(CapError::Denied));
        let _ = ts.close(plain);
        let (Ok(b7), Ok(b9)) = (ts.mint_badge(e, SEND | GRANT, TRANSFERABLE, 7), ts.mint_badge(e, SEND, TRANSFERABLE, u64::MAX)) else { return false };
        check("info", ts.info(b7).is_ok_and(|i| i.badge == 7 && i.rights == SEND | GRANT && i.depth == 1));
        check("no_rebadge", ts.mint_badge(b7, SEND, 0, 8) == Err(CapError::Denied));
        let child = ts.derive(b7, SEND, TRANSFERABLE).unwrap_or(0);
        check("child_keeps", ts.info(child).is_ok_and(|i| i.badge == 7));
        let _ = ts.close(child);
        let plain = ts.derive(e, SEND, TRANSFERABLE).ok().and_then(|h| hand_over(&ts, h, &tc));
        let (Some(c7), Some(c9), Some(c0)) = (hand_over(&ts, b7, &tc), hand_over(&ts, b9, &tc), plain) else { return false };
        check("moved_keeps", tc.info(c7).is_ok_and(|i| i.badge == 7));
        // The server answers each call with the badge `Pending::badge` gave
        // for its token (the server stops if there is none, or if the token
        // still has one once answered).
        let server = {
            let (ts, pending) = (ts.clone(), pending.clone());
            crate::sched::spawn("badge-server", move || {
                let never = || false;
                while let Ok(m) = recv(&ts, &pending, e, 64, Deadline::from_ns(u64::MAX), &never) {
                    let Some(seen) = pending.badge(m.token) else { break };
                    let mut out = seen.to_le_bytes().to_vec();
                    out.push(1);
                    let quit = m.data == b"quit";
                    if reply(&ts, &pending, m.token, out, &[]).is_err() || pending.badge(m.token).is_some() || quit {
                        break;
                    }
                }
            })
        };
        check("server", server.is_ok());
        let badge_of = |h: u32, data: &[u8]| -> Option<(u64, bool)> {
            let r = call(&tc, h, data.to_vec(), &[], 64, after_ms(2000), &never).ok()?;
            let b: [u8; 8] = r.data.get(..8)?.try_into().ok()?;
            Some((u64::from_le_bytes(b), r.data.get(8) == Some(&1)))
        };
        check("badge_7", badge_of(c7, b"x") == Some((7, true)));
        check("badge_max", badge_of(c9, b"x") == Some((u64::MAX, true)));
        check("badge_0", badge_of(c0, b"x") == Some((0, true)));
        let grand = tc.derive(c7, SEND, 0).unwrap_or(0);
        check("derived_7", badge_of(grand, b"x") == Some((7, true)));
        let _ = tc.close(grand);
        check("quit", badge_of(c0, b"quit") == Some((0, true)));
        check("server_done", crate::sched::wait_threads(threads, 3000));
        check("unknown_token", pending.badge(999_999).is_none());
        // Revoking the server's capability reaches every badged one.
        check("revoke", ts.revoke(e).is_ok_and(|n| n >= 3));
        check("revoked", tc.info(c7) == Err(CapError::Revoked) && tc.info(c9) == Err(CapError::Revoked));
        check("call_revoked", call(&tc, c7, Vec::new(), &[], 64, after_ms(10), &never).err() == Some(code::CAP_REVOKED));
        for h in [c7, c9, c0] {
            let _ = tc.close(h);
        }
    }
    check("leaks", (cap::live_nodes(), cap::live_endpoints()) == base);
    ok & crate::sched::wait_threads(threads, 3000)
}

/// DOS-058: a `recv` that timed out no longer counts as a waiting receiver
/// once it has left the queue lock. Its thread is paused right there (on
/// its way out with `TIMED_OUT`); a `call` with deadline 0 meanwhile must
/// get `WOULD_BLOCK`. Before, it saw the stale entry, queued, turned into
/// a wait without end and hung.
#[cfg(feature = "selftest")]
fn stale_receiver(check: &mut dyn FnMut(&str, bool)) {
    use crate::testhook::{self, Point};
    use rights::*;
    static RECV: AtomicU64 = AtomicU64::new(0);
    static CALL: AtomicU64 = AtomicU64::new(0);
    let threads = crate::sched::list().len();
    let (Ok(ts), Ok(tc)) = (Table::new(), Table::new()) else { return check("stale_setup", false) };
    let (Ok(ts), Ok(tc), Ok(pending)) = (TryArc::new(ts), TryArc::new(tc), TryArc::new(Pending::new())) else { return check("stale_setup", false) };
    let Some(ep) = Endpoint::create() else { return check("stale_setup", false) };
    let (Ok(rh), Ok(sh)) = (ts.insert_root(Object::Endpoint(ep.clone()), RECEIVE, 0), tc.insert_root(Object::Endpoint(ep), SEND, 0)) else {
        return check("stale_setup", false);
    };
    // Status + 1 (0 = not back yet).
    RECV.store(0, Ordering::Release);
    CALL.store(0, Ordering::Release);
    let receiver = {
        let (ts, pending) = (ts.clone(), pending.clone());
        crate::sched::spawn("ipc-stale-recv", move || {
            testhook::arm_me(Point::IpcRecvExit);
            let r = recv(&ts, &pending, rh, 8, after_ms(10), &|| false);
            RECV.store(r.err().unwrap_or(0) + 1, Ordering::Release);
        })
    };
    check("stale_paused", receiver.is_ok() && testhook::wait_paused(3000));
    let caller = {
        let tc = tc.clone();
        crate::sched::spawn("ipc-stale-call", move || {
            let r = call(&tc, sh, Vec::new(), &[], 8, Deadline::from_ns(0), &|| false);
            CALL.store(r.err().unwrap_or(0) + 1, Ordering::Release);
        })
    };
    let back = (0..100).any(|_| {
        crate::sched::sleep_ms(10);
        CALL.load(Ordering::Acquire) != 0
    });
    check("stale_would_block", caller.is_ok() && back && CALL.load(Ordering::Acquire) == code::WOULD_BLOCK + 1);
    testhook::release();
    // A call left waiting (the bug) ends with `PEER_DEAD` once the
    // receiving table is gone.
    drop((ts, tc, pending));
    check("stale_done", crate::sched::wait_threads(threads, 3000));
    check("stale_timed_out", RECV.load(Ordering::Acquire) == code::TIMED_OUT + 1);
}

/// Did the last `spawn_caller` thread get what it expected?
#[cfg(feature = "selftest")]
static ABANDONED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// A kernel thread that makes one call on `c` (with `cap`, waiting `ms` or
/// forever) and records whether the status was `expect` (0 = success).
/// One closure type for every such thread keeps the test small.
#[cfg(feature = "selftest")]
fn spawn_caller(tc: &TryArc<Table>, c: u32, data: &'static [u8], cap: Option<u32>, ms: Option<u64>, expect: u64) -> Result<u64, crate::sched::SpawnError> {
    let tc = tc.clone();
    ABANDONED.store(false, Ordering::Release);
    crate::sched::spawn("ipc-caller", move || {
        let deadline = ms.map_or(Deadline::from_ns(u64::MAX), after_ms);
        let caps = cap.as_slice();
        let r = call(&tc, c, data.to_vec(), caps, 64, deadline, &|| false);
        ABANDONED.store(r.err().unwrap_or(0) == expect, Ordering::Release);
    })
}

/// Self-test (GUI-017): two endpoints bound to one notification (bits 1
/// and 2). A call on the second raises bit 2, and the server then takes it
/// without waiting; the last sender of the first going raises bit 1;
/// binding while calls wait raises at once; unbinding stops the raises;
/// nothing leaks.
#[cfg(feature = "selftest")]
pub fn test_endpoint_bind() -> bool {
    use rights::*;
    let threads = crate::sched::list().len();
    let base = (cap::live_nodes(), cap::live_endpoints(), live_notifications());
    let never = || false;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("endpoint_bind fail={}", what));
            ok = false;
        }
    };
    {
        let (Ok(ts), Ok(tc)) = (Table::new(), Table::new()) else { return false };
        let Ok(tc) = TryArc::new(tc) else { return false };
        let Ok(pending) = TryArc::new(Pending::new()) else { return false };
        let (Some(ep1), Some(ep2), Some(n)) = (Endpoint::create(), Endpoint::create(), Notification::create()) else { return false };
        let Ok(r1) = ts.insert_root(Object::Endpoint(ep1.clone()), RECEIVE, 0) else { return false };
        let Ok(r2) = ts.insert_root(Object::Endpoint(ep2.clone()), RECEIVE, 0) else { return false };
        let (Ok(s1), Ok(s2)) = (tc.insert_root(Object::Endpoint(ep1), SEND, 0), tc.insert_root(Object::Endpoint(ep2), SEND, 0)) else { return false };
        let Ok(nh) = ts.insert_root(Object::Notification(n.clone()), SEND | RECEIVE, 0) else { return false };
        check("rights", bind_endpoint(&tc, s1, Some((n.clone(), 1))) == Err(code::CAP_DENIED));
        check("bind", bind_endpoint(&ts, r1, Some((n.clone(), 1))).is_ok() && bind_endpoint(&ts, r2, Some((n.clone(), 2))).is_ok());
        check("quiet", n.take_bits() == 0);
        // A client calls on the second endpoint.
        let tcc = tc.clone();
        let r = crate::sched::spawn("bind-caller", move || {
            let _ = call(&tcc, s2, alloc::vec![7], &[], 8, after_ms(5000), &|| false);
        });
        check("spawn", r.is_ok());
        check("raised", wait(&ts, nh, after_ms(5000), &never) == Ok(2));
        match recv(&ts, &pending, r2, 8, Deadline::from_ns(0), &never) {
            Ok(m) => check("recv", m.data == [7] && reply(&ts, &pending, m.token, Vec::new(), &[]).is_ok()),
            Err(_) => check("recv", false),
        }
        check("caller_done", crate::sched::wait_threads(threads, 5000));
        // The first endpoint's only sender goes: bit 1.
        check("disconnect", tc.close(s1).is_ok() && n.take_bits() == 1);
        // Binding again with nobody left raises at once; unbinding is quiet.
        check("bind_now", bind_endpoint(&ts, r1, Some((n.clone(), 4))).is_ok() && n.take_bits() == 4);
        check("unbind", bind_endpoint(&ts, r2, None).is_ok() && tc.close(s2).is_ok() && n.take_bits() == 0);
    }
    check("leaks", (cap::live_nodes(), cap::live_endpoints(), live_notifications()) == base);
    ok
}
