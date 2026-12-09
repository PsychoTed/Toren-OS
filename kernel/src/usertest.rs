//! Självtester för användarläge (0.4 steg 2): små program i assembler som
//! kopieras in i egna adressrymder och körs i ring 3.
//!
//! Programmen ligger i `.rodata` (de körs aldrig där, bara kopieras) och är
//! positionsoberoende. De anropar kärnan enligt docs/ABI.md.

use crate::process::{self, ExitStatus, Segment};
use crate::mm::{MapFlags, PAGE_SIZE};

/// Antal fel i användarläge som självtesten framkallat med flit (testläget
/// kräver exakt så många `USER_FAULT` i händelseloggen).
static EXPECTED_FAULTS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn expected_user_faults() -> u64 {
    EXPECTED_FAULTS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Där testprogrammen läggs i sin adressrymd.
const CODE: u64 = 0x40_0000;

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".section .rodata.disruption_usertest,\"a\"",
    // exit42: lämnar CPU:n fem gånger, kontrollerar att registren som inte
    // får ändras (rbx, rbp, r12-r15) är orörda och att ABI-versionen är 0.1,
    // och avslutar med 42 (1 vid fel).
    ".global disruption_ut_exit42_start",
    "disruption_ut_exit42_start:",
    "movabs rbx, 0x1111222233334444",
    "movabs r12, 0x5555666677778888",
    "movabs r15, 0x9999aaaabbbbcccc",
    "mov rbp, rsp",
    "mov r13d, 5",
    "2:",
    "push r13",
    "mov eax, 2",
    "syscall",
    "pop r13",
    "test rax, rax",
    "jnz 3f",
    "dec r13d",
    "jnz 2b",
    "xor eax, eax",
    "syscall",
    "test rax, rax",
    "jnz 3f",
    "cmp rdx, 1",
    "jne 3f",
    "movabs rax, 0x1111222233334444",
    "cmp rbx, rax",
    "jne 3f",
    "movabs rax, 0x5555666677778888",
    "cmp r12, rax",
    "jne 3f",
    "movabs rax, 0x9999aaaabbbbcccc",
    "cmp r15, rax",
    "jne 3f",
    "cmp rbp, rsp",
    "jne 3f",
    // Okänt anrop: NOT_SUPPORTED (9).
    "mov eax, 0xFFFF",
    "syscall",
    "cmp rax, 9",
    "jne 3f",
    "mov edi, 42",
    "mov eax, 1",
    "syscall",
    "ud2",
    "3:",
    "mov edi, 1",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global disruption_ut_exit42_end",
    "disruption_ut_exit42_end:",
    // spin: räknar ner länge utan systemanrop (timern måste avbryta i ring 3).
    ".global disruption_ut_spin_start",
    "disruption_ut_spin_start:",
    "mov ecx, 40000000",
    "2: dec ecx",
    "jnz 2b",
    "mov edi, 7",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global disruption_ut_spin_end",
    "disruption_ut_spin_end:",
    // Fel som ska avsluta programmet, inte kärnan.
    ".global disruption_ut_hlt", "disruption_ut_hlt: hlt",
    ".global disruption_ut_cli", "disruption_ut_cli: cli",
    ".global disruption_ut_in", "disruption_ut_in: in al, 0x60",
    ".global disruption_ut_int", "disruption_ut_int: int 0x20",
    ".global disruption_ut_ud", "disruption_ut_ud: ud2",
    ".global disruption_ut_kread",
    "disruption_ut_kread: movabs rax, 0xffffffff80000000",
    "mov rax, [rax]",
    ".global disruption_ut_wcode",
    "disruption_ut_wcode: lea rax, [rip]",
    "mov byte ptr [rax], 0",
    // Skriv `ud2` på stacken och hoppa dit: stacken är inte körbar (NX).
    ".global disruption_ut_xstack",
    "disruption_ut_xstack: sub rsp, 16",
    "mov word ptr [rsp], 0x0b0f",
    "jmp rsp",
    ".global disruption_ut_sse", "disruption_ut_sse: xorps xmm0, xmm0",
    ".global disruption_ut_x87", "disruption_ut_x87: fninit",
    ".global disruption_ut_end",
    "disruption_ut_end:",
    ".section .text",
);

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    static disruption_ut_exit42_start: u8;
    static disruption_ut_exit42_end: u8;
    static disruption_ut_spin_start: u8;
    static disruption_ut_spin_end: u8;
    static disruption_ut_hlt: u8;
    static disruption_ut_cli: u8;
    static disruption_ut_in: u8;
    static disruption_ut_int: u8;
    static disruption_ut_ud: u8;
    static disruption_ut_kread: u8;
    static disruption_ut_wcode: u8;
    static disruption_ut_xstack: u8;
    static disruption_ut_sse: u8;
    static disruption_ut_x87: u8;
    static disruption_ut_end: u8;
}

/// Bytes från `start` till `end` (symboler i `.rodata` ovan).
#[cfg(target_arch = "x86_64")]
fn bytes(start: &'static u8, end: &'static u8) -> &'static [u8] {
    let (s, e) = (start as *const u8, end as *const u8);
    // SAFETY: båda symbolerna ligger i samma sektion, `start` före `end`.
    unsafe { core::slice::from_raw_parts(s, e as usize - s as usize) }
}

fn run(name: &'static str, code: &[u8], cpu: Option<usize>) -> Option<alloc::sync::Arc<process::Process>> {
    let seg = Segment { vaddr: CODE, bytes: code, pages: code.len().div_ceil(PAGE_SIZE as usize).max(1) as u64, flags: MapFlags::RX };
    process::spawn(name, &[seg], CODE, cpu).ok()
}

fn run_wait(name: &'static str, code: &[u8], cpu: Option<usize>) -> Option<ExitStatus> {
    run(name, code, cpu)?.wait(10_000)
}

/// Ett program i ring 3: systemanrop, register som bevaras, ABI-version och
/// `exit` med kod.
#[cfg(target_arch = "x86_64")]
pub fn test_user_mode() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_exit42_start, &disruption_ut_exit42_end) };
    let ok = run_wait("user-exit42", code, None) == Some(ExitStatus::Exited(42));
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Timern avbryter ett program som aldrig gör systemanrop (vägen ring 3 ->
/// avbrott -> ring 3 med `swapgs`), och programmet kör vidare till slutet.
#[cfg(target_arch = "x86_64")]
pub fn test_user_preempt() -> bool {
    let threads = crate::sched::list().len();
    let before = crate::arch::user::user_irqs();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_spin_start, &disruption_ut_spin_end) };
    let ok = run_wait("user-spin", code, None) == Some(ExitStatus::Exited(7));
    ok & (crate::arch::user::user_irqs() > before) & crate::sched::wait_threads(threads, 3000)
}

/// Fel i användarläge avslutar programmet med rätt undantag, och kärnan
/// fortsätter: privilegierade instruktioner, I/O-portar, avbrottsvektorer
/// (grindarna har DPL 0), kärnminne, skrivning till egen kod, körning på
/// stacken och ogiltig instruktion. Sist ett systemanrop på användarhalvans
/// sista byte, vars returadress inte är kanonisk (`sysret`, CVE-2012-0217).
/// SSE och x87 ger #UD respektive #NM: inget flyttalstillstånd delas mellan
/// program.
#[cfg(target_arch = "x86_64")]
pub fn test_user_faults() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan (varje fel slutar vid nästa).
    let cases: [(&'static str, &'static u8, &'static u8, u8); 10] = unsafe {
        [
            ("user-hlt", &disruption_ut_hlt, &disruption_ut_cli, 13),
            ("user-cli", &disruption_ut_cli, &disruption_ut_in, 13),
            ("user-in", &disruption_ut_in, &disruption_ut_int, 13),
            ("user-int", &disruption_ut_int, &disruption_ut_ud, 13),
            ("user-ud", &disruption_ut_ud, &disruption_ut_kread, 6),
            ("user-kread", &disruption_ut_kread, &disruption_ut_wcode, 14),
            ("user-wcode", &disruption_ut_wcode, &disruption_ut_xstack, 14),
            ("user-xstack", &disruption_ut_xstack, &disruption_ut_sse, 14),
            // Flyttal/SIMD är av tills tillståndet sparas per tråd.
            ("user-sse", &disruption_ut_sse, &disruption_ut_x87, 6),
            ("user-x87", &disruption_ut_x87, &disruption_ut_end, 7),
        ]
    };
    let mut ok = true;
    for (name, start, end, vector) in cases {
        EXPECTED_FAULTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let got = run_wait(name, bytes(start, end), None);
        if got != Some(ExitStatus::Faulted(vector)) {
            crate::test::line(format_args!("user_fault {} got={:?}", name, got));
            ok = false;
        }
    }
    // Sista sidan i användarhalvan: `mov eax, 2` (yield), `jmp` till de två
    // sista byten, där `syscall` ligger. Returadressen blir USER_END.
    let mut page = alloc::vec![0xCCu8; PAGE_SIZE as usize];
    page[..10].copy_from_slice(&[0xB8, 0x02, 0x00, 0x00, 0x00, 0xE9, 0xF4, 0x0F, 0x00, 0x00]);
    page[PAGE_SIZE as usize - 2..].copy_from_slice(&[0x0F, 0x05]);
    let last = crate::arch::paging::USER_END - PAGE_SIZE;
    let seg = Segment { vaddr: last, bytes: &page, pages: 1, flags: MapFlags::RX };
    let got = process::spawn("user-noncanon", &[seg], last, None).ok().and_then(|p| p.wait(10_000));
    if got != Some(ExitStatus::BadReturnAddress) {
        crate::test::line(format_args!("user_fault noncanonical got={:?}", got));
        ok = false;
    }
    drop(page);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Program på alla kärnor samtidigt (TSS, kärnstack och GS-bas per kärna):
/// två per kärna, nålade, alla avslutas med rätt kod och inget minne läcker.
#[cfg(target_arch = "x86_64")]
pub fn test_user_smp() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_exit42_start, &disruption_ut_exit42_end) };
    let cpus = crate::arch::smp::online_count();
    let mut procs = alloc::vec::Vec::new();
    for i in 0..2 * cpus {
        match run("user-smp", code, Some(i % cpus)) {
            Some(p) => procs.push(p),
            None => return false,
        }
    }
    let ok = procs.iter().all(|p| p.wait(20_000) == Some(ExitStatus::Exited(42)));
    drop(procs);
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}

/// Varje kärna har tre egna IST-stackar (dubbelfel, NMI, maskinkontroll),
/// och IDT:n skickar just de tre undantagen dit (DOS-025).
#[cfg(target_arch = "x86_64")]
pub fn test_ist() -> bool {
    use crate::arch::gdt;
    let gates = crate::arch::idt::gate_ist(8) == gdt::IST_DOUBLE_FAULT
        && crate::arch::idt::gate_ist(2) == gdt::IST_NMI
        && crate::arch::idt::gate_ist(18) == gdt::IST_MACHINE_CHECK
        && (0u8..=31).filter(|v| ![2, 8, 18].contains(v)).all(|v| crate::arch::idt::gate_ist(v) == 0);
    let mut seen = alloc::vec::Vec::new();
    let mut stacks = true;
    for (cpu, _) in crate::arch::smp::cpus() {
        match gdt::ist_tops(cpu) {
            Some(tops) => {
                stacks &= tops.iter().all(|&t| t != 0 && !seen.contains(&t));
                seen.extend_from_slice(&tops);
            }
            None => stacks = false,
        }
    }
    gates && stacks
}

#[cfg(not(target_arch = "x86_64"))]
pub fn test_user_mode() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_user_preempt() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_user_faults() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_user_smp() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_ist() -> bool {
    true
}
