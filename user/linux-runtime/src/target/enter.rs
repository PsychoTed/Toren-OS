// SPDX-License-Identifier: MIT OR Apache-2.0
//! The way between the program and the runtime.
//!
//! The kernel sends each `syscall` instruction of the program to `linux_entry`, with all registers
//! as the program left them, `rcx` the address to return to and `r11` the flags, as the processor
//! put them (`libtoren::syscall_redirect`). Those in the runtime's own code go to the kernel as
//! always. The program's stack is never touched: the 128 bytes below it are in use.
//!
//! GS points to the thread's `Area`, and FS belongs to the program. This crate and the library are compiled
//! without vector registers, so those still have the program's values here. Going back needs no
//! system call and changes all registers, as the end of a signal handler wants it: nothing after
//! `popfq` changes the flags, and the last jump takes its address from memory.
//!
//! When the program faults, or another thread interrupts it, the kernel itself writes its registers to the
//! area and sends the thread to `linux_event` (`libtoren::thread_upcall`). That never happens in the
//! runtime's own code: an interruption waits until the jump at the end, and a fault here ends the
//! process.

use super::threads::{self, Event, FREE, LAST_CALL, Place};
use core::arch::{global_asm, naked_asm};
use core::convert::Infallible;
use core::mem::offset_of;
use core::sync::atomic::AtomicU32;
use libtoren::Error;
use toren_linux::{Bases, Exception, Registers};

/// What `linux_entry` finds through GS. Every thread has its own.
#[repr(C)]
pub struct Area {
    /// The program's registers while the runtime runs. The kernel writes them and the next three.
    pub registers: Registers,
    /// The number of the exception, or `INTERRUPTED`.
    pub cause: u64,
    pub error: u64,
    pub address: u64,
    /// The end of the runtime's stack for this thread.
    pub stack: u64,
    /// The address of this area.
    pub itself: u64,
    /// The place among the threads.
    pub place: usize,
    /// The last two instructions on the way to a program with a GS base of its own (`linux_last_jumps`).
    pub last_jump: u64,
    /// The one that is taken this time.
    way_out: u64,
    /// The address of what those two need (`Place::jump`).
    pub jump: u64,
    /// The program's.
    pub bases: Bases,
    pub vectors: Vectors,
}

/// What `fxsave64` writes.
#[repr(C, align(16))]
pub struct Vectors([u8; 512]);

impl Area {
    pub const EMPTY: Area = Area {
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
            segments: 0,
        },
        cause: 0,
        error: 0,
        address: 0,
        stack: 0,
        itself: 0,
        place: 0,
        last_jump: 0,
        way_out: 0,
        jump: 0,
        bases: Bases { fs: 0, gs: 0 },
        vectors: Vectors([0; 512]),
    };

    /// Keep the program's floating point and vector registers, for a new thread.
    pub fn save_vectors(&mut self) {
        // SAFETY: the field has the size and the alignment that the instruction wants.
        unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) &raw mut self.vectors) };
    }
}

const _: () = assert!(offset_of!(Area, registers) == 0 && offset_of!(Area, address) == 21 * 8);

global_asm!(
    ".global linux_event",
    ".hidden linux_event",
    "linux_event:",
    "mov rsp, gs:[{stack}]",
    "mov rdi, gs:[{itself}]",
    "call {event}",
    "jmp linux_resume",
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
    "mov rdi, gs:[{itself}]",
    "call {answer}",
    ".global linux_resume",
    ".hidden linux_resume",
    "linux_resume:",
    "cmp qword ptr gs:[{gs}], 0",
    "jne 2f",
    "cmp qword ptr gs:[{segments}], 0",
    "jne 2f",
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
    // The program has a GS base of its own, or goes on in 32-bit code. After this call the runtime's is gone, so all registers come
    // from the area by its address. The kernel gives the runtime's back at the next entry.
    "2:",
    "mov rbx, gs:[{itself}]",
    "mov rsi, gs:[{gs}]",
    "mov edi, 1",
    "mov eax, 9",
    "syscall",
    "test eax, eax",
    "jnz 3f",
    "mov rdx, [rbx + {jump}]",
    "mov rax, [rbx + {rsp}]",
    "mov [rdx], rax",
    "mov rax, [rbx + {rip}]",
    "mov rsi, [rbx + {last_jump}]",
    // In 32-bit code: the address becomes a far one, with the segment above it, and the jump is the other one
    // of this place. Such code can have its stack in another segment than 0x2b. The kernel only writes this
    // word when an event comes from the program, so it is 0 again for the next system call.
    "mov ecx, [rbx + {segments}]",
    "test ecx, ecx",
    "jz 4f",
    "mov qword ptr [rbx + {segments}], 0",
    "add rsi, {far}",
    "mov edi, ecx",
    "shr edi, 16",
    "mov ss, edi",
    "movzx ecx, cx",
    "shl rcx, 32",
    "or rax, rcx",
    "4:",
    "mov [rbx + {way_out}], rsi",
    "mov [rdx + 8], rax",
    // Nothing is pushed from here on: what is below `rsp` is the area.
    "lea rsp, [rbx + {rflags}]",
    "popfq",
    "mov rsp, rbx",
    "pop rax",
    "pop rbx",
    "pop rcx",
    "pop rdx",
    "pop rsi",
    "pop rdi",
    "pop rbp",
    "lea rsp, [rsp + 8]",
    "pop r8",
    "pop r9",
    "pop r10",
    "pop r11",
    "pop r12",
    "pop r13",
    "pop r14",
    "pop r15",
    "jmp qword ptr [rsp + {way_out} - {rip}]",
    "3: ud2",
    gs = const offset_of!(Area, bases) + offset_of!(Bases, gs),
    last_jump = const offset_of!(Area, last_jump),
    way_out = const offset_of!(Area, way_out),
    far = const LAST_JUMP / 2,
    segments = const offset_of!(Area, registers.segments),
    jump = const offset_of!(Area, jump),
    stack = const offset_of!(Area, stack),
    itself = const offset_of!(Area, itself),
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
    event = sym event,
);

/// How many bytes each of `linux_last_jumps` has: one half for 64-bit code, the other for 32-bit code.
const LAST_JUMP: usize = 32;

// The last register is `rsp`, and then nothing is left to find the area with. So each place has two
// instructions of its own, which know where the program's `rsp` and `rip` were put for them, and two
// more that load CS too.
global_asm!(
    ".balign {size}",
    ".global linux_last_jumps",
    ".hidden linux_last_jumps",
    "linux_last_jumps:",
    ".set linux_place, 0",
    ".rept {places}",
    "mov rsp, [rip + {first} + linux_place + {rsp}]",
    "jmp qword ptr [rip + {first} + linux_place + {rip}]",
    ".balign {size} / 2",
    "mov rsp, [rip + {first} + linux_place + {rsp}]",
    "jmp fword ptr [rip + {first} + linux_place + {rip}]",
    ".balign {size}",
    ".set linux_place, linux_place + {stride}",
    ".endr",
    size = const LAST_JUMP,
    places = const threads::THREADS,
    stride = const size_of::<Place>(),
    first = sym threads::PLACES,
    rsp = const offset_of!(Place, jump),
    rip = const offset_of!(Place, jump) + 8,
);

/// Where a program that uses `place` leaves the runtime.
pub fn last_jump(place: usize) -> u64 {
    linux_last_jumps as *const () as u64 + (place * LAST_JUMP) as u64
}

unsafe extern "C" {
    fn linux_last_jumps();
    fn linux_entry();
    fn linux_event();
    fn linux_resume() -> !;
    static __ehdr_start: u8;
}

/// # Safety
/// Only for `linux_entry`, with the area of the thread that calls.
unsafe extern "C" fn answer(area: *mut Area) {
    // SAFETY: from the contract. A thread's area belongs to that thread alone while it runs.
    let area = unsafe { &mut *area };
    threads::answer(area.place, &mut area.registers, Event::Syscall);
}

/// # Safety
/// Only for `linux_event`, with the area of the thread that calls.
unsafe extern "C" fn event(area: *mut Area) {
    // SAFETY: as in `answer`.
    let area = unsafe { &mut *area };
    let event = if area.cause == libtoren::INTERRUPTED {
        Event::Interrupt
    } else {
        // The processor's numbers and error codes have 32 bits.
        Event::Fault(Exception {
            number: area.cause as u32,
            error: area.error as u32,
            address: area.address,
        })
    };
    threads::answer(area.place, &mut area.registers, event);
}

/// GS points to `area`, now and each time this thread comes here from the program.
///
/// # Safety
/// `area` is ready and belongs to this thread.
unsafe fn set_own_base(area: *mut Area) -> Result<(), Error> {
    // SAFETY: nothing in the runtime uses GS otherwise.
    unsafe {
        libtoren::thread_set_base(1, area as u64)?;
        libtoren::thread_set_base(2, area as u64)
    }
}

/// Let the kernel send this thread's faults and interruptions here. Returns the thread's number.
///
/// # Safety
/// `area` is ready and belongs to this thread, and GS points to it.
unsafe fn receive_events(area: *mut Area) -> Result<u64, Error> {
    // SAFETY: `linux_event` follows the contract, and the area begins with what the kernel writes.
    unsafe { libtoren::thread_upcall(linux_event as *const () as u64, area as u64) }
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

/// Start the program in the thread that calls. Only an error comes back.
///
/// # Safety
/// `area` is ready and belongs to this thread.
pub unsafe fn program(area: *mut Area) -> Result<Infallible, Error> {
    let (code, len) = own_code().ok_or(Error::NotSupported)?;
    // SAFETY: nothing in the runtime uses GS otherwise. `linux_entry` follows the contract of the
    // redirection, and the area is ready for it.
    unsafe {
        set_own_base(area)?;
        libtoren::syscall_redirect(linux_entry as *const () as u64, code, len)?;
        threads::first_starts(receive_events(area)?);
        linux_resume()
    }
}

/// Where a copy of this process starts, on the runtime stack of the thread that made it.
///
/// # Safety
/// Only for `process_clone`, with that thread's area.
#[unsafe(naked)]
pub unsafe extern "C" fn copy_entry(area: *mut Area) -> ! {
    naked_asm!("call {}", "ud2", sym copy_started)
}

/// # Safety
/// As for `copy_entry`.
unsafe extern "C" fn copy_started(area: *mut Area) -> ! {
    // SAFETY: this is the only thread here, and the area is the one of the thread that it goes on for. As
    // in `program` and `started`.
    unsafe {
        super::heap::free_in_copy();
        let ready = own_code()
            .ok_or(Error::NotSupported)
            .and_then(|(code, len)| {
                set_own_base(area)?;
                libtoren::syscall_redirect(linux_entry as *const () as u64, code, len)?;
                receive_events(area)
            });
        let Ok(number) = ready else {
            super::fail("a copy of the program cannot start");
        };
        core::arch::asm!("fxrstor64 [{}]", in(reg) &raw const (*area).vectors);
        threads::go_on((*area).place, number, &mut (*area).registers);
        linux_resume()
    }
}

/// Where a new thread starts, on its own runtime stack.
///
/// # Safety
/// Only for `thread_create`, with the address of the new thread's area.
#[unsafe(naked)]
pub unsafe extern "C" fn thread_entry(area: *mut Area) -> ! {
    // The stack's end is aligned to 16 bytes, as `call` wants it.
    naked_asm!("call {}", "ud2", sym started)
}

/// # Safety
/// As for `thread_entry`.
unsafe extern "C" fn started(area: *mut Area) -> ! {
    // SAFETY: the area is this thread's own from its first instruction on. Nothing in the runtime
    // uses FS or GS otherwise, nor the vector registers.
    unsafe {
        let fs_base = (*area).bases.fs;
        if set_own_base(area).is_err()
            || libtoren::thread_set_base(0, fs_base).is_err()
            || receive_events(area).is_err()
        {
            super::fail("a thread cannot start");
        }
        threads::wait_for_start((*area).place);
        core::arch::asm!("fxrstor64 [{}]", in(reg) &raw const (*area).vectors);
        linux_resume()
    }
}

/// End this thread, and give its area and its stack to the next one that starts.
///
/// # Safety
/// `state` is that of the caller's place, and nothing of its stack or area is needed any more.
#[unsafe(naked)]
pub unsafe extern "C" fn leave(state: &AtomicU32) -> ! {
    // From the first instruction on another thread can use the stack, so there is none here.
    naked_asm!(
        "mov dword ptr [rdi], {free}",
        "mov eax, {exit}",
        "syscall",
        "ud2",
        free = const FREE,
        exit = const LAST_CALL,
    )
}

/// Call `function` on another stack.
///
/// # Safety
/// `end` is the end of a stack that nothing else uses, aligned to 16 bytes.
#[unsafe(naked)]
pub unsafe extern "C" fn on_stack(end: u64, function: extern "C" fn(u64) -> !, argument: u64) -> ! {
    naked_asm!("mov rsp, rdi", "mov rdi, rdx", "call rsi", "ud2")
}
