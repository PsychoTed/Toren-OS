//! aarch64 (ARM64): QEMU `virt`, then the Raspberry Pi 5 (docs/AARCH64.md).
//!
//! Several cores, with the kernel's own page tables, interrupts, a timer and threads,
//! and programs in EL0.
//!
//! **Exception level.** Limine enters in EL2 when the firmware runs there and the
//! CPU has the Virtualization Host Extensions (the Pi 5 does), else in EL1. With
//! those extensions the `*_EL1` registers mean EL2's own, so the same code runs
//! in both, and the hypervisor (ADR-0044) can later work without a switch.

pub mod context;
mod exceptions;
mod fdt;
mod gic;
pub(super) mod msi;
pub mod paging;
mod platform;
mod psci;
mod rng;
pub(super) mod rp1;
mod rp1_net;
mod sd;
mod serial;
pub mod smp;
mod timer;

use super::{DateTime, Key, Protection, Security};
use crate::mm::{MapFlags, map_phys};
use core::arch::asm;

pub const NAME: &str = "aarch64";
/// Kernel stacks that exist after boot: on the first core (the kernel's and the idle thread's;
/// the fault stack is static) and on each of the others.
pub const BOOT_STACKS: (usize, usize) = (2, 2);
/// What the fault report calls an undefined instruction (exception class 0, "unknown reason").
pub const UNDEFINED_INSTRUCTION: u64 = 0;
/// What a program's process status calls an access to memory it may not use (a data abort from EL0).
pub const PAGE_FAULT: u8 = 0x24;
/// The same, for running code from it (an instruction abort).
#[cfg(feature = "selftest")]
pub const EXECUTE_FAULT: u8 = 0x20;
pub use exceptions::class_name as exception_name;

/// Read a 32-bit device register.
///
/// # Safety
/// `at` is a device register, mapped as device memory.
unsafe fn read32(at: u64) -> u32 {
    let v: u32;
    // SAFETY: the caller's promise. A plain load, which hypervisors can emulate.
    unsafe { asm!("ldr {:w}, [{}]", out(reg) v, in(reg) at, options(nostack, preserves_flags)) };
    v
}

/// Write a 32-bit device register, after all earlier writes to memory.
///
/// # Safety
/// As `read32`, and the write must be right for the device.
unsafe fn write32(at: u64, v: u32) {
    // SAFETY: the caller's promise.
    unsafe { asm!("dsb st", "str {:w}, [{}]", in(reg) v, in(reg) at, options(nostack, preserves_flags)) };
}

/// Does the kernel run in EL2 (with the Virtualization Host Extensions)?
fn in_el2() -> bool {
    let el: u64;
    // SAFETY: reads the current exception level.
    unsafe { asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack, preserves_flags)) };
    el >> 2 & 3 == 2
}

/// What every core sets first: interrupts masked, its own stack register, FP and SIMD on.
fn init_cpu() {
    const CPACR_FP_ON: u64 = 0b11 << 20;
    // SAFETY: Limine may enter with SP_EL0 as the stack. Interrupts come on
    // the exception level's own, so go on with the same stack there. FP and
    // SIMD are on for programs, and `fpu` switches their registers; the kernel
    // is built without such code.
    unsafe {
        asm!("msr daifset, #0xf", "mov {t}, sp", "msr spsel, #1", "mov sp, {t}", "msr cpacr_el1, {fp}", "isb", t = out(reg) _, fp = in(reg) CPACR_FP_ON, options(preserves_flags));
    }
}

/// Early init: our own stack register and fault handler, then the device tree
/// and the serial port, so that whatever fails next can be seen.
pub fn init() {
    init_cpu();
    smp::init_first(exceptions::fault_stack());
    exceptions::init();
    if let Some(uart) = platform::init().uart {
        paging::early_serial(uart.base);
    }
}

/// Late init, with memory management: the interrupt controller and the timer.
pub fn init_late(_acpi: &crate::acpi::Info, trace: bool, _skip_ps2: bool) {
    let p = platform::get();
    let (Some((distributor, cpu)), Some(timer_irq)) = (p.gic, p.timer_irq) else {
        panic!("The device tree describes no GICv2 interrupt controller or no timer");
    };
    let map = |phys, size| map_phys(phys, size, MapFlags::MMIO).expect("cannot map the interrupt controller") as u64;
    // SAFETY: the windows the device tree gives for the controller, mapped for good.
    unsafe { gic::init(map(distributor, gic::DISTRIBUTOR_SIZE), map(cpu, gic::CPU_INTERFACE_SIZE)) };
    if let Some(frame) = p.msi {
        // SAFETY: as above.
        let usable = unsafe { msi::init(frame, map(frame, msi::FRAME_SIZE)) };
        if !usable {
            crate::println!("Interrupts: the GICv2m frame at {frame:#x} is not usable, so PCI drivers get no interrupts");
        }
    }
    if let Some(at) = p.rng {
        // SAFETY: as above.
        unsafe { rng::init(map(at, rng::SIZE)) };
    }
    smp::init_interrupts();
    start_timer();
    if let Some(irq) = p.uart.and_then(|u| u.irq) {
        serial::enable_irq();
        gic::enable(irq);
    }
    if trace {
        crate::println!("Boot: EL{}, GIC {distributor:#x}, timer interrupt {timer_irq}, {} Hz", if in_el2() { 2 } else { 1 }, timer::frequency());
    }
    // SError too, from here on: there is a console to report it on.
    // SAFETY: the vectors, the controller and the timer are ready.
    unsafe { asm!("msr daifclr, #7", options(nostack, preserves_flags)) };
}

/// This core's own timer interrupts.
fn start_timer() {
    if let Some(irq) = platform::get().timer_irq {
        gic::enable(irq);
        timer::start();
    }
}

pub fn interrupts_enabled() -> bool {
    let daif: u64;
    // SAFETY: reads this CPU's masks.
    unsafe { asm!("mrs {}, daif", out(reg) daif, options(nomem, nostack, preserves_flags)) };
    daif & 1 << 7 == 0
}

/// Mask interrupts. Returns whether they were on.
pub fn interrupts_disable() -> bool {
    let was_on = interrupts_enabled();
    // SAFETY: only this CPU's masks; not `nomem`, so no access moves before it.
    unsafe { asm!("msr daifset, #3", options(nostack, preserves_flags)) };
    was_on
}

pub fn interrupts_restore(was_on: bool) {
    if was_on {
        context::enable_interrupts();
    }
}

pub fn cpu_index() -> usize {
    smp::cpu_index()
}

/// For [`crate::alarm`] alone.
pub fn set_timer(ns: u64) {
    timer::set(ns);
}

pub fn smp_poll() {
    smp::poll()
}

pub fn serial_write(byte: u8) {
    serial::write(byte)
}

/// No PS/2 on this architecture.
pub fn raw_input() -> Option<super::RawInput> {
    None
}

#[cfg(feature = "selftest")]
pub fn inject_raw_input(_raw: super::RawInput) {}

/// A key from the serial console.
pub fn poll_serial_key() -> Option<Key> {
    super::serial_keys::decode(serial::read()?)
}

/// Nanoseconds since reset, from the generic timer (`time::ticks`, DOS-222).
pub fn monotonic_ns() -> u64 {
    timer::monotonic_ns()
}

/// Not offered to programs yet.
pub fn user_counter() -> Option<[u64; 2]> {
    None
}

/// The kernel stack of the program that runs next on this core.
pub fn set_kernel_stack(top: u64) {
    user::KERNEL_STACK[cpu_index()].store(top, core::sync::atomic::Ordering::Relaxed);
}

/// The thread pointer (TPIDR_EL0). There is no second one. A program can also set it itself,
/// so a switch keeps the register's value with the FP/SIMD state (`fpu`).
pub fn set_user_tls(base: u64, _second: u64) {
    // SAFETY: a register that only programs use.
    unsafe { asm!("msr tpidr_el0, {}", in(reg) base, options(nomem, nostack, preserves_flags)) };
}

pub mod fpu;
pub mod user;

/// Sleep until the next interrupt, and take it. A pending interrupt ends `wfi`
/// even while masked, so none can slip in between the caller's check and the sleep.
pub fn wait_for_interrupt() {
    // SAFETY: sleeps, then turns interrupts on, which is what callers ask for.
    unsafe { asm!("dsb sy", "wfi", "msr daifclr, #3", options(nostack, preserves_flags)) };
}

pub fn halt() -> ! {
    loop {
        // SAFETY: masks interrupts for good and sleeps.
        unsafe { asm!("msr daifset, #0xf", "wfi", options(nomem, nostack)) };
    }
}

/// Write `len` bytes of the picture from the CPU's cache to memory, where the display controller
/// reads them. Only the boot loader's tables may map the picture as ordinary cached memory (U-Boot
/// does on the Raspberry Pi, and Limine keeps it): without this, what the kernel draws before
/// `paging::init`, its first failures above all, never shows.
pub fn show_pixels(from: *const u8, len: usize) {
    if paging::own_tables() || len == 0 {
        return;
    }
    clean_cache(from as usize, len);
}

/// Write the range back to memory and drop it from the caches.
fn clean_cache(from: usize, len: usize) {
    let ctr: u64;
    // SAFETY: reads an identification register.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    let line = 4usize << (ctr >> 16 & 0xf);
    let end = from + len;
    let mut at = from & !(line - 1);
    // SAFETY: cache maintenance on memory that is mapped changes no data.
    unsafe {
        while at < end {
            asm!("dc civac, {}", in(reg) at, options(nostack, preserves_flags));
            at += line;
        }
        asm!("dsb sy", options(nostack, preserves_flags));
    }
}

/// End QEMU with `code` through semihosting (test mode only; `-semihosting`).
pub fn exit_emulator(code: u8) {
    const SYS_EXIT: u64 = 0x18;
    const APPLICATION_EXIT: u64 = 0x2_0026;
    let block = [APPLICATION_EXIT, u64::from(code)];
    // SAFETY: the semihosting call reads the block. Without an emulator that
    // answers it is an undefined instruction, which test mode reports.
    unsafe { asm!("hlt #0xf000", inout("x0") SYS_EXIT => _, in("x1") &block, options(nostack)) };
}

/// Where PCI configuration space is.
pub(super) fn pci_host() -> super::pci::Mcfg {
    platform::get().pci.unwrap_or(super::pci::Mcfg::EMPTY)
}

/// What to do without a PCI host. An error says why there is no controller.
pub(super) fn no_pci_host() -> Result<(), &'static str> {
    let card = sd::init().is_some();
    if card {
        msi::poll_instead();
    }
    match rp1::init() {
        Err(why) if card => {
            crate::skipped::note("USB controllers of the Raspberry Pi", 1, 0, why);
            Ok(())
        }
        result => result,
    }
}

/// The address by which a device reaches memory it is given. Some add to it.
pub(super) fn dma_address(device: super::pci_dma::Address, phys: u64, _bytes: u64) -> Option<u64> {
    Some(phys + super::pci::fixed_dma_offset(device))
}

/// A virtual device that goes past the IOMMU, or not. There is none here.
pub(super) fn dma_passes(_device: super::pci_dma::Address, _past: bool) {}

#[cfg(feature = "selftest")]
pub(super) fn dma_translates(_device: super::pci_dma::Address) -> bool {
    false
}

/// What a device is to write, and where, to send an interrupt: nothing checks it here.
pub(super) fn irq_message(_device: super::pci_dma::Address, message: (u64, u16)) -> Option<(u64, u16)> {
    Some(message)
}

pub(super) fn irq_silence(_device: super::pci_dma::Address) {}

/// No IOMMU is used here.
pub(super) fn dma_attach(_device: super::pci_dma::Address) -> bool {
    true
}

pub(super) fn dma_detach(_device: super::pci_dma::Address) -> super::pci::Detach {
    super::pci::Detach::Unprotected
}

/// How drivers map the memory they share with a device.
pub fn dma_cache() -> crate::mm::CacheMode {
    if super::pci::has_fixed() { crate::mm::CacheMode::WriteCombining } else { crate::mm::CacheMode::WriteBack }
}

/// Take new, zeroed DMA memory out of the caches, if devices do not see those. No one writes it
/// through the kernel's own cached mapping until the device has been reset.
pub(super) fn dma_ready(phys: u64, len: u64) {
    if super::pci::has_fixed() {
        clean_cache(crate::mm::phys_to_virt(phys) as usize, len as usize);
    }
}

/// Does the range hold registers of the interrupt controller or the serial port?
pub(super) fn platform_registers(base: u64, end: u64) -> bool {
    let p = platform::get();
    let gic = p.gic.map(|(d, c)| [(d, gic::DISTRIBUTOR_SIZE), (c, gic::CPU_INTERFACE_SIZE)]);
    let others = [p.msi.map(|m| (m, msi::FRAME_SIZE)), p.uart.map(|u| (u.base, crate::mm::PAGE_SIZE)),
        p.pi_pcie.map(|at| (at, rp1::HOST_SIZE)), p.rng.map(|at| (at & !(crate::mm::PAGE_SIZE - 1), rng::SIZE))];
    gic.into_iter().flatten().chain(others.into_iter().flatten()).any(|(at, size)| at < end && base < at + size)
}

/// Stop every user-space driver's device (DMA and interrupts off) before power-off or restart.
pub fn stop_drivers() {
    super::pci::stop_drivers();
}

pub fn reboot() -> ! {
    crate::println!("Restart: firmware (PSCI)");
    psci::reset();
    crate::println!("Restart failed: turn the computer off and on.");
    halt()
}

pub fn poweroff() -> ! {
    crate::println!("Power off: firmware (PSCI)");
    psci::power_off();
    crate::println!("Power off failed: it is now safe to turn the computer off.");
    halt()
}

/// No clock driver yet.
pub fn rtc() -> Option<DateTime> {
    None
}

pub fn cpu_model(buf: &mut [u8; 48]) -> &str {
    use core::fmt::Write;
    let midr: u64;
    // SAFETY: reads an identification register.
    unsafe { asm!("mrs {}, midr_el1", out(reg) midr, options(nomem, nostack, preserves_flags)) };
    let (maker, part) = (midr >> 24 & 0xff, midr >> 4 & 0xfff);
    let name = match (maker, part) {
        (0x41, 0xd03) => "Cortex-A53",
        (0x41, 0xd08) => "Cortex-A72",
        (0x41, 0xd0b) => "Cortex-A76",
        _ => "ARM64",
    };
    struct Text<'a>(&'a mut [u8; 48], usize);
    impl Write for Text<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let end = self.1 + s.len();
            self.0.get_mut(self.1..end).ok_or(core::fmt::Error)?.copy_from_slice(s.as_bytes());
            self.1 = end;
            Ok(())
        }
    }
    let mut t = Text(buf, 0);
    let _ = write!(t, "{name} r{}p{}", midr >> 20 & 0xf, midr & 0xf);
    let Text(buf, len) = t;
    core::str::from_utf8(&buf[..len]).unwrap_or("?")
}

pub fn trigger_exception() {
    // SAFETY: an undefined instruction, on purpose (`crash ud`).
    unsafe { asm!("udf #0") };
}

pub fn switch_stack(top: u64, f: extern "C" fn() -> !) -> ! {
    // SAFETY: a new, mapped stack, and `f` never returns to the old one.
    unsafe { asm!("mov sp, {0}", "mov x29, xzr", "mov x30, xzr", "br {1}", in(reg) top, in(reg) f, options(noreturn)) }
}

/// For the layout of the kernel's own memory: the firmware's `kaslr-seed` mixed
/// with the counter (SplitMix64). Not for keys; see `crate::entropy`.
pub fn random_u64() -> u64 {
    let mut z = platform::get().seed ^ timer::count().wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z >> 31
}

/// The Cortex-A76 has no RNDR. The Pi 5's chip has a generator of its own, QEMU `virt` none. A
/// whole seed is worth a wait for the generator to warm up; one more word is not.
pub fn hw_seed(out: &mut [u64]) -> usize {
    rng::fill(out, if out.len() > 1 { 500_000_000 } else { 200_000 })
}

/// The virtual counter, for timing jitter in `crate::entropy`.
pub fn cycle_counter() -> u64 {
    timer::count()
}

pub fn read_fault_address() -> u64 {
    let far: u64;
    // SAFETY: reads the last fault's address.
    unsafe { asm!("mrs {}, far_el1", out(reg) far, options(nomem, nostack, preserves_flags)) };
    far
}

/// The CPU has "privileged access never" (ARMv8.1): the kernel cannot touch
/// user memory by mistake, as SMAP on x86.
fn has_pan() -> bool {
    let mmfr1: u64;
    // SAFETY: reads an identification register.
    unsafe { asm!("mrs {}, id_aa64mmfr1_el1", out(reg) mmfr1, options(nomem, nostack, preserves_flags)) };
    mmfr1 >> 20 & 0xf != 0
}

/// Called once the kernel's own tables are in use, where nothing is both
/// writable and executable.
fn enable_protections() {
    const WXN: u64 = 1 << 19;
    const SPAN: u64 = 1 << 23;
    // What programs may do: ask for the cache line size (UCT) and zero a line at a time
    // (DZE), as compilers and `memset` expect. Not mask interrupts or maintain caches.
    const UMA: u64 = 1 << 9;
    // The stack pointer must be aligned, here (SA) and in programs (SA0).
    const STACK_ALIGNMENT: u64 = 0b11 << 3;
    const DZE: u64 = 1 << 14;
    const UCT: u64 = 1 << 15;
    const UCI: u64 = 1 << 26;
    // Of the timers, the virtual counter alone (EL0VCTEN).
    const COUNTER_ONLY: u64 = 1 << 1;
    let mut sctlr: u64;
    // SAFETY: WXN only takes away the right to run writable memory. With PAN,
    // SPAN = 0 turns it on at every exception; without PAN the bit must stay 1.
    unsafe {
        asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nomem, nostack, preserves_flags));
        asm!("msr cntkctl_el1, {}", in(reg) COUNTER_ONLY, options(nomem, nostack, preserves_flags));
        sctlr = sctlr & !(UMA | UCI) | WXN | STACK_ALIGNMENT | DZE | UCT;
        if has_pan() {
            sctlr &= !SPAN;
            // `msr pan, #1`, which the assembler only knows with ARMv8.1 on.
            asm!(".inst 0xd500419f", options(nostack, preserves_flags));
        }
        asm!("msr sctlr_el1, {}", "isb", "tlbi vmalle1", "dsb nsh", "isb", in(reg) sctlr, options(nostack, preserves_flags));
    }
}

/// Can a program read kernel memory that its tables map (CVE-2017-5754)? The CPU says no in
/// ID_AA64PFR0_EL1.CSV3. Older ones that are not affected say nothing: those are listed, as Arm's
/// advisory has them. Cortex-A75 is affected.
fn has_meltdown() -> bool {
    /// Implementer Arm; Cortex-A35, A53, A55, A57, A72 and A73.
    const NOT_AFFECTED: [u64; 6] = [0xd04, 0xd03, 0xd05, 0xd07, 0xd08, 0xd09];
    let (pfr0, midr): (u64, u64);
    // SAFETY: reads two identification registers.
    unsafe {
        asm!("mrs {}, id_aa64pfr0_el1", "mrs {}, midr_el1", out(reg) pfr0, out(reg) midr, options(nomem, nostack, preserves_flags))
    };
    pfr0 >> 60 == 0 && !(midr >> 24 & 0xff == 0x41 && NOT_AFFECTED.contains(&(midr >> 4 & 0xfff)))
}

pub fn security() -> Security {
    Security {
        nx: Protection::On,
        kernel_wp: Protection::On,
        // PXN is part of the base architecture.
        smep: Protection::On,
        smap: if has_pan() { Protection::On } else { Protection::Unsupported },
        umip: Protection::Unsupported,
        meltdown: has_meltdown(),
        isolation: false,
        threads: crate::arch::Threads { several: false, known: false, leak: false },
        has_barrier: false,
        barrier: false,
        branches: crate::arch::KernelBranches::Unknown,
        buffers: crate::arch::Buffers::Unknown,
        divider: crate::arch::Divider::Unknown,
        hw_random: rng::present(),
        mem_encryption: None,
    }
}
