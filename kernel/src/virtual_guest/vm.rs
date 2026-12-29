// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `Vm` capability (ADR-0044): a virtual machine with one CPU, run by a user program.
//!
//! The kernel enters and leaves the guest and has its nested page tables, its local APIC and the short
//! list of registers it may reach. Everything else the guest touches ends `vm_run` and is the program's to
//! answer. Neither the guest nor the program can stop the kernel: what they get wrong ends the guest.
//!
//! **Bursts.** Virtualization is turned on for this CPU, the guest runs, and it is turned off again, all
//! with interrupts disabled. A host interrupt always leaves the guest and ends the burst. So the thread is
//! an ordinary one: it can move to another CPU between bursts, and several VMs need no arrangement.
//!
//! **Revocation.** The guest's memory hangs on capability nodes, like a mapping. When one is revoked, the
//! guest is stopped for good, and out of the CPU, before the revocation returns ([`Stop::now`]).

use super::lapic::LocalApic;
use super::runner::{Host, session, set_guest_memory};
use super::table_flags;
use crate::arch::{self, cpu, fpu, smp};
use crate::cap::{self, CapError, MappingNode, Object, rights};
use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::mm::{PAGE_SIZE, frame, phys_to_virt};
use crate::syscall::{CAP_DENIED, CAP_REVOKED, INVALID_ARGUMENT, NO_MEMORY, NOT_SUPPORTED, OK, WOULD_BLOCK};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use x86_vcpu::{
    X86AccessWidth, X86ByteRegister, X86GuestPhysAddr, X86HostPhysAddr, X86NestedPagingConfig,
    X86NestedPagingFormat, X86Vcpu, X86VcpuError, X86VcpuSetupConfig, X86VmExit,
};

/// Memory objects of one guest.
const MAX_REGIONS: usize = 4;
/// The guest's physical addresses end here (4 GiB): one table of the second level.
const ADDRESS_END: u64 = 1 << 32;
/// Pages besides the nested tables: the CPU's control blocks and maps. The most either vendor needs.
const CONTROL_PAGES: u64 = 8;
const ENTRIES: u64 = 512;
const LARGE_SIZE: u64 = ENTRIES * PAGE_SIZE;
const NO_CPU: usize = usize::MAX;
/// Base address registers of a PCI function.
const BARS: usize = 6;
/// What a hypercall answers: there are none (`-KVM_ENOSYS`).
const NO_HYPERCALL: usize = -1000_isize as usize;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Stops the guest. Shared with the capability nodes of its memory, so it does not keep the VM alive.
pub struct Stop {
    pub id: u64,
    stopped: AtomicBool,
    /// The CPU that is in a burst with this guest.
    running_on: AtomicUsize,
    /// The thread that waits for the idle guest, or 0.
    sleeper: AtomicU64,
}

impl Stop {
    fn wake_sleeper(&self) {
        let sleeper = self.sleeper.load(Ordering::SeqCst);
        if sleeper != 0 {
            crate::sched::wake(sleeper);
        }
    }

    /// Never runs the guest again, and returns when it is out of the CPU.
    pub fn now(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.wake_sleeper();
        loop {
            let cpu = self.running_on.load(Ordering::SeqCst);
            // On this CPU the guest cannot be running: a burst does not end up here.
            if cpu == NO_CPU || cpu == arch::cpu_index() {
                return;
            }
            smp::kick(cpu);
            arch::smp_poll();
            core::hint::spin_loop();
        }
    }
}

struct Region {
    /// The guest's address, page-aligned.
    start: u64,
    object: TryArc<MemObject>,
    /// Freed with the VM. Revoked: [`Stop::now`].
    node: MappingNode,
}

impl Drop for Region {
    fn drop(&mut self) {
        cap::close_mapping_node(self.node);
    }
}

/// Addresses of the guest's in a row, and the real ones behind them.
#[derive(Clone, Copy)]
struct Piece {
    at: u64,
    phys: u64,
    bytes: u64,
}

impl Piece {
    /// Does it begin with a page of 2 MiB?
    fn has_large(&self) -> bool {
        (self.at | self.phys).is_multiple_of(LARGE_SIZE) && self.bytes >= LARGE_SIZE
    }

    /// What is left without the first `bytes`.
    fn after(self, bytes: u64) -> Self {
        Self { at: self.at + bytes, phys: self.phys + bytes, bytes: self.bytes - bytes }
    }
}

enum MemoryError {
    Overlap,
    NoMemory,
}

/// The guest's memory and the nested page tables that map it. They never change.
pub(super) struct Memory {
    regions: Vec<Region>,
    tables: Vec<frame::PhysicalBlock>,
    /// The creator's account, and what this VM has put on it.
    charge: Arc<AtomicU64>,
    charged: u64,
}

impl Memory {
    fn new(regions: Vec<Region>, format: X86NestedPagingFormat, charge: &Arc<AtomicU64>, used: u64, limit: u64) -> Result<Self, MemoryError> {
        // The two top tables, one for each GiB, and those with the pages: one more if it is not aligned.
        let most = regions.iter().map(|region| region.object.pages() / ENTRIES + 2).sum::<u64>() + 2 + ADDRESS_END / (1 << 30);
        let charged = most + CONTROL_PAGES;
        charge.try_update(Ordering::AcqRel, Ordering::Acquire, |before| {
            let after = before.checked_add(charged)?;
            (used.checked_add(after)? <= limit).then_some(after)
        }).map_err(|_| MemoryError::NoMemory)?;
        // From here on `Drop` gives everything back.
        let mut memory = Self { regions, tables: Vec::new(), charge: charge.clone(), charged };
        memory.tables.try_reserve_exact(most as usize).map_err(|_| MemoryError::NoMemory)?;
        let root = Self::table(&mut memory.tables)?;
        let large = large_pages(format, true);
        for region in &memory.regions {
            let mut page = 0;
            while page < region.object.pages() {
                let row = region.object.row(page);
                let piece = Piece { at: region.start + page * PAGE_SIZE, phys: region.object.frame(page), bytes: row * PAGE_SIZE };
                // SAFETY: only this function has the tables.
                unsafe { Self::map(root, &mut memory.tables, piece, ram_flags(format), large, format)? };
                page += row;
            }
        }
        Ok(memory)
    }

    /// Let the guest reach `piece`, in pages of 2 MiB where it can be and `large` allows it.
    ///
    /// # Safety
    /// `root` is a guest's top table, and neither a CPU nor another thread uses it.
    unsafe fn map(
        root: u64, tables: &mut Vec<frame::PhysicalBlock>, mut piece: Piece, flags: u64, large: bool, format: X86NestedPagingFormat,
    ) -> Result<(), MemoryError> {
        while piece.bytes > 0 {
            let (shift, flags) = if large && piece.has_large() { (21, flags | super::LARGE) } else { (12, flags) };
            let mut table = root;
            for above in [39, 30, 21].into_iter().filter(|&above| above > shift) {
                let slot = Self::slot(table, piece.at, above);
                // SAFETY: an entry of a table that only the caller has.
                let entry = unsafe { slot.read() };
                table = if entry == 0 {
                    let next = Self::table(tables)?;
                    // SAFETY: as above.
                    unsafe { slot.write(next | table_flags(format, false)) };
                    next
                } else if entry & super::LARGE != 0 {
                    return Err(MemoryError::Overlap);
                } else {
                    entry & super::ADDRESS_MASK
                };
            }
            let slot = Self::slot(table, piece.at, shift);
            // SAFETY: as above.
            unsafe {
                if slot.read() != 0 {
                    return Err(MemoryError::Overlap);
                }
                slot.write(piece.phys | flags);
            }
            piece = piece.after(1 << shift);
        }
        Ok(())
    }

    /// A new empty table.
    fn table(tables: &mut Vec<frame::PhysicalBlock>) -> Result<u64, MemoryError> {
        tables.try_reserve(1).map_err(|_| MemoryError::NoMemory)?;
        let page = frame::alloc_for(frame::Account::Apps).ok_or(MemoryError::NoMemory)?;
        let phys = page.phys();
        tables.push(page);
        Ok(phys)
    }

    /// The entry for `address` in `table`, whose entries are `1 << shift` bytes apart.
    fn slot(table: u64, address: u64, shift: u32) -> *mut u64 {
        phys_to_virt(table).cast::<u64>().wrapping_add((address >> shift & (ENTRIES - 1)) as usize)
    }

    fn root(&self) -> usize {
        self.tables.first().map_or(0, |table| table.phys() as usize)
    }

    /// One byte, for decoding the guest's instructions.
    pub(super) fn read(&self, address: u64) -> Option<u8> {
        self.regions.iter().find_map(|region| {
            let offset = address.checked_sub(region.start)?;
            let page = offset / PAGE_SIZE;
            // SAFETY: the region holds the object, which owns the page. Others may write there: volatile.
            (page < region.object.pages()).then(|| unsafe {
                phys_to_virt(region.object.frame(page)).add((offset % PAGE_SIZE) as usize).read_volatile()
            })
        })
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        for table in self.tables.drain(..) {
            frame::free_block(table);
        }
        self.charge.fetch_sub(self.charged, Ordering::AcqRel);
    }
}

fn ram_flags(format: X86NestedPagingFormat) -> u64 {
    match format {
        X86NestedPagingFormat::Ept => super::READ | super::WRITE | super::EXECUTE | super::WRITE_BACK,
        X86NestedPagingFormat::Npt => super::NPT_PRESENT | super::NPT_WRITE | super::NPT_USER,
    }
}

/// A card's registers: never cached, and no code.
fn register_flags(format: X86NestedPagingFormat) -> u64 {
    match format {
        X86NestedPagingFormat::Ept => super::READ | super::WRITE,
        X86NestedPagingFormat::Npt => super::NPT_PRESENT | super::NPT_WRITE | super::NPT_USER | super::NPT_UNCACHED,
    }
}

/// Can the guest's memory, or without `code` a card's registers, be in pages of 2 MiB?
fn large_pages(format: X86NestedPagingFormat, code: bool) -> bool {
    match format {
        X86NestedPagingFormat::Ept => cpu::ept_large_pages(code),
        X86NestedPagingFormat::Npt => true,
    }
}

/// How many cards a guest can have.
const MAX_LOANS: usize = 4;

/// A card that the guest has, for as long as the VM lives (ADR-0067).
struct Loan {
    /// Where the guest sees its registers.
    window: core::ops::Range<u64>,
    /// Tables that its registers needed. Freed with the VM.
    tables: Vec<frame::PhysicalBlock>,
    /// Hangs on the capability to the card. When that is revoked the guest stops for good, before the registers can
    /// be anybody else's.
    node: MappingNode,
}

impl Drop for Loan {
    fn drop(&mut self) {
        cap::close_mapping_node(self.node);
        for table in self.tables.drain(..) {
            frame::free_block(table);
        }
    }
}

/// Where the program's answer to a read goes.
enum Target {
    Port(X86AccessWidth),
    Memory { width: X86AccessWidth, register: usize, register_width: X86AccessWidth, signed: bool, byte: Option<X86ByteRegister> },
}

/// Why `vm_run` returned: `kind` and its three values, as in docs/ABI.md.
#[derive(Clone, Copy)]
struct Exit {
    kind: u32,
    width: u32,
    address: u64,
    value: u64,
}

impl Exit {
    const PORT_READ: u32 = 1;
    const PORT_WRITE: u32 = 2;
    const MEMORY_READ: u32 = 3;
    const MEMORY_WRITE: u32 = 4;
    /// `vm_interrupt` with vector 0.
    const CALLED: Self = Self { kind: 5, width: 0, address: 0, value: 0 };
    /// The guest shut down (a triple fault).
    const SHUTDOWN: Self = Self { kind: 6, width: 0, address: 0, value: 0 };
    /// The guest did something that cannot be carried on from.
    const FAILED: Self = Self { kind: 7, width: 0, address: 0, value: 0 };
    const BYTES: usize = 24;

    fn access(kind: u32, width: X86AccessWidth, address: u64, value: u64) -> Self {
        Self { kind, width: width.size() as u32, address, value }
    }

    fn bytes(self) -> [u8; Self::BYTES] {
        let mut bytes = [0; Self::BYTES];
        bytes[..4].copy_from_slice(&self.kind.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.width.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.address.to_le_bytes());
        bytes[16..].copy_from_slice(&self.value.to_le_bytes());
        bytes
    }
}

struct Cpu {
    vcpu: X86Vcpu<Host>,
    apic: LocalApic,
    fpu: fpu::State,
    host_fpu: fpu::State,
    halted: bool,
    read: Option<Target>,
    /// The guest cannot run again: what every later `vm_run` answers.
    ended: Option<Exit>,
    /// Its RIP and CR3, and the access in the CPU's words, if it ended by reaching outside its memory.
    fault: Option<[u64; 3]>,
}

pub struct Vm {
    // Dropped in this order: the CPU before the memory it refers to.
    cpu: UnsafeCell<Box<Cpu>>,
    loans: crate::sync::Mutex<Vec<Loan>>,
    memory: Memory,
    /// The guest has been in the CPU, which may remember its page tables: they do not change any more.
    has_run: AtomicBool,
    /// The CPU is Intel's, and the guest knows.
    intel: bool,
    /// See [`emulated_flags_race`].
    not_on_first: bool,
    stop: TryArc<Stop>,
    /// A thread is in `vm_run`, and `cpu` is its.
    busy: AtomicBool,
    /// Interrupts from `vm_interrupt`, one bit for each vector.
    requested: [AtomicU32; 8],
    /// `vm_interrupt` with vector 0.
    called: AtomicBool,
}

// SAFETY: `cpu` is reached only by the thread that has set `busy`, or by `drop`. The rest is atomic or never
// changes.
unsafe impl Send for Vm {}
// SAFETY: as above.
unsafe impl Sync for Vm {}

enum Burst {
    /// A host interrupt ended it.
    Interrupted,
    Idle,
    Exit(Exit),
    Revoked,
}

impl Vm {
    pub fn id(&self) -> u64 {
        self.stop.id
    }

    /// Ask for an interrupt, or with vector 0 for `vm_run` to return.
    fn interrupt(&self, vector: u8) {
        match vector {
            0 => self.called.store(true, Ordering::SeqCst),
            _ => {
                self.requested[usize::from(vector >> 5)].fetch_or(1 << (vector & 31), Ordering::SeqCst);
            }
        }
        // `run` says where it runs, or that it will sleep, before it looks at the requests.
        let cpu = self.stop.running_on.load(Ordering::SeqCst);
        if cpu != NO_CPU {
            smp::kick(cpu);
        }
        self.stop.wake_sleeper();
    }

    /// Give the guest the card behind `handle`. Its BARs in memory come one after another from `base` on, each aligned to
    /// its size. Answers the guest address and the size of each.
    fn lend(&self, process: &crate::process::Process, handle: u32, base: u64) -> Result<[[u64; 2]; BARS], u64> {
        if self.busy.swap(true, Ordering::Acquire) {
            return Err(WOULD_BLOCK);
        }
        // `busy` keeps the guest out of the CPU meanwhile.
        let result = if self.has_run.load(Ordering::Relaxed) { Err(CAP_DENIED) } else { self.lend_first(process, handle, base) };
        self.busy.store(false, Ordering::Release);
        result
    }

    fn lend_first(&self, process: &crate::process::Process, handle: u32, base: u64) -> Result<[[u64; 2]; BARS], u64> {
        let mut loans = self.loans.lock();
        if loans.len() >= MAX_LOANS {
            return Err(CAP_DENIED);
        }
        loans.try_reserve_exact(1).map_err(|_| NO_MEMORY)?;
        let mut device = None;
        let (node, _) = process.caps().derive_mapping_with(handle, rights::READ | rights::WRITE | rights::MAP, |object| {
            let Object::PciDevice(object) = object else { return Err(CapError::Denied) };
            if !object.only_for_guests() {
                return Err(CapError::Denied);
            }
            device = Some(object);
            Ok(Object::GuestMemory(self.stop.clone()))
        }).map_err(crate::ipc::cap_code)?;
        // From here on `Drop` gives everything back.
        let mut new = Loan { window: base..base, tables: Vec::new(), node };
        let device = device.ok_or(CAP_DENIED)?;
        let format = if self.intel { X86NestedPagingFormat::Ept } else { X86NestedPagingFormat::Npt };
        let mut bars = [[0; 2]; BARS];
        let mut next = base;
        let mut pieces: Vec<Piece> = Vec::new();
        for (slot, bar) in bars.iter_mut().enumerate() {
            let size = device.bar_size(slot);
            if size == 0 {
                continue;
            }
            let start = next.checked_next_multiple_of(size.max(PAGE_SIZE)).ok_or(INVALID_ARGUMENT)?;
            next = start.checked_add(size.max(PAGE_SIZE)).filter(|&end| end <= ADDRESS_END).ok_or(INVALID_ARGUMENT)?;
            *bar = [start, size];
            let mut offset = 0;
            while offset < size {
                // Two MiB at a time where the card has them. If the guest cannot have all of them, page by page.
                let whole = offset.is_multiple_of(LARGE_SIZE) && size - offset >= LARGE_SIZE;
                let bytes = if whole && device.mmio_range_checked(slot as u64, offset, LARGE_SIZE).is_ok() { LARGE_SIZE } else { PAGE_SIZE };
                match device.mmio_range_checked(slot as u64, offset, bytes) {
                    Ok((range, _)) => match pieces.last_mut() {
                        Some(last) if (last.at + last.bytes, last.phys + last.bytes) == (start + offset, range.start) => last.bytes += bytes,
                        _ => {
                            pieces.try_reserve(1).map_err(|_| NO_MEMORY)?;
                            pieces.push(Piece { at: start + offset, phys: range.start, bytes });
                        }
                    },
                    // The page of the MSI-X table, or one that is not only the card's: the program answers there.
                    Err((CapError::Denied, _)) => {}
                    Err((error, _)) => return Err(crate::ipc::cap_code(error)),
                }
                offset += bytes;
            }
        }
        // An overlap with memory or another card is found before anything is written.
        new.window.end = next;
        let taken = loans.iter().any(|loan| loan.window.start < next && base < loan.window.end);
        if taken || self.memory.regions.iter().any(|region| region.start < next && base < region.start + region.object.pages() * PAGE_SIZE) {
            return Err(INVALID_ARGUMENT);
        }
        let mut memory = Vec::new();
        memory.try_reserve_exact(self.memory.regions.len()).map_err(|_| NO_MEMORY)?;
        memory.extend(self.memory.regions.iter().map(|region| (region.start, region.object.clone())));
        device.lend(process.id, &memory).map_err(crate::ipc::cap_code)?;
        let large = large_pages(format, false);
        for piece in pieces {
            // SAFETY: the guest has never run and does not now (`busy`), and `loans` is locked.
            let mapped = unsafe { Memory::map(self.memory.root() as u64, &mut new.tables, piece, register_flags(format), large, format) };
            if mapped.is_err() {
                // The tables may be half made: this guest does not start.
                self.stop.now();
                loans.push(new);
                return Err(NO_MEMORY);
            }
        }
        loans.push(new);
        Ok(bars)
    }

    fn has_requests(&self) -> bool {
        self.called.load(Ordering::SeqCst) || self.requested.iter().any(|word| word.load(Ordering::SeqCst) != 0)
    }

    fn run(&self, process: &crate::process::Process, answer: u64) -> Result<Exit, u64> {
        if self.busy.swap(true, Ordering::Acquire) {
            return Err(WOULD_BLOCK);
        }
        self.has_run.store(true, Ordering::Relaxed);
        // SAFETY: `busy` was clear, so no other thread has it, until it is cleared below.
        let cpu = unsafe { &mut *self.cpu.get() };
        let result = self.run_cpu(cpu, process, answer);
        self.busy.store(false, Ordering::Release);
        result
    }

    fn run_cpu(&self, cpu: &mut Cpu, process: &crate::process::Process, answer: u64) -> Result<Exit, u64> {
        if self.not_on_first {
            // Also when it is elsewhere now: it could be moved between two turns.
            crate::sched::stay_on(1);
        }
        // What a guest does is no more to be trusted on the other thread of a core than on this one.
        crate::sched::stay_alone();
        let mut answer = Some(answer);
        loop {
            if self.stop.stopped.load(Ordering::SeqCst) {
                return Err(CAP_REVOKED);
            }
            // The process is ending: it never sees the answer.
            if process.status().is_some() {
                return Err(WOULD_BLOCK);
            }
            if let Some(exit) = cpu.ended {
                return Ok(exit);
            }
            // An answer to a read goes to the guest first.
            if cpu.read.is_none() && self.called.swap(false, Ordering::SeqCst) {
                return Ok(Exit::CALLED);
            }
            if cpu.halted {
                self.sleep(cpu);
            }
            match self.burst(cpu, process.id, &mut answer) {
                Ok(Burst::Interrupted) => {}
                Ok(Burst::Idle) => cpu.halted = true,
                Ok(Burst::Exit(exit)) => {
                    if exit.kind >= Exit::SHUTDOWN.kind {
                        cpu.ended = Some(exit);
                        if let Some([rip, cr3, access]) = cpu.fault {
                            // Without this nobody can tell a broken guest from a mistake of ours (DOS-259).
                            crate::println!(
                                "virtual machine: ended by an access to {:#x}, outside its memory (rip {rip:#x}, cr3 {cr3:#x}, access {access:#x})",
                                exit.address,
                            );
                        }
                    }
                    return Ok(exit);
                }
                Ok(Burst::Revoked) => return Err(CAP_REVOKED),
                // Before the guest was entered: it can be tried again.
                Err(X86VcpuError::NoMemory) => return Err(NO_MEMORY),
                Err(_) => cpu.ended = Some(Exit::FAILED),
            }
        }
    }

    /// Waits until the idle guest may have something to do. The timer is as exact as the host's tick.
    fn sleep(&self, cpu: &Cpu) {
        self.stop.sleeper.store(crate::sched::current_id(), Ordering::SeqCst);
        // The APIC has already let go of an interrupt that the CPU is to take. A guest that slept with one, because
        // it came between a look at its work and `sti; hlt`, would never wake (DOS-252).
        let idle = cpu.apic.pending().is_none() && !cpu.vcpu.has_pending_event();
        if idle && !self.has_requests() && !self.stop.stopped.load(Ordering::SeqCst) {
            let until = cpu.apic.deadline().map_or(u64::MAX, |deadline| {
                let left = deadline.saturating_sub(cpu::rdtsc()) / arch::virtual_guest_tsc_per_ms().max(1);
                if left == 0 { 0 } else { crate::sched::deadline_after_ms(left) }
            });
            crate::sched::block(until);
        }
        self.stop.sleeper.store(0, Ordering::SeqCst);
    }

    fn burst(&self, cpu: &mut Cpu, pid: u64, answer: &mut Option<u64>) -> Result<Burst, X86VcpuError> {
        crate::sync::without_interrupts(|| {
            self.stop.running_on.store(arch::cpu_index(), Ordering::SeqCst);
            #[cfg(feature = "selftest")]
            if self.not_on_first && arch::cpu_index() == 0 {
                ON_FIRST.store(true, Ordering::Relaxed);
            }
            let result = if self.stop.stopped.load(Ordering::SeqCst) { Ok(Burst::Revoked) } else { self.enter(cpu, pid, answer) };
            self.stop.running_on.store(NO_CPU, Ordering::SeqCst);
            // An interrupt that the CPU has already taken. Any other waits until they are enabled.
            super::runner::finish_burst_irq();
            result
        })
    }

    fn enter(&self, cpu: &mut Cpu, pid: u64, answer: &mut Option<u64>) -> Result<Burst, X86VcpuError> {
        session(|| {
            cpu.vcpu.bind()?;
            set_guest_memory(&self.memory);
            // The guest is another process, and one that nobody trusts.
            smp::switch_user_domain(1 << 63 | self.id());
            cpu::flush_before_guest();
            cpu.host_fpu.save();
            cpu.fpu.load();
            let result = self.turns(cpu, answer);
            cpu.fpu.save();
            cpu.host_fpu.load();
            smp::switch_user_domain(pid);
            set_guest_memory(core::ptr::null());
            cpu.vcpu.unbind()?;
            result
        })
    }

    /// Registers that every Intel CPU has. Linux reads the first before it can handle an exception, so
    /// refusing it ends the guest. The answers never change, and a write must agree with them.
    fn intel_register(&self, msr: u32) -> Option<u64> {
        const MISC_ENABLE: u32 = 0x1a0;
        const MICROCODE_REVISION: u32 = 0x8b;
        if !self.intel {
            return None;
        }
        match msr {
            // Fast strings are on. Branch trace and event sampling do not exist.
            MISC_ENABLE => Some(1 | 1 << 11 | 1 << 12),
            MICROCODE_REVISION => Some(0),
            _ => None,
        }
    }

    /// Enters the guest until something needs more than the kernel can do with interrupts disabled. It
    /// ends: a host interrupt that waits leaves the guest at once.
    fn turns(&self, cpu: &mut Cpu, answer: &mut Option<u64>) -> Result<Burst, X86VcpuError> {
        if let (Some(target), Some(value)) = (&cpu.read, *answer) {
            finish_read(&mut cpu.vcpu, target, value);
            cpu.read = None;
        }
        *answer = None;
        loop {
            if self.called.load(Ordering::SeqCst) {
                return Ok(Burst::Interrupted);
            }
            for (word, base) in self.requested.iter().zip((0u8..).step_by(32)) {
                let mut bits = word.swap(0, Ordering::SeqCst);
                while bits != 0 {
                    cpu.apic.request(base + bits.trailing_zeros() as u8);
                    bits &= bits - 1;
                }
            }
            cpu.apic.tick(cpu::rdtsc());
            if !cpu.vcpu.has_pending_event() {
                if let Some(vector) = cpu.apic.pending() {
                    cpu.apic.accept(vector);
                    cpu.vcpu.inject_interrupt(vector.into())?;
                } else if cpu.halted {
                    return Ok(Burst::Idle);
                }
            }
            cpu.halted = false;
            let exit = match cpu.vcpu.run()? {
                X86VmExit::MsrRead { addr } => {
                    let msr = addr.addr() as u32;
                    let value = if LocalApic::owns(msr) { cpu.apic.read(msr).ok() } else { self.intel_register(msr) };
                    match value {
                        Some(value) => cpu.vcpu.finish_msr_access(Some(value))?,
                        _ => cpu.vcpu.refuse_msr_access(),
                    }
                    continue;
                }
                X86VmExit::MsrWrite { addr, value } => {
                    let msr = addr.addr() as u32;
                    let done = if LocalApic::owns(msr) { cpu.apic.write(msr, value).is_ok() } else { self.intel_register(msr) == Some(value) };
                    if done {
                        cpu.vcpu.finish_msr_access(None)?;
                    } else {
                        cpu.vcpu.refuse_msr_access();
                    }
                    continue;
                }
                X86VmExit::Hypercall { .. } => {
                    cpu.vcpu.set_return_value(NO_HYPERCALL);
                    continue;
                }
                X86VmExit::Nothing | X86VmExit::PreemptionTimer => {
                    if super::runner::host_irq_waits() {
                        return Ok(Burst::Interrupted);
                    }
                    continue;
                }
                X86VmExit::Halt => return Ok(Burst::Idle),
                X86VmExit::PortIoRead { port, width } => {
                    cpu.read = Some(Target::Port(width));
                    Exit::access(Exit::PORT_READ, width, port.number().into(), 0)
                }
                X86VmExit::PortIoWrite { port, width, data } => Exit::access(Exit::PORT_WRITE, width, port.number().into(), data),
                X86VmExit::MmioRead { addr, width, reg, reg_width, signed_ext, byte_reg } => {
                    cpu.read = Some(Target::Memory { width, register: reg, register_width: reg_width, signed: signed_ext, byte: byte_reg });
                    Exit::access(Exit::MEMORY_READ, width, addr.as_usize() as u64, 0)
                }
                X86VmExit::MmioWrite { addr, width, data } => Exit::access(Exit::MEMORY_WRITE, width, addr.as_usize() as u64, data),
                X86VmExit::SystemDown => Exit::SHUTDOWN,
                // An access that cannot be decoded, code outside memory: where it was helps whoever debugs it.
                X86VmExit::NestedPageFault { addr, .. } => {
                    cpu.fault = cpu.vcpu.fault_context().ok();
                    Exit { address: addr.as_usize() as u64, ..Exit::FAILED }
                }
                _ => Exit::FAILED,
            };
            return Ok(Burst::Exit(exit));
        }
    }
}

/// The low `width` bytes of `value`, with the rest of the 64 bits zero or copies of the sign.
fn extend(value: u64, width: X86AccessWidth, signed: bool) -> u64 {
    let unused = 64 - 8 * width.size() as u32;
    if signed { ((value << unused) as i64 >> unused) as u64 } else { value << unused >> unused }
}

/// Puts the answer to a read in the guest's register, with the CPU's rules for the bits above it.
fn finish_read(vcpu: &mut X86Vcpu<Host>, target: &Target, value: u64) {
    const RAX: usize = 0;
    const RSP: usize = 4;
    let (width, register, register_width, signed, byte) = match *target {
        Target::Port(width) => (width, RAX, width, false, Some(X86ByteRegister::AL)),
        Target::Memory { width, register, register_width, signed, byte } => (width, register, register_width, signed, byte),
    };
    let value = extend(extend(value, width, signed), register_width, false);
    match (register_width, byte) {
        (X86AccessWidth::Byte, Some(byte)) => vcpu.set_gpr_byte(byte, value as u8),
        // No register: nothing to put it in.
        (X86AccessWidth::Byte, None) => {}
        _ if register == RSP => vcpu.set_gpr_rsp(register_width, value),
        (X86AccessWidth::Word, _) => vcpu.set_gpr_word(register, value as u16),
        (X86AccessWidth::Dword | X86AccessWidth::Qword, _) => vcpu.set_gpr(register, value as usize),
    }
}

/// `vm_create`'s description of the guest, as in docs/ABI.md.
struct Description {
    count: usize,
    entry: u64,
    page_tables: u64,
    argument: u64,
    regions: [(u32, u64); MAX_REGIONS],
}

const DESCRIPTION_WORDS: usize = 4 + 2 * MAX_REGIONS;
const DESCRIPTION_BYTES: usize = DESCRIPTION_WORDS * 8;

fn parse(bytes: &[u8; DESCRIPTION_BYTES]) -> Option<Description> {
    let mut words = [0u64; DESCRIPTION_WORDS];
    for (word, bytes) in words.iter_mut().zip(bytes.as_chunks::<8>().0) {
        *word = u64::from_le_bytes(*bytes);
    }
    let [count, entry, page_tables, argument, pairs @ ..] = words;
    let count = usize::try_from(count).ok().filter(|count| (1..=MAX_REGIONS).contains(count))?;
    if entry >= ADDRESS_END || page_tables >= ADDRESS_END || page_tables % PAGE_SIZE != 0 {
        return None;
    }
    let mut regions = [(0, 0); MAX_REGIONS];
    for (at, (region, pair)) in regions.iter_mut().zip(pairs.as_chunks::<2>().0).enumerate() {
        if at >= count {
            if *pair != [0, 0] {
                return None;
            }
        } else if pair[1] % PAGE_SIZE != 0 {
            return None;
        } else {
            *region = (u32::try_from(pair[0]).ok()?, pair[1]);
        }
    }
    Some(Description { count, entry, page_tables, argument, regions })
}

/// Virtualization that this CPU has and the firmware lets us use.
pub(super) fn supported() -> Option<X86NestedPagingFormat> {
    x86_vcpu::initialize_hardware_support().ok()?;
    let format = x86_vcpu::selected_nested_paging_format().ok()?;
    match format {
        X86NestedPagingFormat::Ept => arch::virtual_guest_firmware_enabled() && cpu::vmx_preserves_pins(),
        X86NestedPagingFormat::Npt => arch::virtual_guest_npt_supported(),
    }.then_some(format)
}

/// QEMU without KVM (8.2 to 10.2 at least) keeps flags of its first CPU that every CPU writes to when it loads
/// floating point registers (`cpu_clear_ignne`), without a lock. One of them says that a guest's addresses go through
/// the nested page tables. If it changes in the same moment, the guest runs without them, or the host with them, and
/// the guest ends (DOS-259, DOS-288). On another CPU nothing happens to it. No real CPU is like this.
fn emulated_flags_race() -> bool {
    core::arch::x86_64::__cpuid(0x4000_0000).ebx.to_le_bytes() == *b"TCGT" && smp::online_count() > 1
}

fn create(process: &crate::process::Process, description: &Description) -> Result<TryArc<Vm>, u64> {
    let format = supported().ok_or(NOT_SUPPORTED)?;
    let stop = TryArc::new(Stop {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        stopped: AtomicBool::new(false),
        running_on: AtomicUsize::new(NO_CPU),
        sleeper: AtomicU64::new(0),
    }).map_err(|_| NO_MEMORY)?;
    let mut regions = Vec::new();
    regions.try_reserve_exact(description.count).map_err(|_| NO_MEMORY)?;
    for &(handle, start) in &description.regions[..description.count] {
        let mut memory = None;
        let (node, _) = process.caps().derive_mapping_with(handle, rights::READ | rights::WRITE | rights::MAP, |object| {
            match object {
                // Never device memory: the guest's pages are ordinary, cached RAM.
                Object::Memory(object) if !object.is_device() => memory = Some(object),
                _ => return Err(CapError::Denied),
            }
            Ok(Object::GuestMemory(stop.clone()))
        }).map_err(crate::ipc::cap_code)?;
        let Some(object) = memory else {
            cap::close_mapping_node(node);
            return Err(CAP_DENIED);
        };
        let end = start.checked_add(object.pages() * PAGE_SIZE);
        regions.push(Region { start, object, node });
        if end.is_none_or(|end| end > ADDRESS_END) {
            return Err(INVALID_ARGUMENT);
        }
    }
    let (used, charge) = process.space().object_charge();
    let memory = Memory::new(regions, format, charge, used, process.page_limit()).map_err(|error| match error {
        MemoryError::Overlap => INVALID_ARGUMENT,
        MemoryError::NoMemory => NO_MEMORY,
    })?;
    let mut config = X86VcpuSetupConfig {
        long_mode_cr3: Some(X86GuestPhysAddr::from_usize(description.page_tables as usize)),
        ..Default::default()
    };
    // Whatever is not memory may be a device: decode the access for the program.
    config.add_intercepted_mmio_range(X86GuestPhysAddr::from_usize(0), ADDRESS_END as usize).map_err(|_| NO_MEMORY)?;
    let vcpu = crate::sync::without_interrupts(|| {
        let vcpu = session(|| {
            let mut vcpu = X86Vcpu::<Host>::new_with_config(0, 0, Default::default())?;
            vcpu.set_entry(X86GuestPhysAddr::from_usize(description.entry as usize))?;
            vcpu.set_nested_page_table(X86NestedPagingConfig::new(X86HostPhysAddr::from_usize(memory.root()), 4, 48, 0))?;
            vcpu.setup(config)?;
            vcpu.unbind()?;
            // RSI, where Linux expects its parameters.
            vcpu.set_gpr(6, description.argument as usize);
            Ok(vcpu)
        });
        super::runner::finish_burst_irq();
        vcpu
    }).map_err(|error| if error == X86VcpuError::NoMemory { NO_MEMORY } else { NOT_SUPPORTED })?;
    let cpu = crate::mm::try_box(Cpu {
        vcpu,
        apic: LocalApic::new(),
        fpu: fpu::State::initial(),
        host_fpu: fpu::State::initial(),
        halted: false,
        read: None,
        ended: None,
        fault: None,
    }).map_err(|_| NO_MEMORY)?;
    TryArc::new(Vm {
        cpu: UnsafeCell::new(cpu),
        loans: crate::sync::Mutex::new(Vec::new()),
        memory,
        has_run: AtomicBool::new(false),
        intel: matches!(format, X86NestedPagingFormat::Ept),
        stop,
        not_on_first: emulated_flags_race(),
        busy: AtomicBool::new(false),
        requested: [const { AtomicU32::new(0) }; 8],
        called: AtomicBool::new(false),
    }).map_err(|_| NO_MEMORY)
}

fn answer(result: Result<u64, u64>) -> (u64, u64) {
    match result {
        Ok(value) => (OK, value),
        Err(code) => (code, 0),
    }
}

fn handle(value: u64) -> Result<u32, u64> {
    u32::try_from(value).map_err(|_| crate::syscall::INVALID_HANDLE)
}

fn vm(process: &crate::process::Process, value: u64, right: u32) -> Result<TryArc<Vm>, u64> {
    match process.caps().object(handle(value)?, right) {
        Ok(Object::Vm(vm)) => Ok(vm),
        Ok(_) => Err(CAP_DENIED),
        Err(error) => Err(crate::ipc::cap_code(error)),
    }
}

/// `vm_create(creator, description)`: a handle to a new VM. The clock's speed goes into the description.
#[inline(never)] // its own stack frame: see `syscall::dispatch`
pub fn sys_create([creator, at, rest @ ..]: [u64; 6]) -> (u64, u64) {
    answer((|| {
        let process = crate::sched::current_process().ok_or(NOT_SUPPORTED)?;
        if rest != [0; 4] {
            return Err(INVALID_ARGUMENT);
        }
        match process.caps().object(handle(creator)?, rights::SEND) {
            Ok(Object::VmCreator) => {}
            Ok(_) => return Err(CAP_DENIED),
            Err(error) => return Err(crate::ipc::cap_code(error)),
        }
        let mut bytes = [0; DESCRIPTION_BYTES];
        process.space().copy_from_user(at, &mut bytes).map_err(|_| INVALID_ARGUMENT)?;
        let description = parse(&bytes).ok_or(INVALID_ARGUMENT)?;
        let vm = create(&process, &description)?;
        process.space().copy_to_user(at, &arch::virtual_guest_tsc_per_ms().to_le_bytes()).map_err(|_| INVALID_ARGUMENT)?;
        process.caps().insert_root(Object::Vm(vm), rights::EXECUTE | rights::SEND, 0).map(u64::from).map_err(crate::ipc::cap_code)
    })())
}

/// `vm_run(vm, exit)`: the calling thread is the guest's CPU until something needs the program.
#[inline(never)] // its own stack frame: see `syscall::dispatch`
pub fn sys_run([value, at, rest @ ..]: [u64; 6]) -> (u64, u64) {
    answer((|| {
        let process = crate::sched::current_process().ok_or(NOT_SUPPORTED)?;
        if rest != [0; 4] {
            return Err(INVALID_ARGUMENT);
        }
        let vm = vm(&process, value, rights::EXECUTE)?;
        let mut bytes = [0; Exit::BYTES];
        process.space().copy_from_user(at, &mut bytes).map_err(|_| INVALID_ARGUMENT)?;
        let [.., v0, v1, v2, v3, v4, v5, v6, v7] = bytes;
        let exit = vm.run(&process, u64::from_le_bytes([v0, v1, v2, v3, v4, v5, v6, v7]))?;
        process.space().copy_to_user(at, &exit.bytes()).map_err(|_| INVALID_ARGUMENT)?;
        Ok(0)
    })())
}

/// `vm_interrupt(vm, vector)`: an edge-triggered interrupt, or with vector 0: end `vm_run`.
pub fn sys_interrupt([value, vector, rest @ ..]: [u64; 6]) -> (u64, u64) {
    answer((|| {
        let process = crate::sched::current_process().ok_or(NOT_SUPPORTED)?;
        let vector = u8::try_from(vector).ok().filter(|vector| *vector == 0 || *vector >= 16).ok_or(INVALID_ARGUMENT)?;
        if rest != [0; 4] {
            return Err(INVALID_ARGUMENT);
        }
        vm(&process, value, rights::SEND)?.interrupt(vector);
        Ok(0)
    })())
}

/// `vm_lend(vm, device, base, bars)`: the guest gets a network card, before it runs. `bars` takes 6 pairs of u64.
#[inline(never)] // its own stack frame: see `syscall::dispatch`
pub fn sys_lend([value, device, base, at, rest @ ..]: [u64; 6]) -> (u64, u64) {
    answer((|| {
        let process = crate::sched::current_process().ok_or(NOT_SUPPORTED)?;
        if rest != [0; 2] || base % PAGE_SIZE != 0 {
            return Err(INVALID_ARGUMENT);
        }
        let vm = vm(&process, value, rights::EXECUTE)?;
        // Before anything is done that cannot be undone.
        process.space().copy_to_user(at, &[0; BARS * 16]).map_err(|_| INVALID_ARGUMENT)?;
        let bars = vm.lend(&process, handle(device)?, base)?;
        let mut bytes = [0; BARS * 16];
        for (to, word) in bytes.chunks_exact_mut(8).zip(bars.as_flattened()) {
            to.copy_from_slice(&word.to_le_bytes());
        }
        process.space().copy_to_user(at, &bytes).map_err(|_| INVALID_ARGUMENT)?;
        Ok(0)
    })())
}

/// A guest ran on the first CPU although [`emulated_flags_race`] forbids it.
#[cfg(feature = "selftest")]
static ON_FIRST: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "selftest")]
/// The case `virtual_machine`: the program `elftest` runs guests, and two are killed: one that never stops and
/// one that sleeps for good. All memory comes back, and no guest ran on a CPU where the emulator can break it.
pub(crate) fn test() -> bool {
    use crate::process::ExitStatus;
    let Some(crate::programs::Target::Module(module)) = crate::programs::find_any("elftest") else { return false };
    let start = |args| {
        let creator = crate::programs::Grant { name: "vm-creator", object: Object::VmCreator, rights: rights::SEND, under: None, flags: 0 };
        crate::programs::start_module(module, args, &[creator]).ok()
    };
    let threads = crate::sched::list().len();
    let mut free = None;
    for round in 0..3 {
        let status = start("vm").and_then(|process| process.wait(30_000));
        if status != Some(ExitStatus::Exited(0)) {
            crate::test::line(format_args!("virtual_machine round={round} status={status:?}"));
            return false;
        }
        for args in ["vm spin", "vm idle"] {
            let Some(process) = start(args) else { return false };
            crate::sched::sleep_ms(100);
            process.kill();
            let status = process.wait(5_000);
            drop(process);
            if status != Some(ExitStatus::Killed) || !crate::sched::wait_threads(threads, 3000) {
                crate::test::line(format_args!("virtual_machine round={round} args={args} killed={status:?}"));
                return false;
            }
        }
        // The first round warms up the heap and the page tables.
        let now = frame::stats().1;
        if round > 0 && free != Some(now) {
            crate::test::line(format_args!("virtual_machine round={round} free={now} before={free:?}"));
            return false;
        }
        free = Some(now);
    }
    if ON_FIRST.load(Ordering::Relaxed) {
        crate::test::line(format_args!("virtual_machine a guest ran on the first CPU"));
        return false;
    }
    true
}
