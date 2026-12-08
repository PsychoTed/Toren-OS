//! Felhantering: Rust-panik och CPU-undantag hamnar här.

use crate::console::{CONSOLE, Color};
use crate::i18n::{Msg, t};
use crate::{arch, cprint, println};

fn take_console() {
    // Vi kan ha kraschat mitt i en utskrift.
    unsafe { CONSOLE.force_unlock() };
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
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

/// Anropas från assembler-stubben i `arch::x86_64::idt`.
#[cfg(target_arch = "x86_64")]
pub extern "C" fn exception(f: &arch::idt::Frame) -> ! {
    take_console();
    let name = EXCEPTIONS.get(f.vector as usize).copied().unwrap_or("?");
    println!();
    cprint!(Color::Red, "{} {}: {} ***\n", t(Msg::CpuException), f.vector, name);
    println!("RIP={:#018x}  CS={:#x}  RFLAGS={:#x}  {}={:#x}", f.rip, f.cs, f.rflags, t(Msg::ErrorCode), f.error);
    println!("RSP={:#018x}  RBP={:#018x}", f.rsp, f.rbp);
    println!("RAX={:#018x}  RBX={:#018x}  RCX={:#018x}", f.rax, f.rbx, f.rcx);
    println!("RDX={:#018x}  RSI={:#018x}  RDI={:#018x}", f.rdx, f.rsi, f.rdi);
    if f.vector == 14 {
        println!("{} {:#018x}", t(Msg::PageFaultAddr), arch::idt::read_cr2());
    }
    println!("{}", t(Msg::Halted));
    arch::halt()
}
