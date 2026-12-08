//! Felhantering: Rust-panik och CPU-undantag hamnar här.

use crate::console::{CONSOLE, Color};
use crate::{arch, cprint, println};

fn take_console() {
    // Vi kan ha kraschat mitt i en utskrift.
    unsafe { CONSOLE.force_unlock() };
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    take_console();
    println!();
    cprint!(Color::Red, "*** KÄRNPANIK ***\n");
    println!("{}", info);
    println!("Systemet har stoppats. Starta om maskinen.");
    arch::halt()
}

#[cfg(target_arch = "x86_64")]
const EXCEPTIONS: [&str; 32] = [
    "Division med noll", "Debug", "NMI", "Brytpunkt", "Overflow", "Bound range",
    "Ogiltig instruktion", "Ingen FPU", "Dubbelfel", "Coprocessor segment",
    "Ogiltigt TSS", "Segment saknas", "Stackfel", "Allmänt skyddsfel", "Sidfel",
    "Reserverad", "x87-flyttalsfel", "Justeringsfel", "Maskinkontroll", "SIMD-flyttalsfel",
    "Virtualiseringsfel", "Kontrollskydd", "Reserverad", "Reserverad", "Reserverad",
    "Reserverad", "Reserverad", "Reserverad", "Hypervisor injection", "VMM communication",
    "Säkerhetsundantag", "Reserverad",
];

/// Anropas från assembler-stubben i `arch::x86_64::idt`.
#[cfg(target_arch = "x86_64")]
pub extern "C" fn exception(f: &arch::idt::Frame) -> ! {
    take_console();
    let name = EXCEPTIONS.get(f.vector as usize).copied().unwrap_or("?");
    println!();
    cprint!(Color::Red, "*** CPU-UNDANTAG {}: {} ***\n", f.vector, name);
    println!("RIP={:#018x}  CS={:#x}  RFLAGS={:#x}  felkod={:#x}", f.rip, f.cs, f.rflags, f.error);
    println!("RSP={:#018x}  RBP={:#018x}", f.rsp, f.rbp);
    println!("RAX={:#018x}  RBX={:#018x}  RCX={:#018x}", f.rax, f.rbx, f.rcx);
    println!("RDX={:#018x}  RSI={:#018x}  RDI={:#018x}", f.rdx, f.rsi, f.rdi);
    if f.vector == 14 {
        println!("Adress som orsakade sidfelet (CR2): {:#018x}", arch::idt::read_cr2());
    }
    println!("Systemet har stoppats. Starta om maskinen.");
    arch::halt()
}
