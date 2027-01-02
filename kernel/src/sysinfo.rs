// SPDX-License-Identifier: MIT OR Apache-2.0

//! `sys_info` (syscall 42, ABI 0.28): read-only system information for user
//! space, gated by a `system-info` capability (kind 11).
//!
//! The kernel answers with fixed little-endian binary records (docs/ABI.md,
//! "System information"), never with text or JSON: user space (the shell)
//! turns them into words in the user's language and into `--json`. Each
//! answer is a sequence of records:
//!
//! ```text
//! u16 tag, u16 size (whole record, header included, a multiple of 8),
//! u32 0, then size - 8 bytes of payload
//! ```
//!
//! A reader skips tags it does not know and reads only the fields it knows
//! from a record (later ABI versions may make records longer, never shorter).
//! Strings are fixed-width UTF-8, padded with zero bytes.
//!
//! The answer is built in a kernel buffer of at most [`MAX`] bytes before
//! one copy to the caller, so no lock is held while user memory is written.
//! Only whole records are copied; the value returned is the size the full
//! answer needs, so a caller whose buffer was too small sees it and can ask
//! again with a larger one.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::cap::{Object, Table, rights};
use crate::cpu::Threads;
use crate::mm::tryarc::TryArc;
use crate::syscall::{CAP_DENIED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, OK};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// The capability's name in a program's startup block.
pub const CAP: &str = "system-info";

/// Most bytes one call returns.
pub const MAX: usize = 64 * 1024;

/// Kinds (stable numbers, docs/ABI.md).
pub const MEMORY: u64 = 1;
pub const CPU: u64 = 2;
pub const IRQ: u64 = 3;
pub const PROCESSES: u64 = 4;
pub const CAPS: u64 = 5;
pub const EVENTS: u64 = 6;
pub const SECURITY: u64 = 7;
pub const ACPI: u64 = 8;
pub const PCI: u64 = 9;
pub const PLATFORM: u64 = 10;
pub const POOLS: u64 = 11;
/// Clocks: uptime, timer calibration and the RTC date (ABI 0.30).
pub const CLOCK: u64 = 12;
/// Hardware and firmware data the kernel left out (ABI 0.50).
pub const SKIPPED: u64 = 13;
/// The system log's lines (ABI 0.54); the argument is the first line's number.
pub const SYSTEM_LOG: u64 = 14;
/// The hardware log's lines (ABI 0.55), as [`SYSTEM_LOG`], and whether it is on.
pub const HARDWARE_LOG: u64 = 15;
/// How busy the computer is, in one record that names no program (ABI 0.76).
pub const TOTALS: u64 = 16;
/// The IOMMUs and what they can do (ABI 0.79), and what they do (ABI 0.80 and 0.81, ADR-0062).
pub const IOMMU: u64 = 17;

/// PCI driver states (kind PCI, `driver`).
pub const DRIVER_NONE: u8 = 0;
pub const DRIVER_NOT_STARTED: u8 = 1;
pub const DRIVER_FIRMWARE_FRAMEBUFFER: u8 = 2;
pub const DRIVER_RUNNING: u8 = 3;
pub const DRIVER_SERVING: u8 = 4;
pub const DRIVER_DENIED: u8 = 5;
pub const DRIVER_START_FAILED: u8 = 6;
pub const DRIVER_ENDED: u8 = 7;
pub const DRIVER_NO_DISK: u8 = 8;
pub const DRIVER_NOT_READY: u8 = 9;
pub const DRIVER_EXITED: u8 = 10;
pub const DRIVER_FAULTED: u8 = 11;
pub const DRIVER_BAD_RETURN: u8 = 12;
pub const DRIVER_LISTED: u8 = 13;
#[cfg(target_arch = "x86_64")]
pub const DRIVER_NOT_LENT: u8 = 14;
/// A driver package has one (ADR-0071), and it is not here or not started yet.
#[cfg(target_arch = "x86_64")]
pub const DRIVER_TO_FETCH: u8 = 15;

/// "Unknown" in a u32 topology field (kind CPU).
const NONE_U32: u32 = u32::MAX;

/// What the Performance app may read (ABI 0.73). An allow list: a new kind is refused until it is added here.
const USAGE: [u64; 4] = [MEMORY, CPU, PROCESSES, CLOCK];

/// What the desktop's bar may read (ABI 0.76).
const BAR: [u64; 1] = [TOTALS];

/// What the Event Viewer may read (ABI 0.78): the logs, and nothing about what runs now.
const LOGS: [u64; 3] = [EVENTS, SYSTEM_LOG, HARDWARE_LOG];

/// What the worker that starts installed apps may read, to tell them about the memory and how many processors there are.
const MACHINE: [u64; 2] = [MEMORY, CPU];

/// What the window that installs Toren may read, to tell what it can do with the computer.
const DEVICES: [u64; 1] = [PCI];

/// The object behind a `system-info` capability: the right to read, everything or a few kinds.
pub struct SystemInfoCap {
    /// For `cap list`.
    pub id: u64,
    /// The only kinds that it answers; `None` for all. A limited one is good for nothing else, such as [`authorized`].
    only: Option<&'static [u64]>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl SystemInfoCap {
    pub fn create() -> Option<TryArc<SystemInfoCap>> {
        Self::with(None)
    }

    /// Only how much the programs use (`USAGE`), for the launch grant `usage`.
    pub fn usage() -> Option<TryArc<SystemInfoCap>> {
        Self::with(Some(&USAGE))
    }

    /// Only how busy the computer is (`BAR`), for the managed desktop.
    pub fn totals() -> Option<TryArc<SystemInfoCap>> {
        Self::with(Some(&BAR))
    }

    /// Only the logs (`LOGS`), for the launch grant `log-read`.
    pub fn logs() -> Option<TryArc<SystemInfoCap>> {
        Self::with(Some(&LOGS))
    }

    /// Only what the computer has (`MACHINE`), for `crate::programs::installed_apps`.
    pub fn machine() -> Option<TryArc<SystemInfoCap>> {
        Self::with(Some(&MACHINE))
    }

    /// Only the devices (`DEVICES`), for the launch grant `setup`.
    pub fn devices() -> Option<TryArc<SystemInfoCap>> {
        Self::with(Some(&DEVICES))
    }

    fn with(only: Option<&'static [u64]>) -> Option<TryArc<SystemInfoCap>> {
        TryArc::new(SystemInfoCap { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), only }).ok()
    }
}

/// Whether handle `h` in `t` is a `system-info` capability with READ and without limits: the
/// syscall's error code otherwise.
pub fn authorized(t: &Table, h: u32) -> Result<(), u64> {
    allowed(t, h, None)
}

/// As [`authorized`], but a limited capability is enough if it answers `kind`.
fn allowed(t: &Table, h: u32, kind: Option<u64>) -> Result<(), u64> {
    match t.object(h, rights::READ) {
        Ok(Object::SystemInfo(info)) => match info.only {
            None => Ok(()),
            Some(kinds) if kind.is_some_and(|kind| kinds.contains(&kind)) => Ok(()),
            Some(_) => Err(CAP_DENIED),
        },
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// Whether the capability answers `kind`, for tests.
#[cfg(feature = "selftest")]
pub fn answers(t: &Table, h: u32, kind: u64) -> bool {
    allowed(t, h, Some(kind)).is_ok()
}

/// The longest record: a line of the system log.
const RECORD: usize = 8 + LINE_FIXED + crate::syslog::ring::MAX_TEXT;

/// One record being built: the header, then the payload.
struct Rec {
    b: [u8; RECORD],
    n: usize,
}

impl Rec {
    fn new(tag: u16) -> Rec {
        let mut r = Rec { b: [0; RECORD], n: 8 };
        r.b[..2].copy_from_slice(&tag.to_le_bytes());
        r
    }

    fn bytes(&mut self, v: &[u8]) -> &mut Rec {
        // Payloads are fixed by this file and fit; a mistake truncates the
        // record instead of overrunning it.
        let end = self.n.saturating_add(v.len()).min(self.b.len());
        let to = &mut self.b[self.n..end];
        to.copy_from_slice(&v[..to.len()]);
        self.n = end;
        self
    }

    fn u8(&mut self, v: u8) -> &mut Rec {
        self.bytes(&[v])
    }

    fn u16(&mut self, v: u16) -> &mut Rec {
        self.bytes(&v.to_le_bytes())
    }

    fn u32(&mut self, v: u32) -> &mut Rec {
        self.bytes(&v.to_le_bytes())
    }

    fn u64(&mut self, v: u64) -> &mut Rec {
        self.bytes(&v.to_le_bytes())
    }

    /// `s` in exactly `width` bytes: cut at a character boundary, padded
    /// with zeros.
    fn str(&mut self, s: &str, width: usize) -> &mut Rec {
        let end = s.floor_char_boundary(width);
        self.bytes(&s.as_bytes()[..end]);
        for _ in end..width {
            self.u8(0);
        }
        self
    }

    /// The finished record, its size in the header, padded to 8 bytes.
    fn done(&mut self) -> &[u8] {
        let end = self.n.next_multiple_of(8).min(self.b.len());
        self.b[self.n..end].fill(0);
        self.n = end;
        let size = self.n as u16;
        self.b[2..4].copy_from_slice(&size.to_le_bytes());
        &self.b[..self.n]
    }
}

/// The answer: whole records up to `limit` bytes, and the size of all.
struct Out {
    buf: Vec<u8>,
    limit: usize,
    needed: usize,
    full: bool,
    no_memory: bool,
}

impl Out {
    fn new(limit: usize) -> Out {
        Out { buf: Vec::new(), limit: limit.min(MAX), needed: 0, full: false, no_memory: false }
    }

    /// Make room for `bytes` more before a part that must not allocate
    /// (it runs under a lock that the allocator's failure path may take).
    fn reserve(&mut self, bytes: usize) {
        let want = bytes.min(self.limit.saturating_sub(self.buf.len()));
        if self.buf.try_reserve(want).is_err() {
            self.no_memory = true;
        }
    }

    fn push(&mut self, r: &mut Rec) {
        let rec = r.done();
        self.needed = self.needed.saturating_add(rec.len());
        if self.full || self.no_memory {
            return;
        }
        let Some(end) = self.buf.len().checked_add(rec.len()) else { return };
        if end > self.limit {
            // Later records are counted, never stored: what is stored stays
            // a prefix of the full answer.
            self.full = true;
            return;
        }
        if end > self.buf.capacity() && self.buf.try_reserve(rec.len().max(1024)).is_err() {
            self.no_memory = true;
            return;
        }
        self.buf.extend_from_slice(rec);
    }

    /// Like `push`, but never allocates: the record is counted and, when
    /// there is no reserved room, the answer is cut there.
    fn push_reserved(&mut self, r: &mut Rec) {
        let rec = r.done();
        self.needed = self.needed.saturating_add(rec.len());
        if self.full || self.no_memory {
            return;
        }
        match self.buf.len().checked_add(rec.len()) {
            Some(end) if end <= self.limit && end <= self.buf.capacity() => self.buf.extend_from_slice(rec),
            _ => self.full = true,
        }
    }
}

/// `sys_info(handle, kind, buf, len, arg)`: write the records of `kind`
/// that fit into `buf` (`len` bytes); value = bytes the full answer needs.
/// `arg` is a pid for [`CAPS`] (0 = every process), a line number for [`SYSTEM_LOG`] and
/// [`HARDWARE_LOG`], and 0 otherwise.
#[inline(never)] // its own stack frame: see `syscall::dispatch`
pub fn sys_call(args: [u64; 6]) -> (u64, u64) {
    let [handle, kind, buf, len, arg, rest] = args;
    if rest != 0 || (!matches!(kind, CAPS | SYSTEM_LOG | HARDWARE_LOG) && arg != 0) || !(MEMORY..=IOMMU).contains(&kind) {
        return (INVALID_ARGUMENT, 0);
    }
    if len != 0 && crate::mm::addrspace::user_range_end(buf, len).is_none() {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    if let Err(code) = allowed(p.caps(), h, Some(kind)) {
        return (code, 0);
    }
    let mut out = Out::new(usize::try_from(len).unwrap_or(usize::MAX));
    match kind {
        MEMORY => memory(&mut out),
        CPU => cpu(&mut out),
        IRQ => irq(&mut out),
        PROCESSES => processes(&mut out),
        CAPS => caps(&mut out, arg),
        EVENTS => events(&mut out),
        SECURITY => security(&mut out),
        ACPI => acpi(&mut out),
        PCI => pci(&mut out),
        PLATFORM => platform(&mut out),
        POOLS => pools(&mut out),
        CLOCK => clock(&mut out),
        SKIPPED => skipped(&mut out),
        SYSTEM_LOG => log_lines(&mut out, &crate::syslog::SYSTEM, arg, true),
        TOTALS => totals(&mut out),
        IOMMU => iommu(&mut out),
        _ => log_lines(&mut out, &crate::syslog::HARDWARE, arg, crate::syslog::hardware_on()),
    }
    if out.no_memory {
        return (NO_MEMORY, 0);
    }
    if !out.buf.is_empty() && p.space().copy_to_user(buf, &out.buf).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    (OK, out.needed as u64)
}

fn memory(out: &mut Out) {
    use crate::mm::PAGE_SIZE;
    let st = crate::mm::stats();
    let reclaimed = u64::from(crate::limine::reclaimed());
    out.push(
        Rec::new(1)
            .u64(st.phys_total)
            .u64(st.phys_free)
            .u64(crate::mm::reclaimed_bytes())
            .u64(st.heap_size)
            .u64(st.heap_used)
            .u64(st.page_tables)
            .u64(st.huge_pages)
            // Was the HHDM offset: a randomized kernel address, never given
            // to user space (DOS-198). Kept as 0 so the record layout stays.
            .u64(0)
            .u64(reclaimed)
            .u64(st.phys_promised)
            .u64(st.charged.kernel.saturating_mul(PAGE_SIZE))
            .u64(st.charged.trusted.saturating_mul(PAGE_SIZE))
            .u64(st.charged.trusted_peak.saturating_mul(PAGE_SIZE))
            .u64(st.charged.apps.saturating_mul(PAGE_SIZE))
            .u64(crate::mm::reserve().pages().saturating_mul(PAGE_SIZE)),
    );
    let stowed = crate::mm::stow::stats();
    if stowed.disk > 0 || stowed.stowed > 0 {
        let pages = [stowed.disk, stowed.stowed, stowed.in_memory, stowed.on_disk].map(|n| n.saturating_mul(PAGE_SIZE));
        let mut r = Rec::new(5);
        pages.into_iter().chain([stowed.written, stowed.read]).for_each(|n| {
            r.u64(n);
        });
        out.push(&mut r);
    }
    for c in crate::mm::heap::slab_stats() {
        out.push(Rec::new(2).u64(c.size as u64).u64(c.slabs).u64(c.in_use).u64(c.capacity));
    }
    for (order, n) in crate::mm::frame::free_blocks().iter().enumerate() {
        out.push(Rec::new(3).u32(order as u32).u32(0).u64(*n));
    }
    for e in crate::limine::memmap() {
        out.push(Rec::new(4).u64(e.base).u64(e.length).u64(e.kind));
    }
}

/// The memory as in [`memory`], and the idle threads' time as [`processes`] gives it, added up.
fn totals(out: &mut Out) {
    let st = crate::mm::stats();
    let (cores, idle) = crate::sched::idle_ticks();
    out.push(
        Rec::new(1)
            .u64(crate::time::uptime_ms())
            .u64(idle.saturating_mul(1000) / crate::time::HZ)
            .u64(st.phys_total)
            .u64(st.phys_free)
            .u32(cores)
            .u32(0),
    );
}

fn cpu(out: &mut Out) {
    use crate::arch;
    let mut model = [0u8; 48];
    let model = arch::cpu_model(&mut model);
    #[cfg(target_arch = "x86_64")]
    let (vendor, family, cpu_model, stepping) = {
        let mut v = [0u8; 12];
        let (vendor, f, m, s) = arch::cpu_signature(&mut v);
        let mut name = [0u8; 12];
        name[..vendor.len().min(12)].copy_from_slice(&vendor.as_bytes()[..vendor.len().min(12)]);
        (name, f, m, s)
    };
    #[cfg(not(target_arch = "x86_64"))]
    let (vendor, family, cpu_model, stepping) = ([0u8; 12], 0, 0, 0);
    out.push(
        Rec::new(1)
            .u32(arch::smp::present_count() as u32)
            .u32(arch::smp::online_count() as u32)
            .u32(family)
            .u32(cpu_model)
            .u32(stepping)
            .u32(0)
            .bytes(&vendor)
            .u32(0)
            .str(model, 48),
    );
    for (i, _) in arch::smp::cpus() {
        let info = crate::cpu::info(i);
        let opt = |v: Option<u32>| v.unwrap_or(NONE_U32);
        let mut r = Rec::new(2);
        r.u32(i as u32).u32(u32::from(info.is_some()));
        match info {
            Some(c) => {
                r.u64(c.hw_id)
                    .u32(c.capacity)
                    .u32(opt(c.package_id))
                    .u32(opt(c.core_id))
                    .u32(opt(c.thread_id))
                    .u32(opt(c.l2_domain))
                    .u32(opt(c.llc_domain))
                    .u32(opt(c.numa_node))
                    .u32(0);
            }
            None => {
                r.u64(0).u32(0);
                for _ in 0..7 {
                    r.u32(NONE_U32);
                }
            }
        }
        r.str(crate::sched::current_on(i).unwrap_or(""), 32);
        #[cfg(target_arch = "x86_64")]
        arch::speeds(i).into_iter().for_each(|mhz| {
            r.u32(mhz);
        });
        #[cfg(not(target_arch = "x86_64"))]
        r.u32(0).u32(0).u32(0);
        out.push(&mut r);
    }
}

fn irq(out: &mut Out) {
    use crate::arch::smp;
    for (i, name) in smp::IRQ_KINDS.iter().enumerate() {
        out.push(Rec::new(1).u32(i as u32).u32(0).str(name, 16));
    }
    for (i, counts) in smp::cpus() {
        let mut r = Rec::new(2);
        r.u32(i as u32).u32(counts.len() as u32);
        for n in counts {
            r.u64(n);
        }
        out.push(&mut r);
    }
}

fn processes(out: &mut Out) {
    let orphans = crate::arch::pci_dma::orphan_pages();
    out.push(Rec::new(1).u64(crate::sched::switches()).u64(orphans));
    for p in crate::sched::processes() {
        let pages = p.space().charged_pages();
        let personality = match p.personality() {
            crate::process::Personality::Native => 0,
            crate::process::Personality::Linux => 1,
        };
        out.push(
            Rec::new(2)
                .u64(p.id)
                .u64(pages.saturating_mul(4))
                .u32(p.threads())
                .u32(personality)
                .str(p.name(), 32)
                // Whatever the parent or the program itself says (ABI 0.74): only to show.
                .str(p.label().as_str(), 32),
        );
    }
    for th in crate::sched::list() {
        let cpu_ms = th.ticks.saturating_mul(1000) / crate::time::HZ;
        out.push(
            Rec::new(3)
                .u64(th.id)
                .u64(th.pid)
                .u64(cpu_ms)
                .u64(th.stack_kib)
                .u32(th.cpu as u32)
                .u32(0)
                .str(th.name, 32)
                .str(th.state.code(), 16),
        );
    }
}

fn caps(out: &mut Out, pid: u64) {
    for p in crate::sched::processes() {
        if pid != 0 && p.id != pid {
            continue;
        }
        let table = p.caps();
        let list = table.list();
        out.push(
            Rec::new(1)
                .u64(p.id)
                .u32(table.budget_used())
                .u32(table.budget_most())
                .u32(u32::from(list.is_err()))
                .u32(0)
                .str(p.name(), 32),
        );
        for l in list.iter().flatten() {
            let mut r = Rec::new(2);
            r.u32(l.handle);
            match l.cap {
                None => {
                    r.u32(0).u32(0).u32(0).u32(0).u32(0).u64(0).u64(0);
                }
                Some(c) => {
                    r.u32(c.kind as u32).u32(c.rights).u32(c.flags).u32(u32::from(c.depth)).u32(0).u64(c.object).u64(c.origin);
                }
            }
            out.push(&mut r);
        }
    }
}

/// Bytes of one event record with every field slot used.
const EVENT_RECORD: usize = 32 + 32 * crate::event::MAX_FIELDS;
const _: () = assert!(EVENT_RECORD <= RECORD);

fn events(out: &mut Out) {
    use crate::event::{Key, Value};
    // The log's lock is held while visiting: reserve first, never allocate
    // under it (a failing allocation emits an event).
    out.reserve(16 + EVENT_RECORD * crate::event::CAPACITY);
    let mut events = Rec::new(2);
    let (total, dropped) = crate::event::for_each(&mut |ev| {
        let fields = ev.fields();
        // Whom it is about (ABI 0.78): 0 the kernel, 1 a driver or a system service, 2 another program.
        let about = ev.fields().find_map(|(k, v)| match v {
            Value::Text(name) if k == Key::Program => Some(if crate::syslog::is_service(name.as_str()) { 1 } else { 2 }),
            _ => None,
        });
        events = Rec::new(2);
        events
            .u32(ev.id.number())
            .u16(ev.severity.number())
            .u16(fields.len() as u16)
            .u64(ev.time_ms)
            .u32(ev.pid)
            .u32(about.unwrap_or(0));
        for (k, v) in fields {
            events.u16(k.number());
            match v {
                Value::U64(n) => events.u16(1).u32(0).u64(*n).u64(0).u64(0),
                Value::Addr(a) => events.u16(2).u32(0).u64(*a).u64(0).u64(0),
                Value::Text(t) => events.u16(3).u32(t.as_str().len() as u32).str(t.as_str(), 24),
            };
        }
        out.push_reserved(&mut events);
    });
    // The summary comes last: the totals are read under the same lock.
    out.push(Rec::new(1).u64(total).u64(dropped));
}

fn security(out: &mut Out) {
    use crate::arch::{self, Protection};
    let sec = arch::security();
    let a = arch::paging::audit();
    let acpi = crate::acpi::info();
    let mut bits = 0u32;
    for (i, p) in [sec.nx, sec.kernel_wp, sec.smep, sec.smap, sec.umip].into_iter().enumerate() {
        if p == Protection::On {
            bits |= 1 << i;
        }
    }
    bits |= u32::from(sec.hw_random) << 5;
    // Whether KASLR moved the kernel, never where to (DOS-198): the base
    // would undo the randomization for every holder of this capability.
    // The field stays in the record as 0.
    let kernel_base = 0u64;
    if let Some((_, v)) = crate::limine::executable_address() {
        bits |= 1 << 6;
        if v != 0xffff_ffff_8000_0000 {
            bits |= 1 << 7;
        }
    }
    bits |= u32::from(acpi.has_table(b"DMAR")) << 8;
    bits |= u32::from(acpi.has_table(b"IVRS")) << 9;
    bits |= u32::from(sec.meltdown) << 10;
    bits |= u32::from(sec.isolation) << 11;
    let sharing = crate::sched::sharing();
    for (bit, how) in [(13, Threads::One), (16, Threads::Apart), (20, Threads::Guard)] {
        bits |= u32::from(sec.threads.several && sharing == how) << bit;
    }
    bits |= u32::from(sec.threads.several && sharing != Threads::One) << 12;
    bits |= u32::from(sec.threads.known) << 14;
    bits |= u32::from(sec.threads.leak) << 15;
    bits |= u32::from(sec.has_barrier) << 17;
    // This kernel has all four ways: those with bit 14 alone do not.
    bits |= u32::from(sec.threads.known) << 19;
    bits |= u32::from(sec.barrier) << 18;
    // Spectre v2 against the kernel: what the CPU has, and for whom it is used where that is a choice.
    bits |= (sec.branches as u32) << 21;
    if sec.branches == crate::arch::KernelBranches::EachEntry {
        bits |= (crate::arch::smp::branches() as u32) << 23;
    }
    bits |= (sec.buffers as u32) << 25;
    bits |= (sec.divider as u32) << 30;
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    {
        let (cards, restart) = crate::virtual_guest::host::cards_now();
        bits |= cards << 27 | u32::from(restart) << 29;
    }
    let orphans = crate::arch::pci_dma::orphan_pages();
    out.push(
        Rec::new(1)
            .u32(bits)
            .u32(u32::from(sec.threads.several && !crate::sched::pages_have_cores()))
            .u64(a.mappings)
            .u64(a.exec_pages)
            .u64(a.virtual_wx)
            .u64(a.physical_wx)
            .u64(kernel_base)
            .u64(orphans)
            .str(sec.mem_encryption.unwrap_or(""), 16),
    );
    {
        use crate::arch::pci_dma::RetentionReason;
        // The visitor runs under the DMA registry's lock: no allocation.
        out.reserve(64 * 32);
        crate::arch::pci_dma::for_each_orphan(|(segment, bus, device, function), pages, reason| {
            let reason = match reason {
                RetentionReason::Drain => 1,
                RetentionReason::Quiescence => 2,
                RetentionReason::Reset => 3,
            };
            out.push_reserved(Rec::new(2).u16(segment).u8(bus).u8(device).u8(function).u8(reason).u16(0).u64(pages));
        });
    }
}

fn acpi(out: &mut Out) {
    let info = crate::acpi::info();
    out.push(Rec::new(1).u32(info.cpus).u32(info.table_count as u32).u64(info.ioapic_addr));
    for name in info.table_names() {
        out.push(Rec::new(2).str(name, 8));
    }
}

/// No record if the firmware describes no IOMMU, or not in a way that can be read.
#[cfg(target_arch = "x86_64")]
fn iommu(out: &mut Out) {
    use crate::arch::iommu::{self, Covers, State, Vendor};
    // Under a lock while visiting: all the room first. At most 16 units and 32 ranges.
    out.reserve(4096);
    let mut add = |iommu: &iommu::Iommu, states: &[State], stopped: u64, pages: u64| {
        let vendor = match iommu.vendor {
            Vendor::Intel => 1,
            Vendor::Amd => 2,
        };
        let flags = u32::from(iommu.interrupts) | u32::from(iommu.opt_out) << 1;
        out.push_reserved(Rec::new(1).u32(vendor).u32(flags).u64(stopped).u64(pages));
        for (index, (unit, registers)) in iommu.units.iter().enumerate() {
            let (on, interrupts, why) = match states.get(index) {
                Some(State::On(Ok(()))) => (1, 1, ""),
                Some(State::On(Err(why))) => (1, 0, *why),
                Some(State::Off(why)) => (0, 0, *why),
                None => (0, 0, "not started"),
            };
            let (covers, [bus, device, function]) = match unit.covers {
                Covers::Rest => (0, [0; 3]),
                Covers::One(bus, device, function) => (1, [bus, device, function]),
                Covers::Listed => (2, [0; 3]),
            };
            let (version, [first, second]) = registers.map_or((0, [0; 2]), |r| (r.version, r.features));
            out.push_reserved(
                Rec::new(2)
                    .u16(unit.segment)
                    .u8(covers)
                    .u8(bus)
                    .u8(device)
                    .u8(function)
                    .u8(u8::from(registers.is_some()))
                    .u8(on)
                    .u64(unit.base)
                    .u64(unit.size)
                    .u64(first)
                    .u64(second)
                    .u32(version)
                    .u32(interrupts)
                    .str(why, 48),
            );
        }
        for range in &iommu.ranges {
            out.push_reserved(Rec::new(3).u64(range.base).u64(range.end));
        }
    };
    iommu::with(|iommu| iommu::status(|states, stopped, pages| add(iommu, states, stopped, pages)));
}

#[cfg(not(target_arch = "x86_64"))]
fn iommu(_: &mut Out) {}

/// What the record of a log line holds before its text.
const LINE_FIXED: usize = 24 + crate::syslog::ring::MAX_SOURCE;

fn log_lines(out: &mut Out, log: &crate::syslog::Log, first: u64, on: bool) {
    // Under the log's lock while visiting: all the room first.
    out.reserve(MAX);
    let mut rec = Rec::new(2);
    let (total, dropped) = log.read(first, &mut |line| {
        rec = Rec::new(2);
        let text = line.text();
        rec.u64(line.seq).u64(line.time_ms).u32(line.pid).u32(text.len() as u32);
        rec.str(line.source(), crate::syslog::ring::MAX_SOURCE).bytes(text.as_bytes());
        out.push_reserved(&mut rec);
    });
    out.push(Rec::new(1).u64(total).u64(dropped).u64(u64::from(on)));
}

fn pci(out: &mut Out) {
    // The visitor runs under the PCI registry's lock: room for all
    // functions first, never allocate there. Their number is fixed after the start.
    out.reserve(crate::arch::pci::function_count().saturating_mul(64).saturating_add(16));
    // The summary needs the count, known only after the visit: it comes
    // last, like the event log's.
    let (count, complete) = crate::arch::pci::snapshot(&mut |f| {
        let (segment, bus, device, function) = f.address;
        out.push_reserved(
            Rec::new(2)
                .u16(segment)
                .u8(bus)
                .u8(device)
                .u8(function)
                .u8(f.msix)
                .u8(f.quarantine)
                .u8(f.driver)
                .u16(f.vendor)
                .u16(f.product)
                .u32(f.class)
                .u64(f.owner)
                .u64(f.detail)
                .u64(f.rip)
                .u64(f.fault_address.unwrap_or(0))
                .u32(u32::from(f.fault_address.is_some()))
                .u32(0),
        );
    });
    match crate::arch::pci::outlook() {
        Some(found) => for o in found {
            let (segment, bus, device, function) = o.address;
            let mut rec = Rec::new(3);
            rec.u16(segment).u8(bus).u8(device).u8(function).u8(o.bits).u8(o.others).u8(0);
            for (bus, device, function) in o.first {
                rec.u8(bus).u8(device).u8(function).u8(0);
            }
            for size in o.sizes {
                rec.u64(size);
            }
            out.push(&mut rec);
        },
        None => out.no_memory = true,
    }
    out.push(Rec::new(1).u32(count as u32).u32(u32::from(complete)));
}

fn platform(out: &mut Out) {
    use crate::limine::Firmware;
    let firmware = match crate::limine::firmware() {
        Some(Firmware::Bios) => 1,
        Some(Firmware::Uefi32) => 2,
        Some(Firmware::Uefi64) => 3,
        _ => 0,
    };
    let c = crate::console::CONSOLE.lock();
    let (w, h) = c.resolution().unwrap_or((0, 0));
    let (cols, rows) = c.size();
    drop(c);
    let (loader, version) = crate::limine::bootloader().unwrap_or(("", ""));
    // Columns and rows came in ABI 0.30, at the end (records only grow).
    out.push(
        Rec::new(1)
            .u32(firmware)
            .u32(w as u32)
            .u32(h as u32)
            .u32(0)
            .str(loader, 32)
            .str(version, 32)
            .u32(cols as u32)
            .u32(rows as u32),
    );
}

fn clock(out: &mut Out) {
    #[cfg(target_arch = "x86_64")]
    let (source, tsc, lapic) = crate::arch::timer_calibration().unwrap_or(("", 0, 0));
    #[cfg(not(target_arch = "x86_64"))]
    let (source, tsc, lapic) = ("", 0u64, 0u64);
    let mut r = Rec::new(1);
    r.u64(crate::time::uptime_ms()).u64(tsc).u64(lapic).str(source, 16);
    match crate::time::date() {
        // 1: from the RTC, 2: from the network (ABI 0.63).
        Some((d, network)) => r.u16(d.year).u8(d.month).u8(d.day).u8(d.hour).u8(d.minute).u8(d.second).u8(if network { 2 } else { 1 }),
        None => r.u64(0),
    };
    out.push(&mut r);
}

fn skipped(out: &mut Out) {
    let (list, more) = crate::skipped::list();
    out.push(Rec::new(1).u64(more as u64));
    for s in list.iter().flatten() {
        out.push(Rec::new(2).u64(s.seen).u64(s.used).str(s.what, 32).str(s.why, 48));
    }
}

fn pools(out: &mut Out) {
    use crate::mm::pool::{self, PoolKind};
    let (pools, n) = pool::list();
    for p in pools[..n].iter().flatten() {
        let kind = match p.kind {
            PoolKind::System => 0,
            PoolKind::Framebuffer => 1,
        };
        out.push(Rec::new(1).u32(kind).u32(p.flags).u64(p.base).u64(p.size));
    }
}

/// The capability check and the record format, for `test=user_shell`.
#[cfg(feature = "test-cases")]
pub fn test_cap_and_records() -> bool {
    let Ok(t) = Table::with_owner(1) else { return false };
    let (Some(cap), Some(usage), Some(bar), Some(logs), Some(power)) = (
        SystemInfoCap::create(),
        SystemInfoCap::usage(),
        SystemInfoCap::totals(),
        SystemInfoCap::logs(),
        crate::power::PowerCap::create(),
    )
    else {
        return false;
    };
    let (Ok(info), Ok(weak), Ok(usage), Ok(bar), Ok(logs), Ok(wrong)) = (
        t.insert_root(Object::SystemInfo(cap.clone()), rights::READ, 0),
        t.insert_root(Object::SystemInfo(cap), rights::SEND, 0),
        t.insert_root(Object::SystemInfo(usage), rights::READ, 0),
        t.insert_root(Object::SystemInfo(bar), rights::READ, 0),
        t.insert_root(Object::SystemInfo(logs), rights::READ, 0),
        t.insert_root(Object::Power(power), rights::READ, 0),
    ) else {
        return false;
    };
    let caps_ok = authorized(&t, info).is_ok()
        && authorized(&t, weak).is_err()
        && authorized(&t, wrong) == Err(CAP_DENIED)
        && authorized(&t, info.wrapping_add(1000)).is_err()
        && t.detach(&[info]).is_err();
    // The limited ones: four kinds, one and three, no other that exists or may come, and nothing that `authorized` guards.
    let limited_ok = (0..64).all(|kind| {
        let only = |answers: bool| if answers { Ok(()) } else { Err(CAP_DENIED) };
        allowed(&t, info, Some(kind)).is_ok()
            && allowed(&t, usage, Some(kind)) == only(matches!(kind, MEMORY | CPU | PROCESSES | CLOCK))
            && allowed(&t, bar, Some(kind)) == only(kind == TOTALS)
            && allowed(&t, logs, Some(kind)) == only(matches!(kind, EVENTS | SYSTEM_LOG | HARDWARE_LOG))
    }) && allowed(&t, weak, Some(MEMORY)).is_err()
        && authorized(&t, usage) == Err(CAP_DENIED)
        && authorized(&t, bar) == Err(CAP_DENIED)
        && authorized(&t, logs) == Err(CAP_DENIED)
        && t.detach(&[usage]).is_err()
        && t.detach(&[bar]).is_err()
        && t.detach(&[logs]).is_err();
    t.close_all();
    // A 3-byte payload is padded to 8 and the size written; a record that
    // does not fit is counted but not stored, and nothing after it is.
    let mut out = Out::new(24);
    out.push(Rec::new(7).u8(1).u8(2).u8(3));
    out.push(Rec::new(8).u64(1).u64(2));
    out.push(&mut Rec::new(9));
    let format_ok = out.buf.len() == 16
        && out.buf[..4] == [7, 0, 16, 0]
        && out.buf[8..11] == [1, 2, 3]
        && out.needed == 16 + 24 + 8
        && out.full;
    // Every core that runs has an idle thread, and together they cannot have been idle for longer than there was time.
    let mut out = Out::new(64);
    let before = crate::time::uptime_ms();
    totals(&mut out);
    let field = |at: usize| out.buf.get(at..).and_then(|b| b.first_chunk()).map_or(0, |b| u64::from_le_bytes(*b));
    let cores = crate::arch::smp::online_count() as u64;
    let totals_ok = out.buf.len() == 48
        && field(8) >= before
        && field(16) <= field(8).saturating_add(10).saturating_mul(cores)
        && field(32) > 0
        && field(32) < field(24)
        && field(40) == cores;
    caps_ok && limited_ok && format_ok && totals_ok
}
