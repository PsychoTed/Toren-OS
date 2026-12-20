// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    Error,
    startup::{HEADER_SIZE, Startup, declared_size},
};

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
pub(crate) fn invoke(number: u64, [a, b, mut c, d, e, f]: [u64; 6]) -> Result<u64, Error> {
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
    Error::from_status(status, c)
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
pub(crate) fn invoke(_: u64, _: [u64; 6]) -> Result<u64, Error> {
    Error::from_status(9, 0)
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
struct Bounded<'a> {
    buf: &'a mut [u8],
    len: usize,
    cut: bool,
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
    let mut out = Bounded {
        buf: body,
        len: 0,
        cut: false,
    };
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
    crate::exit(PANIC_EXIT_CODE)
}

/// Defines the freestanding x86-64 process entry and panic handler.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        core::arch::global_asm!(
            ".global _start",
            ".type _start,@function",
            "_start:",
            "call {entry}",
            "ud2",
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

/// Map zeroed user pages at a fixed virtual address.
///
/// # Safety
/// The caller must manage the resulting mapping and any typed references into it.
pub unsafe fn mem_map(address: u64, length: u64, flags: u64) -> Result<u64, Error> {
    invoke(4, [address, length, flags, 0, 0, 0])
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
