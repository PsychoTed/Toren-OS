// SPDX-License-Identifier: MIT OR Apache-2.0
//! The way between the program and the runtime.
//!
//! The kernel sends each `syscall` instruction of the program to `linux_entry`, with all registers
//! as the program left them, `rcx` the address to return to and `r11` the flags, as the processor
//! put them (`libtoren::syscall_redirect`). Those in the runtime's own code go to the kernel as
//! always. The program's stack is never touched: the 128 bytes below it are in use.
//!
//! GS points to `Area`, and FS belongs to the program. This crate and the library are compiled
//! without vector registers, so those still have the program's values here. Going back needs no
//! system call and changes all registers, as the end of a signal handler wants it: nothing after
//! `popfq` changes the flags, and the last jump takes its address from memory.

use super::Runtime;
use core::arch::{global_asm, naked_asm};
use core::cell::UnsafeCell;
use core::convert::Infallible;
use core::mem::offset_of;
use libtoren::Error;
use toren_linux::Registers;

/// What `linux_entry` finds through GS.
struct Area {
    /// The program's registers while the runtime runs.
    registers: Registers,
    /// The end of the runtime's stack.
    stack: u64,
    runtime: Option<Runtime>,
}

struct Only(UnsafeCell<Area>);

// SAFETY: this process has one thread.
unsafe impl Sync for Only {}

static AREA: Only = Only(UnsafeCell::new(Area {
    registers: Registers {
        rax: 0,
        rbx: 0,
        rcx: 0,
        rdx: 0,
        rsi: 0,
        rdi: 0,
        rbp: 0,
        rsp: 0,
        r8: 0,
        r9: 0,
        r10: 0,
        r11: 0,
        r12: 0,
        r13: 0,
        r14: 0,
        r15: 0,
        rip: 0,
        rflags: 0,
    },
    stack: 0,
    runtime: None,
}));

global_asm!(
    ".global linux_entry",
    ".hidden linux_entry",
    "linux_entry:",
    "mov gs:[{rsp}], rsp",
    "mov rsp, gs:[{stack}]",
    "mov gs:[{rax}], rax",
    "mov gs:[{rbx}], rbx",
    "mov gs:[{rcx}], rcx",
    "mov gs:[{rdx}], rdx",
    "mov gs:[{rsi}], rsi",
    "mov gs:[{rdi}], rdi",
    "mov gs:[{rbp}], rbp",
    "mov gs:[{r8}], r8",
    "mov gs:[{r9}], r9",
    "mov gs:[{r10}], r10",
    "mov gs:[{r11}], r11",
    "mov gs:[{r12}], r12",
    "mov gs:[{r13}], r13",
    "mov gs:[{r14}], r14",
    "mov gs:[{r15}], r15",
    "mov gs:[{rip}], rcx",
    "mov gs:[{rflags}], r11",
    // The stack's end is aligned to 16 bytes, as `call` wants it.
    "call {answer}",
    ".global linux_resume",
    ".hidden linux_resume",
    "linux_resume:",
    "mov rsp, gs:[{stack}]",
    "push qword ptr gs:[{rflags}]",
    "popfq",
    "mov rax, gs:[{rax}]",
    "mov rbx, gs:[{rbx}]",
    "mov rcx, gs:[{rcx}]",
    "mov rdx, gs:[{rdx}]",
    "mov rsi, gs:[{rsi}]",
    "mov rdi, gs:[{rdi}]",
    "mov rbp, gs:[{rbp}]",
    "mov r8, gs:[{r8}]",
    "mov r9, gs:[{r9}]",
    "mov r10, gs:[{r10}]",
    "mov r11, gs:[{r11}]",
    "mov r12, gs:[{r12}]",
    "mov r13, gs:[{r13}]",
    "mov r14, gs:[{r14}]",
    "mov r15, gs:[{r15}]",
    "mov rsp, gs:[{rsp}]",
    "jmp qword ptr gs:[{rip}]",
    stack = const offset_of!(Area, stack),
    rax = const offset_of!(Area, registers.rax),
    rbx = const offset_of!(Area, registers.rbx),
    rcx = const offset_of!(Area, registers.rcx),
    rdx = const offset_of!(Area, registers.rdx),
    rsi = const offset_of!(Area, registers.rsi),
    rdi = const offset_of!(Area, registers.rdi),
    rbp = const offset_of!(Area, registers.rbp),
    rsp = const offset_of!(Area, registers.rsp),
    r8 = const offset_of!(Area, registers.r8),
    r9 = const offset_of!(Area, registers.r9),
    r10 = const offset_of!(Area, registers.r10),
    r11 = const offset_of!(Area, registers.r11),
    r12 = const offset_of!(Area, registers.r12),
    r13 = const offset_of!(Area, registers.r13),
    r14 = const offset_of!(Area, registers.r14),
    r15 = const offset_of!(Area, registers.r15),
    rip = const offset_of!(Area, registers.rip),
    rflags = const offset_of!(Area, registers.rflags),
    answer = sym answer,
);

unsafe extern "C" {
    fn linux_entry();
    fn linux_resume() -> !;
    static __ehdr_start: u8;
}

extern "C" fn answer() {
    // SAFETY: only `linux_entry` calls this, after `program` filled the area. The program does not
    // run meanwhile, and the runtime makes no redirected calls, so there is no other reference.
    let area = unsafe { &mut *AREA.0.get() };
    if let Some(runtime) = &mut area.runtime {
        runtime.syscall(&mut area.registers);
    }
}

/// The runtime's executable segment, from the headers that the linker put at the start of the
/// image.
fn own_code() -> Option<(u64, u64)> {
    let start = &raw const __ehdr_start;
    // SAFETY: the first segment of every program here has its ELF header and its program headers
    // (`libtoren::relocate` reads them too).
    let headers = unsafe {
        let table = start.add(32).cast::<u64>().read() as usize;
        let count = start.add(56).cast::<u16>().read();
        core::slice::from_raw_parts(start.add(table).cast::<[u64; 7]>(), count.into())
    };
    const LOAD_EXECUTABLE: u64 = 1 | 1 << 32;
    let [_, _, address, _, _, size, _] = headers
        .iter()
        .find(|h| h[0] & LOAD_EXECUTABLE == LOAD_EXECUTABLE && h[0] as u32 == 1)?;
    Some((start as u64 + address, *size))
}

/// Start the program. Only an error comes back.
pub fn program(runtime: Runtime, stack: u64, registers: Registers) -> Result<Infallible, Error> {
    let area = AREA.0.get();
    // SAFETY: the program does not run yet, so nothing else uses the area.
    unsafe {
        *area = Area {
            registers,
            stack,
            runtime: Some(runtime),
        };
    }
    let (code, len) = own_code().ok_or(Error::NotSupported)?;
    // SAFETY: nothing in the runtime uses GS otherwise. `linux_entry` follows the contract of the
    // redirection, and the area is ready for it.
    unsafe {
        libtoren::thread_set_base(1, area as u64)?;
        libtoren::syscall_redirect(linux_entry as *const () as u64, code, len)?;
        linux_resume()
    }
}

/// Call `function` on another stack.
///
/// # Safety
/// `end` is the end of a stack that nothing else uses, aligned to 16 bytes.
#[unsafe(naked)]
pub unsafe extern "C" fn on_stack(end: u64, function: extern "C" fn(u64) -> !, argument: u64) -> ! {
    naked_asm!("mov rsp, rdi", "mov rdi, rdx", "call rsi", "ud2")
}
