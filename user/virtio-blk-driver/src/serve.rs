// SPDX-License-Identifier: MIT OR Apache-2.0
//! The block service (`serve` mode): one client, requests over the `block`
//! endpoint, data through the client's shared window (`../block-protocol.rs`,
//! docs/STORAGE_DRIVERS.md). Fails closed: after one device error every later
//! request gets `ERR_IO`, and the driver never touches the device again until
//! it is restarted.

use crate::layout::SECTOR;
use crate::protocol::{
    self, BLOCK, DISCARD, ERR_BUSY, ERR_IO, ERR_MALFORMED, ERR_RANGE, ERR_READ_ONLY, FAILURE,
    FLAG_FLUSH, FLAG_READ_ONLY, FLUSH, OK, OPEN, READ, WINDOW_BYTES, WINDOW_PAGES, WRITE,
};
use crate::target::{Disk, report};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, mem_map_object, mem_unmap};

/// The window's address. Nothing else is mapped above it in this process,
/// so a wrongly sized object maps there harmlessly and is unmapped again.
const WINDOW_VA: u64 = 0x3600_0000;
const SECTORS_PER_BLOCK: u64 = BLOCK / SECTOR;

struct State {
    /// The disk size in protocol blocks (whole 4 KiB blocks only).
    blocks: u64,
    open: bool,
    failed: bool,
}

/// Serve until the client is gone (`Ok`) or the endpoint fails.
pub fn serve(disk: &mut Disk, endpoint: Endpoint) -> Result<(), &'static str> {
    let mut state = State {
        blocks: disk.sectors() / SECTORS_PER_BLOCK,
        open: false,
        failed: false,
    };
    report(format_args!(
        "virtio-blk: serving {} blocks of 4 KiB\n",
        state.blocks
    ));
    let mut request = [0; MAX_MESSAGE];
    let mut reply = [0; MAX_MESSAGE];
    loop {
        let mut message = Message::new(&mut request).map_err(|_| "message buffer")?;
        let mut token = match endpoint.recv(&mut message, Deadline::Never) {
            Ok(token) => token,
            Err(Error::PeerDead) => return Ok(()),
            Err(_) => return Err("receive failed"),
        };
        let mut window = None;
        let mut extra = false;
        for handle in message.caps() {
            if window.is_none() {
                window = Some(handle);
            } else {
                extra = true;
                let _ = handle.close();
            }
        }
        let capacity = token.capacity().max(HEADER_SIZE);
        let out = &mut reply[HEADER_SIZE..capacity];
        let result = match protocol::decode(message.bytes()) {
            Ok(packet) if packet.op == OPEN && !extra => {
                open(disk, &mut state, window.take(), packet.payload, out)
            }
            Ok(packet) if window.is_none() => {
                request_op(disk, &mut state, packet.op, packet.payload)
            }
            _ => Err(ERR_MALFORMED),
        };
        if let Some(handle) = window {
            let _ = handle.close();
        }
        let (op, len) = match result {
            Ok(len) => (OK, len),
            Err(code) if out.len() >= 4 => {
                out[..4].copy_from_slice(&code.to_le_bytes());
                (FAILURE, 4)
            }
            Err(_) => (FAILURE, 0),
        };
        let mut answer = Message::new(&mut reply).map_err(|_| "message buffer")?;
        if HEADER_SIZE + len <= token.capacity() {
            let size =
                protocol::encode(answer.buffer_mut(), op, len).map_err(|_| "reply encoding")?;
            answer.set_len(size).map_err(|_| "reply length")?;
        }
        match token.reply(answer) {
            Ok(()) | Err(Error::PeerDead) => {}
            Err(_) => return Err("reply failed"),
        }
    }
}

/// `OPEN`: map the client's window (exactly `WINDOW_PAGES`, writable) and
/// describe the disk.
fn open(
    disk: &Disk,
    state: &mut State,
    window: Option<Handle>,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, u32> {
    let window = window.ok_or(ERR_MALFORMED)?;
    if state.open {
        let _ = window.close();
        return Err(ERR_BUSY);
    }
    if !payload.is_empty() || out.len() < 16 {
        let _ = window.close();
        return Err(ERR_MALFORMED);
    }
    // SAFETY: WINDOW_VA.. is reserved for the window; it is only accessed
    // through raw pointers.
    let mapped = unsafe { mem_map_object(window, WINDOW_VA, true) };
    match mapped {
        Ok(pages) if pages == WINDOW_PAGES => {}
        Ok(pages) => {
            // SAFETY: exactly what was just mapped.
            let _ = unsafe { mem_unmap(WINDOW_VA, pages * 4096) };
            let _ = window.close();
            return Err(ERR_MALFORMED);
        }
        Err(_) => {
            let _ = window.close();
            return Err(ERR_MALFORMED);
        }
    }
    // The mapping keeps the memory; the handle is not needed any more.
    let _ = window.close();
    state.open = true;
    let mut flags = 0;
    if disk.is_read_only() {
        flags |= FLAG_READ_ONLY;
    }
    if disk.can_flush() {
        flags |= FLAG_FLUSH;
    }
    out[..8].copy_from_slice(&state.blocks.to_le_bytes());
    out[8..12].copy_from_slice(&(BLOCK as u32).to_le_bytes());
    out[12..16].copy_from_slice(&flags.to_le_bytes());
    Ok(16)
}

/// `READ`, `WRITE`, `FLUSH` and `DISCARD` after `OPEN`.
fn request_op(disk: &mut Disk, state: &mut State, op: u32, payload: &[u8]) -> Result<usize, u32> {
    if !state.open {
        return Err(ERR_BUSY);
    }
    match op {
        READ | WRITE => {
            let (Some(block), Some(count), Some(offset), 16) = (
                u64_at(payload, 0),
                u32_at(payload, 8),
                u32_at(payload, 12),
                payload.len(),
            ) else {
                return Err(ERR_MALFORMED);
            };
            protocol::check(state.blocks, block, count, offset)?;
            if op == WRITE && disk.is_read_only() {
                return Err(ERR_READ_ONLY);
            }
            if state.failed {
                return Err(ERR_IO);
            }
            // Cannot overflow: `check` bounds both by the disk and the window.
            let sector = block * SECTORS_PER_BLOCK;
            let sectors = u64::from(count) * SECTORS_PER_BLOCK;
            let at = WINDOW_VA + u64::from(offset);
            debug_assert!(u64::from(offset) + sectors * SECTOR <= WINDOW_BYTES);
            // SAFETY: `check` keeps the range inside the mapped window.
            let done = unsafe {
                if op == READ {
                    disk.read_raw(sector, sectors, at as *mut u8)
                } else {
                    disk.write_raw(sector, sectors, at as *const u8)
                }
            };
            device(disk, state, done)
        }
        FLUSH if payload.is_empty() => {
            if state.failed {
                return Err(ERR_IO);
            }
            let done = disk.flush();
            device(disk, state, done)
        }
        DISCARD => {
            let (Some(block), Some(count), 16) =
                (u64_at(payload, 0), u64_at(payload, 8), payload.len())
            else {
                return Err(ERR_MALFORMED);
            };
            match block.checked_add(count) {
                Some(end) if count > 0 && end <= state.blocks => Ok(0),
                _ => Err(ERR_RANGE),
            }
        }
        _ => Err(ERR_MALFORMED),
    }
}

/// A device result: the first error stops the device for good.
fn device(disk: &Disk, state: &mut State, done: Result<(), &'static str>) -> Result<usize, u32> {
    match done {
        Ok(()) => Ok(0),
        Err(error) => {
            state.failed = true;
            disk.fail();
            report(format_args!(
                "virtio-blk: FAIL {error}; refusing further requests\n"
            ));
            Err(ERR_IO)
        }
    }
}
