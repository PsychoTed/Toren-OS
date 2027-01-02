//! x86_64 (PC, QEMU q35/i440fx).

mod apic;
pub use apic::timer_calibration;
#[cfg(feature = "selftest")]
pub use apic::{cores_behind, set_test_source, test_cpuid_reference, test_timer_consensus, tsc_per_ms as apic_tsc_per_ms};
mod clock_speed;
mod cmos;
pub mod compat;
pub mod context;
pub(crate) mod cpu;
pub mod fpu;
pub mod gdt;
pub mod idt;
pub(crate) mod iommu;
pub(crate) mod isolation;
mod irq;
mod keyboard;
pub mod paging;
#[cfg(feature = "selftest")]
pub mod rest;
pub mod smp;
pub(super) mod irq_line;
pub(super) mod msi;
mod port;
mod serial;
pub mod user;

use super::{DateTime, Key, Protection, Security, ring};

pub const NAME: &str = "x86_64";
/// Kernel stacks that exist after boot: on the first core (the kernel's, the idle thread's,
/// three IST stacks: double fault, NMI, machine check, and the entry page, `gdt`) and on each of the
/// others (start stack, three IST stacks and entry page). The test mode checks them.
pub const BOOT_STACKS: (usize, usize) = (6, 5);
/// What the fault report calls an undefined instruction (vector 6, #UD).
pub const UNDEFINED_INSTRUCTION: u64 = 6;
/// What a program's process status calls an access to memory it may not use (#PF).
#[cfg(feature = "selftest")]
pub const PAGE_FAULT: u8 = 14;
/// The same, for running code from it.
#[cfg(feature = "selftest")]
pub const EXECUTE_FAULT: u8 = PAGE_FAULT;

/// Tidig init: inga avbrott, seriell port, egen GDT/TSS och undantagstabell.
pub fn init() {
    unsafe { core::arch::asm!("cli") };
    serial::init();
    gdt::init();
    smp::init_bsp();
    idt::init();
}

/// Sen init, när minneshanteringen finns: egen stack för dubbelfel,
/// APIC, timer och avbrott från tangentbord och seriell port.
pub fn init_late(acpi: &crate::acpi::Info, trace: bool, skip_ps2: bool) {
    let ist = core::array::from_fn(|_| {
        crate::mm::stack::alloc(smp::IST_PAGES).expect("no IST stack (double fault, NMI, machine check)").leak()
    });
    let entry = crate::mm::stack::alloc(1).expect("no entry page").leak();
    paging::expose_entry();
    for top in ist.into_iter().chain([entry]) {
        paging::expose_stack(top);
    }
    gdt::init_cpu(0, entry, ist);
    isolation::init_cpu(entry);
    idt::use_ist();
    // The first CPU decides, so it always agrees.
    let _ = user::init_cpu(true);
    crate::println!("Boot: {}", match cpu::vector_state() {
        cpu::VectorState::On { .. } => "programs may use AVX",
        cpu::VectorState::Missing => "the processor has no AVX",
        cpu::VectorState::Leaks => "AVX is off: this processor leaks its registers until its firmware is updated",
    });
    irq::install();
    apic::init(acpi, trace);
    clock_speed::start(0);
    if skip_ps2 {
        keyboard::disable();
        crate::println!("Boot: PS/2 skipped (nops2)");
    } else {
        if trace { crate::println!("Boot: PS/2 setup begin"); }
        match keyboard::enable_irq() {
            Ok(()) => {
                if trace { crate::println!("Boot: I/O APIC PS/2 routes begin"); }
                apic::route_ps2(acpi);
                if trace { crate::println!("Boot: I/O APIC PS/2 routes done"); }
            }
            Err(error) => {
                keyboard::disable();
                crate::println!("Boot: PS/2 disabled: {error}");
            }
        }
        if trace { crate::println!("Boot: PS/2 setup done"); }
    }
    if trace { crate::println!("Boot: serial IRQ setup begin"); }
    serial::enable_irq();
    if trace { crate::println!("Boot: enabling interrupts"); }
    unsafe { core::arch::asm!("sti") };
    if trace { crate::println!("Boot: interrupts enabled"); }
}

/// Kärnstacken för avbrott och systemanrop i användarläge (schemaläggaren,
/// före varje trådbyte).
#[inline]
pub fn set_kernel_stack(top: u64) {
    user::set_kernel_stack(top)
}

/// The user thread's FS/GS base (see `user::set_user_tls`).
pub fn set_user_tls(fs: u64, gs: u64) {
    user::set_user_tls(fs, gs)
}

/// Monoton tid i nanosekunder sedan start (TSC; 0 innan den mätts).
pub fn monotonic_ns() -> u64 {
    apic::monotonic_ns()
}

pub use apic::user_counter;
pub use clock_speed::speeds;
#[cfg(feature = "selftest")]
pub use clock_speed::{compare as compare_speeds, test as test_clock_speed};

/// The boot loader's tables never have the picture as cached memory here.
#[inline(always)]
pub fn show_pixels(_from: *const u8, _len: usize) {}

pub(super) use iommu::{address as dma_address, attach as dma_attach, detach as dma_detach, passes as dma_passes};
pub(super) use iommu::{message as irq_message, silence as irq_silence};
#[cfg(feature = "selftest")]
pub(super) use iommu::translates as dma_translates;

/// Devices see the CPU's caches.

#[inline]
pub fn dma_cache() -> crate::mm::CacheMode {
    crate::mm::CacheMode::WriteBack
}

#[inline]
pub(super) fn dma_ready(_phys: u64, _len: u64) {}

/// Sov tills nästa avbrott (tangent, timer). `sti; hlt` i följd är atomiskt:
/// ett avbrott kan inte smita in mellan kontrollen och sömnen.
pub fn wait_for_interrupt() {
    if smp::clears_before_sleep() {
        // No interrupt in between leaves anything new: one that comes now wakes the CPU from `hlt` at once.
        // SAFETY: `hlt` below turns them on again.
        unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
        cpu::clear_buffers();
    }
    #[cfg(feature = "selftest")]
    if rest::deep() {
        return;
    }
    unsafe { core::arch::asm!("sti; hlt", options(nomem, nostack)) };
}

/// For [`crate::alarm`] alone.
pub fn set_timer(ns: u64) {
    apic::set_timer(ns);
}

/// Den här CPU:ns index (0 = den som startade). Se `smp::cpu_index`.
#[inline]
pub fn cpu_index() -> usize {
    smp::cpu_index()
}

/// Är avbrotten påslagna?
pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe { core::arch::asm!("pushfq; pop {}", out(reg) flags, options(nomem, preserves_flags)) };
    flags & 0x200 != 0
}

/// Hantera väntande förfrågningar från andra kärnor (TLB-shootdown). Anropas
/// från väntslingor som kör med avbrott avstängda (låsen).
#[inline]
pub fn smp_poll() {
    smp::poll()
}

/// Stäng av avbrott. Returnerar om de var påslagna innan.
#[inline]
pub fn interrupts_disable() -> bool {
    let flags: u64;
    // Ingen `nomem`: kompilatorn får inte flytta minnesåtkomster förbi `cli`.
    unsafe { core::arch::asm!("pushfq; pop {}; cli", out(reg) flags) };
    flags & 0x200 != 0
}

/// Slå på avbrott igen om de var påslagna (värdet från `interrupts_disable`).
///
/// `sti` verkar först efter nästa instruktion. Följde `ret` direkt och sedan
/// nästa låsets `cli` blev fönstret för väntande avbrott så litet att QEMU
/// (som bara tittar efter avbrott mellan översatta block) nästan aldrig
/// levererade timern: stresstestet gick 25 gånger långsammare i realtid och
/// alla kärnor fick ca 4 timeravbrott per sekund i stället för 100. `nop`
/// efter `sti` ger ett säkert fönster (samma mönster som Linux `sti; nop`
/// i väntslingor). Mätt: 4 s mot 70-140 s.
pub fn interrupts_restore(was_on: bool) {
    if was_on {
        unsafe { core::arch::asm!("sti", "nop", options(nomem, nostack)) };
    }
}

/// Byt till en ny stack och fortsätt i `f`. Kommer aldrig tillbaka.
pub fn switch_stack(top: u64, f: extern "C" fn() -> !) -> ! {
    unsafe {
        core::arch::asm!("mov rsp, {0}", "xor ebp, ebp", "call {1}", "ud2", in(reg) top, in(reg) f, options(noreturn))
    }
}

pub fn random_u64() -> u64 {
    cpu::random_u64()
}

/// Hardware seed words for `crate::entropy` (RDSEED, else RDRAND); count filled.
pub fn hw_seed(out: &mut [u64]) -> usize {
    cpu::hw_seed(out)
}

/// The cycle counter (TSC), for timing jitter in `crate::entropy`.
pub fn cycle_counter() -> u64 {
    cpu::rdtsc()
}

pub fn read_fault_address() -> u64 {
    idt::read_cr2()
}

pub fn security() -> Security {
    let p = cpu::enabled_protections();
    let on = |bit: u32| if p & bit != 0 { Protection::On } else { Protection::Unsupported };
    Security {
        nx: on(cpu::PROT_NX),
        kernel_wp: on(cpu::PROT_WP),
        smep: on(cpu::PROT_SMEP),
        smap: on(cpu::PROT_SMAP),
        umip: on(cpu::PROT_UMIP),
        meltdown: cpu::meltdown(),
        isolation: isolation::on(),
        threads: crate::arch::Threads {
            several: smp::cpus().any(|(cpu, _)| smp::siblings(cpu) != 0),
            known: cpu::topology().is_some(),
            leak: cpu::threads_leak(),
        },
        has_barrier: cpu::user_speculation_policy().ibpb,
        barrier: cpu::user_speculation_policy().ibpb && !smp::barrier_unwanted(),
        branches: cpu::kernel_branches(),
        buffers: cpu::buffers(),
        divider: cpu::divider(),
        hw_random: cpu::has_rdrand(),
        mem_encryption: if cpu::has_sme() {
            Some("AMD SME")
        } else if cpu::has_tme() {
            Some("Intel TME")
        } else {
            None
        },
    }
}

pub fn serial_write(byte: u8) {
    serial::write(byte);
}

/// One raw byte from the PS/2 keyboard or mouse (routed by `crate::input`).
pub fn raw_input() -> Option<crate::arch::RawInput> {
    keyboard::raw_input()
}

/// Self-tests: a raw input byte as if from the device.
#[cfg(feature = "selftest")]
pub fn inject_raw_input(raw: crate::arch::RawInput) {
    keyboard::inject(raw)
}

/// A key from the serial console.
pub fn poll_serial_key() -> Option<Key> {
    super::serial_keys::decode(serial::read()?)
}

pub fn halt() -> ! {
    // Stoppad kärna: ingen ska vänta på att den bekräftar TLB-shootdowns,
    // inte heller en som redan väntar (DOS-024).
    unsafe { core::arch::asm!("cli") };
    smp::go_offline();
    loop {
        unsafe { core::arch::asm!("cli; hlt") };
    }
}

/// Avsluta QEMU med en utfallskod via enheten `isa-debug-exit` på port 0xF4
/// (bara testläget, se `test.rs`). Utan enheten händer ingenting.
pub fn exit_emulator(code: u8) {
    unsafe { port::outb(0xF4, code) };
}

/// Where PCI configuration space is.
pub(super) fn pci_host() -> super::pci::Mcfg {
    crate::acpi::info().mcfg
}

/// Why `pci_host` is empty.
pub(super) fn no_pci_host() -> Result<(), &'static str> {
    Err(if crate::acpi::info().has_table(b"MCFG") { "MCFG table not usable" } else { "no MCFG table" })
}

/// Does the range hold registers of an interrupt controller, the timer or an IOMMU?
pub(super) fn platform_registers(base: u64, end: u64) -> bool {
    use crate::mm::PAGE_SIZE;
    let acpi = crate::acpi::info();
    (base < 0xfef0_0000 && 0xfec0_0000 < end)
        || [acpi.ioapic_addr, acpi.hpet.unwrap_or(0)].into_iter().any(|addr| {
            let page = addr & !(PAGE_SIZE - 1);
            page < end && base < page.saturating_add(PAGE_SIZE)
        })
        || iommu::owns(base, end)
}

/// Stop every user-space driver's device (DMA and interrupts off) before
/// power-off or restart.
pub fn stop_drivers() {
    super::pci::stop_drivers();
}

/// Restart the machine. Call `crate::power::shutdown` instead: it stops the
/// file service and the drivers first. Tries, in order, the ACPI reset
/// register, the 8042 keyboard controller, the PCI reset port `0xCF9`, and
/// a triple fault. Each method gets 100 ms before the next.
pub fn reboot() -> ! {
    let reset = crate::acpi::info().power.reset.and_then(|(register, value)| Some((map_register(register)?, value)));
    unsafe { core::arch::asm!("cli") };
    if let Some((register, value)) = reset {
        crate::println!("Restart: ACPI reset register");
        register.write8(value);
        spin_ms(100);
    }
    crate::println!("Restart: keyboard controller");
    unsafe {
        // Wait for the input buffer to empty, then pulse the reset line.
        for _ in 0..100_000 {
            if port::inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        port::outb(0x64, 0xFE);
    }
    spin_ms(100);
    crate::println!("Restart: PCI reset port");
    unsafe {
        port::outb(0xCF9, 0x02);
        spin_ms(1);
        port::outb(0xCF9, 0x06);
    }
    spin_ms(100);
    crate::println!("Restart: triple fault");
    unsafe {
        // An empty IDT and an exception: triple fault, the CPU resets.
        let null = [0u8; 10];
        core::arch::asm!("lidt [{}]; int3", in(reg) &null);
    }
    halt()
}

/// Turn the machine off (ACPI S5). Call `crate::power::shutdown` instead:
/// it stops the file service and the drivers first, which on Intel Panther
/// Point and Lynx Point also hands the USB ports back to EHCI so the
/// machine does not restart instead (DOS-124). Without S5 the CPU halts.
pub fn poweroff() -> ! {
    let power = crate::acpi::info().power;
    let sleep_control = power.sleep_control.and_then(map_register);
    if let Some((a, b)) = power.s5.filter(|_| power.can_power_off()) {
        if power.pm1a_cnt != 0 {
            acpi_mode(&power);
        }
        crate::println!("Power off: ACPI S5");
        unsafe { core::arch::asm!("cli") };
        const SLP_TYP: u16 = 7 << 10;
        const SLP_EN: u16 = 1 << 13;
        if let Some(register) = sleep_control {
            // Hardware-reduced: SLP_TYP in bits 2..5, SLP_EN is bit 5.
            register.write8((a << 2) | 1 << 5);
        } else {
            // Write SLP_TYP first, then SLP_EN, to both blocks (as ACPICA
            // does, for chipsets that need the two writes).
            let blocks = [(power.pm1a_cnt, a), (power.pm1b_cnt, b)];
            for enable in [0, SLP_EN] {
                for &(block, typ) in &blocks {
                    if block != 0 {
                        unsafe {
                            let value = port::inw(block) & !(SLP_TYP | SLP_EN);
                            port::outw(block, value | (u16::from(typ) << 10) | enable);
                        }
                    }
                }
            }
        }
        spin_ms(1000);
    }
    crate::println!("Power off failed: it is now safe to turn the computer off.");
    halt()
}

/// Switch the chipset to ACPI mode (`SCI_EN`) if the firmware left it in
/// legacy mode: some ignore `SLP_EN` until then.
fn acpi_mode(power: &crate::acpi::Power) {
    const SCI_EN: u16 = 1;
    if unsafe { port::inw(power.pm1a_cnt) } & SCI_EN != 0 || power.smi_cmd == 0 || power.acpi_enable == 0 {
        return;
    }
    unsafe { port::outb(power.smi_cmd, power.acpi_enable) };
    for _ in 0..300 {
        if unsafe { port::inw(power.pm1a_cnt) } & SCI_EN != 0 {
            return;
        }
        spin_ms(10);
    }
    crate::println!("Power off: ACPI mode did not start");
}

/// A power register, mapped while mapping may still sleep.
#[derive(Clone, Copy)]
enum Mapped {
    Port(u16),
    Mmio(*mut u8),
}

impl Mapped {
    fn write8(self, value: u8) {
        match self {
            Mapped::Port(p) => unsafe { port::outb(p, value) },
            Mapped::Mmio(p) => unsafe { core::ptr::write_volatile(p, value) },
        }
    }
}

fn map_register(register: crate::acpi::Register) -> Option<Mapped> {
    match register {
        crate::acpi::Register::Port(p) => Some(Mapped::Port(p)),
        crate::acpi::Register::Mmio(a) => crate::mm::map_phys(a, 1, crate::mm::MapFlags::MMIO).ok().map(Mapped::Mmio),
    }
}

/// Busy-wait (interrupts may be off). Before the TSC is calibrated, a
/// fixed number of port reads (about 1 us each) stands in.
fn spin_ms(ms: u64) {
    let start = monotonic_ns();
    if start == 0 {
        for _ in 0..ms * 1000 {
            unsafe { port::inb(0x80) };
        }
        return;
    }
    while monotonic_ns().saturating_sub(start) < ms * 1_000_000 {
        core::hint::spin_loop();
    }
}

pub fn rtc() -> Option<DateTime> {
    cmos::read()
}

/// Self-test `ps2_start`.
#[cfg(feature = "selftest")]
pub fn test_ps2_start() -> bool {
    keyboard::test_start()
}

/// Self-test: CMOS read retries on lock contention and RTC updates (DOS-225).
#[cfg(feature = "selftest")]
pub fn test_rtc_retry() -> bool {
    cmos::test_read_retry()
}

fn cpuid(leaf: u32) -> [u32; 4] {
    cpu::cpuid(leaf, 0)
}

pub fn cpu_model(buf: &mut [u8; 48]) -> &str {
    if cpuid(0x8000_0000)[0] >= 0x8000_0004 {
        for (i, leaf) in (0x8000_0002..=0x8000_0004u32).enumerate() {
            for (j, reg) in cpuid(leaf).iter().enumerate() {
                buf[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
            }
        }
    } else {
        let r = cpuid(0);
        for (j, reg) in [r[1], r[3], r[2]].iter().enumerate() {
            buf[j * 4..j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
        }
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(48);
    core::str::from_utf8(&buf[..end]).unwrap_or("?").trim()
}

/// CPUID vendor, family, model and stepping (leaf 1, with the extended
/// fields folded in as the SDM and APM describe), for hardware reports.
pub fn cpu_signature(vendor: &mut [u8; 12]) -> (&str, u32, u32, u32) {
    let r = cpuid(0);
    for (j, reg) in [r[1], r[3], r[2]].iter().enumerate() {
        vendor[j * 4..j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
    }
    let eax = cpuid(1)[0];
    let base_family = (eax >> 8) & 0xf;
    let family = if base_family == 0xf { base_family + ((eax >> 20) & 0xff) } else { base_family };
    let model = if base_family == 0x6 || base_family == 0xf {
        ((eax >> 4) & 0xf) | (((eax >> 16) & 0xf) << 4)
    } else {
        (eax >> 4) & 0xf
    };
    (core::str::from_utf8(vendor).unwrap_or("?"), family, model, eax & 0xf)
}

pub fn trigger_exception() {
    unsafe { core::arch::asm!("ud2") };
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_host_irq(vector: u8) {
    irq::dispatch_acknowledged(vector);
}

/// As above, and then what the interrupt entry does after it: let another thread run. With interrupts off.
#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_host_irq_and_schedule(vector: u8) {
    irq::dispatch_acknowledged(vector);
    irq::schedule_after(vector);
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_tsc_per_ms() -> u64 {
    apic::tsc_per_ms()
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_firmware_enabled() -> bool {
    const IA32_FEATURE_CONTROL: u32 = 0x3a;
    const LOCKED: u64 = 1;
    const ENABLED_OUTSIDE_SMX: u64 = 1 << 2;
    let required = LOCKED | ENABLED_OUTSIDE_SMX;
    cpu::rdmsr(IA32_FEATURE_CONTROL) & required == required
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_npt_supported() -> bool {
    use core::arch::x86_64::__cpuid;
    const SVM_FEATURES: u32 = 0x8000_000a;
    const NESTED_PAGING: u32 = 1;
    if __cpuid(0x8000_0000).eax < SVM_FEATURES {
        return false;
    }
    let features = __cpuid(SVM_FEATURES);
    // The library uses guest ASID 1.
    features.ebx > 1 && features.edx & NESTED_PAGING != 0
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_poll_host_irq() {
    irq::poll_virtual_guest_irq();
}
