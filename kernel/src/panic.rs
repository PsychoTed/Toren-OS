//! Felhantering: Rust-panik och CPU-undantag hamnar här.

use crate::console::{CONSOLE, Color};
use crate::i18n::{Msg, t};
use crate::{arch, cprint, println};

/// Kända programmeringsfel som kärnan upptäcker själv och stoppar för, i
/// stället för att fortsätta med trasigt tillstånd. Koden står i panik-
/// meddelandet och testläget jämför den.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Bug {
    /// Frivilligt trådbyte (yield, sleep) medan ett lås hålls (DOS-009).
    ScheduleWithLock = 1,
    /// En fysisk sida frigjordes som redan var ledig (DOS-008).
    FrameDoubleFree = 2,
    /// En fysisk adress som inte är en sida allokatorn delat ut (DOS-008).
    FrameInvalid = 3,
    /// Ett kärnindex utanför per-CPU-tabellerna (DOS-012).
    CpuIndexOutOfRange = 4,
    /// En obligatorisk mappning misslyckades när sidtabellerna byggdes (DOS-018).
    BootMapFailed = 5,
    /// Kontextbytets avbrottsläge rördes med avbrott påslagna (DOS-019).
    SwitchStateMisuse = 6,
}

impl Bug {
    pub fn code(self) -> &'static str {
        match self {
            Bug::ScheduleWithLock => "schedule_with_lock",
            Bug::FrameDoubleFree => "frame_double_free",
            Bug::FrameInvalid => "frame_invalid",
            Bug::CpuIndexOutOfRange => "cpu_index_out_of_range",
            Bug::BootMapFailed => "boot_map_failed",
            Bug::SwitchStateMisuse => "switch_state_misuse",
        }
    }
}

static LAST_BUG: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// Stoppa kärnan för ett upptäckt programmeringsfel.
#[track_caller]
pub fn bug(b: Bug) -> ! {
    LAST_BUG.store(b as u8, core::sync::atomic::Ordering::SeqCst);
    panic!("bug: {}", b.code())
}

/// Som `bug`, med en förklaring (t.ex. vilken adress som inte gick att mappa).
#[track_caller]
pub fn bug_with(b: Bug, detail: core::fmt::Arguments) -> ! {
    LAST_BUG.store(b as u8, core::sync::atomic::Ordering::SeqCst);
    panic!("bug: {}: {}", b.code(), detail)
}

/// Felet som `bug` stoppade för, om något.
pub fn last_bug() -> Option<Bug> {
    match LAST_BUG.load(core::sync::atomic::Ordering::SeqCst) {
        1 => Some(Bug::ScheduleWithLock),
        2 => Some(Bug::FrameDoubleFree),
        3 => Some(Bug::FrameInvalid),
        4 => Some(Bug::CpuIndexOutOfRange),
        5 => Some(Bug::BootMapFailed),
        6 => Some(Bug::SwitchStateMisuse),
        _ => None,
    }
}

fn take_console() {
    // Vi kan ha kraschat mitt i en utskrift.
    unsafe { CONSOLE.force_unlock() };
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    {
        use crate::event::{Event, EventId, Key, Severity};
        let mut ev = Event::new(EventId::KernelPanic, Severity::Fatal);
        if let Some(loc) = info.location() {
            // Filnamnet utan katalog, så att det får plats i händelsen.
            let file = loc.file().rsplit('/').next().unwrap_or("");
            ev = ev.with(Key::File, file).with(Key::Line, loc.line() as u64);
        }
        ev.emit();
    }
    crate::test::on_panic(info);
    take_console();
    println!();
    cprint!(Color::Red, "{}\n", t(Msg::KernelPanic));
    println!("{}", info);
    println!("{}", t(Msg::Halted));
    arch::halt()
}

#[cfg(target_arch = "x86_64")]
// Tekniska namn enligt Intels manual. Avsiktligt oöversatta: de ska gå att söka på.
const EXCEPTIONS: [&str; 32] = [
    "#DE Divide error", "#DB Debug", "NMI", "#BP Breakpoint", "#OF Overflow", "#BR Bound range",
    "#UD Invalid opcode", "#NM Device not available", "#DF Double fault", "Coprocessor segment overrun",
    "#TS Invalid TSS", "#NP Segment not present", "#SS Stack fault", "#GP General protection", "#PF Page fault",
    "Reserved", "#MF x87 FP error", "#AC Alignment check", "#MC Machine check", "#XM SIMD FP",
    "#VE Virtualization", "#CP Control protection", "Reserved", "Reserved", "Reserved",
    "Reserved", "Reserved", "Reserved", "#HV Hypervisor injection", "#VC VMM communication",
    "#SX Security", "Reserved",
];

/// Förklara ett sidfel i klartext. Felkodens bitar: 0 = sidan fanns,
/// 1 = skrivning, 4 = instruktionshämtning.
#[cfg(target_arch = "x86_64")]
fn fault_reason(vector: u64, err: u64, addr: u64) -> Msg {
    if crate::mm::stack::is_guard(addr) {
        return Msg::FaultGuardStack;
    }
    if crate::mm::heap::is_guard(addr) {
        return Msg::FaultGuardHeap;
    }
    if vector == 8 {
        return Msg::FaultOther;
    }
    let present = err & 1 != 0;
    if !present {
        return if addr < 0x1000 { Msg::FaultNull } else { Msg::FaultNotMapped };
    }
    if err & 0x10 != 0 {
        Msg::FaultExec
    } else if err & 0x02 != 0 {
        Msg::FaultWrite
    } else {
        Msg::FaultOther
    }
}

/// Anropas från assembler-stubben i `arch::x86_64::idt`.
#[cfg(target_arch = "x86_64")]
pub extern "C" fn exception(f: &arch::idt::Frame) -> ! {
    take_console();
    let name = EXCEPTIONS.get(f.vector as usize).copied().unwrap_or("?");
    let fault = (f.vector == 14 || f.vector == 8).then(|| {
        let addr = arch::read_fault_address();
        (addr, fault_reason(f.vector, f.error, addr))
    });
    {
        use crate::event::{Event, EventId, Key, Severity};
        let mut ev = Event::new(EventId::CpuException, Severity::Fatal).with(Key::Vector, f.vector).addr(Key::Rip, f.rip);
        if let Some((addr, reason)) = fault {
            ev = ev.addr(Key::Address, addr).with(Key::Reason, crate::selftest::reason_code(reason));
        }
        ev.emit();
    }
    println!();
    cprint!(Color::Red, "{} {}: {} ***\n", t(Msg::CpuException), f.vector, name);
    println!("RIP={:#018x}  CS={:#x}  RFLAGS={:#x}  {}={:#x}", f.rip, f.cs, f.rflags, t(Msg::ErrorCode), f.error);
    println!("RSP={:#018x}  RBP={:#018x}", f.rsp, f.rbp);
    println!("RAX={:#018x}  RBX={:#018x}  RCX={:#018x}", f.rax, f.rbx, f.rcx);
    println!("RDX={:#018x}  RSI={:#018x}  RDI={:#018x}", f.rdx, f.rsi, f.rdi);
    if let Some((addr, reason)) = fault {
        println!("{} {:#018x}", t(Msg::PageFaultAddr), addr);
        cprint!(Color::Yellow, "{}\n", t(reason));
        crate::test::on_exception(f.vector, Some(reason));
    }
    crate::test::on_exception(f.vector, None);
    println!("{}", t(Msg::Halted));
    arch::halt()
}
