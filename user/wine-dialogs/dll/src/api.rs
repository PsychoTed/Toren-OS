// SPDX-License-Identifier: MIT OR Apache-2.0
//! The parts of Windows that are used here, and what a library without Microsoft's C library must have itself.

use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::ptr::{null, null_mut};

pub type Handle = *mut c_void;
pub type Result = i32;

pub const OK: Result = 0;
pub const FALSE: Result = 1;
pub const E_NOINTERFACE: Result = 0x8000_4002_u32.cast_signed();
pub const E_POINTER: Result = 0x8000_4003_u32.cast_signed();
pub const E_FAIL: Result = 0x8000_4005_u32.cast_signed();
pub const E_UNEXPECTED: Result = 0x8000_FFFF_u32.cast_signed();
pub const CLASS_E_NOAGGREGATION: Result = 0x8004_0110_u32.cast_signed();
/// `ERROR_CANCELLED`.
pub const CANCELLED: Result = 0x8007_04C7_u32.cast_signed();

pub const WM_QUIT: u32 = 0x12;
pub const PM_REMOVE: u32 = 1;
pub const GA_ROOT: u32 = 2;
pub const QS_ALLINPUT: u32 = 0x4FF;
pub const GENERIC_READ: u32 = 0x8000_0000;
/// Others may read it, write to it and delete it.
pub const SHARE_ALL: u32 = 7;
pub const OPEN_EXISTING: u32 = 3;
pub const INVALID: Handle = usize::MAX as Handle;

#[repr(C)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

#[repr(C)]
pub struct Message {
    pub window: Handle,
    pub message: u32,
    pub first: usize,
    pub second: isize,
    pub time: u32,
    pub point: [i32; 2],
    pub private: u32,
}

/// `STARTUPINFOW`.
#[repr(C)]
pub struct Startup {
    pub size: u32,
    pub texts: [usize; 3],
    pub numbers: [u32; 8],
    pub more: [u16; 2],
    pub data: usize,
    pub handles: [usize; 3],
}

#[repr(C)]
pub struct Process {
    pub process: Handle,
    pub thread: Handle,
    pub ids: [u32; 2],
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "kernel32",
        kind = "raw-dylib",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    pub fn CloseHandle(handle: Handle) -> i32;
    pub fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *const c_void,
        how: u32,
        flags: u32,
        like: Handle,
    ) -> Handle;
    pub fn CreateProcessW(
        name: *const u16,
        command: *mut u16,
        security: *const c_void,
        thread_security: *const c_void,
        inherits: i32,
        flags: u32,
        environment: *const c_void,
        folder: *const u16,
        startup: *const Startup,
        process: *mut Process,
    ) -> i32;
    pub fn DeleteFileW(name: *const u16) -> i32;
    pub fn DisableThreadLibraryCalls(library: Handle) -> i32;
    pub fn GetCurrentProcessId() -> u32;
    pub fn GetProcAddress(library: Handle, name: *const u8) -> *const c_void;
    pub fn GetProcessHeap() -> Handle;
    pub fn HeapAlloc(heap: Handle, flags: u32, size: usize) -> *mut c_void;
    pub fn HeapFree(heap: Handle, flags: u32, memory: *mut c_void) -> i32;
    pub fn LoadLibraryW(name: *const u16) -> Handle;
    pub fn MultiByteToWideChar(
        page: u32,
        flags: u32,
        from: *const u8,
        len: i32,
        to: *mut u16,
        max: i32,
    ) -> i32;
    pub fn ReadFile(
        file: Handle,
        data: *mut u8,
        len: u32,
        done: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    pub fn SetCurrentDirectoryW(name: *const u16) -> i32;
    pub fn TlsAlloc() -> u32;
    pub fn TlsGetValue(index: u32) -> usize;
    pub fn TlsSetValue(index: u32, value: usize) -> i32;
    pub fn WideCharToMultiByte(
        page: u32,
        flags: u32,
        from: *const u16,
        len: i32,
        to: *mut u8,
        max: i32,
        default: *const u8,
        used: *mut i32,
    ) -> i32;
    fn ExitProcess(code: u32) -> !;
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "kernel32",
        kind = "raw-dylib",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "C" {
    /// Wine's own. The caller frees the text.
    pub fn wine_get_dos_file_name(path: *const u8) -> *mut u16;
}

#[cfg_attr(
    target_arch = "x86",
    link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    pub fn DispatchMessageW(message: *const Message) -> isize;
    pub fn EnableWindow(window: Handle, on: i32) -> i32;
    pub fn GetAncestor(window: Handle, which: u32) -> Handle;
    pub fn MsgWaitForMultipleObjects(
        count: u32,
        handles: *const Handle,
        all: i32,
        time: u32,
        wake: u32,
    ) -> u32;
    pub fn PeekMessageW(
        message: *mut Message,
        window: Handle,
        first: u32,
        last: u32,
        how: u32,
    ) -> i32;
    pub fn PostQuitMessage(code: i32);
    pub fn SetActiveWindow(window: Handle) -> Handle;
    pub fn TranslateMessage(message: *const Message) -> i32;
}

#[cfg_attr(
    target_arch = "x86",
    link(name = "shell32", kind = "raw-dylib", import_name_type = "undecorated")
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "shell32", kind = "raw-dylib"))]
unsafe extern "system" {
    pub fn ILFree(list: *mut c_void);
    pub fn SHCreateItemFromIDList(
        list: *const c_void,
        interface: *const Guid,
        item: *mut *mut c_void,
    ) -> Result;
    pub fn SHCreateShellItemArrayFromIDLists(
        count: u32,
        lists: *const *mut c_void,
        items: *mut *mut c_void,
    ) -> Result;
    pub fn SHSimpleIDListFromPath(path: *const u16) -> *mut c_void;
}

#[cfg_attr(
    target_arch = "x86",
    link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated")
)]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    pub fn CoTaskMemAlloc(size: usize) -> *mut c_void;
    pub fn CoTaskMemFree(memory: *mut c_void);
}

// The compiler calls these four by name. They only have a few short texts to handle. Each byte is read and written by itself,
// `volatile`, or else the compiler would make a call to the function itself of the loop.

/// # Safety
/// As in C, for all four.
#[unsafe(no_mangle)]
unsafe extern "C" fn memcpy(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void {
    let (bytes, from) = (to.cast::<u8>(), from.cast::<u8>());
    for at in 0..len {
        // SAFETY: both have `len` bytes.
        unsafe { bytes.add(at).write_volatile(*from.add(at)) };
    }
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memmove(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void {
    if to.cast_const() <= from {
        // SAFETY: no byte is written before it is read.
        return unsafe { memcpy(to, from, len) };
    }
    let (bytes, from) = (to.cast::<u8>(), from.cast::<u8>());
    for at in (0..len).rev() {
        // SAFETY: both have `len` bytes. From the end, no byte is written before it is read.
        unsafe { bytes.add(at).write_volatile(*from.add(at)) };
    }
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memset(to: *mut c_void, byte: i32, len: usize) -> *mut c_void {
    let bytes = to.cast::<u8>();
    for at in 0..len {
        // SAFETY: there are `len` bytes.
        unsafe { bytes.add(at).write_volatile(byte as u8) };
    }
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, len: usize) -> i32 {
    let (a, b) = (a.cast::<u8>(), b.cast::<u8>());
    for at in 0..len {
        // SAFETY: both have `len` bytes.
        let (a, b) = unsafe { (a.add(at).read_volatile(), b.add(at).read_volatile()) };
        if a != b {
            return i32::from(a).wrapping_sub(i32::from(b));
        }
    }
    0
}

/// The `alloc` crate as it comes with Rust names it, for programs that go on after a panic. This one does not.
#[unsafe(no_mangle)]
extern "C" fn __CxxFrameHandler3() -> i32 {
    1
}

struct Heap;

// SAFETY: Windows' heap gives memory for 8 bytes at least, and 16 in 64-bit programs. Nothing here needs more.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > align_of::<usize>() {
            return null_mut();
        }
        // SAFETY: the process always has this heap.
        unsafe { HeapAlloc(GetProcessHeap(), 0, layout.size()).cast() }
    }

    unsafe fn dealloc(&self, memory: *mut u8, _: Layout) {
        // SAFETY: `alloc` got it from the same heap.
        unsafe { HeapFree(GetProcessHeap(), 0, memory.cast()) };
    }
}

#[global_allocator]
static HEAP: Heap = Heap;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: it takes a number and does not come back.
    unsafe { ExitProcess(3) }
}

/// With the zero that Windows wants at the end.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The text at `text`, without the zero at its end. Empty for null.
///
/// # Safety
/// `text` is null, or what it points to ends with a zero.
pub unsafe fn text(text: *const u16) -> Vec<u16> {
    if text.is_null() {
        return Vec::new();
    }
    let units = (0..).map(|at| {
        // SAFETY: no unit before this one was the zero.
        unsafe { *text.add(at) }
    });
    units.take_while(|unit| *unit != 0).collect()
}

/// A function of Wine's own library.
pub fn wine(name: &core::ffi::CStr) -> Option<*const c_void> {
    let library = wide("wcomdlg32.dll");
    // SAFETY: both names end with a zero.
    let function = unsafe {
        let library = LoadLibraryW(library.as_ptr());
        if library.is_null() {
            return None;
        }
        GetProcAddress(library, name.as_ptr().cast())
    };
    (function != null()).then_some(function)
}
