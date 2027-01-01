// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keeps memory that programs do not use on the disk (ADR-0039, docs/MEMORY.md). The kernel decides what, encrypts it, and finds out if
//! it comes back changed; this program only carries it between the kernel and the partition server.
//!
//! The kernel starts it (`kernel/src/fs.rs`), with:
//! * `block-swap`: SEND and GRANT on the partition server's endpoint for the swap partition (`../../block-protocol.rs`);
//! * `swap`: the right to keep the kernel's stowed memory.
//!
//! One thread writes and one reads, so that a program that waits for its memory does not wait for a long write to be made ready too.
//! All its memory is there from the start: it must never wait for what only it can bring.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the servers and the other clients
mod protocol;

#[cfg(target_os = "none")]
mod target {
    use crate::protocol::{
        self, AWAIT, BLOCK, ERR_IO, FAILURE, LARGE_WINDOW_PAGES, OK, OPEN, READ, WRITE,
    };
    use libtoren::startup::Startup;
    use libtoren::wire::{HEADER_SIZE, u32_at, u64_at};
    use libtoren::{
        Deadline, Endpoint, Handle, Message, Swap, clock_get, debug_write, flags, mem_create,
        rights, when_there_is_memory,
    };

    libtoren::entry!(run);

    /// The window: the pages to write in its first half, and the pages that are read in the second.
    const WINDOW_VA: u64 = 0x3800_0000;
    const READ_AT: u64 = LARGE_WINDOW_PAGES / 2 * BLOCK;
    /// The stack of the thread that reads.
    const STACK_VA: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 16 * 1024;
    /// `mem_map`: writable.
    const MAP_WRITE: u64 = 1;
    /// How long the partition server may take for one request. It gives the disk 20 s, and may have several of others to do first
    /// (tfs-server/src/block.rs).
    const REQUEST_TIMEOUT_NS: u64 = 120_000_000_000;

    fn run(start: Startup<'_>) -> u32 {
        let (Some(disk), Some(swap)) = (start.capability("block-swap"), start.capability("swap"))
        else {
            return fail("a capability is missing");
        };
        // The app Disks can make one at any time. This program takes no memory for the window before that.
        if call(disk, AWAIT, &[], None, &mut [], None).is_err() {
            return fail("the disk cannot be swapped to");
        }
        let blocks = match open(disk) {
            Ok(blocks) => blocks,
            Err(why) => return fail(why),
        };
        // SAFETY: nothing else is at the address, which is this thread's stack for as long as the program runs.
        let thread = unsafe {
            libtoren::mem_map(libtoren::window(STACK_VA), STACK_SIZE, MAP_WRITE).and_then(|_| {
                // Before the disk is attached, or nobody would read what has been written.
                libtoren::swap(swap, Swap::Attach(blocks))?;
                let both = u64::from(disk.raw()) << 32 | u64::from(swap.raw());
                let top = libtoren::window(STACK_VA) + STACK_SIZE;
                libtoren::thread_create(&raw const swap_reader_start as u64, top, both)
            })
        };
        if thread.is_err() {
            let _ = libtoren::swap(swap, Swap::Failed);
            return fail("the kernel does not use the disk");
        }
        let _ = debug_write("swap-service: programs can use the swap partition\n");
        carry(disk, swap, WRITE, 0)
    }

    libtoren::thread_entry!("swap_reader_start", reader);
    unsafe extern "C" {
        static swap_reader_start: u8;
    }

    extern "C" fn reader(both: u64) -> ! {
        if let (Ok(disk), Ok(swap)) = (
            Handle::from_raw((both >> 32) as u32),
            Handle::from_raw(both as u32),
        ) {
            carry(disk, swap, READ, READ_AT);
        }
        libtoren::thread_exit()
    }

    /// Do what the kernel says, for as long as the disk works.
    fn carry(disk: Handle, swap: Handle, op: u32, offset: u64) -> u32 {
        let address = libtoren::window(WINDOW_VA) + offset;
        loop {
            let next = if op == WRITE {
                Swap::Write(address)
            } else {
                Swap::Read(address)
            };
            let Ok((first, pages)) = libtoren::swap(swap, next) else {
                return fail("the swap partition is not used any more");
            };
            let mut payload = [0; 16];
            payload[..8].copy_from_slice(&first.to_le_bytes());
            payload[8..12].copy_from_slice(&(pages as u32).to_le_bytes());
            payload[12..].copy_from_slice(&(offset as u32).to_le_bytes());
            let most = Some(REQUEST_TIMEOUT_NS);
            if call(disk, op, &payload, None, &mut [], most).is_err() {
                let _ = libtoren::swap(swap, Swap::Failed);
                return fail("the disk does not work");
            }
        }
    }

    /// Give the partition server the window: how many blocks the swap partition has.
    fn open(disk: Handle) -> Result<u64, &'static str> {
        let memory = mem_create(LARGE_WINDOW_PAGES).map_err(|_| "no memory")?;
        // SAFETY: nothing else is at the address, and the window is only used by the kernel and the disk.
        let mapped =
            unsafe { libtoren::mem_map_object(memory.handle(), libtoren::window(WINDOW_VA), true) };
        if mapped != Ok(LARGE_WINDOW_PAGES) {
            return Err("the window cannot be mapped");
        }
        let shared = memory
            .handle()
            .derive(
                rights::READ | rights::WRITE | rights::MAP,
                flags::TRANSFERABLE,
            )
            .map_err(|_| "no capability")?;
        // It stays mapped.
        core::mem::forget(memory);
        let mut reply = [0; 24];
        let most = Some(REQUEST_TIMEOUT_NS);
        let opened = call(disk, OPEN, &[], Some(shared.handle()), &mut reply, most);
        match opened {
            // Both halves of the window are used, so all of it has to be there.
            Ok(24) if u32_at(&reply, 20).is_some_and(|n| u64::from(n) >= 2 * READ_AT) => {
                u64_at(&reply, 0).ok_or("an answer without a size")
            }
            Ok(24) => Err("the disk driver has no memory for the window"),
            _ => Err("the partition server does not open the swap partition"),
        }
    }

    /// One request: the length of the answer, or an error (`ERR_*`). `most`: how long it may take.
    fn call(
        to: Handle,
        op: u32,
        payload: &[u8],
        cap: Option<Handle>,
        out: &mut [u8],
        most: Option<u64>,
    ) -> Result<usize, u32> {
        let mut buffer = [0u8; 64];
        let len = protocol::encode(&mut buffer, op, payload.len()).map_err(|_| ERR_IO)?;
        buffer[HEADER_SIZE..len].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer).map_err(|_| ERR_IO)?;
        message.set_len(len).map_err(|_| ERR_IO)?;
        if let Some(cap) = cap {
            message.push_cap(cap).map_err(|_| ERR_IO)?;
        }
        let deadline = most
            .and_then(|most| clock_get().ok()?.checked_add(most))
            .map_or(Deadline::Never, Deadline::At);
        // Memory is short when this is needed most. Without a window to pass on a request can be sent again.
        let sent = match cap {
            None => when_there_is_memory(|| Endpoint(to).call(&mut message, deadline)),
            Some(_) => Endpoint(to).call(&mut message, deadline),
        };
        sent.map_err(|_| ERR_IO)?;
        let packet = protocol::decode(message.bytes()).map_err(|_| ERR_IO)?;
        match packet.op {
            OK if packet.payload.len() <= out.len() => {
                out[..packet.payload.len()].copy_from_slice(packet.payload);
                Ok(packet.payload.len())
            }
            FAILURE => Err(u32_at(packet.payload, 0).unwrap_or(ERR_IO)),
            _ => Err(ERR_IO),
        }
    }

    fn fail(why: &str) -> u32 {
        for part in ["swap-service: FAIL ", why, "\n"] {
            let _ = debug_write(part);
        }
        1
    }
}
