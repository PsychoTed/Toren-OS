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
    // threxit: tre trådar och huvudtråden väntar på samma flagga och gör
    // sedan `thread_exit` samtidigt (DOS-030). Stackar på 0x2000_0000
    // (16 sidor), flaggan på 0x3000_0000. Processen ska alltid sluta med
    // `Exited(0)`. Misslyckas en förberedelse: exit(1).
    ".global disruption_ut_threxit_start",
    "disruption_ut_threxit_start:",
    "mov eax, 4", "mov edi, 0x20000000", "mov esi, 65536", "mov edx, 1", "syscall", "test rax, rax", "jnz 3f",
    "mov eax, 4", "mov edi, 0x30000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 3f",
    "mov r12d, 0x20004000",
    "mov r13d, 3",
    "2:",
    "mov eax, 6", "lea rdi, [rip + 4f]", "mov rsi, r12", "xor edx, edx", "syscall", "test rax, rax", "jnz 3f",
    "add r12d, 0x4000",
    "dec r13d", "jnz 2b",
    // Ge trådarna en chans att hamna på andra kärnor och börja snurra.
    "mov r13d, 3",
    "5: mov eax, 2", "syscall", "dec r13d", "jnz 5b",
    "mov dword ptr [0x30000000], 1",
    "mov eax, 8", "syscall",
    "ud2",
    "3:",
    "mov edi, 1", "mov eax, 1", "syscall", "ud2",
    "4:",
    "pause",
    "cmp dword ptr [0x30000000], 1",
    "jne 4b",
    "mov eax, 8", "syscall",
    "ud2",
    ".global disruption_ut_threxit_end",
    "disruption_ut_threxit_end:",
    // rdgsbase: ska ge #UD (CR4.FSGSBASE av, DOS-029). Lyckas den avslutas
    // programmet med 0 och testet underkänns.
    ".global disruption_ut_rdgsbase_start",
    "disruption_ut_rdgsbase_start:",
    "rdgsbase rax",
    "xor edi, edi",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global disruption_ut_rdgsbase_end",
    "disruption_ut_rdgsbase_end:",
    // io: debug_write med giltig och ogiltiga pekare, clock_get. Exit 42
    // om alla svar är rätt, annars numret på första felet (10 + n).
    ".global disruption_ut_io_start",
    "disruption_ut_io_start:",
    "mov r15d, 11",
    "mov eax, 3", "lea rdi, [rip + 8f]", "mov esi, 6", "syscall",
    "test rax, rax", "jnz 7f", "cmp rdx, 6", "jne 7f",
    "inc r15d",
    "mov eax, 3", "movabs rdi, 0xffffffff80000000", "mov esi, 4", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "mov edi, 0x10000000", "mov esi, 4", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "xor edi, edi", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "mov rdi, -16", "mov esi, 32", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "lea rdi, [rip + 8f]", "mov esi, 0x100000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Från texten och 4000 byte framåt: nästa sida är inte mappad.
    "mov eax, 3", "lea rdi, [rip + 8f]", "mov esi, 4000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 3", "lea rdi, [rip + 9f]", "mov esi, 2", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 7", "syscall", "test rax, rax", "jnz 7f", "test rdx, rdx", "jz 7f", "mov r12, rdx",
    "mov eax, 7", "syscall", "cmp rdx, r12", "jb 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d",
    "mov eax, 1",
    "syscall",
    "ud2",
    "8: .ascii \"hello\\n\"",
    "9: .byte 0xC3, 0x28",
    ".global disruption_ut_io_end",
    "disruption_ut_io_end:",
    // mem: mem_map/mem_unmap, trådar och att `exit` avslutar alla trådar.
    // Exit 42 om allt stämmer, annars 20 + steg.
    ".global disruption_ut_mem_start",
    "disruption_ut_mem_start:",
    "mov r15d, 21",
    // 1: två skrivbara sidor på 0x1000_0000.
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 8192", "mov edx, 1", "syscall",
    "test rax, rax", "jnz 7f", "cmp rdx, 2", "jne 7f",
    "inc r15d",
    "mov rax, 0x12345678", "mov [0x10001ff8], rax", "cmp [0x10001ff8], rax", "jne 7f",
    "inc r15d",
    // W+X, bara X, okänd flagga, ojusterad adress, för stort.
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 4096", "mov edx, 3", "syscall", "cmp rax, 10", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 4096", "mov edx, 2", "syscall", "cmp rax, 9", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 4096", "mov edx, 4", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000010", "mov esi, 4096", "mov edx, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 4", "mov edi, 0x11000000", "mov esi, 0x1001000", "mov edx, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Delvis överlapp: 0x0FFF_F000 + 2 sidor krockar på andra sidan. Allt
    // eller inget: första sidan får inte finnas kvar.
    "mov eax, 4", "mov edi, 0x0FFFF000", "mov esi, 8192", "mov edx, 1", "syscall", "cmp rax, 5", "jne 7f",
    "mov eax, 3", "mov edi, 0x0FFFF000", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Ta bort, och sedan är minnet borta.
    "mov eax, 5", "mov edi, 0x10000000", "mov esi, 8192", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 2", "jne 7f",
    "mov eax, 3", "mov edi, 0x10001000", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    // Tråd: stack på 0x2000_0000 (4 sidor), flagga på 0x2000_0000.
    "mov eax, 4", "mov edi, 0x20000000", "mov esi, 16384", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov eax, 6", "lea rdi, [rip + 5f]", "mov esi, 0x20003ff1", "mov edx, 0x20000000", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 6", "lea rdi, [rip + 5f]", "mov esi, 0x20004000", "mov edx, 0x20000000", "syscall", "test rax, rax", "jnz 7f",
    "mov r13d, 2000",
    "2:", "cmp qword ptr [0x20000000], 0x55", "je 3f",
    "mov eax, 2", "syscall", "dec r13d", "jnz 2b", "jmp 7f",
    "3:",
    "inc r15d",
    // En tråd som snurrar för evigt; `exit` måste avsluta den också.
    "mov eax, 6", "lea rdi, [rip + 6f]", "mov esi, 0x20002000", "xor edx, edx", "syscall", "test rax, rax", "jnz 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    // Trådens kod: skriv 0x55 till [rdi] och avsluta tråden.
    "5:", "mov qword ptr [rdi], 0x55", "mov eax, 8", "syscall", "ud2",
    "6:", "jmp 6b",
    ".global disruption_ut_mem_end",
    "disruption_ut_mem_end:",
    // dwoom: `debug_write` av 3001 byte (nollor från en ny sida) när kärnan
    // inte kan allokera bufferten ska ge NO_MEMORY (4), inte stoppa kärnan,
    // och samma anrop ska lyckas när minnet räcker igen (DOS-033).
    ".global disruption_ut_dwoom_start",
    "disruption_ut_dwoom_start:",
    "mov r15d, 1",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "inc r15d",
    "mov eax, 3", "mov edi, 0x10000000", "mov esi, 3001", "syscall", "cmp rax, 4", "jne 7f", "test rdx, rdx", "jnz 7f",
    "inc r15d",
    "mov eax, 3", "mov edi, 0x10000000", "mov esi, 3001", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 3001", "jne 7f",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global disruption_ut_dwoom_end",
    "disruption_ut_dwoom_end:",
    // tblom: `mem_map` när en mellanliggande sidtabell inte kan skapas ska ge
    // NO_MEMORY (4), inte INVALID_ARGUMENT (DOS-034). Programmet sätter
    // [0x1000_0000] = 1 och väntar på 2 (felet är då injicerat), mappar på
    // 0x40_0000_0000 (256 GiB: nya mellantabeller), och sedan igen när
    // felet är borta.
    ".global disruption_ut_tblom_start",
    "disruption_ut_tblom_start:",
    "mov r15d, 1",
    "mov eax, 4", "mov edi, 0x10000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f",
    "mov qword ptr [0x10000000], 1",
    "inc r15d",
    "mov r13d, 200000",
    "2:", "cmp qword ptr [0x10000000], 2", "je 3f",
    "mov eax, 2", "syscall", "dec r13d", "jnz 2b", "jmp 7f",
    "3:",
    "inc r15d",
    "mov eax, 4", "movabs rdi, 0x4000000000", "mov esi, 4096", "mov edx, 1", "syscall", "cmp rax, 4", "jne 7f", "test rdx, rdx", "jnz 7f",
    "inc r15d",
    // Inget ligger kvar på adressen.
    "mov eax, 3", "movabs rdi, 0x4000000000", "mov esi, 1", "syscall", "cmp rax, 5", "jne 7f",
    "inc r15d",
    "mov eax, 4", "movabs rdi, 0x4000000000", "mov esi, 4096", "mov edx, 1", "syscall", "test rax, rax", "jnz 7f", "cmp rdx, 1", "jne 7f",
    "movabs rax, 0x4000000000", "mov qword ptr [rax], 7",
    "mov r15d, 42",
    "7:",
    "mov edi, r15d", "mov eax, 1", "syscall", "ud2",
    ".global disruption_ut_tblom_end",
    "disruption_ut_tblom_end:",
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
    static disruption_ut_threxit_start: u8;
    static disruption_ut_threxit_end: u8;
    static disruption_ut_rdgsbase_start: u8;
    static disruption_ut_rdgsbase_end: u8;
    static disruption_ut_io_start: u8;
    static disruption_ut_io_end: u8;
    static disruption_ut_mem_start: u8;
    static disruption_ut_mem_end: u8;
    static disruption_ut_dwoom_start: u8;
    static disruption_ut_dwoom_end: u8;
    static disruption_ut_tblom_start: u8;
    static disruption_ut_tblom_end: u8;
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

/// Systemanrop med pekare: `debug_write` med en giltig text och med pekare
/// till kärnminne, omappat minne, adress 0, ett intervall som flödar över,
/// för lång text, en text som går in på en omappad sida och ogiltig UTF-8
/// (alla ska ge `INVALID_ARGUMENT` utan fel i kärnan), och `clock_get` som
/// aldrig går bakåt. Programmet avslutas med 42 bara om alla svar stämmer,
/// och texten som skrevs är exakt `hello\n` (fångad, inte till konsolen).
#[cfg(target_arch = "x86_64")]
pub fn test_user_io() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_io_start, &disruption_ut_io_end) };
    let mut got = None;
    let text = crate::syscall::capture_debug_write(|| got = run_wait("user-io", code, None));
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("user_io got={:?}", got));
    }
    let ok = got == Some(ExitStatus::Exited(42)) && text == b"hello\n";
    ok & copy_checks() & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// `copy_to_user`/`copy_from_user` direkt: skrivning till en sida som bara är
/// läsbar för programmet vägras, ett intervall som går in på en omappad sida
/// vägras utan att något kopieras, och en kopiering över en sidgräns mellan
/// två mappade sidor går fram och tillbaka.
fn copy_checks() -> bool {
    use crate::mm::addrspace::{AddressSpace, UserCopyError};
    use crate::mm::frame;
    let Ok(space) = AddressSpace::new() else { return false };
    let (a, b, ro) = (0x50_0000u64, 0x50_1000u64, 0x60_0000u64);
    for (va, flags) in [(a, MapFlags::RW), (b, MapFlags::RW), (ro, MapFlags::READ)] {
        let Some(p) = frame::alloc() else { return false };
        if space.map(va, p, flags).is_err() {
            return false;
        }
    }
    let data: alloc::vec::Vec<u8> = (0..64u8).collect();
    let mut back = [0u8; 64];
    let cross = b - 32;
    let mut ok = space.copy_to_user(cross, &data).is_ok()
        && space.copy_from_user(cross, &mut back).is_ok()
        && back[..] == data[..];
    ok &= space.copy_to_user(ro, &data) == Err(UserCopyError::NotMapped);
    // b + 4096 är inte mappad: inget får skrivas, inte heller på b.
    let tail = b + PAGE_SIZE - 16;
    ok &= space.copy_to_user(tail, &[0xEE; 32]) == Err(UserCopyError::NotMapped);
    let mut probe = [0u8; 16];
    ok &= space.copy_from_user(tail, &mut probe).is_ok() && probe == [0u8; 16];
    ok &= space.copy_from_user(u64::MAX - 8, &mut probe) == Err(UserCopyError::BadRange);
    ok &= space.copy_from_user(0x1000, &mut probe) == Err(UserCopyError::BadRange);
    ok &= space.copy_from_user(crate::arch::paging::USER_END - 8, &mut probe) == Err(UserCopyError::BadRange);
    ok
}

/// Minne och trådar: `mem_map` (skrivbart, W^X-vägran, felaktiga argument,
/// allt-eller-inget vid delvis överlapp), `mem_unmap`, `thread_create` med en
/// tråd som skriver en flagga och avslutar sig själv, och `exit` medan en
/// annan tråd snurrar: processen räknas som slut först när alla trådar
/// avslutats. Inget minne läcker.
#[cfg(target_arch = "x86_64")]
pub fn test_user_mem() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_mem_start, &disruption_ut_mem_end) };
    let got = run_wait("user-mem", code, None);
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("user_mem got={:?}", got));
    }
    (got == Some(ExitStatus::Exited(42))) & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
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

/// Programavbilden och ingångspunkten kontrolleras innan något allokeras
/// (DOS-027, DOS-028): extrema storlekar, adressöverflöd, segment utanför
/// användarhalvan, överlappande och angränsande segment, segment i stacken
/// eller dess skyddssida, för många segment och sidor, samt ingångspunkter i
/// omappat minne, i ett icke-körbart segment, i kärnhalvan, icke-kanoniska,
/// precis efter ett segment och på 0. Varje fall ska ge exakt det väntade
/// felet. Därefter `spawn` med felaktiga avbilder: inget minne tas och ingen
/// tråd skapas.
#[cfg(target_arch = "x86_64")]
pub fn test_user_image() -> bool {
    use crate::arch::paging::USER_END;
    use crate::mm::addrspace::USER_MIN;
    use process::{STACK_REGION, SpawnError as E, check_image};
    const P: u64 = PAGE_SIZE;
    fn seg(vaddr: u64, pages: u64, flags: MapFlags) -> Segment<'static> {
        Segment { vaddr, bytes: &[], pages, flags }
    }
    let rx = |v, n| seg(v, n, MapFlags::RX);
    let rw = |v, n| seg(v, n, MapFlags::RW);
    let wx = MapFlags { exec: true, ..MapFlags::RW };
    let big = alloc::vec![0u8; P as usize + 1];
    let many: alloc::vec::Vec<Segment> = (0..process::MAX_SEGMENTS as u64 + 1).map(|i| rx(CODE + i * P, 1)).collect();
    let max = process::MAX_PAGES_PER_PROCESS;
    let stack_pages = process::USER_STACK_PAGES;
    let below_stack = STACK_REGION.start - P;
    let check = |name: &str, segs: &[Segment], entry: u64, want: Result<(), E>| {
        let got = check_image(segs, entry);
        let ok = match (&got, &want) {
            (Ok(_), Ok(())) => true,
            (Err(a), Err(b)) => core::mem::discriminant(a) == core::mem::discriminant(b),
            _ => false,
        };
        if !ok {
            crate::test::line(format_args!("user_image {} got={:?}", name, got));
        }
        ok
    };
    let mut ok = true;
    // DOS-027: storlekar och adresser.
    ok &= check("ok", &[rx(CODE, 1)], CODE, Ok(()));
    ok &= check("pages_max", &[rx(CODE, u64::MAX)], CODE, Err(E::BadRange));
    ok &= check("pages_2^52", &[rx(CODE, 1 << 52)], CODE, Err(E::BadRange));
    ok &= check("pages_2^40", &[rx(CODE, 1 << 40)], CODE, Err(E::BadRange));
    ok &= check("vaddr_wrap", &[rx(0xFFFF_FFFF_FFFF_F000, 2)], CODE, Err(E::BadRange));
    ok &= check("vaddr_kernel", &[rx(0xFFFF_8000_0000_0000, 1)], 0xFFFF_8000_0000_0000, Err(E::BadRange));
    ok &= check("cross_user_end", &[rx(USER_END - P, 2)], USER_END - P, Err(E::BadRange));
    ok &= check("below_min", &[rx(USER_MIN - P, 1)], USER_MIN - P, Err(E::BadRange));
    ok &= check("zero_page", &[rx(0, 1)], 0, Err(E::BadRange));
    ok &= check("unaligned", &[rx(CODE + 1, 1)], CODE + 1, Err(E::BadSegment));
    ok &= check("no_pages", &[rx(CODE, 0)], CODE, Err(E::BadSegment));
    ok &= check("bytes_too_long", &[Segment { vaddr: CODE, bytes: &big, pages: 1, flags: MapFlags::RX }], CODE, Err(E::BadSegment));
    ok &= check("w_and_x", &[seg(CODE, 1, wx)], CODE, Err(E::BadSegment));
    ok &= check("too_many_pages", &[rx(CODE, max - stack_pages + 1)], CODE, Err(E::TooLarge));
    ok &= check("max_pages", &[rx(CODE, max - stack_pages)], CODE, Ok(()));
    ok &= check("sum_too_large", &[rx(CODE, max / 2), rw(CODE + (max / 2) * P, max / 2)], CODE, Err(E::TooLarge));
    ok &= check("too_many_segments", &many, CODE, Err(E::TooLarge));
    // Överlapp: delvis, helt, inneslutet, angränsande (tillåtet).
    ok &= check("overlap_partial", &[rx(CODE, 2), rw(CODE + P, 2)], CODE, Err(E::Overlap));
    ok &= check("overlap_full", &[rx(CODE, 2), rw(CODE, 2)], CODE, Err(E::Overlap));
    ok &= check("overlap_inside", &[rx(CODE, 4), rw(CODE + P, 1)], CODE, Err(E::Overlap));
    ok &= check("overlap_reverse", &[rw(CODE + P, 1), rx(CODE, 4)], CODE, Err(E::Overlap));
    ok &= check("adjacent", &[rx(CODE, 2), rw(CODE + 2 * P, 2)], CODE, Ok(()));
    // Stacken och skyddssidan under den.
    ok &= check("stack_overlap", &[rx(STACK_REGION.start + P, 1)], STACK_REGION.start + P, Err(E::Overlap));
    ok &= check("stack_guard", &[rx(STACK_REGION.start, 1)], STACK_REGION.start, Err(E::Overlap));
    ok &= check("into_stack", &[rx(below_stack, 2)], below_stack, Err(E::Overlap));
    ok &= check("over_stack", &[rx(STACK_REGION.start - P, 8)], STACK_REGION.start - P, Err(E::Overlap));
    ok &= check("below_guard", &[rx(below_stack, 1)], below_stack, Ok(()));
    // DOS-028: ingångspunkten.
    ok &= check("entry_unmapped", &[rx(CODE, 1)], CODE + 16 * P, Err(E::BadEntry));
    ok &= check("entry_nx", &[rx(CODE, 1), rw(CODE + P, 1)], CODE + P, Err(E::BadEntry));
    ok &= check("entry_kernel", &[rx(CODE, 1)], 0xFFFF_FFFF_8000_0000, Err(E::BadEntry));
    ok &= check("entry_noncanonical", &[rx(CODE, 1)], USER_END, Err(E::BadEntry));
    ok &= check("entry_noncanonical_high", &[rx(CODE, 1)], 0x8000_0000_0000_0000, Err(E::BadEntry));
    ok &= check("entry_after_end", &[rx(CODE, 1)], CODE + P, Err(E::BadEntry));
    ok &= check("entry_last_byte", &[rx(CODE, 1)], CODE + P - 1, Ok(()));
    ok &= check("entry_zero", &[rx(CODE, 1)], 0, Err(E::BadEntry));
    ok &= check("no_segments", &[], CODE, Err(E::BadEntry));
    // `spawn` med felaktiga avbilder: inga sidor, inga trådar, ingen process.
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let bad: [(&[Segment], u64); 4] = [
        (&[rx(CODE, 1), rw(CODE + P, 1)], CODE + P),
        (&[rx(CODE, 2), rw(CODE + P, 2)], CODE),
        (&[rx(CODE, 1 << 40)], CODE),
        (&[rx(CODE, 1)], 0xFFFF_FFFF_8000_0000),
    ];
    for (segs, entry) in bad {
        if process::spawn("user-bad-image", segs, entry, None).is_ok() {
            crate::test::line(format_args!("user_image spawn accepted entry={:#x}", entry));
            ok = false;
        }
    }
    drop(big);
    drop(many);
    ok & (crate::sched::list().len() == threads) & (crate::selftest::kept_frames() == kept)
}

/// FSGSBASE är av på varje kärna som är igång (DOS-029): CR4-biten läses
/// på varje kärna av en tråd som körs just där, och ett program som provar
/// `rdgsbase` får #UD på varje kärna. Med FSGSBASE på kunde ett program sätta
/// sin GS-bas till en adress i kärnhalvan, och undantagsstubben (som avgör
/// `swapgs` efter GS-basens tecken) skulle då tro att undantaget kom från
/// kärnan.
#[cfg(target_arch = "x86_64")]
pub fn test_fsgsbase() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static ON: AtomicU64 = AtomicU64::new(0);
    static CHECKED: AtomicU64 = AtomicU64::new(0);
    ON.store(0, Ordering::Relaxed);
    CHECKED.store(0, Ordering::Relaxed);
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut want = 0u64;
    let mut ok = true;
    for (cpu, _) in crate::arch::smp::cpus() {
        want |= 1 << cpu;
        let r = crate::sched::spawn_on(cpu, "fsgsbase-check", move || {
            let me = crate::arch::cpu_index();
            if crate::arch::user::fsgsbase_enabled() || me != cpu {
                ON.fetch_or(1 << cpu, Ordering::Relaxed);
            }
            CHECKED.fetch_or(1 << cpu, Ordering::Release);
        });
        ok &= r.is_ok();
    }
    let deadline = crate::sched::deadline_after_ms(5000);
    while CHECKED.load(Ordering::Acquire) != want && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
    let checked = CHECKED.load(Ordering::Acquire);
    let on = ON.load(Ordering::Relaxed);
    if checked != want || on != 0 {
        crate::test::line(format_args!("fsgsbase cpus={:#x} checked={:#x} on={:#x}", want, checked, on));
        ok = false;
    }
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_rdgsbase_start, &disruption_ut_rdgsbase_end) };
    for (cpu, _) in crate::arch::smp::cpus() {
        EXPECTED_FAULTS.fetch_add(1, Ordering::Relaxed);
        let got = run("user-rdgsbase", code, Some(cpu)).and_then(|p| p.wait(10_000));
        if got != Some(ExitStatus::Faulted(6)) {
            crate::test::line(format_args!("fsgsbase rdgsbase cpu={} got={:?}", cpu, got));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}

/// Samtidiga trådavslut (DOS-030): fyra trådar per process gör
/// `thread_exit` i samma ögonblick, på flera kärnor, i många processer
/// samtidigt. Varje process ska sluta med `Exited(0)` och 0 trådar; förut
/// kunde två trådar båda tro att de inte var sist och lämna processen utan
/// status (då ger `wait` `None`).
#[cfg(target_arch = "x86_64")]
pub fn test_thread_exit_race() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_threxit_start, &disruption_ut_threxit_end) };
    let cpus = crate::arch::smp::online_count();
    let mut ok = true;
    for round in 0..16 {
        let mut procs = alloc::vec::Vec::new();
        // Inte bundna till kärnor: trådarna sprids ändå över alla kärnor av
        // schemaläggaren. (En bunden huvudtråd kunde svältas ut av de
        // snurrande trådarna med 16 kärnor; se CHANGELOG, eget fel.)
        // Högst 8 processer (32 trådar): med 16 kärnor tar IST- och
        // startstackarna redan 64 av de 128 stackplatserna.
        for _ in 0..cpus.clamp(2, 8) {
            match run("user-threxit", code, None) {
                Some(p) => procs.push(p),
                None => return false,
            }
        }
        for p in &procs {
            let got = p.wait(20_000);
            if got != Some(ExitStatus::Exited(0)) || p.threads() != 0 {
                crate::test::line(format_args!("thread_exit_race round={} got={:?} threads={}", round, got, p.threads()));
                ok = false;
            }
        }
        // Städa bort trådarna innan nästa omgång (tråd- och stackplatserna
        // är begränsade).
        drop(procs);
        ok &= crate::sched::wait_threads(threads, 5000);
    }
    ok & crate::sched::wait_threads(threads, 5000) & (crate::selftest::kept_frames() == kept)
}

/// `debug_write` vid minnesbrist (DOS-033): bufferten allokeras fallibelt,
/// så programmet får NO_MEMORY och kärnan kör vidare. Felet injiceras för
/// exakt den storleken (3001 byte, ingen annan kod allokerar just den) och
/// bara en gång; nästa anrop lyckas.
#[cfg(target_arch = "x86_64")]
pub fn test_debug_write_oom() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_dwoom_start, &disruption_ut_dwoom_end) };
    let mut got = None;
    let text = crate::syscall::capture_debug_write(|| {
        crate::mm::heap::fail_next_alloc(3001, None);
        got = run_wait("user-dwoom", code, None);
    });
    crate::mm::heap::fail_next_alloc(0, None);
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("debug_write_oom got={:?} text={}", got, text.len()));
    }
    let ok = got == Some(ExitStatus::Exited(42)) && text.len() == 3001 && text.iter().all(|&b| b == 0);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// `mem_map` när en mellanliggande sidtabell inte kan skapas (DOS-034):
/// felkoden ska vara NO_MEMORY som vid annan minnesbrist, inget ska ligga
/// kvar, och samma anrop ska lyckas när minnet räcker igen. Felet injiceras
/// först när programmet kört igång (dess egna tabeller är redan skapade).
#[cfg(target_arch = "x86_64")]
pub fn test_mem_map_table_oom() -> bool {
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    // SAFETY: symboler från global_asm ovan.
    let code = unsafe { bytes(&disruption_ut_tblom_start, &disruption_ut_tblom_end) };
    let Some(p) = run("user-tblom", code, None) else { return false };
    let flag = 0x1000_0000u64;
    let deadline = crate::time::ticks() + 5 * crate::time::HZ;
    let mut ready = false;
    while !ready && crate::time::ticks() < deadline {
        let mut v = [0u8; 8];
        ready = p.space().copy_from_user(flag, &mut v).is_ok() && u64::from_le_bytes(v) == 1;
        if !ready {
            crate::sched::sleep_ms(1);
        }
    }
    crate::arch::paging::fail_next_user_table(true);
    let mut ok = ready && p.space().copy_to_user(flag, &2u64.to_le_bytes()).is_ok();
    let got = p.wait(10_000);
    crate::arch::paging::fail_next_user_table(false);
    if got != Some(ExitStatus::Exited(42)) {
        crate::test::line(format_args!("mem_map_table_oom got={:?}", got));
        ok = false;
    }
    drop(p);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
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
pub fn test_user_io() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_user_mem() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_ist() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_user_image() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_fsgsbase() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_thread_exit_race() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_debug_write_oom() -> bool {
    true
}
#[cfg(not(target_arch = "x86_64"))]
pub fn test_mem_map_table_oom() -> bool {
    true
}
