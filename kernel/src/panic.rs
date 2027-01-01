//! Felhantering: Rust-panik och CPU-undantag hamnar här.

#[cfg(target_arch = "x86_64")]
use crate::process::UserFault;
use crate::console::{CONSOLE, Color};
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
    /// En kärna bekräftade inte en TLB-shootdown inom tidsgränsen (DOS-024).
    TlbShootdownTimeout = 7,
    /// En TLB-shootdown slutade på en annan kärna än den började (DOS-020).
    ShootdownMigrated = 8,
    /// Avsiktlig panik (testfallet `crash:panic_smp`, DOS-021).
    TestPanic = 9,
    /// En adressrymd frigjordes medan en kärna hade den laddad (0.4).
    AddressSpaceActive = 10,
    /// CR4.FSGSBASE gick inte att stänga av (DOS-029).
    FsgsbaseEnabled = 11,
    /// No reliable reference for the TSC and LAPIC timers was available.
    TimerCalibrationFailed = 12,
    /// A pinned control-register bit was missing and had to be restored.
    ControlPinLost = 13,
    /// A spawner's live-children count was given back more often than taken
    /// (ADR-0030).
    SpawnerBudget = 14,
    /// CR0, CR4 or EFER did not take the bits that user floating point needs (DOS-233).
    FpuControls = 15,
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
            Bug::TlbShootdownTimeout => "tlb_shootdown_timeout",
            Bug::ShootdownMigrated => "shootdown_migrated",
            Bug::TestPanic => "test_panic",
            Bug::AddressSpaceActive => "address_space_active",
            Bug::FsgsbaseEnabled => "fsgsbase_enabled",
            Bug::TimerCalibrationFailed => "timer_calibration_failed",
            Bug::ControlPinLost => "control_pin_lost",
            Bug::SpawnerBudget => "spawner_budget",
            Bug::FpuControls => "fpu_controls",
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
        7 => Some(Bug::TlbShootdownTimeout),
        8 => Some(Bug::ShootdownMigrated),
        9 => Some(Bug::TestPanic),
        10 => Some(Bug::AddressSpaceActive),
        11 => Some(Bug::FsgsbaseEnabled),
        12 => Some(Bug::TimerCalibrationFailed),
        13 => Some(Bug::ControlPinLost),
        14 => Some(Bug::SpawnerBudget),
        15 => Some(Bug::FpuControls),
        _ => None,
    }
}

// ---- En kärna i taget (DOS-021) ----
//
// Med flera kärnor kan en annan kärna hålla konsolens (eller vilket annat)
// lås, och skriva, när en kärna får panik. Därför:
// 1. Avbrotten stängs av, och **en** kärna väljs (`PANIC_CPU`, atomiskt).
//    En kärna som kommer efter stoppas tyst, och samma kärna en gång till
//    (panik under paniken) skriver en rad direkt på serieporten och stannar.
// 2. Den valda kärnan stoppar alla andra med NMI (kommer fram även med
//    avbrott avstängda) och väntar en begränsad tid på att de bekräftat.
// 3. Först därefter skrivs något. Händelseloggen och testläget tar inga lås
//    som kan vänta för evigt (försök med gräns, serieporten är låsfri).
//    Konsolens lås bryts **bara** om alla andra kärnor bekräftat att de
//    stoppat: då kan ingen annan använda konsolen. Annars skrivs allt bara
//    till serieporten, utan lås.
//
// Inget här beror på ett lås som en kärna som inte svarar kan hålla. Det är
// också felvägen för en TLB-shootdown som inte bekräftas (DOS-024).

const NO_CPU: usize = usize::MAX;
static PANIC_CPU: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(NO_CPU);
/// (stoppade, förväntade) kärnor, när den valda kärnan stoppat de andra.
static STOP_RESULT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Has any core started a panic? (The console then allocates nothing.)
pub fn in_progress() -> bool {
    PANIC_CPU.load(core::sync::atomic::Ordering::Acquire) != NO_CPU
}

/// Har en annan kärna än den här redan panik? (NMI-hanteraren frågar.)
pub fn other_cpu_panicking() -> bool {
    let p = PANIC_CPU.load(core::sync::atomic::Ordering::Acquire);
    p != NO_CPU && p != arch::cpu_index()
}

/// (stoppade, förväntade) andra kärnor vid den här paniken.
pub fn stop_result() -> (u32, u32) {
    let v = STOP_RESULT.load(core::sync::atomic::Ordering::Acquire);
    ((v >> 32) as u32, v as u32)
}

/// Steg 1 och 2 ovan. Kommer bara tillbaka på den kärna som valts, första
/// gången. Returnerar om alla andra kärnor bekräftat att de stoppat.
fn enter_panic() -> bool {
    use core::sync::atomic::Ordering;
    arch::interrupts_disable();
    let me = arch::cpu_index();
    match PANIC_CPU.compare_exchange(NO_CPU, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {}
        Err(p) if p == me => {
            // Panik under paniken: ingenting här är längre pålitligt.
            emergency(format_args!("\r\n*** nested panic, halted ***\r\n"));
            crate::test::on_nested_panic();
            arch::halt()
        }
        Err(_) => arch::smp::stop_this_cpu(),
    }
    let (stopped, expected) = arch::smp::stop_other_cpus();
    STOP_RESULT.store(((stopped as u64) << 32) | expected as u64, Ordering::Release);
    stopped == expected
}

/// Skriv direkt på serieporten: inga lås, ingen heap.
fn emergency(args: core::fmt::Arguments) {
    struct Raw;
    impl core::fmt::Write for Raw {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for b in s.bytes() {
                arch::serial_write(b);
            }
            Ok(())
        }
    }
    let _ = core::fmt::Write::write_fmt(&mut Raw, args);
}

/// Konsolen får användas bara om alla andra kärnor stoppat: då kan ingen
/// annan hålla eller vänta på dess lås, och det bryts. (Var det den här
/// kärnan som höll det, mitt i en utskrift, är rutnätet i värsta fall
/// halvskrivet, men ingen annan rör det samtidigt.)
fn take_console(all_stopped: bool) -> bool {
    if all_stopped {
        // SAFETY: inga andra kärnor kör (bekräftat ovan) och den här kärnan
        // kommer aldrig tillbaka till koden som höll låset.
        unsafe { CONSOLE.force_unlock() };
        // A program may own the screen (`display`): the message is drawn
        // over it.
        crate::console::unpause_for_panic();
        crate::console::boot_panic();
    }
    all_stopped
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let all_stopped = enter_panic();
    let console = take_console(all_stopped);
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
    if console {
        println!();
        cprint!(Color::Red, "{}\n", PANIC_TITLE);
        println!("{}", info);
        println!("{}", HALTED);
    } else {
        emergency(format_args!("\r\n{}\r\n{}\r\n{}\r\n", PANIC_TITLE, info, HALTED));
    }
    arch::halt()
}

/// The kernel's own panic texts: English, never translated (see
/// `FaultReason`).
const PANIC_TITLE: &str = "*** KERNEL PANIC ***";
const HALTED: &str = "The system has been halted. Restart the machine.";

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

/// The technical name of exception `vector` (DOS-202: the console line
/// for a program that faulted).
pub fn exception_name(vector: u64) -> &'static str {
    #[cfg(target_arch = "x86_64")]
    return EXCEPTIONS.get(vector as usize).copied().unwrap_or("Exception");
    #[cfg(not(target_arch = "x86_64"))]
    arch::exception_name(vector)
}

/// Why a page fault (or double fault) happened. The kernel's own panic
/// screen is English with stable codes and never goes through the
/// translation table: the table is the shell's and leaves the kernel with
/// it (ROADMAP 0.5), and a panic must not depend on more state than needed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FaultReason {
    StackGuard,
    HeapGuard,
    Null,
    NotMapped,
    ExecNx,
    UserAccess,
    UserExec,
    WriteReadonly,
    Other,
}

impl FaultReason {
    /// Stable code (events, test output; never translated).
    pub fn code(self) -> &'static str {
        match self {
            FaultReason::StackGuard => "stack_guard",
            FaultReason::HeapGuard => "heap_guard",
            FaultReason::Null => "null",
            FaultReason::NotMapped => "not_mapped",
            FaultReason::ExecNx => "exec_nx",
            FaultReason::UserAccess => "user_access",
            FaultReason::UserExec => "user_exec",
            FaultReason::WriteReadonly => "write_readonly",
            FaultReason::Other => "other",
        }
    }

    /// Explanation on the panic screen.
    pub fn text(self) -> &'static str {
        match self {
            FaultReason::StackGuard => "Cause: stack guard page hit (stack overflow)",
            FaultReason::HeapGuard => "Cause: heap guard page hit",
            FaultReason::Null => "Cause: null pointer",
            FaultReason::NotMapped => "Cause: address is not mapped",
            FaultReason::ExecNx => "Cause: tried to run memory that may not be run (NX / W^X)",
            FaultReason::UserAccess => "Cause: the kernel touched user memory directly (SMAP)",
            FaultReason::UserExec => "Cause: the kernel tried to run user memory (SMEP)",
            FaultReason::WriteReadonly => "Cause: write to read-only page (W^X / write protection)",
            FaultReason::Other => "Cause: protection violation",
        }
    }
}

/// Förklara ett sidfel i klartext. Felkodens bitar: 0 = sidan fanns,
/// 1 = skrivning, 4 = instruktionshämtning.
#[cfg(target_arch = "x86_64")]
fn fault_reason(vector: u64, err: u64, addr: u64) -> FaultReason {
    if crate::mm::stack::is_guard(addr) {
        return FaultReason::StackGuard;
    }
    if crate::mm::heap::is_guard(addr) {
        return FaultReason::HeapGuard;
    }
    if vector == 8 {
        return FaultReason::Other;
    }
    let present = err & 1 != 0;
    if !present {
        return if addr < 0x1000 { FaultReason::Null } else { FaultReason::NotMapped };
    }
    // Kärnan (U-biten 0) rörde en användarsida: SMEP (körning) eller SMAP.
    if err & 0x04 == 0 && addr < arch::paging::USER_END {
        return if err & 0x10 != 0 { FaultReason::UserExec } else { FaultReason::UserAccess };
    }
    if err & 0x10 != 0 {
        FaultReason::ExecNx
    } else if err & 0x02 != 0 {
        FaultReason::WriteReadonly
    } else {
        FaultReason::Other
    }
}

/// What the exception was, when it came from a program. Before anything else can fault.
#[cfg(target_arch = "x86_64")]
pub fn user_fault(f: &arch::idt::Frame) -> UserFault {
    let address = (f.vector == 14).then(|| {
        let addr = arch::read_fault_address();
        (addr, fault_reason(f.vector, f.error, addr).code())
    });
    UserFault { vector: f.vector, rip: f.rip, address }
}

/// Anropas från assembler-stubben i `arch::x86_64::idt`.
#[cfg(target_arch = "x86_64")]
pub extern "C" fn exception(f: &arch::idt::Frame) -> ! {
    // NMI från en kärna som har panik: stanna här, tyst (DOS-021).
    if f.vector == 2 && other_cpu_panicking() {
        arch::smp::stop_this_cpu()
    }
    arch::cpu::resume_msr(f);
    // Undantag i användarläge avslutar processen, inte kärnan. Inte för
    // vektorer med egen IST-stack (NMI 2, dubbelfel 8, maskinkontroll 18):
    // den stacken får inte lämnas genom ett trådbyte, och felen är kärnans
    // eller hårdvarans.
    if f.cs & 3 == 3 && !matches!(f.vector, 2 | 8 | 18) {
        crate::process::user_fault(user_fault(f));
    }
    // A fault on the `iretq` back to ring 3 belongs to that program too
    // (DOS-204): end it with the program's own `rip`, not the kernel's.
    if let Some(rip) = arch::user::bad_user_iret(f) {
        crate::process::user_fault(UserFault { vector: f.vector, rip, address: None });
    }
    let all_stopped = enter_panic();
    let console = take_console(all_stopped);
    let name = EXCEPTIONS.get(f.vector as usize).copied().unwrap_or("?");
    let fault = (f.vector == 14 || f.vector == 8).then(|| {
        let addr = arch::read_fault_address();
        (addr, fault_reason(f.vector, f.error, addr))
    });
    {
        use crate::event::{Event, EventId, Key, Severity};
        let mut ev = Event::new(EventId::CpuException, Severity::Fatal).with(Key::Vector, f.vector).addr(Key::Rip, f.rip);
        if let Some((addr, reason)) = fault {
            ev = ev.addr(Key::Address, addr).with(Key::Reason, reason.code());
        }
        ev.emit();
    }
    // Testläget först: det skriver bara på serieporten och avslutar QEMU.
    // Registren skrivs också där, så att ett oväntat undantag i CI går att
    // förstå utan omkörning (testloggarna går inte alltid att hämta). Kärnans
    // adress till `exception` ger KASLR-förskjutningen (jämför med `nm`).
    if crate::test::active() {
        let cr3: u64;
        // SAFETY: läser bara CR3.
        unsafe { core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
        // Ursprungligt APIC-ID via CPUID (inte via GS eller LAPIC-MMIO, som
        // kanske inte är uppsatta när felet kom).
        let apic = (core::arch::x86_64::__cpuid(1).ebx >> 24) & 0xff;
        crate::test::line(format_args!(
            "exception_regs apic={} rip={:#x} cs={:#x} rflags={:#x} err={:#x} rsp={:#x} rbp={:#x} cr3={:#x} handler={:#x}",
            apic,
            f.rip,
            f.cs,
            f.rflags,
            f.error,
            f.rsp,
            f.rbp,
            cr3,
            exception as *const () as u64
        ));
        crate::test::line(format_args!(
            "exception_regs rax={:#x} rbx={:#x} rcx={:#x} rdx={:#x} rsi={:#x} rdi={:#x} r8={:#x} r12={:#x} r13={:#x} r14={:#x} r15={:#x}",
            f.rax, f.rbx, f.rcx, f.rdx, f.rsi, f.rdi, f.r8, f.r12, f.r13, f.r14, f.r15
        ));
    }
    crate::test::on_exception(f.vector, fault.map(|(_, r)| r));
    let say = |color: Color, args: core::fmt::Arguments| {
        if console {
            cprint!(color, "{}\n", args);
        } else {
            emergency(format_args!("{}\r\n", args));
        }
    };
    say(Color::Normal, format_args!(""));
    say(Color::Red, format_args!("*** CPU EXCEPTION {}: {} ***", f.vector, name));
    say(Color::Normal, format_args!("RIP={:#018x}  CS={:#x}  RFLAGS={:#x}  error code={:#x}", f.rip, f.cs, f.rflags, f.error));
    say(Color::Normal, format_args!("RSP={:#018x}  RBP={:#018x}", f.rsp, f.rbp));
    say(Color::Normal, format_args!("RAX={:#018x}  RBX={:#018x}  RCX={:#018x}", f.rax, f.rbx, f.rcx));
    say(Color::Normal, format_args!("RDX={:#018x}  RSI={:#018x}  RDI={:#018x}", f.rdx, f.rsi, f.rdi));
    if let Some((addr, reason)) = fault {
        say(Color::Normal, format_args!("Address that caused the page fault (CR2): {:#018x}", addr));
        say(Color::Yellow, format_args!("{}", reason.text()));
    }
    say(Color::Normal, format_args!("{}", HALTED));
    arch::halt()
}

/// A fault in the kernel on aarch64, called from `arch::aarch64::exceptions`.
/// `registers` writes the register lines through the function it is given.
#[cfg(target_arch = "aarch64")]
pub fn kernel_fault(
    class: u64,
    name: &str,
    pc: u64,
    fault: Option<(u64, FaultReason)>,
    registers: impl FnOnce(&dyn Fn(core::fmt::Arguments)),
) -> ! {
    use crate::event::{Event, EventId, Key, Severity};
    let all_stopped = enter_panic();
    let console = take_console(all_stopped);
    let mut ev = Event::new(EventId::CpuException, Severity::Fatal).with(Key::Vector, class).addr(Key::Rip, pc);
    if let Some((addr, reason)) = fault {
        ev = ev.addr(Key::Address, addr).with(Key::Reason, reason.code());
    }
    ev.emit();
    crate::test::on_exception(class, fault.map(|(_, r)| r));
    let say = |color: Color, args: core::fmt::Arguments| {
        if console {
            cprint!(color, "{}\n", args);
        } else {
            emergency(format_args!("{}\r\n", args));
        }
    };
    say(Color::Red, format_args!("\n*** CPU EXCEPTION {:#04x}: {} ***", class, name));
    registers(&|args| say(Color::Normal, args));
    if let Some((addr, reason)) = fault {
        say(Color::Normal, format_args!("Address that caused the fault (FAR): {:#018x}", addr));
        say(Color::Yellow, format_args!("{}", reason.text()));
    }
    say(Color::Normal, format_args!("{}", HALTED));
    arch::halt()
}
