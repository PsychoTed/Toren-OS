// SPDX-License-Identifier: MIT OR Apache-2.0

//! A small Windows program in text mode, which Wine runs. It uses only `kernel32.dll` and `ws2_32.dll`, and needs neither
//! the Windows SDK nor MinGW to build. With `offline` it leaves out the sockets.

#![no_std]
#![no_main]
#![windows_subsystem = "console"]

use core::ffi::{CStr, c_void};
use core::fmt::{self, Write};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = *mut c_void;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn CloseHandle(object: Handle) -> i32;
    fn CreateEventA(security: *const c_void, manual: i32, set: i32, name: *const i8) -> Handle;
    fn CreateFileA(
        name: *const i8,
        access: u32,
        share: u32,
        security: *const c_void,
        how: u32,
        attributes: u32,
        template: Handle,
    ) -> Handle;
    fn CreateThread(
        security: *const c_void,
        stack: usize,
        start: extern "system" fn(*mut c_void) -> u32,
        argument: *mut c_void,
        flags: u32,
        id: *mut u32,
    ) -> Handle;
    fn DeleteFileA(name: *const i8) -> i32;
    fn ExitProcess(status: u32) -> !;
    fn GetExitCodeThread(thread: Handle, code: *mut u32) -> i32;
    fn GetCommandLineA() -> *const i8;
    fn GetLastError() -> u32;
    fn GetStdHandle(which: u32) -> Handle;
    fn ReadFile(
        file: Handle,
        to: *mut u8,
        len: u32,
        done: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn SetEvent(event: Handle) -> i32;
    fn SetFilePointer(file: Handle, to: i32, high: *mut i32, from: u32) -> u32;
    fn SetLastError(error: u32);
    fn VirtualAlloc(at: *mut c_void, len: usize, how: u32, access: u32) -> *mut c_void;
    fn VirtualProtect(at: *mut c_void, len: usize, access: u32, old: *mut u32) -> i32;
    fn WaitForSingleObject(object: Handle, milliseconds: u32) -> u32;
    fn WriteFile(
        file: Handle,
        from: *const u8,
        len: u32,
        done: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

/// `struct sockaddr_in`: the family, the port and the address, the first as this computer has it and the others as the network
/// does.
#[repr(C)]
#[derive(Clone, Copy)]
struct Name {
    family: u16,
    port: u16,
    address: [u8; 4],
    zeros: [u8; 8],
}

#[link(name = "ws2_32", kind = "raw-dylib")]
unsafe extern "system" {
    fn WSAGetLastError() -> i32;
    fn WSAStartup(version: u16, data: *mut [u8; 512]) -> i32;
    fn accept(socket: usize, from: *mut Name, len: *mut i32) -> usize;
    fn bind(socket: usize, to: *const Name, len: i32) -> i32;
    fn closesocket(socket: usize) -> i32;
    fn connect(socket: usize, to: *const Name, len: i32) -> i32;
    fn getpeername(socket: usize, name: *mut Name, len: *mut i32) -> i32;
    fn getsockname(socket: usize, name: *mut Name, len: *mut i32) -> i32;
    fn listen(socket: usize, backlog: i32) -> i32;
    fn recv(socket: usize, to: *mut u8, len: i32, flags: i32) -> i32;
    fn send(socket: usize, from: *const u8, len: i32, flags: i32) -> i32;
    fn socket(family: i32, kind: i32, protocol: i32) -> usize;
}

// What the compiler expects of a C runtime: these four, and two names.
#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "C" {
    fn memcmp(a: *const c_void, b: *const c_void, len: usize) -> i32;
    fn memcpy(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
    fn memmove(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
    fn memset(at: *mut c_void, value: i32, len: usize) -> *mut c_void;
    fn strlen(text: *const i8) -> usize;
}
type Copy = unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> *mut c_void;
#[used]
static COPY: [Copy; 2] = [memcpy, memmove];
#[used]
static COMPARE: unsafe extern "C" fn(*const c_void, *const c_void, usize) -> i32 = memcmp;
#[used]
static FILL: unsafe extern "C" fn(*mut c_void, i32, usize) -> *mut c_void = memset;
#[used]
static LENGTH: unsafe extern "C" fn(*const i8) -> usize = strlen;
#[unsafe(no_mangle)]
static _fltused: i32 = 0;
/// For exceptions, which the program does not have.
#[unsafe(no_mangle)]
extern "C" fn __CxxFrameHandler3() {}

const STD_OUTPUT: u32 = -11i32 as u32;
const READ_AND_WRITE: u32 = 0xC000_0000;
const CREATE_ALWAYS: u32 = 2;
const OPEN_EXISTING: u32 = 3;
const RESERVE_AND_COMMIT: u32 = 0x3000;
const EXECUTE_READ: u32 = 0x20;
const EXECUTE_READ_WRITE: u32 = 0x40;
const FOREVER: u32 = u32::MAX;

struct Output;

impl Write for Output {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut done = 0;
        // SAFETY: the text and `done` live through the call.
        let ok = unsafe {
            let to = GetStdHandle(STD_OUTPUT);
            WriteFile(to, text.as_ptr(), text.len() as u32, &mut done, null_mut())
        };
        if ok != 0 && done as usize == text.len() {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

macro_rules! say {
    ($($what:tt)*) => { writeln!(Output, $($what)*).unwrap() };
}

fn open(name: &CStr, how: u32) -> Handle {
    // SAFETY: the name ends with a zero.
    unsafe { CreateFileA(name.as_ptr(), READ_AND_WRITE, 0, null(), how, 0, null_mut()) }
}

fn files() {
    let name = c"C:\\test.txt";
    let text = b"written by a Windows program";
    let mut buf = [0u8; 64];
    let mut done = 0;
    let file = open(name, CREATE_ALWAYS);
    // SAFETY: all buffers live through the calls, with their right lengths.
    unsafe {
        let ok = WriteFile(
            file,
            text.as_ptr(),
            text.len() as u32,
            &mut done,
            null_mut(),
        );
        say!("written: {ok}, {done} bytes");
        say!("back to: {}", SetFilePointer(file, 11, null_mut(), 0));
        let ok = ReadFile(
            file,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut done,
            null_mut(),
        );
        let read = core::str::from_utf8(&buf[..done as usize]).unwrap();
        say!("read: {ok}, {read:?}");
        say!("closed: {}", CloseHandle(file));
        say!("deleted: {}", DeleteFileA(name.as_ptr()));
        let gone = open(name, OPEN_EXISTING);
        say!("gone: {}, error {}", gone as isize, GetLastError());
    }
}

static TURNS: AtomicU32 = AtomicU32::new(0);

extern "system" fn thread(event: *mut c_void) -> u32 {
    // SAFETY: `threads` keeps the event until this thread has ended.
    unsafe {
        // Kept per thread, which Windows programs reach through GS.
        SetLastError(77);
        WaitForSingleObject(event, FOREVER);
        TURNS.fetch_add(1, SeqCst);
        GetLastError()
    }
}

fn threads() {
    // SAFETY: the handles are open until they are closed at the end.
    unsafe {
        let event = CreateEventA(null(), 1, 0, null());
        let new = || CreateThread(null(), 0, thread, event, 0, null_mut());
        let all = [new(), new(), new()];
        SetLastError(5);
        say!("before: {}", TURNS.load(SeqCst));
        SetEvent(event);
        for thread in all {
            let mut code = 0;
            let waited = WaitForSingleObject(thread, FOREVER);
            GetExitCodeThread(thread, &mut code);
            say!("a thread: {waited}, {code}");
            CloseHandle(thread);
        }
        CloseHandle(event);
        say!("after: {}, here {}", TURNS.load(SeqCst), GetLastError());
    }
}

fn code() {
    // `mov eax, 42; ret`
    let bytes = [0xB8u8, 42, 0, 0, 0, 0xC3];
    // SAFETY: new memory of a page, which nothing else uses, with a function in it.
    unsafe {
        let page = VirtualAlloc(null_mut(), 4096, RESERVE_AND_COMMIT, EXECUTE_READ_WRITE);
        let run = || core::mem::transmute::<*mut c_void, extern "system" fn() -> u32>(page)();
        bytes.as_ptr().copy_to(page.cast(), bytes.len());
        say!("made while running: {}", run());
        *page.cast::<u8>().add(1) = 43;
        say!("changed: {}", run());
        let mut old = 0;
        let ok = VirtualProtect(page, 4096, EXECUTE_READ, &mut old);
        say!("protected: {ok}, {old:#x}, {}", run());
    }
}

/// Both ends in this program, at 127.0.0.1. Wine makes each socket in another program, which hands it over.
fn sockets() {
    const LEN: i32 = size_of::<Name>() as i32;
    let mut name = Name {
        family: 2,
        port: 0,
        address: [127, 0, 0, 1],
        zeros: [0; 8],
    };
    let mut peer = name;
    let mut data = [0; 512];
    let mut buf = [0u8; 16];
    // SAFETY: all buffers live through the calls, with their right lengths.
    unsafe {
        say!("sockets: {}", WSAStartup(0x0202, &mut data));
        let server = socket(2, 1, 0);
        let bound = bind(server, &name, LEN);
        let mut len = LEN;
        getsockname(server, &mut name, &mut len);
        say!("bound: {bound}, has a port: {}", name.port != 0);
        say!("listens: {}", listen(server, 1));
        let client = socket(2, 1, 0);
        say!("connected: {}", connect(client, &name, LEN));
        let other = accept(server, null_mut(), null_mut());
        let sent = send(client, b"over the network".as_ptr(), 16, 0);
        let came = recv(other, buf.as_mut_ptr(), 16, 0);
        let text = core::str::from_utf8(&buf[..came.max(0) as usize]).unwrap();
        say!("sent {sent}, came {came}: {text:?}");
        len = LEN;
        getpeername(client, &mut peer, &mut len);
        say!(
            "the other end: {:?}, {}",
            peer.address,
            peer.port == name.port
        );
        closesocket(client);
        say!("the end: {}", recv(other, buf.as_mut_ptr(), 16, 0));
        closesocket(server);
        let client = socket(2, 1, 0);
        let refused = connect(client, &name, LEN);
        say!("nobody there: {refused}, error {}", WSAGetLastError());
    }
}

#[unsafe(no_mangle)]
extern "system" fn start() -> ! {
    say!("Hello from Windows");
    files();
    threads();
    code();
    // SAFETY: the system keeps it, with a zero at the end.
    let line = unsafe { CStr::from_ptr(GetCommandLineA()) };
    if !line.to_bytes().ends_with(b"offline") {
        sockets();
    }
    // SAFETY: ends everything.
    unsafe { ExitProcess(3) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: ends everything.
    unsafe { ExitProcess(101) }
}
