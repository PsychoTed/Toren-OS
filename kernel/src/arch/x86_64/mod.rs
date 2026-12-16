//! x86_64 (PC, QEMU q35/i440fx).

mod apic;
pub use apic::timer_calibration;
#[cfg(feature = "selftest")]
pub use apic::{set_test_source, test_cpuid_reference, test_timer_consensus, tsc_per_ms as apic_tsc_per_ms};
mod cmos;
pub mod context;
pub(crate) mod cpu;
pub mod gdt;
pub mod idt;
mod irq;
mod keyboard;
pub mod paging;
pub mod smp;
pub(crate) mod pci;
pub(crate) mod pci_dma;
mod pci_irq;
mod pci_ahci;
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
    gdt::set_ist_bsp(ist);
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
            return None;
        }
        2 => {
            SER_STATE.store(0, Ordering::Relaxed);
            return match b {
                b'A' => Some(Key::Up),
                b'B' => Some(Key::Down),
                b'C' => Some(Key::Right),
                b'D' => Some(Key::Left),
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
        0x0C => Some(Key::CtrlL),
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

pub fn reboot() -> ! {
    unsafe {
        // Be tangentbordskretsen pulsa reset-linjen.
        for _ in 0..100_000 {
            if port::inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        port::outb(0x64, 0xFE);
        // Fungerade inte det: tom IDT + undantag = trippelfel = omstart.
        let null = [0u8; 10];
        core::arch::asm!("lidt [{}]; int3", in(reg) &null);
    }
    halt()
}

pub fn poweroff() -> ! {
    pci::shutdown_xhci();
    unsafe {
        port::outw(0x604, 0x2000); // QEMU (q35 / nyare i440fx)
        port::outw(0xB004, 0x2000); // äldre QEMU/Bochs
        port::outw(0x4004, 0x3400); // VirtualBox
    }
    halt()
}

pub fn rtc() -> Option<DateTime> {
    cmos::read()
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

pub fn trigger_exception() {
    unsafe { core::arch::asm!("ud2") };
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_host_irq(vector: u8) {
    irq::dispatch_acknowledged(vector);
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
    const FLUSH_BY_ASID: u32 = 1 << 6;
    if __cpuid(0x8000_0000).eax < SVM_FEATURES {
        return false;
    }
    let features = __cpuid(SVM_FEATURES);
    // The library uses guest ASID 1 and flushes the TLB by ASID.
    let required = NESTED_PAGING | FLUSH_BY_ASID;
    features.ebx > 1 && features.edx & required == required
}

#[cfg(feature = "hypervisor")]
pub(crate) fn virtual_guest_poll_host_irq() {
    irq::poll_virtual_guest_irq();
}
