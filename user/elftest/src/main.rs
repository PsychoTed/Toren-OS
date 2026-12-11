//! Test program for the kernel's ELF loader (boot module `elftest`).
//!
//! It checks what the loader promises (docs/ABI.md, "Process startup"): the
//! startup block in `rdi`, initialized data, zeroed `.bss`, read-only data,
//! and the arguments. Started by `pair` it finds a capability named `test`
//! and becomes the server (RECEIVE) or the client (SEND + GRANT) of a short
//! IPC exchange that also passes a notification capability.
//!
//! Output goes through `debug_write`; the exit code is 0 on success and a
//! check number otherwise, so the self-test can name what failed. Kept free
//! of any library on purpose: it tests the loader, not a runtime.

#![no_std]
#![no_main]

use core::arch::asm;

const SYS_EXIT: u64 = 1;
const SYS_DEBUG_WRITE: u64 = 3;
const SYS_CAP_INFO: u64 = 13;
const SYS_IPC_CALL: u64 = 15;
const SYS_IPC_RECV: u64 = 16;
const SYS_IPC_REPLY: u64 = 17;
const SYS_NOTIFY_CREATE: u64 = 18;
const SYS_NOTIFY_SIGNAL: u64 = 19;
const SYS_NOTIFY_WAIT: u64 = 20;

const RIGHT_GRANT: u64 = 1 << 4;
const RIGHT_SEND: u64 = 1 << 6;
const RIGHT_RECEIVE: u64 = 1 << 7;
const KIND_ENDPOINT: u64 = 1;
const NEVER: u64 = u64::MAX;

/// Raw syscall: (status, value).
fn syscall(nr: u64, a: u64, b: u64, c: u64) -> (u64, u64) {
    let (status, value);
    // SAFETY: the native ABI (docs/ABI.md): the kernel validates every
    // argument and clobbers only rcx and r11 besides rax and rdx.
    unsafe {
        asm!("syscall", inlateout("rax") nr => status, in("rdi") a, in("rsi") b, inlateout("rdx") c => value,
             out("rcx") _, out("r11") _, options(nostack));
    }
    (status, value)
}

fn write(s: &[u8]) {
    syscall(SYS_DEBUG_WRITE, s.as_ptr() as u64, s.len() as u64, 0);
}

fn exit(code: u64) -> ! {
    syscall(SYS_EXIT, code, 0, 0);
    loop {}
}

fn fail(code: u64, what: &[u8]) -> ! {
    write(b"elftest: FAIL ");
    write(what);
    write(b"\n");
    exit(code)
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Initialized data (`.data`): must arrive with these values, writable.
static mut DATA: [u32; 4] = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];
/// `.bss`: must arrive zeroed (8 KiB, so it spans pages past the file).
static mut BSS: [u64; 1024] = [0; 1024];
/// Read-only data.
static RODATA: &[u8; 8] = b"toren-ro";

/// The IPC message descriptor (docs/ABI.md, 40 bytes).
#[repr(C)]
struct Msg {
    data: u64,
    len: u32,
    capacity: u32,
    caps: [u32; 4],
    cap_count: u32,
    reply_capacity: u32,
}

impl Msg {
    fn new(buf: &mut [u8], len: u32) -> Msg {
        Msg { data: buf.as_mut_ptr() as u64, len, capacity: buf.len() as u32, caps: [0; 4], cap_count: 0, reply_capacity: 0 }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(startup: *const u8) -> ! {
    // The header first, then the whole block by the size it states.
    if startup.is_null() {
        fail(2, b"no startup block");
    }
    // SAFETY: the kernel maps the block read-only at this address; its
    // header is 32 bytes and `size` is at most one page.
    let head = unsafe { core::slice::from_raw_parts(startup, 32) };
    let size = u32_at(head, 4) as usize;
    if u32_at(head, 0) != 0x3142_5354 || !(32..=4096).contains(&size) {
        fail(3, b"startup header");
    }
    // SAFETY: as above, `size` checked against one page.
    let block = unsafe { core::slice::from_raw_parts(startup, size) };
    let abi = u64::from(u32_at(block, 8)) | u64::from(u32_at(block, 12)) << 32;
    let (caps, args_len, args_off) = (u32_at(block, 16) as usize, u32_at(block, 20) as usize, u32_at(block, 24) as usize);
    if abi != 6 || caps > 16 || args_off != 32 + caps * 32 || args_off + args_len != size || u32_at(block, 28) != 0 {
        fail(4, b"startup fields");
    }
    let args = &block[args_off..];

    // Loader checks: data, bss, rodata.
    // SAFETY: single-threaded; plain reads and writes of our own statics.
    unsafe {
        let data = &mut *core::ptr::addr_of_mut!(DATA);
        let bss = &mut *core::ptr::addr_of_mut!(BSS);
        if *data != [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444] {
            fail(5, b"data");
        }
        if bss.iter().any(|&w| w != 0) {
            fail(6, b"bss not zero");
        }
        data[0] = 7;
        bss[1023] = 9;
        if core::ptr::read_volatile(&data[0]) != 7 || core::ptr::read_volatile(&bss[1023]) != 9 {
            fail(7, b"write");
        }
    }
    if core::hint::black_box(RODATA) != b"toren-ro" {
        fail(8, b"rodata");
    }

    // A capability named "test" makes this a server or a client.
    let mut test = None;
    for i in 0..caps {
        let e = &block[32 + i * 32..64 + i * 32];
        let name = &e[..24];
        let len = name.iter().position(|&b| b == 0).unwrap_or(24);
        if &name[..len] == b"test" && e[24 + 4..32] == [0; 4] {
            test = Some(u64::from(u32_at(e, 24)));
        }
    }
    let Some(h) = test else {
        write(b"elftest: OK args=");
        write(args);
        write(b"\n");
        exit(0)
    };
    let (st, info) = syscall(SYS_CAP_INFO, h, 0, 0);
    if st != 0 || (info >> 40) & 0xff != KIND_ENDPOINT {
        fail(10, b"cap info");
    }
    let rights = info & 0xffff_ffff;
    if rights == RIGHT_RECEIVE {
        server(h)
    } else if rights == RIGHT_SEND | RIGHT_GRANT {
        client(h)
    } else {
        fail(11, b"rights")
    }
}

/// Answer `ping n` with `n + 1`; signal bit 1 on a notification that comes
/// with a call; end after `bye`.
fn server(ep: u64) -> ! {
    let mut buf = [0u8; 64];
    loop {
        let mut m = Msg::new(&mut buf, 0);
        let (st, token) = syscall(SYS_IPC_RECV, ep, &mut m as *mut Msg as u64, NEVER);
        if st != 0 {
            fail(20, b"server recv");
        }
        let n = m.len as usize;
        if m.cap_count == 1 {
            let (st, _) = syscall(SYS_NOTIFY_SIGNAL, u64::from(m.caps[0]), 2, 0);
            if st != 0 {
                fail(21, b"server signal");
            }
        }
        let bye = &buf[..n] == b"bye";
        if n == 4 && !bye {
            let v = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]).wrapping_add(1);
            buf[..4].copy_from_slice(&v.to_le_bytes());
        }
        let mut r = Msg::new(&mut buf, n as u32);
        let (st, _) = syscall(SYS_IPC_REPLY, token, &mut r as *mut Msg as u64, 0);
        if st != 0 {
            fail(22, b"server reply");
        }
        if bye {
            write(b"elftest: server OK\n");
            exit(0)
        }
    }
}

fn client(ep: u64) -> ! {
    let mut buf = [0u8; 64];
    for i in 0..10u32 {
        buf[..4].copy_from_slice(&(i * 3).to_le_bytes());
        let mut m = Msg::new(&mut buf, 4);
        let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
        if st != 0 || m.len != 4 || u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) != i * 3 + 1 {
            fail(30, b"client ping");
        }
    }
    // Pass a notification (needs GRANT on the endpoint); the server signals.
    let (st, n) = syscall(SYS_NOTIFY_CREATE, 0, 0, 0);
    if st != 0 {
        fail(31, b"notify create");
    }
    let mut keep = [0u8; 1];
    let mut m = Msg::new(&mut keep, 0);
    // Keep a handle: the one sent is moved. Derive a send-only copy that can
    // be transferred.
    let (st, copy) = syscall(10, n, RIGHT_SEND, 1);
    if st != 0 {
        fail(32, b"derive");
    }
    m.caps[0] = copy as u32;
    m.cap_count = 1;
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 {
        fail(33, b"call with cap");
    }
    let (st, bits) = syscall(SYS_NOTIFY_WAIT, n, NEVER, 0);
    if st != 0 || bits != 2 {
        fail(34, b"notify wait");
    }
    buf[..3].copy_from_slice(b"bye");
    let mut m = Msg::new(&mut buf, 3);
    let (st, _) = syscall(SYS_IPC_CALL, ep, &mut m as *mut Msg as u64, NEVER);
    if st != 0 {
        fail(35, b"bye");
    }
    write(b"elftest: client OK\n");
    exit(0)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    fail(99, b"panic")
}
