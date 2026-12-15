// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-server`: the TFS file service (roadmap 0.5, "TFS mounted from RAM"). Owns one TFS pool
//! on a RAM device and serves it over the endpoint `tfs` (protocol in `../tfs-protocol.rs`).
//! The kernel starts it at boot and keeps the only send capability; the shell's file commands
//! reach it through `tfs-client`. A disk-backed pool (0.6) swaps the `MemDevice` for a block
//! device behind the same protocol.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

#[cfg(not(target_os = "none"))]
extern crate std;

#[cfg(not(target_os = "none"))]
fn main() {}

#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod protocol;
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // only the host tests use it there
mod service;

#[cfg(target_os = "none")]
mod heap;

#[cfg(all(test, not(target_os = "none")))]
mod peak;

#[cfg(target_os = "none")]
mod target {
    use crate::protocol::{self, ERR_MALFORMED, FAILURE};
    use crate::service::{POOL_BLOCKS, Service};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, clock_get, debug_write, exit,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE},
    };

    libtoren::entry!(run);

    /// The serving thread's stack. TFS keeps block buffers on the stack; the startup stack
    /// (16 KiB, docs/ABI.md) is too small for it. One unmapped guard page lies below.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 256 * 1024;

    fn run(start: Startup<'_>) -> u32 {
        let Some(endpoint) = start.capability("tfs") else {
            let _ = debug_write("tfs-server: FAIL missing endpoint\n");
            return 1;
        };
        if crate::heap::init().is_err() {
            let _ = debug_write("tfs-server: FAIL no memory for the heap\n");
            return 1;
        }
        // SAFETY: the range is reserved for this stack and owned by the new thread only.
        let started = unsafe {
            libtoren::mem_map(STACK_BASE, STACK_SIZE, crate::heap::MAP_WRITE).and_then(|_| {
                libtoren::thread_create(
                    serve_start as *const () as u64,
                    STACK_BASE + STACK_SIZE,
                    u64::from(endpoint.raw()),
                )
            })
        };
        if started.is_err() {
            let _ = debug_write("tfs-server: FAIL no serving thread\n");
            return 1;
        }
        // The serving thread keeps the process alive.
        libtoren::thread_exit()
    }

    // Entered on a 16-aligned stack with no return address: align for the System V call.
    core::arch::global_asm!(
        ".global tfs_serve_start",
        "tfs_serve_start:",
        "and rsp, -16",
        "call {main}",
        "ud2",
        main = sym serve_main,
    );
    unsafe extern "C" {
        #[link_name = "tfs_serve_start"]
        fn serve_start();
    }

    extern "C" fn serve_main(endpoint: u64) -> ! {
        let code = match Handle::from_raw(endpoint as u32).and_then(|h| serve(Endpoint(h))) {
            Ok(()) => 0,
            Err(_) => {
                let _ = debug_write("tfs-server: FAIL\n");
                1
            }
        };
        exit(code)
    }

    /// Not a source of secrets: the seed only names the pool and salts directory hashes of a
    /// RAM volume. A disk pool (0.6) must take these from the kernel's key source.
    fn seed() -> [u8; 32] {
        let mut x = clock_get().unwrap_or(0) ^ unsafe { core::arch::x86_64::_rdtsc() };
        let mut out = [0; 32];
        for chunk in out.chunks_mut(8) {
            // splitmix64
            x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            chunk.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
        }
        out
    }

    fn serve(endpoint: Endpoint) -> Result<(), Error> {
        let now = || clock_get().unwrap_or(0);
        let Ok(mut service) = Service::new(POOL_BLOCKS, seed(), now()) else {
            let _ = debug_write("tfs-server: FAIL could not create the RAM pool\n");
            return Err(Error::NoMemory);
        };
        // Silent on success: the kernel announces the service at boot, and a line here could
        // land inside a captured `ls --json`.
        let mut request = [0; MAX_MESSAGE];
        let mut reply = [0; MAX_MESSAGE];
        loop {
            let mut message = Message::new(&mut request)?;
            let mut token = endpoint.recv(&mut message, Deadline::Never)?;
            let mut has_caps = false;
            for handle in message.caps() {
                has_caps = true;
                let _ = handle.close();
            }
            let capacity = token.capacity().max(HEADER_SIZE);
            let out = &mut reply[HEADER_SIZE..capacity];
            let (op, len) = match protocol::decode(message.bytes()) {
                Ok(p) if !has_caps => service.handle(p.op, p.payload, out, now()),
                _ if out.len() >= 4 => {
                    out[..4].copy_from_slice(&ERR_MALFORMED.to_le_bytes());
                    (FAILURE, 4)
                }
                _ => (FAILURE, 0),
            };
            let mut answer = Message::new(&mut reply)?;
            if HEADER_SIZE + len <= token.capacity() {
                let size = protocol::encode(answer.buffer_mut(), op, len)
                    .map_err(|_| Error::InvalidArgument)?;
                answer.set_len(size)?;
            }
            match token.reply(answer) {
                Ok(()) | Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
    }
}
