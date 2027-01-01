// SPDX-License-Identifier: MIT OR Apache-2.0

//! User-space process creation (ADR-0030): `process_spawn` (37) and
//! `process_ctl` (38).
//!
//! The authority is a `spawner` capability, which only the kernel creates.
//! With `SEND` it starts programs and cannot be passed on. With `EXECUTE` it
//! only makes copies of a Linux program (`process_clone`, ADR-0050). The image comes from a memory object: the
//! ELF header and the program header table are copied into the kernel and
//! checked there, and only the checked copy decides what is loaded, so the
//! caller cannot change a header between check and use. Segment bytes are
//! copied straight from the object into the child's fresh pages; the child
//! never maps the caller's object. Every grant is derived under the caller's
//! capability (a subset), so the caller can revoke it. The caller gets a
//! `process` capability for the child: status, kill, and a notification
//! when the child has fully ended.
//!
//! The kernel gives a spawner to the shell (`crate::user_shell`) and to the
//! self-test.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use super::{StartError, startup_block, STARTUP_MAX_CAPS, STARTUP_NAME};
use crate::cap::{CapError, Object, flags, rights};
use crate::elf::{self, ElfError};
use crate::ipc::Notification;
use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::mm::PAGE_SIZE;
use crate::mm::frame::Account;
use crate::process::{self, ExitStatus, Identity, Personality, Process, Segment, SpawnError};
use crate::syscall::{CAP_DENIED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, NOT_SUPPORTED, OK, WOULD_BLOCK};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Size of the `process_spawn` request (docs/ABI.md).
pub const REQUEST_SIZE: usize = 48;
/// Size of the `process_clone` request (docs/ABI.md).
pub const CLONE_REQUEST_SIZE: usize = 48;
/// Size of one grant entry in the request.
pub const GRANT_SIZE: usize = 40;
/// Spawn flag: end the child when the last capability to its process
/// handle closes.
pub const KILL_ON_CLOSE: u32 = 1 << 0;
/// Spawn flag (ABI 0.30): keep the child's `debug_write` text for the
/// parent (`OP_OUTPUT`) instead of printing it on the console.
pub const CAPTURE_OUTPUT: u32 = 1 << 1;
const SPAWN_FLAGS: u32 = KILL_ON_CLOSE | CAPTURE_OUTPUT;
/// Most captured output kept per child; text beyond it is dropped and the
/// loss reported (`OUTPUT_CUT`).
pub const OUTPUT_MAX: usize = 4096;
/// `OP_OUTPUT` value bit: some output was dropped because the parent did
/// not read it in time.
pub const OUTPUT_CUT: u64 = 1 << 63;
/// `process_ctl` operations.
pub const OP_STATUS: u64 = 1;
pub const OP_KILL: u64 = 2;
pub const OP_BIND: u64 = 3;
/// The child's process id (ABI 0.29), as `ps` and `cap list` show it.
pub const OP_ID: u64 = 4;
/// Read and remove the child's captured output (ABI 0.30).
pub const OP_OUTPUT: u64 = 5;
/// Set or remove (length 0) the [`Label`] of the child, or of the caller itself with handle 0, which
/// only a Linux program may: it can become another one (`execve`). ABI 0.74.
pub const OP_LABEL: u64 = 6;
/// The name every spawned process gets. Never chosen by the caller: kernel
/// code still recognizes some programs by name (the session launcher's
/// terminal), and a caller must not be able to pose as one.
pub const CHILD_NAME: &str = "spawned";
/// The longest [`Label`].
pub const LABEL_MAX: usize = 32;

/// What to call a spawned process when showing it to people (DOS-273). It is not to be trusted: the
/// parent or the program itself chose it, so the kernel compares it with nothing, and whoever shows it
/// also shows that the process is a spawned one ([`CHILD_NAME`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Label([u8; LABEL_MAX]);

impl Label {
    pub const NONE: Label = Label([0; LABEL_MAX]);

    /// Printable ASCII, without a space first or last. That leaves out all that is invisible, changes the
    /// direction of the text or looks like another letter, without tables of Unicode in the kernel.
    pub fn new(text: &[u8]) -> Option<Label> {
        let mut label = Label::NONE;
        label.0.get_mut(..text.len())?.copy_from_slice(text);
        let printable = text.iter().all(|b| matches!(b, b' '..=b'~'));
        (printable && text.first() != Some(&b' ') && text.last() != Some(&b' ')).then_some(label)
    }

    pub fn as_str(&self) -> &str {
        let len = self.0.iter().position(|&b| b == 0).unwrap_or(LABEL_MAX);
        core::str::from_utf8(&self.0[..len]).unwrap_or("")
    }
}

/// What the parent gets for the child.
const HANDLE_RIGHTS: u32 = rights::READ | rights::WRITE | rights::GRANT;

const ELF_HEADER: usize = 64;
const MAX_TABLE: usize = elf::MAX_PHDRS * 56;

static NEXT_SPAWNER: AtomicU64 = AtomicU64::new(1);

/// The right to create processes, with a budget of live children shared by
/// every capability to this object.
pub struct Spawner {
    pub id: u64,
    live: AtomicU32,
    limit: u32,
}

impl Spawner {
    pub fn create(limit: u32) -> Option<TryArc<Spawner>> {
        TryArc::new(Spawner { id: NEXT_SPAWNER.fetch_add(1, Ordering::Relaxed), live: AtomicU32::new(0), limit }).ok()
    }

    /// Children that have not fully ended.
    #[cfg(feature = "selftest")]
    pub fn live(&self) -> u32 {
        self.live.load(Ordering::Acquire)
    }

    fn take(&self) -> bool {
        self.live.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1).filter(|&n| n <= self.limit)).is_ok()
    }

    fn give_back(&self) {
        // Each unit is given back once (`ChildRecord::refunded`); a count
        // that would go below 0 is a kernel bug, never a wrap to u32::MAX.
        if self.live.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)).is_err() {
            crate::panic::bug(crate::panic::Bug::SpawnerBudget);
        }
    }
}

/// Shared by a spawned process and the handles to it: the exit status
/// outlives the process, and the budget unit goes back exactly once.
pub struct ChildRecord {
    /// 0 while running, else `ExitStatus::code`.
    status: AtomicU64,
    binding: crate::sync::Mutex<Option<(TryArc<Notification>, u64)>>,
    /// `None` for an app the session launcher started (DOS-202): its
    /// admission limits those, not a spawner budget.
    spawner: Option<TryArc<Spawner>>,
    refunded: AtomicBool,
    /// `Some` when spawned with `CAPTURE_OUTPUT`: the text not read yet
    /// and whether any was dropped.
    output: crate::sync::Mutex<Option<(Vec<u8>, bool)>>,
}

impl ChildRecord {
    /// The process has fully ended: its threads are gone and its
    /// capabilities closed (`Process::leave`).
    pub(crate) fn ended(&self, s: ExitStatus) {
        let binding = {
            let b = self.binding.lock();
            self.status.store(s.code(), Ordering::Release);
            b.clone()
        };
        self.refund();
        if let Some((n, bits)) = binding {
            n.raise(bits);
        }
    }

    fn refund(&self) {
        if !self.refunded.swap(true, Ordering::AcqRel)
            && let Some(spawner) = &self.spawner
        {
            spawner.give_back();
        }
    }

    fn status(&self) -> u64 {
        self.status.load(Ordering::Acquire)
    }

    /// Keep `text` from the child's `debug_write` if the parent asked for
    /// its output: `None` if not (the text goes to the console). Never
    /// fails the child's write: text beyond `OUTPUT_MAX` unread bytes, or
    /// that the kernel has no memory for, is dropped and reported to the
    /// parent instead.
    pub(crate) fn capture(&self, text: &str) -> Option<()> {
        let mut output = self.output.lock();
        let (buf, cut) = output.as_mut()?;
        let room = OUTPUT_MAX.saturating_sub(buf.len());
        let n = text.len().min(room);
        if n < text.len() || buf.try_reserve(n).is_err() {
            *cut = true;
        }
        if buf.capacity().saturating_sub(buf.len()) >= n {
            buf.extend_from_slice(&text.as_bytes()[..n]);
        }
        Some(())
    }

    /// Replace the binding; raise it at once if the child already ended.
    /// The status is read under the lock `ended` stores it under, so one of
    /// the two always raises.
    fn bind(&self, binding: Option<(TryArc<Notification>, u64)>) {
        let now = {
            let mut b = self.binding.lock();
            *b = binding.clone();
            self.status() != 0
        };
        if now && let Some((n, bits)) = binding {
            n.raise(bits);
        }
    }
}

/// A record for a process the kernel starts itself (the session
/// launcher's apps, DOS-202): no spawner budget, no captured output. Set it
/// on the process before its first thread runs (`programs::start_watched`).
pub(crate) fn kernel_record() -> Option<TryArc<ChildRecord>> {
    TryArc::new(ChildRecord {
        status: AtomicU64::new(0),
        binding: crate::sync::Mutex::new(None),
        spawner: None,
        refunded: AtomicBool::new(true),
        output: crate::sync::Mutex::new(None),
    })
    .ok()
}

/// A `process` object for `child`, which carries `record`: status, bind
/// and id for whoever gets it. It never kills on close.
pub(crate) fn kernel_handle(child: &Arc<Process>, record: TryArc<ChildRecord>) -> Option<Object> {
    TryArc::new(ProcessHandle { id: child.id, process: Arc::downgrade(child), record, kill_on_close: false })
        .ok()
        .map(Object::Process)
}

/// A shared record, as a process and its handles hold it.
pub(crate) type ChildRecordRef = TryArc<ChildRecord>;

/// The object behind a `process` capability.
pub struct ProcessHandle {
    /// The child's process id (also its `cap list` number).
    pub id: u64,
    /// Weak: a handle must not keep an ended child's memory alive.
    process: Weak<Process>,
    record: TryArc<ChildRecord>,
    kill_on_close: bool,
}

impl ProcessHandle {
    /// 0 while the process runs, else its `ExitStatus::code`.
    #[cfg(feature = "selftest")]
    pub(crate) fn status(&self) -> u64 {
        self.record.status()
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        // The last capability to this object is gone.
        if self.kill_on_close && let Some(p) = self.process.upgrade() {
            p.kill();
        }
    }
}

fn le32(b: &[u8], at: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[at..][..4]);
    u32::from_le_bytes(a)
}

fn le64(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..][..8]);
    u64::from_le_bytes(a)
}

/// Copy `out.len()` bytes at `offset` from the object. The caller checked
/// that the range lies within the object.
#[expect(clippy::arithmetic_side_effects, reason = "the range lies within the object")]
fn read_object(m: &MemObject, offset: u64, out: &mut [u8]) {
    let mut done = 0usize;
    while done < out.len() {
        let at = offset + done as u64;
        let in_page = (at % PAGE_SIZE) as usize;
        let n = (PAGE_SIZE as usize - in_page).min(out.len() - done);
        let src = crate::mm::phys_to_virt(m.frame(at / PAGE_SIZE));
        // SAFETY: the frame belongs to the object, which the caller holds
        // alive, and is RAM (device objects were refused). The owner may
        // write it at the same time; that only changes the bytes copied,
        // like a concurrent `copy_from_user`, and the copy is all the kernel
        // looks at afterwards.
        unsafe { core::ptr::copy_nonoverlapping(src.add(in_page), out[done..].as_mut_ptr(), n) };
        done += n;
    }
}

/// One checked grant from the request.
struct GrantReq {
    name: [u8; STARTUP_NAME],
    len: usize,
    handle: u32,
    rights: u32,
    flags: u32,
}

impl GrantReq {
    fn name(&self) -> &str {
        // Checked to be UTF-8 when the request was read.
        core::str::from_utf8(&self.name[..self.len]).unwrap_or("")
    }
}

fn cap_err(e: CapError) -> u64 {
    crate::ipc::cap_code(e)
}

fn start_err(e: StartError) -> u64 {
    super::session_launcher::start_status(e)
}

/// Read and check the grants: each names a distinct, non-empty UTF-8 name,
/// a live `TRANSFERABLE`, reusable capability of the caller, and a subset of
/// its rights and flags.
fn read_grants(p: &Process, ptr: u64, count: usize) -> Result<Vec<GrantReq>, u64> {
    if count > STARTUP_MAX_CAPS {
        return Err(INVALID_ARGUMENT);
    }
    let mut raw = [0u8; STARTUP_MAX_CAPS * GRANT_SIZE];
    let bytes = count.checked_mul(GRANT_SIZE).ok_or(INVALID_ARGUMENT)?;
    if count > 0 && p.space().copy_from_user(ptr, &mut raw[..bytes]).is_err() {
        return Err(INVALID_ARGUMENT);
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| NO_MEMORY)?;
    for e in raw[..bytes].chunks_exact(GRANT_SIZE) {
        let name = &e[..STARTUP_NAME];
        let len = name.iter().position(|&b| b == 0).unwrap_or(STARTUP_NAME);
        if len == 0 || name[len..].iter().any(|&b| b != 0) || core::str::from_utf8(&name[..len]).is_err() {
            return Err(INVALID_ARGUMENT);
        }
        let (handle, r, f, reserved) = (le32(e, 24), le32(e, 28), le32(e, 32), le32(e, 36));
        if reserved != 0 || r & !rights::ALL != 0 || f & !flags::ALL != 0 {
            return Err(INVALID_ARGUMENT);
        }
        if out.iter().any(|g: &GrantReq| g.name[..g.len] == name[..len]) {
            return Err(INVALID_ARGUMENT);
        }
        let info = p.caps().info(handle).map_err(cap_err)?;
        if info.flags & flags::TRANSFERABLE == 0 || info.flags & flags::ONCE != 0 || r & !info.rights != 0 {
            return Err(CAP_DENIED);
        }
        let mut n = [0u8; STARTUP_NAME];
        n.copy_from_slice(name);
        out.push(GrantReq { name: n, len, handle, rights: r, flags: f });
    }
    Ok(out)
}

/// The spawner behind the caller's `handle`, if it has `right`: `SEND` for new programs, `EXECUTE` for
/// copies of the caller.
fn spawner_with(p: &Process, handle: u64, right: u32) -> Result<TryArc<Spawner>, u64> {
    let handle = u32::try_from(handle).map_err(|_| INVALID_HANDLE)?;
    match p.caps().object(handle, right).map_err(cap_err)? {
        Object::Spawner(s) => Ok(s),
        _ => Err(CAP_DENIED),
    }
}

/// Take one child from the budget. The record gives it back.
fn admit(spawner: &TryArc<Spawner>, flags: u32) -> Result<TryArc<ChildRecord>, u64> {
    let record = TryArc::new(ChildRecord {
        status: AtomicU64::new(0),
        binding: crate::sync::Mutex::new(None),
        spawner: Some(spawner.clone()),
        refunded: AtomicBool::new(true),
        output: crate::sync::Mutex::new((flags & CAPTURE_OUTPUT != 0).then(|| (Vec::new(), false))),
    })
    .map_err(|_| NO_MEMORY)?;
    if !spawner.take() {
        return Err(WOULD_BLOCK);
    }
    // From here the unit is the record's to give back.
    record.refunded.store(false, Ordering::Release);
    Ok(record)
}

/// Derive what `g` says under the caller's capability, for the child. Everything is checked again on the
/// lookup that derives it: the handle may name another capability since `read_grants` (DOS-196).
fn give(p: &Process, g: &GrantReq, child: &Process) -> Result<u32, SpawnError> {
    p.caps().derive_transfer_into(g.handle, g.rights, g.flags, child.caps()).map_err(|_| SpawnError::NoMemory)
}

/// The last before the child's first thread runs.
fn join(p: &Process, child: &Process, record: &TryArc<ChildRecord>) {
    child.set_child(record.clone());
    // A child of a program in a terminal window writes there too.
    if let Some(t) = p.tty() {
        child.set_tty(&t);
    }
}

/// The caller's handle to the child that was made.
fn hand_over(p: &Process, child: Result<Arc<Process>, SpawnError>, record: TryArc<ChildRecord>, flags: u32) -> Result<u32, u64> {
    let child = match child {
        Ok(c) => c,
        Err(e) => {
            // No thread ran, so the record was never ended.
            record.refund();
            return Err(start_err(StartError::Spawn(e)));
        }
    };
    let kill_on_close = flags & KILL_ON_CLOSE != 0;
    let object = TryArc::new(ProcessHandle { id: child.id, process: Arc::downgrade(&child), record, kill_on_close });
    let inserted = object
        .map_err(|_| CapError::NoMemory)
        .and_then(|o| p.caps().insert_root(Object::Process(o), HANDLE_RIGHTS, crate::cap::flags::TRANSFERABLE));
    match inserted {
        Ok(h) => Ok(h),
        Err(e) => {
            // The child already runs and nobody could ever reach it.
            child.kill();
            Err(cap_err(e))
        }
    }
}

/// `process_spawn(spawner, request, request_len)` → process handle.
#[inline(never)] // its own stack frame: see `syscall::dispatch`
/// `beside`: a process (`WRITE`) whose app the new one is part of, or 0 for an app of its own.
pub fn sys_spawn(spawner: u64, request: u64, request_len: u64, beside: u64) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    #[cfg(feature = "selftest")]
    let step = no_memory::arm();
    let result = spawn(&p, spawner, request, request_len, beside);
    #[cfg(feature = "selftest")]
    no_memory::disarm(step, &result);
    match result {
        Ok(h) => (OK, h as u64),
        Err(code) => (code, 0),
    }
}

fn spawn(p: &Process, spawner: u64, request: u64, request_len: u64, beside: u64) -> Result<u32, u64> {
    let spawner = spawner_with(p, spawner, rights::SEND)?;
    if request_len != REQUEST_SIZE as u64 {
        return Err(INVALID_ARGUMENT);
    }
    let mut req = [0u8; REQUEST_SIZE];
    p.space().copy_from_user(request, &mut req).map_err(|_| INVALID_ARGUMENT)?;
    let (image_h, spawn_flags, image_len) = (le32(&req, 0), le32(&req, 4), le64(&req, 8));
    let (personality, grant_count) = (le32(&req, 16), le32(&req, 20));
    let (grants_ptr, args_ptr, args_len) = (le64(&req, 24), le64(&req, 32), le64(&req, 40));
    if spawn_flags & !SPAWN_FLAGS != 0 {
        return Err(INVALID_ARGUMENT);
    }
    let personality = Personality::from_raw(personality).map_err(|_| NOT_SUPPORTED)?;
    let app = if beside == 0 {
        None
    } else {
        let beside = u32::try_from(beside).map_err(|_| INVALID_HANDLE)?;
        match p.caps().object(beside, rights::WRITE).map_err(cap_err)? {
            // One that has ended has nothing to share.
            Object::Process(beside) => beside.process.upgrade().map(|beside| beside.app.clone()),
            _ => return Err(CAP_DENIED),
        }
    };

    // Arguments: UTF-8, at most a page (the startup block checks the rest).
    if args_len > PAGE_SIZE {
        return Err(INVALID_ARGUMENT);
    }
    let mut args = Vec::new();
    args.try_reserve_exact(args_len as usize).map_err(|_| NO_MEMORY)?;
    args.resize(args_len as usize, 0u8);
    if args_len > 0 {
        p.space().copy_from_user(args_ptr, &mut args).map_err(|_| INVALID_ARGUMENT)?;
    }
    let args = core::str::from_utf8(&args).map_err(|_| INVALID_ARGUMENT)?;

    let grants = read_grants(p, grants_ptr, grant_count as usize)?;

    // The image: a RAM memory object the caller may read.
    let image = match p.caps().object(image_h, rights::READ).map_err(cap_err)? {
        Object::Memory(m) => m,
        _ => return Err(CAP_DENIED),
    };
    let size = image.pages().checked_mul(PAGE_SIZE).ok_or(INVALID_ARGUMENT)?;
    if image.is_device() || image_len == 0 || image_len > size {
        return Err(INVALID_ARGUMENT);
    }

    // Header and table: copied once, checked on the copy only.
    let mut head = [0u8; ELF_HEADER];
    let n = (image_len as usize).min(ELF_HEADER);
    read_object(&image, 0, &mut head[..n]);
    let header = elf::header(&head[..n], image_len).map_err(|e| start_err(StartError::Elf(e)))?;
    let table_len = header.table.len();
    if table_len > MAX_TABLE {
        return Err(start_err(StartError::Elf(ElfError::BadHeader)));
    }
    let mut table = [0u8; MAX_TABLE];
    read_object(&image, header.table.start as u64, &mut table[..table_len]);
    let mut layouts = Vec::new();
    layouts.try_reserve_exact(process::MAX_SEGMENTS).map_err(|_| NO_MEMORY)?;
    let entry = elf::layout(&header, &table[..table_len], image_len, crate::entropy::random_u64(), &mut layouts)
        .map_err(|e| start_err(StartError::Elf(e)))?;
    let mut segments = Vec::new();
    segments.try_reserve_exact(layouts.len()).map_err(|_| NO_MEMORY)?;
    segments.extend(layouts.iter().map(|l| Segment { vaddr: l.vaddr, bytes: &[], pages: l.pages, flags: l.flags }));

    // The startup block must fit before anything is created.
    let mut names: Vec<(&str, u32)> = Vec::new();
    names.try_reserve_exact(grants.len()).map_err(|_| NO_MEMORY)?;
    names.extend(grants.iter().map(|g| (g.name(), 0)));
    drop(startup_block(args, &names).map_err(start_err)?);

    let record = admit(&spawner, spawn_flags)?;
    let init = |child: &Process| {
        let mut names = super::try_clone_names(&names)?;
        for (slot, g) in names.iter_mut().zip(&grants) {
            // Checked again here, on the lookup that derives it: the handle
            // may name another capability since `read_grants` (DOS-196).
            slot.1 = give(p, g, child)?;
        }
        let block = startup_block(args, &names).map_err(|_| SpawnError::NoMemory)?;
        let arg = process::map_startup(child, &block)?;
        join(p, child, &record);
        Ok(arg)
    };
    let fill = |k: usize, page: u64, dst: *mut u8| {
        let l = layouts[k];
        // `layout` checked `from..to` against the image length and that
        // `from` is page-aligned; `page` is below the segment's page count.
        let Some(off) = page.checked_mul(PAGE_SIZE).and_then(|o| l.from.checked_add(o)) else { return };
        if off >= l.to {
            return;
        }
        let n = l.to.saturating_sub(off).min(PAGE_SIZE) as usize;
        // SAFETY: `dst` is a fresh, zeroed, kernel-only page of PAGE_SIZE.
        let out = unsafe { core::slice::from_raw_parts_mut(dst, n) };
        read_object(&image, off, out);
    };
    hand_over(p, process::spawn_filled(Identity { name: CHILD_NAME, personality, account: Account::Apps }, &segments, entry, None, &init, Some(&fill), app), record, spawn_flags)
}

/// `process_clone(spawner, request, request_len)` → process handle (ADR-0050).
#[cfg(target_arch = "x86_64")]
#[inline(never)] // its own stack frame: see `syscall::dispatch`
pub fn sys_clone(spawner: u64, request: u64, request_len: u64) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    match clone(&p, spawner, request, request_len) {
        Ok(h) => (OK, h.into()),
        Err(code) => (code, 0),
    }
}

/// A process with the caller's memory, and the capabilities that the request lists. It is told their
/// handles in its own copy of the array at `handles`.
#[cfg(target_arch = "x86_64")]
fn clone(p: &Process, spawner: u64, request: u64, request_len: u64) -> Result<u32, u64> {
    if p.personality() != Personality::Linux {
        return Err(NOT_SUPPORTED);
    }
    let spawner = spawner_with(p, spawner, rights::EXECUTE)?;
    if request_len != CLONE_REQUEST_SIZE as u64 {
        return Err(INVALID_ARGUMENT);
    }
    let mut req = [0u8; CLONE_REQUEST_SIZE];
    p.space().copy_from_user(request, &mut req).map_err(|_| INVALID_ARGUMENT)?;
    let start = process::Start { entry: le64(&req, 0), stack: le64(&req, 8), arg: le64(&req, 16) };
    let (clone_flags, grant_count) = (le32(&req, 24), le32(&req, 28));
    let (grants_ptr, handles_ptr) = (le64(&req, 32), le64(&req, 40));
    if clone_flags & !SPAWN_FLAGS != 0 {
        return Err(INVALID_ARGUMENT);
    }
    let grants = read_grants(p, grants_ptr, grant_count as usize)?;
    let record = admit(&spawner, clone_flags)?;
    let init = |child: &Process| {
        let mut handles = [0u8; STARTUP_MAX_CAPS * 4];
        for (handle, g) in handles.chunks_exact_mut(4).zip(&grants) {
            handle.copy_from_slice(&give(p, g, child)?.to_le_bytes());
        }
        child.space().copy_to_user(handles_ptr, handles.as_chunks::<4>().0[..grants.len()].as_flattened()).map_err(|_| SpawnError::BadRange)?;
        join(p, child, &record);
        // Still the same program.
        child.set_label(p.label());
        Ok(())
    };
    let child = process::copy(p, CHILD_NAME, start, init);
    hand_over(p, child, record, clone_flags)
}

/// `process_ctl(handle, op, a, b)`.
pub fn sys_ctl(handle: u64, op: u64, a: u64, b: u64) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    let need = match op {
        OP_STATUS | OP_BIND | OP_ID | OP_OUTPUT => rights::READ,
        OP_KILL | OP_LABEL => rights::WRITE,
        _ => return (INVALID_ARGUMENT, 0),
    };
    // Handle 0 is never a capability.
    if op == OP_LABEL && h == 0 {
        return match p.personality() {
            Personality::Linux => (set_label(&p, Some(&p), a, b), 0),
            Personality::Native => (CAP_DENIED, 0),
        };
    }
    if !matches!(op, OP_BIND | OP_OUTPUT | OP_LABEL) && (a != 0 || b != 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let ph = match p.caps().object(h, need) {
        Ok(Object::Process(ph)) => ph,
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (cap_err(e), 0),
    };
    match op {
        OP_STATUS => (OK, ph.record.status()),
        OP_ID => (OK, ph.id),
        OP_KILL => {
            if let Some(c) = ph.process.upgrade() {
                c.kill();
            }
            (OK, 0)
        }
        OP_OUTPUT => read_output(p.space(), &ph.record, a, b),
        OP_LABEL => (set_label(&p, ph.process.upgrade().as_deref(), a, b), 0),
        _ => {
            if (a == 0) != (b == 0) {
                return (INVALID_ARGUMENT, 0);
            }
            let binding = if a == 0 {
                None
            } else {
                let Ok(nh) = u32::try_from(a) else { return (INVALID_HANDLE, 0) };
                match p.caps().object(nh, rights::SEND) {
                    Ok(Object::Notification(n)) => Some((n, b)),
                    Ok(_) => return (CAP_DENIED, 0),
                    Err(e) => return (cap_err(e), 0),
                }
            };
            ph.record.bind(binding);
            (OK, 0)
        }
    }
}

/// `OP_LABEL`: the label of `target` is the `len` bytes at `text` in the caller `p`. There is no target
/// when it has ended, which is not an error.
fn set_label(p: &Process, target: Option<&Process>, text: u64, len: u64) -> u64 {
    let mut bytes = [0u8; LABEL_MAX];
    let Some(to) = usize::try_from(len).ok().and_then(|len| bytes.get_mut(..len)) else { return INVALID_ARGUMENT };
    if !to.is_empty() && p.space().copy_from_user(text, to).is_err() {
        return INVALID_ARGUMENT;
    }
    let Some(label) = Label::new(to) else { return INVALID_ARGUMENT };
    if let Some(target) = target {
        target.set_label(label);
    }
    OK
}

/// `OP_OUTPUT`: copy at most `len` bytes of the child's captured output to
/// `buf` and remove them; `len` 0 only asks how many wait. Value: bytes
/// copied (or waiting), with `OUTPUT_CUT` set if text was ever dropped.
/// `NOT_SUPPORTED` if the child was not spawned with `CAPTURE_OUTPUT`.
/// The bytes are taken out under the lock and copied to the caller after
/// it, so the child's writes never wait on the caller's memory; if that
/// copy fails (a bad buffer), they are gone.
fn read_output(space: &crate::mm::addrspace::AddressSpace, record: &ChildRecord, buf: u64, len: u64) -> (u64, u64) {
    if len != 0 && crate::mm::addrspace::user_range_end(buf, len).is_none() {
        return (INVALID_ARGUMENT, 0);
    }
    let mut taken = Vec::new();
    let flag = {
        let mut output = record.output.lock();
        let Some((text, cut)) = output.as_mut() else { return (NOT_SUPPORTED, 0) };
        let flag = if *cut { OUTPUT_CUT } else { 0 };
        if len == 0 {
            return (OK, text.len() as u64 | flag);
        }
        let n = text.len().min(usize::try_from(len).unwrap_or(usize::MAX));
        if taken.try_reserve_exact(n).is_err() {
            return (NO_MEMORY, 0);
        }
        taken.extend(text.drain(..n));
        flag
    };
    if !taken.is_empty() && space.copy_to_user(buf, &taken).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    (OK, taken.len() as u64 | flag)
}

/// `process_spawn` without memory at each of its steps (self-tests): each call fails one allocation later than the one before.
#[cfg(feature = "selftest")]
mod no_memory {
    use super::*;
    use crate::mm::heap::step_fault;

    const OFF: u64 = u64::MAX;
    static STEP: AtomicU64 = AtomicU64::new(OFF);
    /// Calls in which an allocation failed, and those that then answered `NO_MEMORY`.
    pub static FAILED: AtomicU64 = AtomicU64::new(0);
    pub static ANSWERED: AtomicU64 = AtomicU64::new(0);

    pub fn start() {
        FAILED.store(0, Ordering::SeqCst);
        ANSWERED.store(0, Ordering::SeqCst);
        STEP.store(0, Ordering::SeqCst);
    }

    /// The step that would have been the next.
    pub fn stop() -> u64 {
        STEP.swap(OFF, Ordering::SeqCst)
    }

    pub fn arm() -> u64 {
        let step = STEP.load(Ordering::SeqCst);
        if step != OFF {
            step_fault::arm(step);
        }
        step
    }

    pub fn disarm(step: u64, result: &Result<u32, u64>) {
        if step == OFF {
            return;
        }
        let failed = step_fault::disarm();
        // The child before is still ending: the same step again.
        if *result == Err(WOULD_BLOCK) {
            return;
        }
        STEP.fetch_add(1, Ordering::SeqCst);
        FAILED.fetch_add(failed.into(), Ordering::SeqCst);
        ANSWERED.fetch_add((*result == Err(NO_MEMORY)).into(), Ordering::SeqCst);
    }
}

/// Self-test (ADR-0030): `elftest` gets a spawner with a budget of two and
/// its own file as `image`, starts copies of itself and checks the rules
/// (grants, refusals, kill, `KILL_ON_CLOSE`, budget). Nothing may be left
/// behind: threads, frames, capability nodes, and the budget is back at 0.
#[cfg(feature = "selftest")]
pub fn test_spawn() -> bool {
    probe("spawn", "elftest: spawn OK\n", 2)
}

/// Self-test (#652): the same, but memory runs out in the first allocation of a start, then in the second and so on, until starts
/// come through. Each answers `NO_MEMORY`, or manages without, and leaves nothing behind.
#[cfg(feature = "selftest")]
pub fn test_spawn_no_memory() -> bool {
    no_memory::start();
    let ok = probe("spawn-no-memory", "elftest: spawn without memory OK\n", 1);
    let steps = no_memory::stop();
    let (failed, answered) = (no_memory::FAILED.load(Ordering::SeqCst), no_memory::ANSWERED.load(Ordering::SeqCst));
    crate::test::line(format_args!("process_spawn_oom steps={steps} failed={failed} no_memory={answered}"));
    // It has far more than ten allocations, and the last calls had none left to fail.
    ok && failed > 10 && failed < steps && answered > 10 && answered <= failed
}

/// Self-test (#652): another thread of the caller changes the program's header during the starts.
#[cfg(feature = "selftest")]
pub fn test_spawn_changing() -> bool {
    probe("spawn-changing", "elftest: spawn changing OK\n", 1)
}

#[cfg(feature = "selftest")]
fn probe(what: &str, says: &str, budget: u32) -> bool {
    use super::{BootModuleGrant, Grant, Target, find_any, start_module_with_boot_modules};
    let Some(Target::Module(module)) = find_any("elftest") else {
        crate::test::line(format_args!("spawn no module elftest"));
        return false;
    };
    let Some(image) = BootModuleGrant::find("elftest", "image", module.bytes().len()) else {
        crate::test::line(format_args!("spawn no image grant"));
        return false;
    };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let base = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    let Some(spawner) = Spawner::create(budget) else { return false };
    let grant = Grant { name: "spawner", object: Object::Spawner(spawner.clone()), rights: rights::SEND, under: None, flags: 0 };
    let args = alloc::format!("{what} {}", image.len());
    let mut status = None;
    let out = crate::syscall::capture_debug_write(|| {
        if let Ok(p) = start_module_with_boot_modules(module, &args, &[grant], &[image]) {
            status = p.wait(15_000);
        }
    });
    let out = alloc::string::String::from_utf8_lossy(&out);
    let mut ok = status == Some(ExitStatus::Exited(0)) && out.contains(says) && !out.contains("FAIL");
    if !ok {
        crate::test::line(format_args!("{what} status={status:?} out={out}"));
    }
    ok &= crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept);
    if spawner.live() != 0 {
        ok = false;
        crate::test::line(format_args!("{what} budget still {}", spawner.live()));
    }
    let after = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    if after != base {
        ok = false;
        crate::test::line(format_args!("{what} objects {base:?} -> {after:?}"));
    }
    ok
}
