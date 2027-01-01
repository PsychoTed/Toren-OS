//! Användarläge (ring 3) på x86_64: systemanropets ingång och utgång
//! (`syscall`/`sysret`), första hoppet till ett program och MSR:erna per kärna.
//!
//! **GS-basen.** I kärnan pekar GS på kärnans per-CPU-data, i användarläge
//! på användarens bas (0; inget systemanrop kan ändra den än). `swapgs` byter
//! vid varje övergång: här, i avbrottsstubbarna (`irq`) och i
//! undantagsstubben (`idt`, som tittar på själva basen).
//!
//! **Systemanropets ingång** körs med avbrott avstängda (`SFMASK` nollställer
//! IF, och TF, DF, AC, NT, IOPL och RF). Användarens `rsp` sparas i per-CPU-data,
//! kärnstacken (`PerCpu::kernel_rsp`, samma som TSS:ens `rsp0`) laddas, och
//! registren sparas i samma `Frame` som undantagen använder.
//!
//! **Utgången med `sysret`.** `sysret` laddar RIP från RCX. Är RCX inte
//! kanonisk ger Intel-processorer #GP *i ring 0 med användarens rsp*
//! (CVE-2012-0217). Därför returnerar ett systemanrop aldrig till en adress
//! utanför användarhalvan: processen avslutas i stället
//! (`process::ExitStatus::BadReturnAddress`). RFLAGS rensas från IOPL, NT,
//! RF och VM, och IF slås alltid på.
//!
//! **The other exit.** A process with the Linux personality can have its
//! program's syscalls continue at an entry of its own (`process::redirect`).
//! Those leave through the `iretq` of the interrupt stubs, because the entry
//! needs the program's `rcx` and `r11`. The frame has the kernel's own CS and
//! SS values, an entry checked to be in the user half, and cleaned flags.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use super::cpu::{self, Control, wrmsr};
use super::gdt::{KERNEL_CS, USER_CS, USER_CS32, USER_DS};
use super::idt::Frame;
use super::smp::{PERCPU_KERNEL_RSP, PERCPU_USER_RSP};
use core::arch::global_asm;
use core::sync::atomic::{AtomicU64, Ordering};

const SYSENTER_CS: u32 = 0x174;
const SYSENTER_ESP: u32 = 0x175;
const SYSENTER_EIP: u32 = 0x176;
const STAR: u32 = 0xC000_0081;
const LSTAR: u32 = 0xC000_0082;
const CSTAR: u32 = 0xC000_0083;
const SFMASK: u32 = 0xC000_0084;
const FS_BASE: u32 = 0xC000_0100;
const KERNEL_GS_BASE: u32 = 0xC000_0102;

const RFLAGS_TF: u64 = 1 << 8;
const RFLAGS_IF: u64 = 1 << 9;
const RFLAGS_DF: u64 = 1 << 10;
const RFLAGS_IOPL: u64 = 3 << 12;
const RFLAGS_NT: u64 = 1 << 14;
const RFLAGS_RF: u64 = 1 << 16;
const RFLAGS_VM: u64 = 1 << 17;
const RFLAGS_AC: u64 = 1 << 18;
const RFLAGS_VIF: u64 = 1 << 19;
const RFLAGS_VIP: u64 = 1 << 20;

/// Nollställs av processorn vid `syscall`.
const SYSCALL_MASK: u64 = RFLAGS_TF | RFLAGS_IF | RFLAGS_DF | RFLAGS_IOPL | RFLAGS_NT | RFLAGS_RF | RFLAGS_AC;
/// Får aldrig följa med tillbaka till användarläge.
const USER_FORBIDDEN: u64 = RFLAGS_IOPL | RFLAGS_NT | RFLAGS_RF | RFLAGS_VM | RFLAGS_VIF | RFLAGS_VIP;

/// Markering i `Frame::vector` för ett systemanrop (inte ett undantag).
const SYSCALL_MARK: u64 = 0x100;

global_asm!(
    ".section .entry.text,\"ax\"",
    // Before a program runs again: its own guesses may be as fast as they can. rsp is the thread's kernel stack.
    ".macro toren_branches_free",
    "cmp byte ptr gs:[{at_entry}], {entry_ibrs}",
    "jne 90f",
    "push rax", "push rcx", "push rdx",
    "mov eax, gs:[{spec_program}]", "xor edx, edx",
    "mov ecx, {spec_ctrl}",
    "wrmsr",
    "pop rdx", "pop rcx", "pop rax",
    "90:",
    ".endm",
    // The way in and out, five times: as is, with isolated page tables
    // (`isolation`), each of them with IBRS, and as is with the barrier (`cpu::way_in`; those CPUs need no isolation). Entries rather
    // than branches, so that a CPU that needs nothing pays nothing, and none can guess wrong.
    ".macro toren_syscall isolated, ibrs, barrier",
    "swapgs",
    "mov gs:[{user_rsp}], rsp",
    ".if \\isolated",
    "mov rsp, gs:[{kernel_cr3}]",
    "mov cr3, rsp",
    ".endif",
    "mov rsp, gs:[{kernel_rsp}]",
    // Samma ram som ett undantag från ring 3: ss, rsp, rflags, cs, rip,
    // felkod, vektor och sedan registren.
    "push {user_ds}",
    "push qword ptr gs:[{user_rsp}]",
    "push r11",
    "push {user_cs}",
    "push rcx",
    "push 0",
    "push {mark}",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "cld",
    // From here on no branch follows what the program has taught the CPU. There is none before this.
    ".if \\ibrs",
    "mov ecx, {spec_ctrl}",
    "mov eax, 1",
    "xor edx, edx",
    "wrmsr",
    ".endif",
    ".if \\barrier",
    cpu::entry_barrier!(),
    ".endif",
    // Kärnstacken är sidjusterad och 22 värden (176 byte) har lagts på:
    // rsp är 16-justerad vid `call`.
    "mov rdi, rsp",
    "call {handler}",
    "test al, al",
    "jnz 6f",
    // Avbrotten är avstängda igen (handler). Alla användarens register
    // tillbaka, utom rcx och r11 som `sysret` använder.
    ".if \\ibrs",
    "mov ecx, {spec_ctrl}",
    "mov eax, gs:[{spec_program}]",
    "xor edx, edx",
    "wrmsr",
    ".endif",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "add rsp, 16",
    "mov rcx, [rsp]",
    "mov r11, [rsp + 16]",
    ".if \\isolated",
    // The per-CPU table is mapped on both sides, the thread's stack is not.
    "add rsp, 24",
    "pop qword ptr gs:[{user_rsp}]",
    ".else",
    // Från och med här är rsp användarens; ett NMI eller #MC hamnar på sin
    // egen IST-stack (gdt), och undantagsstubben ser användarens GS-bas.
    "mov rsp, [rsp + 24]",
    ".endif",
    "cmp byte ptr gs:[{clear_buffers}], 0",
    "je 5f",
    "verw word ptr [rip + {verw_selector}]",
    "5:",
    ".if \\isolated",
    "mov rsp, gs:[{user_cr3}]",
    "cmp byte ptr gs:[{flush_user}], 0",
    "je 8f",
    "btr rsp, 63",
    "mov byte ptr gs:[{flush_user}], 0",
    "8: mov cr3, rsp",
    "mov rsp, gs:[{user_rsp}]",
    ".endif",
    "swapgs",
    "sysretq",
    // Redirected (`process::redirect`): to the program's own entry, with every
    // register as it was, also rcx and r11, which `sysret` would use up. The
    // frame's rip and rflags are the handler's; `iretq` takes them from the stack.
    "6:",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "add rsp, 16",
    ".if \\isolated",
    "jmp toren_isolated_iret",
    ".else",
    "toren_branches_free",
    "cmp byte ptr gs:[{clear_buffers}], 0",
    "je 7f",
    "verw word ptr [rip + {verw_selector}]",
    "7: swapgs",
    // The `iretq` that `bad_user_iret` knows.
    "jmp toren_irq_return_iret",
    ".endif",
    ".endm",
    ".global toren_syscall_entry",
    "toren_syscall_entry:",
    "toren_syscall 0, 0, 0",
    ".global toren_syscall_entry_ibrs",
    "toren_syscall_entry_ibrs:",
    "toren_syscall 0, 1, 0",
    ".global toren_syscall_entry_isolated",
    "toren_syscall_entry_isolated:",
    "toren_syscall 1, 0, 0",
    ".global toren_syscall_entry_isolated_ibrs",
    "toren_syscall_entry_isolated_ibrs:",
    "toren_syscall 1, 1, 0",
    ".global toren_syscall_entry_barrier",
    "toren_syscall_entry_barrier:",
    "toren_syscall 0, 0, 1",
    ".purgem toren_syscall",
    "",
    // Första hoppet till användarläge. rdi = ingång, rsi = stack, rdx =
    // argument (blir rdi i programmet), rcx = SS (always USER_DS outside the
    // DOS-204 self-test, which passes a bad one).
    ".global toren_enter_user",
    "toren_enter_user:",
    "cli",
    "push rcx",
    "push rsi",
    "push {user_flags}",
    "push {user_cs}",
    "push rdi",
    // Inga kärnvärden följer med i registren.
    "mov rdi, rdx",
    "xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx",
    "xor esi, esi", "xor ebp, ebp",
    "xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
    "xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
    "cmp qword ptr gs:[{kernel_cr3}], 0",
    "jne toren_isolated_iret",
    "toren_branches_free",
    "cmp byte ptr gs:[{clear_buffers}], 0",
    "je 6f",
    "verw word ptr [rip + {verw_selector}]",
    "6: swapgs",
    // Global (and hidden) so `bad_user_iret` can recognize a fault here.
    ".global toren_enter_user_iret",
    ".hidden toren_enter_user_iret",
    "toren_enter_user_iret:",
    "iretq",
    ".purgem toren_branches_free",
    ".section .text",
    at_entry = const super::smp::PERCPU_AT_ENTRY,
    entry_ibrs = const cpu::ENTRY_IBRS,
    spec_program = const super::smp::PERCPU_SPEC_PROGRAM,
    spec_ctrl = const cpu::IA32_SPEC_CTRL,
    clear_buffers = const super::smp::PERCPU_CLEAR_USER_BUFFERS,
    verw_selector = sym super::cpu::VERW_SELECTOR,
    user_rsp = const PERCPU_USER_RSP,
    kernel_rsp = const PERCPU_KERNEL_RSP,
    kernel_cr3 = const super::smp::PERCPU_KERNEL_CR3,
    user_cr3 = const super::smp::PERCPU_USER_CR3,
    flush_user = const super::smp::PERCPU_FLUSH_USER,
    user_ds = const USER_DS as u64,
    user_cs = const USER_CS as u64,
    user_flags = const RFLAGS_IF | 0x2,
    mark = const SYSCALL_MARK,
    handler = sym syscall_handler,
);

unsafe extern "C" {
    fn toren_syscall_entry();
    fn toren_syscall_entry_isolated();
    fn toren_syscall_entry_ibrs();
    fn toren_syscall_entry_isolated_ibrs();
    fn toren_syscall_entry_barrier();
    fn toren_enter_user(entry: u64, stack: u64, arg: u64, ss: u64) -> !;
    static toren_enter_user_iret: u8;
    static toren_irq_return_iret: u8;
    static toren_isolated_iret_iret: u8;
}

/// Systemanropen på den här kärnan: MSR:erna för `syscall`, och användarens
/// GS-bas (0). Anropas en gång per kärna, efter GDT:n.
#[must_use]
pub fn init_cpu(first: bool) -> bool {
    super::smp::init_user_speculation();
    // STAR: the kernel CS (and SS = CS + 8) for `syscall`; for `sysret` in
    // 64-bit mode CS = base + 16 and SS = base + 8. DOS-203: the base must
    // carry RPL 3 itself. Intel forces RPL 3 into both selectors, but AMD
    // CPUs load SS = base + 8 as written: with RPL 0 the program ran with
    // SS = 0x20 (its value then), and the first interrupt from ring 3 that returned with
    // `iretq` took #GP(0x20) in ring 0 (seen under KVM on an AMD E2-9000e).
    // Linux writes __USER32_CS (RPL 3) here for the same reason.
    let sysret_base = USER_CS32 as u64;
    const _: () = assert!(USER_CS32 & 3 == 3);
    const _: () = assert!(USER_DS == USER_CS32 + 8 && USER_CS == USER_CS32 + 16);
    wrmsr(STAR, (sysret_base << 48) | ((KERNEL_CS as u64) << 32));
    set_entry(cpu::ENTRY_OPEN);
    cpu::keep_branches_apart();
    super::smp::refresh_branches();
    // From 32-bit code (`compat`), and only on AMD: refused.
    wrmsr(CSTAR, super::compat::toren_syscall_compat as *const () as u64);
    // `sysenter`, which 32-bit code could try, is a #GP while its CS is 0.
    // Nobody has set these, but the firmware may have.
    for sysenter in [SYSENTER_CS, SYSENTER_ESP, SYSENTER_EIP] {
        wrmsr(sysenter, 0);
    }
    wrmsr(SFMASK, SYSCALL_MASK);
    wrmsr(KERNEL_GS_BASE, 0);
    wrmsr(FS_BASE, 0);
    cpu::enable_syscall();
    let same = super::fpu::init_cpu(first);
    disable_fsgsbase();
    same
}

/// This CPU (`local`) guards each entry from now on, or not (`cpu::way_in`, which is not `ENTRY_OPEN`). Interrupts are off. A system call
/// that is under way when it changes leaves the way it came in: at worst its program runs with IBRS until its next call.
pub(super) fn guard_branches(local: &super::smp::PerCpu, on: bool) {
    // The kernel on the core's other thread may be without IBRS, so this program must not reach it either (STIBP). With
    // `Branches::All` it has IBRS too.
    let apart = on && super::smp::branches() == crate::cpu::Branches::Guard && cpu::has_stibp();
    local.spec_program.store(if apart { cpu::STIBP } else { 0 }, Ordering::Relaxed);
    if on != local.guards_entry() {
        let way = cpu::way_in();
        // Now for the kernel; with IBRS every way out turns it off for the program.
        if on { cpu::restrict_branches(way) } else { cpu::free_branches(way) }
        let now = if on { way } else { cpu::ENTRY_OPEN };
        local.at_entry.store(now, Ordering::Release);
        set_entry(now);
    }
}

fn set_entry(way: u8) {
    let entry = match (super::isolation::on(), way) {
        (false, cpu::ENTRY_IBRS) => toren_syscall_entry_ibrs,
        (false, cpu::ENTRY_BARRIER) => toren_syscall_entry_barrier,
        (false, _) => toren_syscall_entry,
        (true, cpu::ENTRY_IBRS) => toren_syscall_entry_isolated_ibrs,
        (true, _) => toren_syscall_entry_isolated,
    };
    wrmsr(LSTAR, entry as *const () as u64);
}

const CR4_FSGSBASE: u64 = 1 << 16;

/// FSGSBASE av (DOS-029), uttryckligen, oavsett vad firmware eller
/// bootladdaren lämnade i CR4. Med biten på kan ring 3 sätta sin GS-bas
/// själv (`wrgsbase`), till exempel till en adress i kärnhalvan.
/// Undantagsstubben avgör `swapgs` efter GS-basens tecken och skulle då
/// köra kärnan med en GS-bas som programmet valt. Kontrolleras direkt
/// efteråt: är biten fortfarande på stoppas kärnan.
fn disable_fsgsbase() {
    // SAFETY: Only FSGSBASE is cleared during CPU setup.
    unsafe { Control::Cr4.write(Control::Cr4.read() & !CR4_FSGSBASE) }.expect("disable FSGSBASE");
    if fsgsbase_enabled() {
        crate::panic::bug(crate::panic::Bug::FsgsbaseEnabled);
    }
}

/// Är FSGSBASE på i den här kärnans CR4? Ska alltid vara nej.
pub fn fsgsbase_enabled() -> bool {
    Control::Cr4.read() & CR4_FSGSBASE != 0
}

/// Hoppa till användarläge i den nuvarande trådens adressrymd. Kommer
/// aldrig tillbaka: tråden lämnar användarläge bara via systemanrop eller
/// avbrott, och avslutas med `exit` eller när processen dödas.
///
/// # Safety
/// Tråden måste köra i en användarrymd (CR3), där `entry` är mappad körbar
/// och `stack` en adress i användarhalvan (en omappad ingång eller stack ger
/// sidfel i ring 3, som avslutar processen, aldrig fel i kärnan).
/// Schemaläggaren måste ha satt trådens kärnstack (`gdt::set_kernel_stack`).
pub unsafe fn enter(entry: u64, stack: u64, arg: u64) -> ! {
    // SAFETY: enligt kontraktet ovan.
    unsafe { toren_enter_user(entry, stack, arg, USER_DS as u64) }
}

/// DOS-204 self-test: the first jump to user mode with SS = USER_DS with
/// RPL 0, the state DOS-203 left behind. `iretq` faults in ring 0, and
/// `bad_user_iret` must turn that into a fault of this process.
///
/// # Safety
/// As `enter`.
#[cfg(feature = "selftest")]
pub unsafe fn enter_with_bad_ss(entry: u64, stack: u64, arg: u64) -> ! {
    // SAFETY: as `enter`; the bad SS only makes `iretq` fault.
    unsafe { toren_enter_user(entry, stack, arg, (USER_DS & !3) as u64) }
}

/// DOS-204 ("bad iret", Linux `fixup_bad_iret`): a #NP, #SS or #GP in ring 0
/// on one of the `iretq` instructions that return to ring 3. The fault
/// belongs to the program being returned to (bad segment state in its
/// frame), not to the kernel: the caller ends that process instead of
/// stopping the system. Returns the program's own `rip` from the frame
/// `iretq` was loading (never the kernel's, so no kernel address leaks).
///
/// Only when the frame at the fault's stack pointer returns to ring 3: the
/// same `iretq` in `irq_common` also returns to kernel code, and a fault
/// there is a kernel bug. The exception stub has already restored the
/// kernel GS base (it looks at the base itself, which is the user's after
/// the `swapgs` before `iretq`).
pub fn bad_user_iret(f: &Frame) -> Option<u64> {
    if f.cs & 3 != 0 || !matches!(f.vector, 11..=13) {
        return None;
    }
    let irets = [
        core::ptr::addr_of!(toren_enter_user_iret) as u64,
        core::ptr::addr_of!(toren_irq_return_iret) as u64,
        core::ptr::addr_of!(toren_isolated_iret_iret) as u64,
    ];
    if !irets.contains(&f.rip) {
        return None;
    }
    // The fault came in ring 0 without a stack switch, so `f.rsp` points at
    // the five-word frame `iretq` was popping, on this thread's kernel stack
    // (with isolation: on this CPU's entry stack, and interrupts are off).
    // Check that it is a kernel address, aligned, and inside one page
    // (the frame sits at the top of the stack page).
    const FRAME: u64 = 5 * 8;
    const KERNEL_HALF: u64 = 0xffff_8000_0000_0000;
    if f.rsp < KERNEL_HALF || f.rsp % 8 != 0 || (f.rsp & 0xfff) > 0x1000 - FRAME {
        return None;
    }
    // SAFETY: a mapped, aligned kernel stack address (checked above) that
    // `iretq` itself was reading when it faulted.
    let (rip, cs) = unsafe {
        let frame = f.rsp as *const u64;
        (frame.read_volatile(), frame.add(1).read_volatile())
    };
    (cs & 3 == 3).then_some(rip)
}

/// The thread's FS and GS base in user mode (ADR-0017 requirement 6), loaded
/// by the scheduler before every switch to a user thread. The kernel runs
/// with its own GS base, so the user's GS base sits in `KERNEL_GS_BASE`
/// until `swapgs` on the way out swaps them. Both values were checked (in
/// the user half) when they were set (`syscall::thread_set_base`), so the
/// exception stub, which decides `swapgs` by the sign of the GS base, can
/// never take a user base for the kernel's (DOS-029).
pub fn set_user_tls(fs: u64, gs: u64) {
    set_user_fs(fs);
    set_user_gs(gs);
}

/// Only the FS base, see `set_user_tls`.
pub fn set_user_fs(fs: u64) {
    wrmsr(FS_BASE, fs);
}

/// Only the GS base, see `set_user_tls`.
pub fn set_user_gs(gs: u64) {
    wrmsr(KERNEL_GS_BASE, gs);
}

/// Sätt kärnstacken som systemanrop och avbrott i användarläge använder på
/// den här kärnan (`PerCpu::kernel_rsp` och TSS:ens `rsp0`). Schemaläggaren,
/// avbrott avstängda, före varje trådbyte.
pub fn set_kernel_stack(top: u64) {
    let cpu = super::smp::cpu_index();
    super::smp::this_cpu().kernel_rsp.store(top, Ordering::Relaxed);
    super::gdt::set_kernel_stack(cpu, top);
}

/// The flags for code that the kernel sends a program to, instead of where it was: the program's own,
/// without those that `syscall` clears and those that no program may have.
pub fn entry_flags(rflags: u64) -> u64 {
    (rflags & !(USER_FORBIDDEN | SYSCALL_MASK)) | RFLAGS_IF | 0x2
}

/// Returns whether the call was redirected: the exit is then `iretq` with the
/// registers unchanged.
extern "C" fn syscall_handler(f: &mut Frame) -> bool {
    // Before interrupts are on: the answer is this CPU's, for this thread.
    // Nothing else happens in the kernel. A killed process ends at the next
    // interrupt or call, as while it computes.
    if let Some(entry) = crate::process::redirect(f.rip) {
        // `redirect_syscalls` checked that `entry` is in the user half.
        f.rip = entry;
        f.rflags = entry_flags(f.rflags);
        crate::sched::enter_runtime();
        return true;
    }
    let given_up = crate::process::given_up_here();
    // Avbrott på under själva anropet: det kan ta tid och får schemaläggas.
    super::context::enable_interrupts();
    crate::testhook::moved();
    // Har en annan tråd avslutat processen slutar den här också.
    crate::process::check_killed();
    let (status, value) = crate::syscall::dispatch(f.rax, [f.rdi, f.rsi, f.rdx, f.r10, f.r8, f.r9], given_up);
    f.rax = status;
    f.rdx = value;
    // Returadressen måste ligga i användarhalvan, annars kunde `sysret` ge
    // #GP i ring 0 (se modulens kommentar). Processen avslutas.
    if f.rip >= super::paging::USER_END {
        crate::process::exit_current(crate::process::ExitStatus::BadReturnAddress);
    }
    crate::process::check_killed();
    // SAFETY: stänger bara av avbrotten fram till `sysret`.
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
    f.rflags = (f.rflags & !USER_FORBIDDEN) | RFLAGS_IF | 0x2;
    false
}

/// Avbrott som kommit medan en kärna körde i användarläge (alla kärnor).
/// Visar att vägen ring 3 -> avbrott -> ring 3 (med `swapgs`) används.
static USER_IRQS: AtomicU64 = AtomicU64::new(0);

pub fn count_user_irq() {
    USER_IRQS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(feature = "selftest")]
pub fn user_irqs() -> u64 {
    USER_IRQS.load(Ordering::Relaxed)
}
