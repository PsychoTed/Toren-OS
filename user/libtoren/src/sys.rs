// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    Error,
    startup::{HEADER_SIZE, Startup, declared_size},
};

#[cfg(all(any(target_os = "none", toren), target_arch = "x86_64"))]
fn kernel(number: u64, [a, b, mut c, d, e, f]: [u64; 6]) -> (u64, u64) {
    let mut status = number;
    // SAFETY: this is Toren's documented kernel entry instruction. The kernel
    // validates syscall arguments. Calls may access the supplied user buffers.
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") status,
            in("rdi") a, in("rsi") b, inlateout("rdx") c,
            in("r10") d, in("r8") e, in("r9") f,
            lateout("rcx") _, lateout("r11") _,
            options(nostack)
        );
    }
    (status, c)
}

#[cfg(all(any(target_os = "none", toren), target_arch = "aarch64"))]
fn kernel(number: u64, [a, b, c, d, e, f]: [u64; 6]) -> (u64, u64) {
    let (status, value);
    // SAFETY: as on x86-64. The kernel changes no other registers (docs/ABI.md).
    unsafe {
        core::arch::asm!(
            "svc #0",
            in("x8") number,
            inlateout("x0") a => status, inlateout("x1") b => value,
            in("x2") c, in("x3") d, in("x4") e, in("x5") f,
            options(nostack)
        );
    }
    (status, value)
}

#[cfg(not(any(target_os = "none", toren)))]
fn kernel(_: u64, _: [u64; 6]) -> (u64, u64) {
    (9, 0)
}

pub(crate) fn invoke(number: u64, args: [u64; 6]) -> Result<u64, Error> {
    let (status, value) = kernel(number, args);
    Error::from_status(status, value)
}

/// For a call whose value says more about the error.
pub(crate) fn invoke_explained(number: u64, args: [u64; 6]) -> Result<u64, (Error, u64)> {
    let (status, value) = kernel(number, args);
    Error::from_status(status, value).map_err(|error| (error, value))
}

/// Starts a Toren process using the block provided by its trusted loader.
///
/// # Safety
/// The loader must provide an immutable, readable startup allocation within
/// one page for the duration of this call. The fixed header and the checked
/// extent it describes must be readable.
pub unsafe fn enter(block: *const u8, main: fn(Startup<'_>) -> u32) -> ! {
    let page_size = crate::startup::MAX_STARTUP_SIZE;
    let remaining = page_size - block.addr() % page_size;
    if !block.is_null() && remaining >= HEADER_SIZE {
        // SAFETY: the loader contract guarantees the fixed header is readable.
        let header = unsafe { core::slice::from_raw_parts(block, HEADER_SIZE) };
        if let Ok(size) = declared_size(header)
            && size <= remaining
        {
            // SAFETY: the checked size lies within the readable, immutable startup page.
            let bytes = unsafe { core::slice::from_raw_parts(block, size) };
            if let Ok(startup) = Startup::parse(bytes)
                && crate::abi_version() == Ok(startup.abi_version())
            {
                crate::exit(main(startup));
            }
        }
    }
    let _ = crate::debug_write("ipc-demo: FAIL invalid startup block or ABI\n");
    crate::exit(1)
}

/// The exit code of a program that panicked (DOS-202): the code Rust's own
/// runtime uses, so the desktop can tell a crash from an ordinary error exit.
pub const PANIC_EXIT_CODE: u32 = 101;
/// The longest panic line `panic_exit` writes, in bytes.
pub const PANIC_TEXT_MAX: usize = 512;

/// Writes into a fixed buffer and drops what does not fit, at a character
/// boundary: a panic must not allocate.
pub(crate) struct Bounded<'a> {
    buf: &'a mut [u8],
    len: usize,
    cut: bool,
}

impl<'a> Bounded<'a> {
    pub(crate) fn new(buf: &'a mut [u8]) -> Self {
        Bounded {
            buf,
            len: 0,
            cut: false,
        }
    }

    pub(crate) fn text(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl core::fmt::Write for Bounded<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.buf.len() - self.len;
        let mut n = s.len().min(room);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        if n < s.len() {
            self.cut = true;
            return Err(core::fmt::Error);
        }
        Ok(())
    }
}

/// The panic line `panic_exit` writes, `panicked at <file>:<line>:<column>:
/// <message>` and a newline, in `buf`; a message too long for it ends in
/// `...`. Returns the used length (always valid UTF-8).
pub fn panic_text(info: &core::panic::PanicInfo<'_>, buf: &mut [u8; PANIC_TEXT_MAX]) -> usize {
    use core::fmt::Write;
    // Room for "...\n" stays free.
    let (body, _) = buf.split_at_mut(PANIC_TEXT_MAX - 4);
    let mut out = Bounded::new(body);
    let _ = match info.location() {
        Some(at) => write!(
            out,
            "panicked at {}:{}:{}: {}",
            at.file(),
            at.line(),
            at.column(),
            info.message()
        ),
        None => write!(out, "panicked: {}", info.message()),
    };
    let (mut len, cut) = (out.len, out.cut);
    let tail: &[u8] = if cut { b"...\n" } else { b"\n" };
    buf[len..len + tail.len()].copy_from_slice(tail);
    len += tail.len();
    len
}

/// Report a panic on the console and end the process with
/// [`PANIC_EXIT_CODE`] (the `entry!` panic handler).
pub fn panic_exit(info: &core::panic::PanicInfo<'_>) -> ! {
    let mut buf = [0; PANIC_TEXT_MAX];
    let len = panic_text(info, &mut buf);
    if let Ok(text) = core::str::from_utf8(&buf[..len]) {
        let _ = crate::debug_write(text);
    }
    let (path, line) = info.location().map_or(("", 0), |at| (at.file(), at.line()));
    crate::panicked(path, line)
}

/// Makes a static PIE program runnable where the kernel put it (DOS-228): adds
/// the load address (the file is linked at 0) to every pointer in the image,
/// that is each entry of the `DT_RELA` (7) table, `DT_RELASZ` (8) bytes long.
/// The linker emits only `R_X86_64_RELATIVE` (8) for these programs
/// (user/check-elf.py); anything else ends the program with an invalid
/// instruction. The relocated tables (`PT_GNU_RELRO`) are then read-only for the
/// rest of the program's life (DOS-234).
///
/// The first call in `_start`, before any Rust code: a Rust function may read
/// a pointer that is not valid yet, so this is assembly. Keeps `rdi` (the
/// startup block), the callee-saved registers and the stack.
///
/// # Safety
/// Once, by the process's first instruction, before anything uses the image.
#[cfg(all(any(target_os = "none", toren), target_arch = "x86_64"))]
#[unsafe(naked)]
pub unsafe extern "C" fn relocate() {
    core::arch::naked_asm!(
        ".hidden _DYNAMIC",
        ".hidden __ehdr_start",
        "lea rsi, [rip + _DYNAMIC]",
        "lea rdx, [rip + __ehdr_start]",
        "xor r8d, r8d",
        "xor ecx, ecx",
        "2:",
        "mov rax, [rsi]",
        "mov r9, [rsi + 8]",
        "add rsi, 16",
        "cmp rax, 7",
        "cmove r8, r9",
        "cmp rax, 8",
        "cmove rcx, r9",
        "test rax, rax",
        "jnz 2b",
        "add r8, rdx",
        "add rcx, r8",
        "3:",
        "cmp r8, rcx",
        "jae 4f",
        "cmp qword ptr [r8 + 8], 8",
        "jne 5f",
        "mov rax, [r8]",
        "mov r9, [r8 + 16]",
        "add r9, rdx",
        "mov [rax + rdx], r9",
        "add r8, 24",
        "jmp 3b",
        "5:",
        "ud2",
        "4:",
        // The relocated tables are done. Make them read-only: find
        // PT_GNU_RELRO (0x6474e552) among the e_phnum (+56) program headers
        // (56 bytes each, from e_phoff, +32) ...
        "mov r8, [rdx + 32]",
        "add r8, rdx",
        "movzx ecx, word ptr [rdx + 56]",
        "6:",
        "test ecx, ecx",
        "jz 5b",
        "cmp dword ptr [r8], 0x6474e552",
        "je 7f",
        "add r8, 56",
        "dec ecx",
        "jmp 6b",
        "7:",
        // ... and give its pages to mem_read_only (48).
        "push rdi",
        "mov rdi, [r8 + 16]",
        "mov rsi, [r8 + 40]",
        "add rsi, rdi",
        "and rdi, -4096",
        "and rsi, -4096",
        "sub rsi, rdi",
        "add rdi, rdx",
        "xor edx, edx",
        "xor r10d, r10d",
        "xor r8d, r8d",
        "xor r9d, r9d",
        "mov eax, 48",
        "syscall",
        "pop rdi",
        "test rax, rax",
        "jnz 5b",
        "ret",
    )
}

/// The same for aarch64, whose relocations are `R_AARCH64_RELATIVE` (1027). Keeps `x0` (the
/// startup block), the callee-saved registers and the stack.
///
/// # Safety
/// Once, by the process's first instruction, before anything uses the image.
#[cfg(all(any(target_os = "none", toren), target_arch = "aarch64"))]
#[unsafe(naked)]
pub unsafe extern "C" fn relocate() {
    core::arch::naked_asm!(
        ".hidden _DYNAMIC",
        ".hidden __ehdr_start",
        "adrp x1, _DYNAMIC",
        "add x1, x1, :lo12:_DYNAMIC",
        "adrp x2, __ehdr_start",
        "add x2, x2, :lo12:__ehdr_start",
        "mov x3, xzr",
        "mov x4, xzr",
        "2:",
        "ldp x5, x6, [x1], #16",
        "cmp x5, #7",
        "csel x3, x6, x3, eq",
        "cmp x5, #8",
        "csel x4, x6, x4, eq",
        "cbnz x5, 2b",
        "add x3, x3, x2",
        "add x4, x4, x3",
        "3:",
        "cmp x3, x4",
        "b.hs 4f",
        "ldp x5, x6, [x3]",
        "cmp x6, #1027",
        "b.ne 5f",
        "ldr x7, [x3, #16]",
        "add x7, x7, x2",
        "str x7, [x5, x2]",
        "add x3, x3, #24",
        "b 3b",
        "5:",
        "udf #0",
        "4:",
        // PT_GNU_RELRO, as above.
        "ldr x3, [x2, #32]",
        "add x3, x3, x2",
        "ldrh w4, [x2, #56]",
        "movz w6, #0xe552",
        "movk w6, #0x6474, lsl #16",
        "6:",
        "cbz w4, 5b",
        "ldr w5, [x3]",
        "cmp w5, w6",
        "b.eq 7f",
        "add x3, x3, #56",
        "sub w4, w4, #1",
        "b 6b",
        "7:",
        "mov x9, x0",
        "ldr x0, [x3, #16]",
        "ldr x1, [x3, #40]",
        "add x1, x1, x0",
        "and x0, x0, #-4096",
        "and x1, x1, #-4096",
        "sub x1, x1, x0",
        "add x0, x0, x2",
        "mov x2, xzr",
        "mov x3, xzr",
        "mov x4, xzr",
        "mov x5, xzr",
        "mov x8, #48",
        "svc #0",
        "cbnz x0, 5b",
        "mov x0, x9",
        "ret",
    )
}

/// Defines the symbol `$name`, where a thread can start (`thread_create`). It calls `$main`, an
/// `extern "C" fn(u64) -> !`, with the thread's argument. The kernel enters without a return
/// address; on x86-64 the call gives the stack the alignment that a function expects.
#[macro_export]
macro_rules! thread_entry {
    ($name:literal, $main:path) => {
        #[cfg(target_arch = "x86_64")]
        core::arch::global_asm!(
            concat!(".global ", $name),
            concat!($name, ":"),
            "and rsp, -16",
            "call {main}",
            "ud2",
            main = sym $main,
        );
        #[cfg(target_arch = "aarch64")]
        core::arch::global_asm!(
            concat!(".global ", $name),
            concat!($name, ":"),
            "bl {main}",
            "udf #0",
            main = sym $main,
        );
    };
}

/// Defines a process entry that leaves the small startup stack: `$stack`, an
/// `extern "C" fn() -> u64`, maps a larger one and returns its top, and `$enter`, an
/// `extern "C" fn(*const u8) -> !`, runs there with the startup block.
#[macro_export]
macro_rules! entry_on_stack {
    ($stack:path, $enter:path) => {
        #[cfg(target_arch = "x86_64")]
        core::arch::global_asm!(
            ".global _start",
            ".type _start,@function",
            "_start:",
            "call {relocate}",
            "mov r12, rdi",
            "call {stack}",
            "mov rsp, rax",
            "mov rdi, r12",
            "call {enter}",
            "ud2",
            relocate = sym $crate::relocate,
            stack = sym $stack,
            enter = sym $enter,
        );
        #[cfg(target_arch = "aarch64")]
        core::arch::global_asm!(
            ".global _start",
            ".type _start,@function",
            "_start:",
            "bl {relocate}",
            "mov x19, x0",
            "bl {stack}",
            "mov sp, x0",
            "mov x0, x19",
            "bl {enter}",
            "udf #0",
            relocate = sym $crate::relocate,
            stack = sym $stack,
            enter = sym $enter,
        );
    };
}

/// Defines the freestanding process entry and panic handler.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[cfg(target_arch = "x86_64")]
        core::arch::global_asm!(
            ".global _start",
            ".type _start,@function",
            "_start:",
            "call {relocate}",
            "call {entry}",
            "ud2",
            relocate = sym $crate::relocate,
            entry = sym toren_start,
        );
        #[cfg(target_arch = "aarch64")]
        core::arch::global_asm!(
            ".global _start",
            ".type _start,@function",
            "_start:",
            "bl {relocate}",
            "bl {entry}",
            "udf #0",
            relocate = sym $crate::relocate,
            entry = sym toren_start,
        );

        extern "C" fn toren_start(block: *const u8) -> ! {
            // SAFETY: the Toren ELF loader supplies the startup allocation.
            unsafe { $crate::enter(block, $main) }
        }

        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
            $crate::panic_exit(info)
        }
    };
}

/// Address space a program's own mappings share: [`window`] offsets go up to here (1 TiB).
pub const WINDOW_SPAN: u64 = 0x100_0000_0000;

/// The address of `offset` in this process's mapping window (DOS-228). The window starts at a
/// random page, chosen once per process and the same for all its threads, so the heap, the thread
/// stacks and the shared buffers lie somewhere else at every start while a program still lays
/// them out with constants that the compiler can check against each other. Use it for every
/// address given to [`mem_map`], [`mem_map_object`], `pci_map_mmio` and `pci_dma_alloc_map`.
///
/// Off the Toren target (host tests) the window starts at 0.
#[inline]
pub fn window(offset: u64) -> u64 {
    assert!(offset < WINDOW_SPAN, "offset outside the mapping window");
    window_base() + offset
}

#[cfg(not(any(target_os = "none", toren)))]
fn window_base() -> u64 {
    0
}

#[cfg(any(target_os = "none", toren))]
#[inline]
fn window_base() -> u64 {
    match WINDOW_BASE.load(core::sync::atomic::Ordering::Relaxed) {
        0 => pick_window_base(),
        base => base,
    }
}

/// 0 until the first use.
#[cfg(any(target_os = "none", toren))]
static WINDOW_BASE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(any(target_os = "none", toren))]
#[cold]
fn pick_window_base() -> u64 {
    use core::sync::atomic::Ordering::Relaxed;
    let mut random = [0u8; 8];
    if crate::random_fill(&mut random).is_err() {
        // The kernel refuses only bad arguments. Never run at a known address instead.
        let _ = crate::debug_write("libtoren: no random mapping window\n");
        crate::exit(1);
    }
    let base = window_base_from(u64::from_le_bytes(random));
    // Another thread may have been first: its choice counts.
    match WINDOW_BASE.compare_exchange(0, base, Relaxed, Relaxed) {
        Ok(_) => base,
        Err(first) => first,
    }
}

/// The window base a random value picks: page-aligned, from 1 TiB (above every fixed address
/// programs use) to 1 TiB below 0x4000_0000_0000, where the kernel's own random places for
/// images and stacks begin (docs/MEMORY.md). About 2^34 places.
#[cfg_attr(not(any(target_os = "none", toren)), allow(dead_code))]
const fn window_base_from(random: u64) -> u64 {
    const PAGE: u64 = 4096;
    const END: u64 = 0x4000_0000_0000 - WINDOW_SPAN;
    WINDOW_SPAN + random % ((END - WINDOW_SPAN) / PAGE + 1) * PAGE
}

const _: () = assert!(window_base_from(0) == WINDOW_SPAN);
const _: () = assert!(window_base_from(u64::MAX) + WINDOW_SPAN <= 0x4000_0000_0000);

/// For [`mem_map`], with 1 (to write): the pages are in the memory that programs share and not in this program's own. Only
/// for the desktop that has the screen (ADR-0074).
pub const MAP_FOR_APPS: u64 = 1 << 6;

/// Map zeroed user pages at a fixed virtual address (see [`window`]).
///
/// # Safety
/// The caller must manage the resulting mapping and any typed references into it.
pub unsafe fn mem_map(address: u64, length: u64, flags: u64) -> Result<u64, Error> {
    invoke(4, [address, length, flags, 0, 0, 0])
}

/// Map pages that hold a copy of `data`, whose length is a multiple of the page size and at most 1 MiB. No thread
/// sees them before they do. `code` is a `new-code` capability with `EXECUTE`: then they are code, and never
/// could be written (ABI 0.75).
///
/// # Safety
/// As for [`mem_map`], and with `code` the data must be code that may run in this process.
pub unsafe fn mem_map_filled(
    address: u64,
    data: &[u8],
    writable: bool,
    code: Option<crate::Handle>,
) -> Result<u64, Error> {
    const EXECUTABLE: u64 = 1 << 1;
    const FILLED: u64 = 1 << 3;
    let access = if code.is_some() { EXECUTABLE } else { 0 };
    let source = data.as_ptr() as u64;
    let code = code.map_or(0, |code| code.raw().into());
    let flags = FILLED | access | u64::from(writable);
    invoke(4, [address, data.len() as u64, flags, source, code, 0])
}

/// Like [`mem_map_filled`], to read, in memory for ordinary programs, so that [`mem_lend`](crate::mem_lend) can lend it (ABI 0.83).
/// A system program may have so much of it beside its own budget. `NoMemory` when it has that, or when ordinary programs
/// have little left.
///
/// # Safety
/// As for [`mem_map`].
pub unsafe fn mem_map_to_lend(address: u64, data: &[u8]) -> Result<u64, Error> {
    // SAFETY: the caller's promise.
    unsafe { map_to_lend(address, data, 0, 0) }
}

/// Like [`mem_map_to_lend`]. From now on the kernel raises `bits` in `told` when a program waits for memory that this one
/// could give back (ABI `lend-more`). Until it has enough, there is no more to lend: `NoMemory`.
///
/// # Safety
/// As for [`mem_map`].
pub unsafe fn mem_map_to_lend_until_told(
    address: u64,
    data: &[u8],
    told: crate::Handle,
    bits: u64,
) -> Result<u64, Error> {
    // SAFETY: the caller's promise.
    unsafe { map_to_lend(address, data, u64::from(told.raw()), bits) }
}

/// # Safety
/// As for [`mem_map`].
unsafe fn map_to_lend(address: u64, data: &[u8], told: u64, bits: u64) -> Result<u64, Error> {
    const FILLED: u64 = 1 << 3;
    const TO_LEND: u64 = 1 << 4;
    let source = data.as_ptr() as u64;
    let flags = FILLED | TO_LEND;
    invoke(4, [address, data.len() as u64, flags, source, told, bits])
}

/// Map pages that somebody lends ([`mem_lend`](crate::mem_lend)), from page `first` of `object`, as if they were new ones
/// that hold the same (ABI 0.83). `code` as in [`mem_map_filled`]. They stay when `object` goes.
///
/// # Safety
/// As for [`mem_map_filled`].
pub unsafe fn mem_map_lent(
    address: u64,
    length: u64,
    object: crate::Handle,
    first: u32,
    code: Option<crate::Handle>,
) -> Result<u64, Error> {
    const EXECUTABLE: u64 = 1 << 1;
    const LENT: u64 = 1 << 5;
    let flags = LENT | if code.is_some() { EXECUTABLE } else { 0 };
    let (object, code) = (
        object.raw().into(),
        code.map_or(0, |code| code.raw().into()),
    );
    invoke(4, [address, length, flags, object, code, first.into()])
}

/// Unmap a user address range.
///
/// # Safety
/// No thread may access this range or retain live references into it after unmapping.
pub unsafe fn mem_unmap(address: u64, length: u64) -> Result<u64, Error> {
    invoke(5, [address, length, 0, 0, 0, 0])
}

/// Start a native thread.
///
/// # Safety
/// The entry and argument must agree with the native startup convention. The
/// writable stack must belong exclusively to the new thread until termination.
pub unsafe fn thread_create(entry: u64, stack: u64, arg: u64) -> Result<u64, Error> {
    invoke(6, [entry, stack, arg, 0, 0, 0])
}

pub fn thread_exit() -> ! {
    let _ = invoke(8, [0; 6]);
    loop {
        core::hint::spin_loop();
    }
}

/// Set a segment base for the current thread.
///
/// # Safety
/// The caller must preserve any TLS and segment-base invariants of the program.
pub unsafe fn thread_set_base(which: u64, value: u64) -> Result<(), Error> {
    invoke(9, [which, value, 0, 0, 0, 0]).map(|_| ())
}

/// What a program may do with a page of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u64)]
pub enum Access {
    None = 0,
    Read = 1,
    ReadWrite = 3,
}

/// Change the access to pages from [`mem_map`], all or nothing. What they hold stays, also
/// without access.
///
/// # Safety
/// No thread may use them in a way that the new access does not allow, and no reference to them may
/// live on that needs more.
pub unsafe fn mem_protect(address: u64, length: u64, access: Access) -> Result<u64, Error> {
    invoke(50, [address, length, access as u64, 0, 0, 0])
}

/// Turn pages from [`mem_map`] into code, all or nothing. They cannot be written any more, until
/// [`mem_protect`] gives them another access. `right` is a `new-code` capability with `EXECUTE`,
/// and works only in the runtime of a Linux program.
///
/// # Safety
/// As for [`mem_protect`], and what the pages hold must be code that may run in this process.
pub unsafe fn mem_make_code(address: u64, length: u64, right: crate::Handle) -> Result<u64, Error> {
    const READ_EXECUTE: u64 = 5;
    invoke(
        50,
        [address, length, READ_EXECUTE, right.raw().into(), 0, 0],
    )
}

/// Take write access away from the process's own pages for good.
///
/// # Safety
/// The program must not write to them any more.
pub unsafe fn mem_read_only(address: u64, length: u64) -> Result<u64, Error> {
    invoke(48, [address, length, 0, 0, 0, 0])
}

/// Send every `syscall` instruction outside `code..code + length` to `entry` instead of the kernel,
/// from now on and in all threads. At `entry` all registers are as at the instruction, except that
/// `rcx` is the address after it and `r11` the flags, and the direction flag is clear. Only a
/// process with the Linux personality can ask, once (ABI 0.46).
///
/// # Safety
/// The code at `entry` must keep to this, and be ready for it in every thread.
pub unsafe fn syscall_redirect(entry: u64, code: u64, length: u64) -> Result<(), Error> {
    invoke(49, [entry, code, length, 0, 0, 0]).map(|_| ())
}

/// Give up every system call whose bit is set in `mask` (bit N for call N, N < 64): from now on each such
/// call from this process, and from every copy it makes, returns [`Error::NotSupported`] and does nothing
/// (ABI 0.82, ADR-0063). Only a Linux-personality process can ask. The mask only grows; nothing takes a
/// call back. Giving up a call the runtime itself needs would stop the program, so the caller chooses with
/// care.
pub fn give_up_syscalls(mask: u64) -> Result<(), Error> {
    invoke(59, [mask, 0, 0, 0, 0, 0]).map(|_| ())
}

/// Let the program's faults and interruptions in this thread go to `handler`, and return the thread's
/// number (ABI 0.57). At `handler`, `rdi` is `area`. There are 22 words: rax, rbx, rcx, rdx, rsi, rdi,
/// rbp, rsp, r8 to r15, rip and rflags of the program; CS and, from bit 16, SS of 32-bit code, or 0; then the exception's number ([`INTERRUPTED`] if
/// there is none), its error code, and for a page fault the address. All other registers are as the
/// program left them, also `rsp`. There is no call to go back.
///
/// # Safety
/// The code at `handler` must keep to this. `area` is 8-aligned, writable as long as the thread
/// runs, and nothing else uses it while the program runs.
pub unsafe fn thread_upcall(handler: u64, area: u64) -> Result<u64, Error> {
    invoke(56, [0, handler, area, 0, 0, 0])
}

/// What an area says when another thread is the cause ([`thread_interrupt`]).
pub const INTERRUPTED: u64 = 0x100;

/// Interrupt the program in thread `number` of this process at `time` ([`clock_get`]): 0 for now,
/// `u64::MAX` for never. Replaces the time from before. While the thread is in the runtime it waits.
pub fn thread_interrupt(number: u64, time: u64) -> Result<(), Error> {
    invoke(56, [1, number, time, 0, 0, 0]).map(drop)
}

/// End the process with the last fault that this thread's handler got, as if it had no handler. It
/// comes back only if there was none.
pub fn end_with_fault() -> Error {
    match invoke(56, [2, 0, 0, 0, 0, 0]) {
        Err(error) => error,
        Ok(_) => Error::NotSupported,
    }
}

/// Map a shared memory object and return the mapped page count.
///
/// # Safety
/// The caller must reserve the entire possible mapping range at `address` for
/// this mapping. Shared pages may change externally and must not be accessed
/// through Rust references.
pub unsafe fn mem_map_object(
    handle: crate::Handle,
    address: u64,
    writable: bool,
) -> Result<u64, Error> {
    invoke(
        22,
        [handle.raw().into(), address, u64::from(writable), 0, 0, 0],
    )
}

/// Map `pages` pages of a shared memory object, from its page `first`.
///
/// # Safety
/// As for [`mem_map_object`].
pub unsafe fn mem_map_object_part(
    handle: crate::Handle,
    address: u64,
    writable: bool,
    first: u32,
    pages: u32,
) -> Result<(), Error> {
    let part = u64::from(first) | u64::from(pages) << 32;
    let handle = handle.raw().into();
    let mapped = invoke(22, [handle, address, u64::from(writable), 0, 0, part])?;
    if mapped != u64::from(pages) {
        return Err(Error::InvalidArgument);
    }
    Ok(())
}

/// Read the fixed-size screen descriptor defined by ABI 0.9.
pub fn display_info(handle: crate::Handle) -> Result<[u8; 24], Error> {
    let mut bytes = [0; 24];
    let written = invoke(
        23,
        [
            handle.raw().into(),
            bytes.as_mut_ptr() as u64,
            bytes.len() as u64,
            0,
            0,
            0,
        ],
    )?;
    if written != bytes.len() as u64 {
        return Err(Error::InvalidArgument);
    }
    Ok(bytes)
}
