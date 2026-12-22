//! x86_64 (PC, QEMU q35/i440fx).

mod apic;
pub use apic::timer_calibration;
#[cfg(feature = "selftest")]
pub use apic::{set_test_source, test_cpuid_reference, test_timer_consensus, tsc_per_ms as apic_tsc_per_ms};
mod cmos;
pub mod context;
pub(crate) mod cpu;
pub mod fpu;
pub mod gdt;
pub mod idt;
pub(crate) mod isolation;
mod irq;
mod keyboard;
pub mod paging;
pub mod smp;
pub(crate) mod pci;
pub(crate) mod pci_dma;
mod pci_irq;
mod irq_line;
mod pci_ahci;
mod pci_lpss;
mod pci_nvme;
mod pci_virtio;
mod pci_xhci;
mod port;
mod ring;
mod serial;
pub mod user;

use super::{DateTime, Key, Keymap, Protection, Security};
use core::sync::atomic::{AtomicU8, Ordering};

pub const NAME: &str = "x86_64";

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
    user::init_cpu();
    irq::install();
    apic::init(acpi, trace);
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

/// Sov tills nästa avbrott (tangent, timer). `sti; hlt` i följd är atomiskt:
/// ett avbrott kan inte smita in mellan kontrollen och sömnen.
pub fn wait_for_interrupt() {
    unsafe { core::arch::asm!("sti; hlt", options(nomem, nostack)) };
}

/// Timeravbrottens fördröjning (medel och största i µs, antal). Information.
pub fn timer_latency_us() -> Option<(u64, u64, u64)> {
    Some(apic::timer_latency_us())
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

// Liten tillståndsmaskin för escape-sekvenser och UTF-8 från seriell terminal.
static SER_STATE: AtomicU8 = AtomicU8::new(0);
static SER_UTF8: AtomicU8 = AtomicU8::new(0);

fn poll_serial() -> Option<Key> {
    let b = serial::read()?;
    match SER_STATE.load(Ordering::Relaxed) {
        1 => {
            SER_STATE.store(if b == b'[' { 2 } else { 0 }, Ordering::Relaxed);
            // The key alone could also be the start of a sequence, so it takes two.
            return (b == 0x1B).then_some(Key::Escape);
        }
        2 => {
            SER_STATE.store(0, Ordering::Relaxed);
            return match b {
                b'A' => Some(Key::Up),
                b'B' => Some(Key::Down),
                b'C' => Some(Key::Right),
                b'D' => Some(Key::Left),
                b'H' => Some(Key::Home),
                b'F' => Some(Key::End),
                b'0'..=b'9' => {
                    SER_UTF8.store(b, Ordering::Relaxed);
                    SER_STATE.store(4, Ordering::Relaxed);
                    None
                }
                _ => None,
            };
        }
        // `ESC [ digit`: up to the last character of the sequence.
        4 => {
            if matches!(b, b' '..=b'?') {
                // More than one digit: none of ours.
                SER_UTF8.store(0, Ordering::Relaxed);
                return None;
            }
            SER_STATE.store(0, Ordering::Relaxed);
            return match (b, SER_UTF8.load(Ordering::Relaxed)) {
                (b'~', b'1' | b'7') => Some(Key::Home),
                (b'~', b'4' | b'8') => Some(Key::End),
                (b'~', b'2') => Some(Key::Insert),
                (b'~', b'3') => Some(Key::Delete),
                _ => None,
            };
        }
        3 => {
            SER_STATE.store(0, Ordering::Relaxed);
            let lead = SER_UTF8.load(Ordering::Relaxed) as u32;
            let cp = ((lead & 0x1F) << 6) | (b as u32 & 0x3F);
            return char::from_u32(cp).map(Key::Char);
        }
        _ => {}
    }
    match b {
        0x1B => {
            SER_STATE.store(1, Ordering::Relaxed);
            None
        }
        0xC0..=0xDF => {
            SER_UTF8.store(b, Ordering::Relaxed);
            SER_STATE.store(3, Ordering::Relaxed);
            None
        }
        b'\r' | b'\n' => Some(Key::Enter),
        0x08 | 0x7F => Some(Key::Backspace),
        b'\t' => Some(Key::Tab),
        0x03 => Some(Key::CtrlC),
        0x04 => Some(Key::CtrlD),
        0x0C => Some(Key::CtrlL),
        0x01..=0x1A => Some(Key::Ctrl(char::from(b'a' + b - 1))),
        0x20..=0x7E => Some(Key::Char(b as char)),
        _ => None,
    }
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

/// A keyboard scancode as a console key (layout and modifiers applied).
pub fn decode_key(code: u8) -> Option<Key> {
    keyboard::decode(code)
}

/// A complete key from a keyboard driver in user space (see `decode_key`).
pub fn decode_key_event(extended: bool, code: u8) -> Option<Key> {
    keyboard::decode_event(extended, code)
}

/// A key from the serial console.
pub fn poll_serial_key() -> Option<Key> {
    poll_serial()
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

/// Stop every user-space driver's device (DMA and interrupts off) before
/// power-off or restart.
pub fn stop_drivers() {
    pci::stop_drivers();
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

pub fn set_keymap(map: Keymap) {
    keyboard::set_keymap(map);
}

pub fn keymap() -> Keymap {
    keyboard::keymap()
}

/// Whether Num Lock is on for the console's keypad (DOS-206).
pub fn num_lock() -> bool {
    keyboard::num_lock()
}

/// Self-tests: put Num Lock in a known state.
#[cfg(feature = "selftest")]
pub fn set_num_lock(on: bool) {
    keyboard::set_num_lock(on);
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
