// SPDX-License-Identifier: MIT OR Apache-2.0
//! System information commands: `mem`, `cpu`, `irq`, `ps`, `cap list`,
//! `log`, `security`, `acpi`, `pools` and `hwinfo`, with `--json` (except
//! `hwinfo`).
//!
//! The kernel gives only binary records (`sys_info`, ABI 0.28, through the
//! `system-info` capability); every word and every JSON key is made here.
//! JSON keys and values are those the kernel shell used, so scripts keep
//! working when the shell moves.

use super::{BRIGHT, CYAN, DIM, GREEN, NORMAL, RED, Shell, YELLOW};
use crate::json::Json;
use crate::text::{Msg, Plain};
use core::fmt::Write;
use libtoren::Handle;
use libtoren::launch::SavedLog;
use libtoren::sysinfo::{MAX, NONE_U32, Record, Records, kind};

/// Room for all three logs as text: the kernel keeps at most 64, 128 and a few KiB.
const SAVE_BYTES: usize = 512 * 1024;
const SAVE_AT: u64 = 0x15_0000_0000;

/// The kernel's answer to `log save`: a file's name, or what went wrong.
pub(super) struct Name([u8; 160], usize);

/// Whether there is a file, or the number of the reason why not, with the kernel's text.
pub(super) type Written = (Result<(), u8>, Name);

impl Name {
    pub(super) fn bytes(&self) -> &[u8] {
        &self.0[..self.1]
    }
}

impl core::fmt::Display for Name {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(core::str::from_utf8(self.bytes()).unwrap_or("?"))
    }
}

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// The answer buffer: taken out of the shell during a query, so a query
/// can never run inside another one's answer.
pub type Buffer = &'static mut [u8; MAX];

/// The one buffer, handed to the shell once at start.
pub fn buffer() -> Option<Buffer> {
    static TAKEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    static mut BUF: [u8; MAX] = [0; MAX];
    if TAKEN.swap(true, core::sync::atomic::Ordering::AcqRel) {
        return None;
    }
    // SAFETY: `TAKEN` lets this run once, so this is the only reference to
    // `BUF` there ever is.
    unsafe { (&raw mut BUF).as_mut() }
}

/// Stable names of capability kinds (docs/ABI.md), by number.
const KINDS: [&str; 17] = [
    "-",
    "endpoint",
    "notification",
    "memory",
    "input",
    "pci-device",
    "input-source",
    "power",
    "spawner",
    "process",
    "console",
    "system-info",
    "launcher",
    "console-host",
    "vm-creator",
    "vm",
    "new-code",
];

const RIGHTS: [&str; 8] = [
    "read", "write", "execute", "map", "grant", "revoke", "send", "receive",
];
const CAP_FLAGS: [&str; 2] = ["transferable", "once"];
const POOL_FLAGS: [&str; 6] = [
    "cpu-visible",
    "device-local",
    "contiguous",
    "coherent",
    "cacheable",
    "write-combining",
];
const SEVERITIES: [&str; 5] = ["debug", "info", "warning", "error", "fatal"];
const EVENTS: [(&str, Msg); 13] = [
    ("BOOT_COMPLETE", Msg::EvBootComplete),
    ("CPU_EXCEPTION", Msg::EvCpuException),
    ("KERNEL_PANIC", Msg::EvKernelPanic),
    ("MEMORY_ALLOCATION_FAILED", Msg::EvMemoryAllocationFailed),
    ("SELFTEST_FINISHED", Msg::EvSelftestFinished),
    ("WX_AUDIT_FAILED", Msg::EvWxAuditFailed),
    ("SETTING_CHANGED", Msg::EvSettingChanged),
    ("MEMORY_RECLAIMED", Msg::EvMemoryReclaimed),
    ("SMP_STARTED", Msg::EvSmpStarted),
    ("USER_FAULT", Msg::EvUserFault),
    ("MEMORY_REVOKED", Msg::EvMemoryRevoked),
    ("WALLPAPER_UNAVAILABLE", Msg::EvWallpaperUnavailable),
    ("PROGRAM_PANICKED", Msg::EvProgramPanicked),
];
const EVENT_KEYS: [&str; 23] = [
    "version",
    "mem_free_kib",
    "boot_ms",
    "vector",
    "rip",
    "address",
    "reason",
    "requested",
    "available",
    "passed",
    "total",
    "violations",
    "setting",
    "value",
    "file",
    "line",
    "reclaimed_kib",
    "cpus",
    "expected",
    "pid",
    "object",
    "pages",
    "program",
];
/// Orphaned DMA reasons by number - 1: the stable JSON value, and the text.
const DMA_REASONS: [(&str, Msg); 3] = [
    ("PCIe transaction drain failed", Msg::DmaOrphanDrain),
    ("device quiescence not verified", Msg::DmaOrphanQuiescence),
    (
        "DMA reset and invalidation not verified",
        Msg::DmaOrphanReset,
    ),
];
const QUARANTINE: [&str; 5] = [
    "unusable (PCI BAR restore failed)",
    "unusable (xHCI retirement failed)",
    "unusable (MSI storm)",
    "unusable (PCIe transaction drain failed)",
    "unusable (DMA reset not verified)",
];
const CLAIM_ERRORS: [&str; 6] = [
    "NotFound",
    "Busy",
    "Unusable",
    "ProbeMapping",
    "Handoff",
    "NoMemory",
];

/// Why the driver VM cannot have a network card (state 14), from 1.
const NOT_LENT: [&str; 8] = [
    "no IOMMU is on",
    "it goes past the IOMMU",
    "the IOMMU does not check interrupts",
    "it can reach a device in use",
    "it has no MSI",
    "it is not a PCI Express card",
    "see the log",
    "there is no memory in one piece for it",
];

/// Why a network card that the driver VM has is less protected than it should be (state 3), from 1.
const EXPOSED: [&str; 4] = [
    "it reaches all memory: no IOMMU is on",
    "it reaches all memory: it goes past the IOMMU",
    "the IOMMU does not check its interrupts",
    "it can reach a device in use",
];

/// For the last of those: what failed, from 1. The same words as in the kernel's log.
const NOT_LENT_STEPS: [&str; 19] = [
    "it cannot be stopped",
    "it still waits for answers",
    "it does not answer",
    "its registers cannot be written",
    "nothing would show that it was reset",
    "its port is damaged",
    "the registers of its port cannot be written",
    "its link did not come back after the reset",
    "it did not come back after the reset",
    "it waits for answers after the reset",
    "it may still reach memory after the reset",
    "its command register was not cleared by the reset",
    "its addresses were not cleared by the reset",
    "it came back damaged from the reset",
    "it did not take its addresses back after the reset",
    "its MSI-X does not turn off",
    "No Snoop cannot be turned off",
    "its registers do not turn on",
    "neither its port nor its own command resets it",
];

fn name<'a>(names: &[&'a str], i: u64) -> &'a str {
    usize::try_from(i)
        .ok()
        .and_then(|i| names.get(i))
        .copied()
        .unwrap_or("?")
}

/// Names of the set bits, comma-separated, or "-".
struct Bits<'a>(u32, &'a [&'a str]);

impl core::fmt::Display for Bits<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut any = false;
        for (i, n) in self.1.iter().enumerate() {
            if self.0 & (1 << i) != 0 {
                if any {
                    f.write_str(",")?;
                }
                f.write_str(n)?;
                any = true;
            }
        }
        if !any {
            f.write_str("-")?;
        }
        Ok(())
    }
}

/// `-` for an unknown value, with the same width and alignment.
struct OrDash(u32);

impl core::fmt::Display for OrDash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.0 == NONE_U32 {
            f.pad("-")
        } else {
            core::fmt::Display::fmt(&self.0, f)
        }
    }
}

/// Text padded to `width` characters (not bytes, so å, ä and ö keep the
/// columns straight).
struct Pad<'a>(&'a str, usize);

impl core::fmt::Display for Pad<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)?;
        for _ in self.0.chars().count()..self.1 {
            f.write_str(" ")?;
        }
        Ok(())
    }
}

fn set_bits(bits: u32, names: &[&str], j: &mut Json) {
    j.begin_arr();
    for (i, n) in names.iter().enumerate() {
        if bits & (1 << i) != 0 {
            j.str(n);
        }
    }
    j.end_arr();
}

/// Split `--json` off the arguments.
pub(super) fn json_flag(args: &str) -> (bool, &str) {
    match args.trim().strip_suffix("--json") {
        Some(rest) => (true, rest.trim()),
        None => match args.trim().strip_prefix("--json") {
            Some(rest) => (true, rest.trim()),
            None => (false, args.trim()),
        },
    }
}

/// The security tier and its reason (ADR-0026). Full needs enforced IOMMU
/// isolation, TPM 2.0 and Secure Boot; Toren uses only the first of them yet, so
/// every machine is Basic for now and only the reason differs.
fn security_tier(iommus: Iommus) -> Msg {
    match iommus.memory {
        Iommu::Missing => Msg::SecTierNoIommu,
        Iommu::Off => Msg::SecTierIommuOff,
        Iommu::Partly => Msg::SecTierIommuPartly,
        Iommu::On if iommus.interrupts != Iommu::On => Msg::SecTierInterrupts,
        Iommu::On => Msg::SecTierNoTpm,
    }
}

#[derive(Clone, Copy)]
struct Iommus {
    /// Which memory devices reach.
    memory: Iommu,
    /// Which interrupts they send.
    interrupts: Iommu,
    /// How many accesses and interrupts were stopped.
    stopped: u64,
    /// A network card in the driver VM is less protected than it should be. `true`: it reaches all memory.
    card: Option<bool>,
}

impl Iommus {
    /// `bits` from the security record: there is a table, also if it could not be read.
    fn found(self, bits: u32) -> Iommus {
        Iommus {
            memory: self.memory.found(bits),
            interrupts: self.interrupts.found(bits),
            ..self
        }
    }
}

/// What the IOMMUs do, all of them together (ADR-0062).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Iommu {
    Missing,
    Off,
    Partly,
    On,
}

impl Iommu {
    fn found(self, bits: u32) -> Iommu {
        match self {
            Iommu::Missing if bits & (SEC_DMAR | SEC_IVRS) != 0 => Iommu::Off,
            state => state,
        }
    }

    /// The word in JSON.
    fn word(self) -> &'static str {
        match self {
            Iommu::Missing => "missing",
            Iommu::Off => "off",
            Iommu::Partly => "partly",
            Iommu::On => "on",
        }
    }
}

const SEC_KASLR_KNOWN: u32 = 1 << 6;
const SEC_KASLR: u32 = 1 << 7;
const SEC_DMAR: u32 = 1 << 8;
const SEC_IVRS: u32 = 1 << 9;
/// The processor is open to Meltdown, and programs run without the kernel mapped.
const SEC_MELTDOWN: u32 = 1 << 10;
const SEC_ISOLATION: u32 = 1 << 11;
/// Two threads of a core work; or one of each does, and the others rest.
const SEC_THREADS_SHARED: u32 = 1 << 12;
const SEC_THREADS_REST: u32 = 1 << 13;
/// The processor says which threads share a core, and lets them read each other's data.
const SEC_THREADS_KNOWN: u32 = 1 << 14;
const SEC_THREADS_LEAK: u32 = 1 << 15;
/// In the second word: too few cores to give a web page one of its own.
const SEC_FEW_CORES: u32 = 1;
/// Programs that do not belong together are kept off the same core.
const SEC_THREADS_APART: u32 = 1 << 16;
/// Only programs that have locked themselves in and virtual machines are.
const SEC_THREADS_GUARD: u32 = 1 << 20;
/// The processor has the barrier between programs (IBPB), and it is used.
const SEC_HAS_BARRIER: u32 = 1 << 17;
const SEC_BARRIER: u32 = 1 << 18;

/// Whether the processor's buffers are cleared before a program goes on.
fn buffers(bits: u32) -> Option<(&'static str, Msg)> {
    Some(match bits >> 25 & 3 {
        1 => ("unneeded", Msg::SecIsolationNotNeeded),
        2 => ("cleared", Msg::SecOn),
        3 => ("left", Msg::SecBuffersLeft),
        // A kernel from before it, or another processor.
        _ => return None,
    })
}

/// Whether the processor leaves nothing of a division for the next program.
fn divider(bits: u32) -> Option<(&'static str, Msg)> {
    Some(match bits >> 30 {
        1 => ("unneeded", Msg::SecIsolationNotNeeded),
        2 => ("prevented", Msg::SecOn),
        3 => ("left", Msg::SecDividerLeft),
        // A kernel from before it, or for ARM.
        _ => return None,
    })
}

/// How the kernel is kept from Spectre v2: two bits for what the processor has, and two for whom it is used, where that is a choice.
fn kernel_branches(bits: u32) -> (&'static str, Msg) {
    match (bits >> 21 & 3, bits >> 23 & 3) {
        (3, _) => ("always", Msg::SecBranchesAlways),
        (2, 1) => ("all", Msg::SecBranchesAll),
        // Without the barrier the kernel does it for all programs.
        (2, 2) if bits & SEC_BARRIER == 0 => ("all", Msg::SecBranchesAll),
        (2, 2) => ("guard", Msg::SecBranchesGuard),
        (2, _) => ("off", Msg::SecBranchesOff),
        (1, _) => ("unavailable", Msg::SecBranchesNone),
        _ => ("unknown", Msg::SecBranchesNone),
    }
}

/// How many lines `log system` shows when not told.
const LOG_LINES: u64 = 40;

impl Shell {
    /// Ask the kernel for `kind` and give the answer to `f`, with whether
    /// it was cut. Prints why when there is no answer.
    pub(super) fn info(
        &mut self,
        kind: u64,
        arg: u64,
        f: impl FnOnce(&mut Shell, Records<'_>, bool),
    ) {
        let Some(handle) = self.system_info else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoSystemInfo));
            return;
        };
        let Some(buf) = self.info_buf.take() else {
            return;
        };
        match libtoren::sys_info(handle, kind, &mut buf[..], arg) {
            Ok(needed) => {
                let len = needed.min(buf.len());
                f(self, Records::new(&buf[..len]), needed > buf.len());
            }
            Err(e) => out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::NoSystemInfo)),
        }
        self.info_buf = Some(buf);
    }

    /// What Linux programs are told about the memory: how much the machine has, and how much of it they can still get,
    /// in bytes. This is the one place that decides it. Many programs size their caches by the first number, so one
    /// that is too low makes them drop what they need (DOS-287).
    pub(super) fn memory_for_programs(&self) -> [u64; 2] {
        // Only the first record, which has the sums.
        let mut buf = [0; 256];
        let kind = libtoren::sysinfo::kind::MEMORY;
        let answer = self
            .system_info
            .and_then(|handle| libtoren::sys_info(handle, kind, &mut buf, 0).ok());
        let sums = answer.and_then(|needed| Records::new(&buf[..needed.min(buf.len())]).next());
        // The kernel and the system's programs keep the reserve.
        sums.map_or([0; 2], |r| [r.u64(0), r.u64(8).saturating_sub(r.u64(112))])
    }

    /// How many processors work, for Linux programs. 0: not known.
    pub(super) fn processors_for_programs(&self) -> u32 {
        // Only the first record, the summary.
        let mut buf = [0; 256];
        let answer = self
            .system_info
            .and_then(|handle| libtoren::sys_info(handle, kind::CPU, &mut buf, 0).ok());
        let summary = answer.and_then(|needed| Records::new(&buf[..needed.min(buf.len())]).next());
        summary.filter(|r| r.tag == 1).map_or(0, |r| r.u32(4))
    }

    fn truncated(&mut self, cut: bool) {
        if cut {
            out!(self, "{YELLOW}{}{NORMAL}\n", self.t(Msg::Truncated));
        }
    }

    /// Write a JSON value and a line break.
    pub(super) fn json(&mut self, f: impl FnOnce(&mut Json)) {
        f(&mut Json::new(&mut self.out));
        out!(self, "\n");
    }

    fn label(&mut self, msg: Msg, width: usize) {
        let text = self.t(msg);
        out!(self, "{}", Pad(text, width));
    }

    // ---- mem ----

    pub fn mem(&mut self, args: &str) {
        let (json, args) = json_flag(args);
        let verbose = args == "-v";
        self.info(kind::MEMORY, 0, |s, records, cut| {
            if json {
                s.mem_json(records);
            } else {
                s.mem_text(records, verbose);
            }
            s.truncated(cut);
        });
    }

    fn mem_text(&mut self, records: Records<'_>, verbose: bool) {
        let mib = |b: u64| b / (1024 * 1024);
        let kib = |b: u64| b / 1024;
        let summary = records.clone().find(|r| r.tag == 1);
        let sum = |at| summary.map_or(0, |r: Record<'_>| r.u64(at));
        let (total, free) = (sum(0), sum(8));
        let (slab_kib, slab_objects) = records
            .clone()
            .filter(|r| r.tag == 2)
            .fold((0, 0), |a, r| (a.0 + r.u64(8) * 4, a.1 + r.u64(16)));
        self.label(Msg::MemPhysTotal, 26);
        out!(self, "{:>7} MiB\n", mib(total));
        self.label(Msg::MemFree, 26);
        out!(self, "{:>7} MiB\n", mib(free));
        self.label(Msg::MemUsed, 26);
        let used = total.saturating_sub(free);
        out!(self, "{:>7} MiB", mib(used));
        // With a disk to swap to, what programs have asked for and not touched yet is theirs below, and still free here.
        let promised =
            mib((sum(80).saturating_add(sum(88)).saturating_add(sum(104))).saturating_sub(used));
        if promised > 0 {
            out!(self, "  ({promised} MiB {})", self.t(Msg::MemPromised));
        }
        out!(self, "\n");
        self.label(Msg::MemPrograms, 26);
        out!(self, "{:>7} MiB\n", mib(sum(104)));
        self.label(Msg::MemSystem, 26);
        out!(
            self,
            "{:>7} MiB  ({} MiB {})\n",
            mib(sum(80).saturating_add(sum(88))),
            mib(sum(112)),
            self.t(Msg::MemReserve)
        );
        self.label(Msg::MemOfWhichPrograms, 26);
        out!(self, "{:>7} MiB\n", mib(sum(88)));
        if let Some(swap) = records.clone().find(|r| r.tag == 5) {
            self.label(Msg::MemSwap, 26);
            out!(
                self,
                "{:>7} MiB  ({} MiB {})\n",
                mib(swap.u64(0)),
                mib(swap.u64(24)),
                self.t(Msg::MemSwapUsed)
            );
            self.label(Msg::MemStowed, 26);
            out!(
                self,
                "{:>7} MiB  ({})\n",
                mib(swap.u64(8)),
                self.t(Msg::MemStowedWhere)
            );
        }
        self.label(Msg::MemHeap, 26);
        out!(
            self,
            "{:>7} KiB  ({} KiB {})\n",
            kib(sum(24)),
            kib(sum(32)),
            self.t(Msg::MemOfWhichUsed)
        );
        self.label(Msg::MemPageTables, 26);
        out!(
            self,
            "{:>7}      ({} {})\n",
            sum(40),
            sum(48),
            self.t(Msg::MemHugePages)
        );
        self.label(Msg::MemSlab, 26);
        out!(
            self,
            "{slab_kib:>7} KiB  ({slab_objects} {})\n",
            self.t(Msg::MemSlabObjects)
        );
        if !verbose {
            out!(self, "{DIM}(mem -v){NORMAL}\n");
            return;
        }
        out!(self, "\n{}\n", self.t(Msg::MemBuddy));
        for r in records.clone().filter(|r| r.tag == 3) {
            let (order, n) = (r.u32(0), r.u64(8));
            let size = 4u64.checked_shl(order).unwrap_or(0);
            if size >= 1024 {
                out!(self, "  {:>3} MiB: {n:<5}", size / 1024);
            } else {
                out!(self, "  {size:>3} KiB: {n:<5}");
            }
            if order % 4 == 3 {
                out!(self, "\n");
            }
        }
        out!(self, "\n{}\n", self.t(Msg::MemSlabClasses));
        for r in records.clone().filter(|r| r.tag == 2) {
            out!(
                self,
                "  {:>5} B: {:>5} / {:<5} ({} slabs)\n",
                r.u64(0),
                r.u64(16),
                r.u64(24),
                r.u64(8)
            );
        }
        out!(self, "\n");
        let reclaimed = sum(64) != 0;
        let mut regions = 0;
        for r in records.filter(|r| r.tag == 4) {
            regions += 1;
            let (base, length) = (r.u64(0), r.u64(8));
            let kind = match r.u64(16) {
                0 => Msg::MemUsable,
                1 => Msg::MemReserved,
                2 => Msg::MemAcpiReclaim,
                3 => Msg::MemAcpiNvs,
                4 => Msg::MemBad,
                5 if reclaimed => Msg::MemBootloaderReclaimed,
                5 => Msg::MemBootloader,
                6 => Msg::MemKernelModules,
                7 => Msg::MemFramebuffer,
                _ => Msg::MemUnknown,
            };
            out!(
                self,
                "{base:#014x} - {:#014x}  {:>9} KiB  {}\n",
                base.saturating_add(length),
                length / 1024,
                self.t(kind)
            );
        }
        if regions == 0 {
            out!(self, "{}\n", self.t(Msg::NoMemmap));
            return;
        }
        out!(self, "{DIM}{regions} {}{NORMAL}\n", self.t(Msg::MemRegions));
    }

    fn mem_json(&mut self, records: Records<'_>) {
        const KINDS: [&str; 8] = [
            "usable",
            "reserved",
            "acpi_reclaimable",
            "acpi_nvs",
            "bad",
            "bootloader_reclaimable",
            "kernel_and_modules",
            "framebuffer",
        ];
        self.json(|j| {
            let summary = records.clone().find(|r| r.tag == 1);
            let sum = |at| summary.map_or(0, |r: Record<'_>| r.u64(at));
            j.begin_obj()
                .field_u64("phys_total", sum(0))
                .field_u64("phys_free", sum(8))
                .field_u64("phys_used", sum(0).saturating_sub(sum(8)))
                .field_u64("reclaimed_from_bootloader", sum(16))
                .field_u64("heap_size", sum(24))
                .field_u64("heap_used", sum(32))
                .field_u64("page_tables", sum(40))
                .field_u64("huge_pages", sum(48))
                .field_u64("kernel", sum(80))
                .field_u64("system_programs", sum(88))
                .field_u64("system_programs_peak", sum(96))
                .field_u64("programs", sum(104))
                .field_u64("reserve", sum(112));
            if let Some(swap) = records.clone().find(|r| r.tag == 5) {
                let names = [
                    "swap",
                    "stowed",
                    "stowed_in_memory",
                    "swap_used",
                    "swap_written",
                    "swap_read",
                ];
                for (i, name) in names.into_iter().enumerate() {
                    j.field_u64(name, swap.u64(i * 8));
                }
            }
            j.key("slab_classes").begin_arr();
            for r in records.clone().filter(|r| r.tag == 2) {
                j.begin_obj()
                    .field_u64("size", r.u64(0))
                    .field_u64("slabs", r.u64(8))
                    .field_u64("in_use", r.u64(16))
                    .field_u64("capacity", r.u64(24))
                    .end_obj();
            }
            j.end_arr().key("buddy_free_blocks").begin_arr();
            for r in records.clone().filter(|r| r.tag == 3) {
                j.u64(r.u64(8));
            }
            j.end_arr().key("regions").begin_arr();
            for r in records.filter(|r| r.tag == 4) {
                let kind = KINDS.get(r.u64(16) as usize).copied().unwrap_or("unknown");
                j.begin_obj()
                    .field_hex("base", r.u64(0))
                    .field_u64("length", r.u64(8))
                    .field_str("kind", kind)
                    .end_obj();
            }
            j.end_arr().end_obj();
        });
    }

    // ---- cpu ----

    pub fn cpu(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        self.info(kind::CPU, 0, |s, records, cut| {
            let summary = records.clone().find(|r| r.tag == 1);
            let (cpus, online) = summary.map_or((0, 0), |r| (r.u32(0), r.u32(4)));
            let model = summary.map_or("", |r| r.str(40, 48));
            let cores = records.filter(|r| r.tag == 2);
            if json {
                let arch = s.arch;
                s.json(|j| {
                    j.begin_obj()
                        .field_str("arch", arch.as_str())
                        .field_str("model", model)
                        .field_u64("cpus", u64::from(cpus))
                        .field_u64("online", u64::from(online));
                    j.key("cores").begin_arr();
                    for r in cores {
                        j.begin_obj().field_u64("cpu", u64::from(r.u32(0)));
                        if r.u32(4) != 0 {
                            j.field_u64("hw_id", r.u64(8))
                                .field_u64("capacity", u64::from(r.u32(16)));
                            for (i, k) in [
                                "package_id",
                                "core_id",
                                "thread_id",
                                "l2_domain",
                                "llc_domain",
                                "numa_node",
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                j.key(k);
                                match r.u32(20 + 4 * i) {
                                    NONE_U32 => j.null(),
                                    n => j.u64(u64::from(n)),
                                };
                            }
                        }
                        j.key("running");
                        match r.str(48, 32) {
                            "" => j.null(),
                            name => j.str(name),
                        };
                        for (at, key) in [(80, "mhz"), (84, "mhz_at_start"), (88, "mhz_asked")] {
                            j.key(key);
                            match r.u32(at) {
                                0 => j.null(),
                                n => j.u64(u64::from(n)),
                            };
                        }
                        j.end_obj();
                    }
                    j.end_arr().end_obj();
                });
            } else {
                s.label(Msg::Architecture, 14);
                out!(s, "{}\n", s.arch);
                s.label(Msg::Processor, 14);
                out!(s, "{model}\n");
                s.label(Msg::CpuCores, 14);
                out!(s, "{online} / {cpus}\n");
                out!(
                    s,
                    "{DIM}  CPU    HW-ID  KAP   LLC   MHz  {:>9}  {:>6}  {}{NORMAL}\n",
                    s.t(Msg::CpuAtStart),
                    s.t(Msg::CpuAsked),
                    s.t(Msg::CpuRunning)
                );
                for r in cores.filter(|r| r.u32(4) != 0) {
                    let running = match r.str(48, 32) {
                        "" => "-",
                        name => name,
                    };
                    let mhz = |at| OrDash(if r.u32(at) == 0 { NONE_U32 } else { r.u32(at) });
                    out!(
                        s,
                        "  {:>3}  {:>7}  {:>4}  {:>4}  {:>4}  {:>9}  {:>6}  {running}\n",
                        r.u32(0),
                        r.u64(8),
                        r.u32(16),
                        OrDash(r.u32(36)),
                        mhz(80),
                        mhz(84),
                        mhz(88)
                    );
                }
            }
            s.truncated(cut);
        });
    }

    // ---- irq ----

    pub fn irq(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        self.info(kind::IRQ, 0, |s, records, cut| {
            let mut names = [""; 8];
            for r in records.clone().filter(|r| r.tag == 1) {
                if let Some(slot) = names.get_mut(r.u32(0) as usize) {
                    *slot = r.str(8, 16);
                }
            }
            let cpus = records.filter(|r| r.tag == 2);
            if json {
                s.json(|j| {
                    j.begin_obj().key("cpus").begin_arr();
                    for r in cpus {
                        j.begin_obj().field_u64("cpu", u64::from(r.u32(0)));
                        for (i, n) in names.iter().enumerate().take(r.u32(4) as usize) {
                            j.field_u64(n, r.u64(8 + 8 * i));
                        }
                        j.end_obj();
                    }
                    j.end_arr().end_obj();
                });
            } else {
                out!(s, "{DIM}  CPU");
                for n in names.iter().filter(|n| !n.is_empty()) {
                    out!(s, " {n:>10}");
                }
                out!(s, "{NORMAL}\n");
                for r in cpus {
                    out!(s, "  {:>3}", r.u32(0));
                    for i in 0..(r.u32(4) as usize).min(names.len()) {
                        out!(s, " {:>10}", r.u64(8 + 8 * i));
                    }
                    out!(s, "\n");
                }
            }
            s.truncated(cut);
        });
    }

    // ---- ps ----

    pub fn ps(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        self.info(kind::PROCESSES, 0, |s, records, cut| {
            if json {
                s.ps_json(records);
            } else {
                s.ps_text(records);
            }
            s.truncated(cut);
        });
    }

    fn ps_text(&mut self, records: Records<'_>) {
        let summary = records.clone().find(|r| r.tag == 1);
        let (switches, orphans) = summary.map_or((0, 0), |r| (r.u64(0), r.u64(8)));
        out!(
            self,
            "{}: {orphans} {}\n",
            self.t(Msg::DmaOrphan),
            self.t(Msg::DmaOrphanPages)
        );
        let procs = records.clone().filter(|r| r.tag == 2).count();
        if procs > 0 {
            out!(
                self,
                "{DIM}{:>4}  {:<12} {:<7} {:>7} {:>9}{NORMAL}\n",
                "PID",
                self.t(Msg::PsName),
                "ABI",
                self.t(Msg::PsThreadCount),
                self.t(Msg::PsMemory)
            );
            for r in records.clone().filter(|r| r.tag == 2) {
                let abi = if r.u32(20) == 1 { "linux" } else { "native" };
                let name = r.str(24, 32);
                // What a spawned process calls itself never stands alone, as if Toren said it.
                let (mark, label) = match r.str(56, 32) {
                    "" => ("", ""),
                    label => (":", label),
                };
                let width = 12usize.saturating_sub(name.len() + mark.len());
                out!(
                    self,
                    "{:>4}  {name}{mark}{label:<width$} {abi:<7} {:>7} {:>5} KiB\n",
                    r.u64(0),
                    r.u32(16),
                    r.u64(8)
                );
            }
            out!(self, "\n");
        }
        out!(
            self,
            "{DIM}{:>4} {:>4}  {:<12} {:<10} {:>4} {:>9} {:>7}{NORMAL}\n",
            "ID",
            "PID",
            self.t(Msg::PsName),
            self.t(Msg::PsState),
            "CPU#",
            self.t(Msg::PsCpu),
            self.t(Msg::PsStack)
        );
        let mut threads = 0;
        for r in records.filter(|r| r.tag == 3) {
            threads += 1;
            let ms = r.u64(16);
            out!(
                self,
                "{:>4} {:>4}  {:<12} {:<10} {:>4} {:>6}.{:02} {:>3} KiB\n",
                r.u64(0),
                r.u64(8),
                r.str(40, 32),
                r.str(72, 16),
                r.u32(32),
                ms / 1000,
                (ms % 1000) / 10,
                r.u64(24)
            );
        }
        out!(
            self,
            "{DIM}{procs} {}, {threads} {}, {switches} {}{NORMAL}\n",
            self.t(Msg::PsProcesses),
            self.t(Msg::PsThreads),
            self.t(Msg::PsSwitches)
        );
    }

    fn ps_json(&mut self, records: Records<'_>) {
        self.json(|j| {
            j.begin_obj().key("processes").begin_arr();
            for r in records.clone().filter(|r| r.tag == 2) {
                let abi = if r.u32(20) == 1 { "linux" } else { "native" };
                j.begin_obj()
                    .field_u64("pid", r.u64(0))
                    .field_str("name", r.str(24, 32))
                    .field_str("label", r.str(56, 32))
                    .field_str("personality", abi)
                    .field_u64("threads", u64::from(r.u32(16)))
                    .field_u64("memory_kib", r.u64(8))
                    .end_obj();
            }
            j.end_arr().key("threads").begin_arr();
            for r in records.clone().filter(|r| r.tag == 3) {
                j.begin_obj()
                    .field_u64("id", r.u64(0))
                    .field_u64("pid", r.u64(8))
                    .field_str("name", r.str(40, 32))
                    .field_str("state", r.str(72, 16))
                    .field_u64("cpu", u64::from(r.u32(32)))
                    .field_u64("cpu_ms", r.u64(16))
                    .field_u64("stack_kib", r.u64(24))
                    .end_obj();
            }
            let summary = records.clone().find(|r| r.tag == 1);
            j.end_arr()
                .field_u64("switches", summary.map_or(0, |r| r.u64(0)))
                .field_u64("orphaned_dma_pages", summary.map_or(0, |r| r.u64(8)))
                .end_obj();
        });
    }

    // ---- cap list ----

    pub fn cap(&mut self, args: &str) {
        let (json, args) = json_flag(args);
        let mut words = args.split_whitespace();
        let pid = match (words.next(), words.next(), words.next()) {
            (Some("list"), None, None) => Some(0),
            (Some("list"), Some(w), None) => w.parse::<u64>().ok().filter(|&p| p != 0),
            _ => None,
        };
        let Some(pid) = pid else {
            if json {
                self.json(|j| {
                    j.begin_obj()
                        .field_bool("ok", false)
                        .field_str("error", "usage")
                        .end_obj();
                });
            } else {
                out!(self, "{} cap list [pid]\n", self.t(Msg::Usage));
            }
            return;
        };
        self.info(kind::CAPS, pid, |s, records, cut| {
            let found = records.clone().any(|r| r.tag == 1);
            if json {
                s.cap_json(records, pid != 0 && !found);
            } else if pid != 0 && !found {
                out!(s, "{RED}{} {pid}{NORMAL}\n", s.t(Msg::CapNoProcess));
            } else {
                s.cap_text(records);
            }
            s.truncated(cut);
        });
    }

    fn cap_text(&mut self, records: Records<'_>) {
        let mut any = false;
        let mut empty = false;
        for r in records {
            match r.tag {
                1 => {
                    if empty {
                        out!(self, "{DIM}  {}{NORMAL}\n", self.t(Msg::CapNone));
                    }
                    any = true;
                    out!(self, "{CYAN}PID {}  {}{NORMAL}", r.u64(0), r.str(24, 32));
                    out!(
                        self,
                        "{DIM}  {} {} {}{NORMAL}\n",
                        r.u32(8),
                        self.t(Msg::CapBudget),
                        r.u32(12)
                    );
                    empty = true;
                    if r.u32(16) != 0 {
                        out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::CapListNoMemory));
                        empty = false;
                        continue;
                    }
                }
                2 => {
                    if empty {
                        out!(
                            self,
                            "{DIM}  {:<10} {:<13} {:>6}  {:<22} {:<18} {:>5}  {}{NORMAL}\n",
                            "HANDLE",
                            self.t(Msg::CapKind),
                            self.t(Msg::CapObject),
                            self.t(Msg::CapRights),
                            self.t(Msg::CapFlags),
                            self.t(Msg::CapDepth),
                            self.t(Msg::CapOrigin)
                        );
                        empty = false;
                    }
                    let handle = r.u32(0);
                    if r.u32(4) == 0 {
                        out!(
                            self,
                            "{YELLOW}  {handle:<#10x} {}{NORMAL}\n",
                            self.t(Msg::CapRevoked)
                        );
                        continue;
                    }
                    out!(
                        self,
                        "  {handle:<#10x} {:<13} {:>6}  {:<22} {:<18} {:>5}  ",
                        name(&KINDS, u64::from(r.u32(4))),
                        r.u64(24),
                        Padded(Bits(r.u32(8), &RIGHTS)),
                        Padded(Bits(r.u32(12), &CAP_FLAGS)),
                        r.u32(16)
                    );
                    match r.u64(32) {
                        0 => out!(self, "{}\n", self.t(Msg::CapKernel)),
                        pid => out!(self, "PID {pid}\n"),
                    }
                }
                _ => {}
            }
        }
        if empty || !any {
            out!(self, "{DIM}  {}{NORMAL}\n", self.t(Msg::CapNone));
        }
    }

    fn cap_json(&mut self, records: Records<'_>, no_process: bool) {
        self.json(|j| {
            if no_process {
                j.begin_obj()
                    .field_bool("ok", false)
                    .field_str("error", "no_process")
                    .end_obj();
                return;
            }
            j.begin_obj()
                .field_bool("ok", true)
                .key("processes")
                .begin_arr();
            let mut open = false;
            for r in records {
                match r.tag {
                    1 => {
                        if open {
                            j.end_arr().end_obj();
                        }
                        j.begin_obj()
                            .field_u64("pid", r.u64(0))
                            .field_str("name", r.str(24, 32))
                            .field_u64("budget_used", u64::from(r.u32(8)))
                            .field_u64("budget_max", u64::from(r.u32(12)));
                        if r.u32(16) != 0 {
                            j.field_str("error", "no_memory").end_obj();
                            open = false;
                        } else {
                            j.key("caps").begin_arr();
                            open = true;
                        }
                    }
                    2 if open => {
                        let revoked = r.u32(4) == 0;
                        j.begin_obj()
                            .field_u64("handle", u64::from(r.u32(0)))
                            .field_bool("revoked", revoked);
                        if !revoked {
                            j.field_str("kind", name(&KINDS, u64::from(r.u32(4))))
                                .field_u64("object", r.u64(24))
                                .key("rights");
                            set_bits(r.u32(8), &RIGHTS, j);
                            j.key("flags");
                            set_bits(r.u32(12), &CAP_FLAGS, j);
                            // 0 = created by the kernel.
                            j.field_u64("depth", u64::from(r.u32(16)))
                                .field_u64("origin_pid", r.u64(32));
                        }
                        j.end_obj();
                    }
                    _ => {}
                }
            }
            if open {
                j.end_arr().end_obj();
            }
            j.end_arr().end_obj();
        });
    }

    // ---- log ----

    pub fn log(&mut self, args: &str) {
        let (json, args) = json_flag(args);
        let mut words = args.split_whitespace();
        let (log, rest) = (words.next(), words.next());
        let kind = match log {
            _ if words.next().is_some() => None,
            None => return self.events(json),
            Some("save") if rest.is_none() && !json => {
                self.save_log_and_repeat();
                return;
            }
            Some("system") => Some(kind::SYSTEM_LOG),
            Some("hw") => match rest {
                Some("on") => return self.turn_hardware_log(json, true),
                Some("off") => return self.turn_hardware_log(json, false),
                _ => Some(kind::HARDWARE_LOG),
            },
            Some(_) => None,
        };
        let last = match rest {
            None => Some(LOG_LINES),
            Some("all") => Some(u64::MAX),
            Some(n) => n.parse().ok().filter(|&n| n != 0),
        };
        match kind.zip(last) {
            Some((kind, last)) => self.log_lines(json, kind, last),
            None if json => self.json(|j| {
                j.begin_obj()
                    .field_bool("ok", false)
                    .field_str("error", "usage")
                    .end_obj();
            }),
            None => out!(
                self,
                "{} log [system|hw [<{}>|all]] [--json], log hw on|off, log save\n",
                self.t(Msg::Usage),
                self.t(Msg::ArgLines)
            ),
        }
    }

    /// The boot entry "Log issues": the logs of the start go to the USB stick without a command.
    pub(crate) fn log_start(&mut self) {
        /// The services and the driver VM start beside the shell, and what they say belongs to the start.
        const SETTLES_NS: u64 = 15_000_000_000;
        out!(self, "{YELLOW}{}{NORMAL}\n", self.t(Msg::LogStart));
        self.out.flush();
        self.rest(SETTLES_NS, false);
        self.save_log_and_repeat();
        out!(self, "{}\n", self.t(Msg::LogStarted));
    }

    /// On the text console the lines of the USB drivers and the Wi-Fi, which start again after the save, push what came of it
    /// off the screen. So it is said once more when they are done.
    fn save_log_and_repeat(&mut self) {
        let saved = self.save_log();
        if self.windows.is_some() {
            return;
        }
        self.until_quiet();
        if let Some(Ok((Ok(()), name))) = &saved {
            out!(
                self,
                "\n{BRIGHT}{} TOREN-LOGS\\{name}{NORMAL}\n",
                self.t(Msg::LogSaved)
            );
        } else {
            out!(self, "\n{RED}{}{NORMAL}\n", self.t(Msg::LogNotSaved));
        }
    }

    /// Wait for `ns`, or with `for_key` until a key comes. Keys are kept for the next line. False: a key came.
    fn rest(&mut self, ns: u64, for_key: bool) -> bool {
        let end = libtoren::clock_get().unwrap_or(0).saturating_add(ns);
        while libtoren::clock_get().is_ok_and(|now| now < end) {
            if self.wake.wait(libtoren::Deadline::At(end)).is_err() {
                break;
            }
            if self.read_keys() > 0 && for_key {
                return false;
            }
        }
        true
    }

    /// Wait until neither log has got a line for a while, a key comes, or it has taken too long.
    fn until_quiet(&mut self) {
        const LOOK_NS: u64 = 500_000_000;
        /// Joining a Wi-Fi network is silent for four seconds on a Surface Pro 2.
        const QUIET: u32 = 12;
        const LOOKS: u32 = 60;
        let (mut before, mut quiet) = (None, 0);
        for _ in 0..LOOKS {
            let lines = [kind::SYSTEM_LOG, kind::HARDWARE_LOG]
                .map(|log| self.log_totals(log).map(|totals| totals.0));
            quiet = if Some(lines) == before { quiet + 1 } else { 0 };
            before = Some(lines);
            if quiet == QUIET || !self.rest(LOOK_NS, true) {
                break;
            }
        }
    }

    /// `log save`: every log as text, in a new file on a USB stick (ADR-0046 section 4).
    pub(super) fn save_log(&mut self) -> Option<Result<Written, libtoren::Error>> {
        let launcher = self.launcher()?;
        out!(
            self,
            "{YELLOW}{}{NORMAL}\n{}\n",
            self.t(Msg::LogSaveOpen),
            self.t(Msg::LogSaving)
        );
        self.out.flush();
        let result = self.write_log(launcher);
        match &result {
            Ok((Ok(()), name)) => out!(self, "{} TOREN-LOGS\\{name}\n", self.t(Msg::LogSaved)),
            Ok((Err(_), why)) => out!(self, "{RED}{}: {why}{NORMAL}\n", self.t(Msg::LogNotSaved)),
            Err(e) => out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::LogNotSaved)),
        }
        Some(result)
    }

    pub(super) fn write_log(&mut self, launcher: Handle) -> Result<Written, libtoren::Error> {
        let result = self.write_log_text(launcher);
        // Also when the text could not be made: from here on it goes to the screen.
        self.out.file = None;
        // SAFETY: only `write_log_text` maps there, and the slice went with `file`.
        let _ = unsafe { libtoren::mem_unmap(libtoren::window(SAVE_AT), SAVE_BYTES as u64) };
        result
    }

    fn write_log_text(&mut self, launcher: Handle) -> Result<Written, libtoren::Error> {
        let object = libtoren::mem_create((SAVE_BYTES / 4096) as u64)?;
        let at = libtoren::window(SAVE_AT);
        // SAFETY: nothing else is mapped at SAVE_AT, and the pages stay until `write_log` has
        // dropped the slice.
        let room = unsafe {
            libtoren::mem_map_object(object.handle(), at, true)?;
            core::slice::from_raw_parts_mut(at as *mut u8, SAVE_BYTES)
        };
        self.out.file = Some(Plain::new(room));
        self.ver("");
        out!(self, "\n== log ==\n");
        self.events(false);
        out!(self, "\n== log system ==\n");
        self.log_lines(false, kind::SYSTEM_LOG, u64::MAX);
        out!(self, "\n== log hw ==\n");
        self.log_lines(false, kind::HARDWARE_LOG, u64::MAX);
        self.out.flush();
        let len = self.out.file.take().map_or(0, Plain::finish);
        let mut name = Name([0; 160], 0);
        let answer =
            libtoren::launch::save_log(launcher, object.handle(), len as u32, &mut name.0)?;
        let (saved, n) = match answer {
            SavedLog::File(len) => (Ok(()), len),
            SavedLog::Nothing { reason, len } => (Err(reason), len),
        };
        name.1 = n;
        Ok((saved, name))
    }

    fn turn_hardware_log(&mut self, json: bool, on: bool) {
        let result = self.hardware_log(on);
        if json {
            self.json(|j| {
                j.begin_obj().field_bool("ok", result.is_ok());
                match result {
                    Ok(()) => j.field_bool("on", on),
                    Err(e) => j.field_str(
                        "error",
                        if e == libtoren::Error::NoMemory {
                            "no_memory"
                        } else {
                            "denied"
                        },
                    ),
                }
                .end_obj();
            });
            return;
        }
        match result {
            Ok(()) if on => out!(self, "{}\n", self.t(Msg::HwLogOn)),
            Ok(()) => out!(self, "{}\n", self.t(Msg::HwLogOff)),
            Err(e) => out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::HwLogFailed)),
        }
    }

    pub(super) fn hardware_log(&self, on: bool) -> Result<(), libtoren::Error> {
        let system = self.system_info.ok_or(libtoren::Error::CapDenied)?;
        libtoren::hwlog::turn(system, on)
    }

    /// How many lines the system or the hardware log ever got and lost, and whether it is on.
    pub(super) fn log_totals(&mut self, kind: u64) -> Option<(u64, u64, bool)> {
        let mut totals = None;
        // Past the end: only the totals.
        self.info(kind, u64::MAX, |_, mut records, _| {
            totals = records
                .find(|r| r.tag == 1)
                .map(|r| (r.u64(0), r.u64(8), r.u64(16) != 0));
        });
        totals
    }

    /// The first word of `SECURITY`'s record: what the processor has and the kernel uses.
    pub(super) fn security_bits(&mut self) -> Option<u32> {
        let mut bits = None;
        self.info(kind::SECURITY, 0, |_, mut records, _| {
            bits = records.find(|r| r.tag == 1).map(|r| r.u32(0));
        });
        bits
    }

    /// The `last` lines of the system or the hardware log (`sys_info` kinds 14 and 15, ADR-0046).
    fn log_lines(&mut self, json: bool, kind: u64, last: u64) {
        let Some((total, dropped, on)) = self.log_totals(kind) else {
            return;
        };
        if total == 0 && !on && !json {
            out!(self, "{}\n", self.t(Msg::HwLogEmpty));
            return;
        }
        let mut next = total.saturating_sub(last) + 1;
        if json {
            self.info(kind, next, |s, records, cut| {
                s.json(|j| {
                    j.begin_obj().key("lines").begin_arr();
                    for r in records.filter(|r| r.tag == 2) {
                        j.begin_obj()
                            .field_u64("number", r.u64(0))
                            .field_u64("time_ms", r.u64(8))
                            .field_u64("pid", u64::from(r.u32(16)))
                            .field_str("source", r.str(24, 24))
                            .field_str("text", r.str(48, r.u32(20) as usize))
                            .end_obj();
                    }
                    j.end_arr()
                        .field_u64("total", total)
                        .field_u64("dropped", dropped)
                        .field_bool("on", on)
                        .field_bool("cut", cut)
                        .end_obj();
                });
            });
            return;
        }
        // One answer can be too small for all the lines. Those that come meanwhile are left out.
        let mut shown = 0u64;
        loop {
            let from = next;
            let mut more = false;
            self.info(kind, next, |s, records, cut| {
                for r in records.filter(|r| r.tag == 2 && r.u64(0) <= total) {
                    // The first lines stay in a log, and the newest: some between them can be gone.
                    let gone = r.u64(0).saturating_sub(next);
                    if gone > 0 {
                        out!(s, "{YELLOW}({gone} {}){NORMAL}\n", s.t(Msg::LogGone));
                    }
                    let ms = r.u64(8);
                    let (pid, source) = (r.u32(16), r.str(24, 24));
                    out!(s, "{DIM}[{:>5}.{:03}] ", ms / 1000, ms % 1000);
                    if pid != 0 {
                        out!(s, "{source}[{pid}] ");
                    }
                    out!(s, "{NORMAL}{}\n", r.str(48, r.u32(20) as usize));
                    next = r.u64(0) + 1;
                    shown += 1;
                }
                more = cut;
            });
            if !more || next == from || next > total {
                break;
            }
        }
        out!(
            self,
            "{DIM}{shown}/{total} {}{NORMAL}",
            self.t(Msg::LogLines)
        );
        if dropped > 0 {
            out!(
                self,
                "{YELLOW}, {dropped} {}{NORMAL}",
                self.t(Msg::LogDropped)
            );
        }
        out!(self, "\n");
        if kind == kind::HARDWARE_LOG && !on {
            out!(self, "{YELLOW}{}{NORMAL}\n", self.t(Msg::HwLogOff));
        }
    }

    fn events(&mut self, json: bool) {
        self.info(kind::EVENTS, 0, |s, records, cut| {
            let summary = records.clone().find(|r| r.tag == 1);
            let (total, dropped) = summary.map_or((0, 0), |r| (r.u64(0), r.u64(8)));
            let events = records.filter(|r| r.tag == 2);
            if json {
                s.json(|j| {
                    j.begin_obj().key("events").begin_arr();
                    for r in events {
                        let id = r.u32(0);
                        j.begin_obj()
                            .field_u64("id", u64::from(id))
                            .field_str("event", event(id).0)
                            .field_str("severity", name(&SEVERITIES, u64::from(r.u16(4))))
                            .field_u64("time_ms", r.u64(8))
                            .field_u64("pid", u64::from(r.u32(16)));
                        j.key("fields").begin_obj();
                        for f in fields(&r) {
                            j.key(f.key);
                            match f.value {
                                Field::Number(n) => j.u64(n),
                                Field::Address(a) => j.hex(a),
                                Field::Text(t) => j.str(t),
                            };
                        }
                        j.end_obj().end_obj();
                    }
                    j.end_arr()
                        .field_u64("total", total)
                        .field_u64("dropped", dropped)
                        .end_obj();
                });
            } else {
                for r in events {
                    let (code, text) = event(r.u32(0));
                    let severity = r.u16(4);
                    let colour = match severity {
                        0 => DIM,
                        1 => NORMAL,
                        2 => YELLOW,
                        _ => RED,
                    };
                    let ms = r.u64(8);
                    out!(s, "{DIM}[{:>5}.{:03}] {NORMAL}", ms / 1000, ms % 1000);
                    let text = text.map_or(code, |m| s.t(m));
                    out!(
                        s,
                        "{colour}{:<7} {text}{NORMAL}",
                        name(&SEVERITIES, u64::from(severity))
                    );
                    out!(s, "{DIM}  {code}");
                    for f in fields(&r) {
                        match f.value {
                            Field::Number(n) => out!(s, " {}={n}", f.key),
                            Field::Address(a) => out!(s, " {}={a:#x}", f.key),
                            Field::Text(t) => out!(s, " {}={t}", f.key),
                        }
                    }
                    out!(s, "{NORMAL}\n");
                }
                out!(s, "{DIM}{} {total}{NORMAL}", s.t(Msg::LogTotal));
                if dropped > 0 {
                    out!(s, "{YELLOW}, {dropped} {}{NORMAL}", s.t(Msg::LogDropped));
                }
                out!(s, "\n");
            }
            s.truncated(cut);
        });
    }

    // ---- security ----

    pub fn security(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        let iommu = self.iommu_state();
        self.info(kind::SECURITY, 0, |s, records, cut| {
            if json {
                s.security_json(records, iommu);
            } else {
                s.security_text(records, iommu);
            }
            s.truncated(cut);
        });
    }

    fn status_line(&mut self, label: Msg, ok: bool, detail: core::fmt::Arguments<'_>) {
        self.label(label, 56);
        let colour = if ok { GREEN } else { YELLOW };
        out!(self, "{colour}{detail}{NORMAL}\n");
    }

    fn security_text(&mut self, records: Records<'_>, iommus: Iommus) {
        let Some(r) = records.clone().find(|r| r.tag == 1) else {
            return;
        };
        let bits = r.u32(0);
        let (on, off) = (self.t(Msg::SecOn), self.t(Msg::SecOff));
        let (mappings, exec, virtual_wx, physical_wx) = (r.u64(8), r.u64(16), r.u64(24), r.u64(32));
        let (sm, sv, se) = (
            self.t(Msg::SecMappings),
            self.t(Msg::SecViolations),
            self.t(Msg::SecExecPages),
        );
        self.status_line(
            Msg::SecWx,
            virtual_wx == 0,
            format_args!("{on} ({mappings} {sm}, {virtual_wx} {sv})"),
        );
        let state = if physical_wx == 0 {
            on
        } else {
            self.t(Msg::Violated)
        };
        self.status_line(
            Msg::SecWxPhys,
            physical_wx == 0,
            format_args!("{state} ({exec} {se}, {physical_wx} {sv})"),
        );
        let unsupported = self.t(Msg::SecUnsupported);
        for (i, label) in [
            Msg::SecNx,
            Msg::SecWp,
            Msg::SecSmep,
            Msg::SecSmap,
            Msg::SecUmip,
        ]
        .into_iter()
        .enumerate()
        {
            let ok = bits & (1 << i) != 0;
            self.status_line(
                label,
                ok,
                format_args!("{}", if ok { on } else { unsupported }),
            );
        }
        let (safe, isolation) = match (bits & SEC_ISOLATION != 0, bits & SEC_MELTDOWN != 0) {
            (true, _) => (true, on),
            (false, false) => (true, self.t(Msg::SecIsolationNotNeeded)),
            (false, true) => (false, self.t(Msg::SecIsolationMissing)),
        };
        self.status_line(Msg::SecIsolation, safe, format_args!("{isolation}"));
        // A processor that leaks does so from the kernel too, unless only one thread works.
        let leak = bits & SEC_THREADS_LEAK != 0;
        let few_cores = r.u32(4) & SEC_FEW_CORES != 0;
        let (safe, threads) = match () {
            () if bits & SEC_THREADS_REST != 0 => (true, Msg::SecThreadsRest),
            () if bits & SEC_THREADS_APART != 0 => (!leak, Msg::SecThreadsApart),
            () if bits & SEC_THREADS_GUARD != 0 && few_cores => (false, Msg::SecThreadsGuardFew),
            () if bits & SEC_THREADS_GUARD != 0 => (!leak, Msg::SecThreadsGuard),
            () if bits & SEC_THREADS_SHARED != 0 => (false, Msg::SecThreadsShared),
            () if bits & SEC_THREADS_KNOWN == 0 => (false, Msg::SecThreadsUnknown),
            () => (true, Msg::SecThreadsNone),
        };
        let threads = self.t(threads);
        let but = if leak && !safe {
            self.t(Msg::SecThreadsLeak)
        } else {
            ""
        };
        self.status_line(Msg::SecThreads, safe, format_args!("{threads}{but}"));
        let (safe, barrier) = match (bits & SEC_BARRIER != 0, bits & SEC_HAS_BARRIER != 0) {
            (true, _) => (true, on),
            (false, true) => (false, self.t(Msg::SecBarrierOff)),
            (false, false) => (false, self.t(Msg::SecBarrierNone)),
        };
        self.status_line(Msg::SecBarrier, safe, format_args!("{barrier}"));
        if let Some((code, buffers)) = buffers(bits) {
            let buffers = self.t(buffers);
            self.status_line(Msg::SecBuffers, code != "left", format_args!("{buffers}"));
        }
        if let Some((code, divider)) = divider(bits) {
            let divider = self.t(divider);
            self.status_line(Msg::SecDivider, code != "left", format_args!("{divider}"));
        }
        // A kernel from before it, or for ARM, says nothing.
        let (code, branches) = kernel_branches(bits);
        if code != "unknown" {
            let branches = self.t(branches);
            self.status_line(
                Msg::SecBranches,
                matches!(code, "always" | "all" | "guard"),
                format_args!("{branches}"),
            );
        }
        if bits & SEC_KASLR_KNOWN != 0 {
            let kaslr = bits & SEC_KASLR != 0;
            // The kernel never reports where it is loaded (DOS-198).
            self.status_line(
                Msg::SecKaslr,
                kaslr,
                format_args!("{}", if kaslr { on } else { off }),
            );
        }
        self.status_line(Msg::SecGuard, true, format_args!("{on}"));
        self.status_line(Msg::SecZero, true, format_args!("{on}"));
        let random = bits & (1 << 5) != 0;
        let weak = self.t(Msg::SecRandomWeak);
        self.status_line(
            Msg::SecRandom,
            random,
            format_args!("{}", if random { on } else { weak }),
        );
        let iommus = iommus.found(bits);
        for (label, iommu, stopped) in [
            (Msg::SecIommu, iommus.memory, iommus.stopped),
            (Msg::SecIommuInterrupts, iommus.interrupts, 0),
        ] {
            let state = match iommu {
                Iommu::Missing => self.t(Msg::SecIommuNone),
                Iommu::Off => self.t(Msg::SecIommuOff),
                Iommu::Partly => self.t(Msg::SecIommuPartly),
                Iommu::On => on,
            };
            if stopped == 0 {
                self.status_line(label, iommu == Iommu::On, format_args!("{state}"));
            } else {
                let word = self.t(Msg::SecIommuStopped);
                self.status_line(label, false, format_args!("{state}; {word}: {stopped}"));
            }
        }
        if let Some(all) = iommus.card {
            let state = self.t(if all {
                Msg::SecCardAll
            } else {
                Msg::SecCardPart
            });
            self.status_line(Msg::SecCard, false, format_args!("{state}"));
        }
        let tier = self.t(security_tier(iommus));
        self.status_line(Msg::SecTier, false, format_args!("{tier}"));
        match r.str(56, 16) {
            "" => {
                let none = self.t(Msg::SecMemEncNone);
                self.status_line(Msg::SecMemEnc, false, format_args!("{none}"));
            }
            name => {
                let supported = self.t(Msg::SecMemEncSupported);
                self.status_line(Msg::SecMemEnc, false, format_args!("{name}: {supported}"));
            }
        }
        let pages_word = self.t(Msg::DmaOrphanPages);
        for o in records.filter(|r| r.tag == 2) {
            let reason = DMA_REASONS
                .get(usize::from(o.u8(5)).wrapping_sub(1))
                .map_or("?", |(_, m)| self.t(*m));
            out!(
                self,
                "  {:04x}:{:02x}:{:02x}.{}: {} {pages_word} ({reason})\n",
                o.u16(0),
                o.u8(2),
                o.u8(3),
                o.u8(4),
                o.u64(8)
            );
        }
        out!(
            self,
            "{}: {} {pages_word}\n",
            self.t(Msg::DmaOrphan),
            r.u64(48)
        );
    }

    fn security_json(&mut self, records: Records<'_>, iommus: Iommus) {
        let Some(r) = records.clone().find(|r| r.tag == 1) else {
            return;
        };
        let bits = r.u32(0);
        let bit = |i: u32| bits & (1 << i) != 0;
        self.json(|j| {
            j.begin_obj();
            j.key("wx")
                .begin_obj()
                .field_bool("ok", r.u64(24) == 0 && r.u64(32) == 0)
                .field_u64("mappings", r.u64(8))
                .field_u64("exec_pages", r.u64(16))
                .field_u64("virtual_violations", r.u64(24))
                .field_u64("physical_violations", r.u64(32))
                .field_u64("jit_aliases", 0) // Legacy field: no kernel JIT exception.
                .end_obj();
            j.field_bool("nx", bit(0))
                .field_bool("kernel_wp", bit(1))
                .field_bool("smep", bit(2))
                .field_bool("smap", bit(3))
                .field_bool("umip", bit(4))
                .field_bool("hw_random", bit(5))
                .field_bool("meltdown_affected", bits & SEC_MELTDOWN != 0)
                .field_bool("page_table_isolation", bits & SEC_ISOLATION != 0)
                .field_bool("core_threads_known", bits & SEC_THREADS_KNOWN != 0)
                .field_bool("core_threads_shared", bits & SEC_THREADS_SHARED != 0)
                .field_bool("core_threads_rest", bits & SEC_THREADS_REST != 0)
                .field_bool("core_threads_apart", bits & SEC_THREADS_APART != 0)
                .field_bool("core_threads_guard", bits & SEC_THREADS_GUARD != 0)
                .field_bool("core_threads_few_cores", r.u32(4) & SEC_FEW_CORES != 0)
                .field_bool("core_threads_leak", bits & SEC_THREADS_LEAK != 0)
                .field_bool("barrier_available", bits & SEC_HAS_BARRIER != 0)
                .field_bool("barrier", bits & SEC_BARRIER != 0)
                .field_str("kernel_branches", kernel_branches(bits).0)
                .field_str("buffers", buffers(bits).map_or("unknown", |(code, _)| code))
                .field_str("divider", divider(bits).map_or("unknown", |(code, _)| code));
            j.key("kaslr");
            if bits & SEC_KASLR_KNOWN != 0 {
                j.begin_obj()
                    .field_bool("on", bits & SEC_KASLR != 0)
                    .end_obj();
            } else {
                j.null();
            }
            j.field_bool("guard_pages", true)
                .field_bool("zero_on_free", true)
                .field_bool("iommu_present", bits & (SEC_DMAR | SEC_IVRS) != 0)
                .field_str("iommu", iommus.memory.found(bits).word())
                .field_str("iommu_interrupts", iommus.interrupts.found(bits).word())
                .field_u64("iommu_stopped", iommus.stopped)
                .field_str(
                    "network_card",
                    match iommus.card {
                        // Also without a card.
                        None => "no_exposure",
                        Some(false) => "partly",
                        Some(true) => "reaches_all_memory",
                    },
                );
            j.key("mem_encryption_supported");
            match r.str(56, 16) {
                "" => j.null(),
                name => j.str(name),
            };
            j.key("orphaned_dma").begin_arr();
            for o in records.filter(|r| r.tag == 2) {
                let reason = DMA_REASONS
                    .get(usize::from(o.u8(5)).wrapping_sub(1))
                    .map_or("?", |(code, _)| code);
                j.begin_obj()
                    .field_u64("segment", u64::from(o.u16(0)))
                    .field_u64("bus", u64::from(o.u8(2)))
                    .field_u64("device", u64::from(o.u8(3)))
                    .field_u64("function", u64::from(o.u8(4)))
                    .field_u64("pages", o.u64(8))
                    .field_str("reason", reason)
                    .end_obj();
            }
            j.end_arr().end_obj();
        });
    }

    // ---- acpi ----

    pub fn acpi(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        self.info(kind::ACPI, 0, |s, records, cut| {
            let summary = records.clone().find(|r| r.tag == 1);
            let (cpus, tables, ioapic) =
                summary.map_or((0, 0, 0), |r| (r.u32(0), r.u32(4), r.u64(8)));
            let names = records.filter(|r| r.tag == 2).map(|r| r.str(0, 8));
            if json {
                s.json(|j| {
                    j.begin_obj().key("tables").begin_arr();
                    for n in names {
                        j.str(n);
                    }
                    j.end_arr().field_u64("cpus", u64::from(cpus)).key("ioapic");
                    if ioapic != 0 {
                        j.hex(ioapic);
                    } else {
                        j.null();
                    }
                    j.end_obj();
                });
                s.truncated(cut);
                return;
            }
            if tables == 0 {
                out!(s, "{}\n", s.t(Msg::AcpiNone));
                return;
            }
            out!(s, "{} ", s.t(Msg::AcpiTables));
            for n in names {
                out!(s, "{CYAN}{n}{NORMAL} ");
            }
            out!(s, "\n{} {cpus}\n", s.t(Msg::AcpiCpus));
            if ioapic != 0 {
                out!(s, "{} {ioapic:#x}\n", s.t(Msg::AcpiIoapic));
            }
            s.truncated(cut);
        });
        if !json_flag(args).0 {
            self.pci_list();
        }
    }

    /// Every PCI function, as the kernel shell's `acpi` listed them.
    fn pci_list(&mut self) {
        self.info(kind::PCI, 0, |s, records, cut| {
            for f in records.filter(|r| r.tag == 2) {
                out!(
                    s,
                    "{:04x}:{:02x}:{:02x}.{} {:04x}:{:04x} class={:06x}",
                    f.u16(0),
                    f.u8(2),
                    f.u8(3),
                    f.u8(4),
                    f.u16(8),
                    f.u16(10),
                    f.u32(12)
                );
                match (f.u8(6), f.u8(5)) {
                    (0, 1) => out!(s, " MSI-X (BAR ranges verified)"),
                    (0, 2) => out!(s, " MSI-X (BAR ranges unavailable)"),
                    (0, 3) => out!(s, " invalid PCI capability list"),
                    (0, _) => {}
                    (q, _) => out!(s, " {}", name(&QUARANTINE, u64::from(q) - 1)),
                }
                out!(s, "\n");
            }
            s.truncated(cut);
        });
    }

    // ---- pools ----

    pub fn pools(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        self.info(kind::POOLS, 0, |s, records, cut| {
            if json {
                s.json(|j| {
                    j.begin_obj().key("pools").begin_arr();
                    for p in records {
                        let kind = if p.u32(0) == 1 {
                            "framebuffer"
                        } else {
                            "system"
                        };
                        j.begin_obj()
                            .field_str("kind", kind)
                            .field_hex("base", p.u64(8))
                            .field_u64("size", p.u64(16));
                        j.key("flags");
                        set_bits(p.u32(4), &POOL_FLAGS, j);
                        j.end_obj();
                    }
                    j.end_arr().end_obj();
                });
            } else {
                for (i, p) in records.filter(|r| r.tag == 1).enumerate() {
                    let label = if p.u32(0) == 1 {
                        Msg::PoolFramebuffer
                    } else {
                        Msg::PoolSystem
                    };
                    out!(s, "{CYAN}{i} {NORMAL}");
                    s.label(label, 14);
                    out!(s, "{:>7} MiB  ", p.u64(16) / (1024 * 1024));
                    if p.u64(8) != 0 {
                        out!(s, "@ {:#x}  ", p.u64(8));
                    }
                    out!(s, "{DIM}{}{NORMAL}\n", ListBits(p.u32(4), &POOL_FLAGS));
                }
                out!(s, "{DIM}{}{NORMAL}\n", s.t(Msg::PoolNote));
            }
            s.truncated(cut);
        });
    }

    // ---- hwinfo ----

    /// `hwinfo`: what docs/HARDWARE.md asks for, on one screen, so a
    /// hardware report is one photo. The labels are a report format, like
    /// `--json` keys: English in every language, so reports read the same.
    pub fn hwinfo(&mut self, _: &str) {
        let mut loader = Text32::default();
        let mut loader_version = Text32::default();
        let (mut firmware, mut screen) = (0, (0, 0));
        self.info(kind::PLATFORM, 0, |_, mut records, _| {
            if let Some(r) = records.find(|r| r.tag == 1) {
                firmware = r.u32(0);
                screen = (r.u32(4), r.u32(8));
                loader.set(r.str(16, 32));
                loader_version.set(r.str(48, 32));
            }
        });
        let loader_name = match loader.as_str() {
            "" => "?",
            name => name,
        };
        out!(
            self,
            "Toren OS {} (commit {})  {}  {loader_name} {}\n",
            self.version,
            self.commit,
            self.arch,
            loader_version.as_str()
        );
        self.info(kind::CPU, 0, |s, mut records, _| {
            let Some(r) = records.find(|r| r.tag == 1) else {
                return;
            };
            out!(s, "CPU       {}\n", r.str(40, 48));
            out!(
                s,
                "          {} family {:#x} model {:#x} stepping {}, {}/{} cores\n",
                r.str(24, 12),
                r.u32(8),
                r.u32(12),
                r.u32(16),
                r.u32(4),
                r.u32(0)
            );
            let missing = r.u32(0).saturating_sub(r.u32(4));
            if missing > 0 {
                out!(
                    s,
                    "{YELLOW}Warning   {missing} of {} CPU cores not started{NORMAL}\n",
                    r.u32(0)
                );
            }
        });
        self.info(kind::MEMORY, 0, |s, mut records, _| {
            if let Some(r) = records.find(|r| r.tag == 1) {
                out!(
                    s,
                    "RAM       {} MiB usable, {} MiB free\n",
                    r.u64(0) >> 20,
                    r.u64(8) >> 20
                );
            }
        });
        let firmware_name = match firmware {
            1 => "BIOS/CSM",
            2 => "UEFI 32-bit",
            3 => "UEFI 64-bit",
            _ => "unknown",
        };
        // Toren cannot read the SecureBoot variable (no UEFI runtime
        // services). The ISO's Limine is unsigned: with Secure Boot on,
        // firmware with only the default keys refuses to start it.
        let secure_boot = if firmware >= 2 {
            "not read (unsigned ISO: off or own keys)"
        } else {
            "n/a"
        };
        out!(
            self,
            "Firmware  {firmware_name}, Secure Boot {secure_boot}\n"
        );
        let mut iommu = "none";
        let iommus = self.iommu_state();
        self.info(kind::SECURITY, 0, |s, mut records, _| {
            let Some(r) = records.find(|r| r.tag == 1) else {
                return;
            };
            let bits = r.u32(0);
            let on = |i: u32| if bits & (1 << i) != 0 { "+" } else { "-" };
            let tier = s.t(security_tier(iommus.found(bits)));
            let meltdown = match (bits & SEC_ISOLATION != 0, bits & SEC_MELTDOWN != 0) {
                (true, _) => "isolated",
                (false, false) => "not affected",
                (false, true) => "OPEN",
            };
            let wx = if r.u64(24) == 0 && r.u64(32) == 0 {
                "ok"
            } else {
                "VIOLATED"
            };
            out!(
                s,
                "Security  {tier}; NX{} WP{} SMEP{} SMAP{} UMIP{} RDRAND{} W^X {wx}; Meltdown: {meltdown}\n",
                on(0),
                on(1),
                on(2),
                on(3),
                on(4),
                on(5)
            );
            if bits & SEC_DMAR != 0 {
                iommu = "DMAR";
            } else if bits & SEC_IVRS != 0 {
                iommu = "IVRS";
            }
        });
        self.info(kind::ACPI, 0, |s, mut records, _| {
            let tables = records.find(|r| r.tag == 1).map_or(0, |r| r.u32(4));
            out!(s, "ACPI      {tables} tables, IOMMU table: {iommu}\n");
        });
        if iommu == "none" {
            // The firmware makes no table when its setup has the IOMMU off.
            out!(
                self,
                "IOMMU     none found: not in this computer, or off in its firmware setup\n"
            );
        }
        self.info(kind::IOMMU, 0, |s, records, _| s.hwinfo_iommu(records));
        self.info(kind::PCI, 0, |s, records, cut| s.hwinfo_pci(records, cut));
        self.info(kind::SKIPPED, 0, |s, records, _| {
            for r in records {
                match r.tag {
                    1 if r.u64(0) > 0 => {
                        out!(
                            s,
                            "{YELLOW}Warning   {} more kinds of data skipped{NORMAL}\n",
                            r.u64(0)
                        );
                    }
                    2 => out!(
                        s,
                        "{YELLOW}Warning   {}: {} of {} used ({}){NORMAL}\n",
                        r.str(16, 32),
                        r.u64(8),
                        r.u64(0),
                        r.str(48, 48)
                    ),
                    _ => {}
                }
            }
        });
        match screen {
            (0, _) | (_, 0) => out!(self, "Screen    none\n"),
            (w, h) => out!(self, "Screen    {w}x{h}\n"),
        }
        out!(self, "Disks\n");
        self.file_command("lsblk --short");
    }

    /// What the IOMMUs do together, and how many accesses they have stopped.
    fn iommu_state(&mut self) -> Iommus {
        let mut answer = Iommus {
            memory: Iommu::Missing,
            interrupts: Iommu::Missing,
            stopped: 0,
            card: None,
        };
        self.info(kind::IOMMU, 0, |_, mut records, _| {
            let (mut units, mut on, mut interrupts) = (0, 0, 0);
            for r in records.clone().filter(|r| r.tag == 2) {
                units += 1;
                on += u32::from(r.u8(7) == 1);
                interrupts += u32::from(r.u32(44) == 1);
            }
            let state = |on| match on {
                _ if units == 0 => Iommu::Missing,
                0 => Iommu::Off,
                on if on == units => Iommu::On,
                _ => Iommu::Partly,
            };
            answer = Iommus {
                memory: state(on),
                interrupts: state(interrupts),
                stopped: records.find(|r| r.tag == 1).map_or(0, |r| r.u64(8)),
                card: None,
            };
        });
        // `EXPOSED`: the first two reach all memory.
        self.info(kind::PCI, 0, |_, records, _| {
            answer.card = records
                .filter(|r| r.tag == 2 && r.u8(6) == 0 && r.u8(7) == 3 && r.u64(24) != 0)
                .map(|r| matches!(r.u64(24) as u32, 1 | 2))
                .max();
        });
        answer
    }

    /// What the IOMMUs can do, with the raw registers for whoever reads a photo of it.
    fn hwinfo_iommu(&mut self, records: Records<'_>) {
        let Some(summary) = records.clone().find(|r| r.tag == 1) else {
            return;
        };
        let intel = summary.u32(0) == 1;
        let flags = summary.u32(4);
        out!(
            self,
            "IOMMU     {}, {} of {} unit(s) on, {} reserved range(s), {} KiB tables{}{}\n",
            if intel { "Intel VT-d" } else { "AMD-Vi" },
            records
                .clone()
                .filter(|r| r.tag == 2 && r.u8(7) == 1)
                .count(),
            records.clone().filter(|r| r.tag == 2).count(),
            records.clone().filter(|r| r.tag == 3).count(),
            summary.u64(16) * 4,
            if intel && flags & 1 == 0 {
                ", no interrupt remapping"
            } else {
                ""
            },
            if flags & 2 != 0 {
                ", firmware asks to leave it off"
            } else {
                ""
            }
        );
        for r in records {
            match r.tag {
                2 => {
                    out!(self, "  {:x} for ", r.u64(8));
                    match r.u8(2) {
                        0 => out!(self, "all other devices"),
                        1 => out!(self, "{:02x}:{:02x}.{}", r.u8(3), r.u8(4), r.u8(5)),
                        _ => out!(self, "listed devices"),
                    }
                    if r.u16(0) != 0 {
                        out!(self, " in segment {}", r.u16(0));
                    }
                    if r.u8(7) == 1 && r.u32(44) == 1 {
                        out!(self, " on, checks interrupts");
                    } else if r.u8(7) == 1 {
                        let why = r.str(48, 48);
                        out!(self, " on, {YELLOW}interrupts not checked: {why}{NORMAL}");
                    } else {
                        out!(self, " {YELLOW}off: {}{NORMAL}", r.str(48, 48));
                    }
                    let (first, second) = (r.u64(24), r.u64(32));
                    if r.u8(6) == 0 {
                        out!(self, ", {YELLOW}registers not read{NORMAL}\n");
                    } else if intel {
                        let version = r.u32(40);
                        out!(
                            self,
                            ", version {}.{}, cap {first:x} ecap {second:x}\n",
                            version >> 4 & 0xf,
                            version & 0xf
                        );
                    } else {
                        out!(self, ", features {first:x}\n");
                    }
                }
                3 => out!(self, "  reserved {:x}-{:x}\n", r.u64(0), r.u64(8)),
                _ => {}
            }
        }
    }

    /// The storage, network, USB, display and sound functions, one line each, with the
    /// driver's state. Other functions are only counted.
    fn hwinfo_pci(&mut self, records: Records<'_>, cut: bool) {
        let summary = records.clone().find(|r| r.tag == 1);
        // The summary is the last record: without it the list was cut.
        let complete = !cut && summary.is_some_and(|r| r.u32(4) != 0);
        let count = summary.map_or_else(
            || records.clone().filter(|r| r.tag == 2).count(),
            |r| r.u32(0) as usize,
        );
        out!(self, "PCI       {count} functions\n");
        if !complete {
            out!(
                self,
                "{YELLOW}Warning   PCI scan incomplete: devices may be missing from this list{NORMAL}\n"
            );
        }
        for f in records.clone().filter(|r| r.tag == 2) {
            let class = f.u32(12);
            let kind = match class >> 8 {
                0x0101 => "IDE",
                0x0104 => "RAID",
                0x0106 => "SATA",
                0x0108 => "NVMe",
                0x0c03 => match class & 0xff {
                    0x30 => "USB xHCI",
                    0x20 => "USB EHCI",
                    0x10 => "USB OHCI",
                    0x00 => "USB UHCI",
                    _ => "USB",
                },
                0x0200 => "Ethernet",
                // Wi-Fi cards report "other network controller".
                0x0280 => "Wi-Fi",
                c if c >> 8 == 0x01 => "storage",
                c if c >> 8 == 0x02 => "network",
                c if c >> 8 == 0x03 => "display",
                0x0401 | 0x0403 => "sound",
                _ => continue,
            };
            out!(
                self,
                "  {:02x}:{:02x}.{} {:04x}:{:04x} {kind:<8} ",
                f.u8(2),
                f.u8(3),
                f.u8(4),
                f.u16(8),
                f.u16(10)
            );
            self.hwinfo_driver(&f);
            if kind == "sound" && f.u8(7) == 3 {
                out!(
                    self,
                    "                    analogue outputs only, no sound over HDMI yet\n"
                );
            }
            // On its own line: the state is what one looks for, and terminals are narrow.
            if let Some((maker, device)) = crate::devices::name(f.u16(8), f.u16(10)) {
                out!(
                    self,
                    "{:20}{maker}{}{device}\n",
                    "",
                    if device.is_empty() { "" } else { " " }
                );
            }
            // The same address: segment, bus, device and function.
            let mut outlooks = records.clone().filter(|r| r.tag == 3);
            if matches!(class >> 16, 0x03 | 0x04)
                && let Some(o) = outlooks.find(|r| r.payload.get(..5) == f.payload.get(..5))
            {
                self.hwinfo_outlook(&o);
            }
        }
    }

    /// What lending a display or sound controller would take (ADR-0071): one line, for a photo.
    fn hwinfo_outlook(&mut self, o: &Record<'_>) {
        let has = |bit: u8| o.u8(5) & 1 << bit != 0;
        out!(self, "{:20}", "");
        if !has(6) {
            out!(self, "{YELLOW}does not answer{NORMAL}\n");
            return;
        }
        if has(3) {
            out!(self, "has the screen, ");
        }
        out!(self, "{}", if has(0) { "MSI" } else { "no MSI" });
        out!(
            self,
            ", reset: {}",
            match (has(1), has(2)) {
                (true, true) => "itself, port",
                (true, false) => "itself",
                (false, true) => "port",
                (false, false) => "none",
            }
        );
        if has(5) {
            out!(self, ", memory");
            let mut any = false;
            for size in (0..6).map(|i| o.u64(24 + 8 * i)).filter(|size| *size > 0) {
                any = true;
                match size {
                    0x10_0000.. => out!(self, " {}M", size >> 20),
                    0x400.. => out!(self, " {}K", size >> 10),
                    _ => out!(self, " {size}"),
                }
            }
            if !any {
                out!(self, " none");
            }
        } else {
            out!(self, ", memory not read");
        }
        let others = usize::from(o.u8(6));
        if !has(4) {
            out!(self, ", group unknown\n");
            return;
        }
        if others == 0 {
            out!(self, ", alone\n");
            return;
        }
        out!(self, ", with");
        for at in (0..others.min(4)).map(|i| 8 + 4 * i) {
            let (bus, device, function) = (o.u8(at), o.u8(at + 1), o.u8(at + 2));
            out!(self, " {bus:02x}:{device:02x}.{function}");
        }
        if others > 4 {
            out!(self, " and {} more", others - 4);
        }
        out!(self, "\n");
    }

    fn hwinfo_neighbour(&mut self, other: u64) {
        out!(
            self,
            " ({:04x}:{:02x}:{:02x}.{})",
            other >> 16,
            other >> 8 & 0xff,
            other >> 3 & 31,
            other & 7
        );
    }

    /// What the driver of a PCI function does, up to the end of the line.
    fn hwinfo_driver(&mut self, f: &Record<'_>) {
        let (owner, detail) = (f.u64(16), f.u64(24));
        if f.u8(6) != 0 {
            out!(self, "{}\n", name(&QUARANTINE, u64::from(f.u8(6)) - 1));
            return;
        }
        match f.u8(7) {
            1 => out!(self, "driver not started\n"),
            2 => out!(self, "no driver (firmware framebuffer)\n"),
            3 => {
                out!(self, "driver running (pid {owner})");
                if detail != 0 {
                    let why = name(&EXPOSED, u64::from(detail as u32).wrapping_sub(1));
                    out!(self, ", less protected: {why}");
                }
                if detail as u32 == 4 {
                    self.hwinfo_neighbour(detail >> 32);
                }
                out!(self, "\n");
            }
            4 => out!(self, "driver serves disk (pid {owner})\n"),
            5 => out!(self, "driver denied: {}\n", name(&CLAIM_ERRORS, detail)),
            6 => out!(self, "driver failed to start\n"),
            7 => out!(self, "driver ended\n"),
            8 => out!(self, "driver ended: no disk\n"),
            9 => out!(self, "driver ended: not ready\n"),
            10 => out!(self, "driver exited: code {detail}\n"),
            11 => {
                out!(self, "driver faulted: vector {detail} rip={:#x}", f.u64(32));
                if f.u32(48) != 0 {
                    out!(self, " addr={:#x}", f.u64(40));
                }
                out!(self, "\n");
            }
            12 => out!(self, "driver stopped: bad return address\n"),
            13 => out!(self, "driver listed its disks\n"),
            14 => {
                let why = match (detail as u32, detail >> 32) {
                    (7, step @ 1..=19) => name(&NOT_LENT_STEPS, step - 1),
                    (why, _) => name(&NOT_LENT, u64::from(why).wrapping_sub(1)),
                };
                out!(self, "not lent to the driver VM: {why}");
                if detail as u32 == 4 {
                    self.hwinfo_neighbour(detail >> 32);
                }
                out!(self, "\n");
            }
            15 => out!(
                self,
                "driver comes from Toren's releases, not started (Settings, Drivers)\n"
            ),
            _ => out!(self, "no driver\n"),
        }
    }
}

/// `Bits`, padded like a `&str` (the kernel shell's `{:<22}`).
struct Padded<'a>(Bits<'a>);

impl core::fmt::Display for Padded<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut buf = Text32::default();
        let _ = write!(buf, "{}", self.0);
        f.pad(buf.as_str())
    }
}

/// Pool flags as the kernel shell listed them: ", "-separated, nothing if
/// none.
struct ListBits<'a>(u32, &'a [&'a str]);

impl core::fmt::Display for ListBits<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut first = true;
        for (i, n) in self.1.iter().enumerate() {
            if self.0 & (1 << i) != 0 {
                if !first {
                    f.write_str(", ")?;
                }
                f.write_str(n)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// A short text kept by value (64 bytes; longer is cut).
struct Text32 {
    buf: [u8; 64],
    len: usize,
}

impl Default for Text32 {
    fn default() -> Self {
        Text32 {
            buf: [0; 64],
            len: 0,
        }
    }
}

impl Text32 {
    fn set(&mut self, s: &str) {
        self.len = 0;
        let _ = self.write_str(s);
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl Write for Text32 {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for c in s.chars() {
            let mut b = [0u8; 4];
            let e = c.encode_utf8(&mut b).as_bytes();
            let Some(dst) = self.buf.get_mut(self.len..self.len + e.len()) else {
                break;
            };
            dst.copy_from_slice(e);
            self.len += e.len();
        }
        Ok(())
    }
}

/// An event's stable code and its text, by number.
fn event(id: u32) -> (&'static str, Option<Msg>) {
    match id.checked_sub(1).and_then(|i| EVENTS.get(i as usize)) {
        Some(&(code, msg)) => (code, Some(msg)),
        None => ("UNKNOWN", None),
    }
}

enum Field<'a> {
    Number(u64),
    Address(u64),
    Text(&'a str),
}

struct EventField<'a> {
    key: &'static str,
    value: Field<'a>,
}

/// The fields of an event record.
fn fields<'a>(r: &Record<'a>) -> impl Iterator<Item = EventField<'a>> {
    let r = *r;
    // Six is the most that the kernel has room for (`event::MAX_FIELDS`).
    (0..usize::from(r.u16(6)).min(6)).map(move |i| {
        let at = 24 + 32 * i;
        let key = name(&EVENT_KEYS, u64::from(r.u16(at)).wrapping_sub(1));
        let value = match r.u16(at + 2) {
            2 => Field::Address(r.u64(at + 8)),
            3 => {
                let len = (r.u32(at + 4) as usize).min(24);
                Field::Text(r.str(at + 8, len))
            }
            _ => Field::Number(r.u64(at + 8)),
        };
        EventField { key, value }
    })
}
