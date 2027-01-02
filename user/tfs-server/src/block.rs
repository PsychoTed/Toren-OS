// SPDX-License-Identifier: MIT OR Apache-2.0
//! A TFS [`BlockDevice`] over the block service (protocol 4, `../../block-protocol.rs`): the
//! partition server's endpoint plus a window of shared memory that this process creates and
//! passes to it in `OPEN`. The first half is for the requests that somebody waits for, and the other one for the
//! file service's request behind them (`hand.rs`). Data is copied between TFS's buffers and the window; the
//! window is only accessed through raw pointers, as the driver writes it too.

use crate::blockproto::{
    self, BLOCK, DISCARD, FAILURE, FLAG_FLUSH, FLAG_READ_ONLY, FLUSH, LARGE_WINDOW_PAGES, OK, OPEN,
    READ, WINDOW_BYTES, WINDOW_PAGES, WRITE,
};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at};
use libtoren::{
    Deadline, Endpoint, Handle, Message, OwnedHandle, clock_get, flags, mem_create, rights,
    when_there_is_memory,
};
use tfs::dev::{BlockDevice, IoError, check_blocks, check_range};

/// The window in this process: above the serving stack
/// (0x3000_1000, 256 KiB), with nothing else mapped near it.
const WINDOW_VA: u64 = 0x3800_0000;
/// How long one request may take. The partition server gives the driver 20 s for a request, and says at once to all who wait when it has given up. Before this one
/// it may have another of this client and some of others to do. So this limit is only for a partition server that hangs.
const REQUEST_TIMEOUT_NS: u64 = 120_000_000_000;

pub struct BlockClient {
    /// The window's memory object, kept open for as long as the window is used.
    _window: OwnedHandle,
    endpoint: Endpoint,
    blocks: u64,
    flags: u32,
    /// How many pages the window has.
    pages: u64,
    /// How many bytes of it requests can use: a driver that had no memory for all of it has mapped less.
    usable: u64,
    /// The most bytes that one request has.
    most: u64,
    /// Set by the first failed request: the driver has stopped the device (fail closed), so
    /// every later request fails here without a call.
    failed: bool,
}

/// Why the block service could not be opened.
pub type OpenError = &'static str;

impl BlockClient {
    /// Create and map the window, pass it to the driver and read the disk's size.
    pub fn open(endpoint: Handle) -> Result<Self, OpenError> {
        Self::open_with(endpoint, &[])
    }

    /// `open` with an `OPEN` payload (the installer names the partition to serve).
    pub fn open_with(endpoint: Handle, payload: &[u8]) -> Result<Self, OpenError> {
        let memory = mem_create(LARGE_WINDOW_PAGES)
            .or_else(|_| mem_create(WINDOW_PAGES))
            .map_err(|_| "no memory for the window")?;
        // SAFETY: WINDOW_VA.. is reserved for the window; it is accessed through raw
        // pointers only.
        let pages =
            unsafe { libtoren::mem_map_object(memory.handle(), libtoren::window(WINDOW_VA), true) }
                .map_err(|_| "window mapping failed")?;
        let shared = memory
            .handle()
            .derive(
                rights::READ | rights::WRITE | rights::MAP,
                flags::TRANSFERABLE,
            )
            .map_err(|_| "window capability")?;
        let mut client = BlockClient {
            _window: memory,
            endpoint: Endpoint(endpoint),
            blocks: 0,
            flags: 0,
            pages,
            usable: 0,
            most: WINDOW_BYTES,
            failed: false,
        };
        let mut reply = [0u8; 24];
        let len = client
            .call(OPEN, payload, Some(shared.handle()), &mut reply)
            .map_err(|code| match code {
                blockproto::ERR_BUSY => "the disk has another client",
                blockproto::ERR_NO_VOLUME => {
                    "no Toren partition to use (the driver's line above says why)"
                }
                blockproto::ERR_DENIED => "the driver does not allow this (install mode)",
                _ => "the driver refused OPEN",
            })?;
        let (Some(blocks), Some(size), Some(flags), Some(most), Some(usable), 24) = (
            u64_at(&reply, 0),
            u32_at(&reply, 8),
            u32_at(&reply, 12),
            u32_at(&reply, 16),
            u32_at(&reply, 20),
            len,
        ) else {
            return Err("malformed OPEN reply");
        };
        if u64::from(size) != BLOCK {
            return Err("unexpected block size");
        }
        client.blocks = blocks;
        client.flags = flags;
        client.usable = usable.into();
        if client.half() > 0 {
            client.most = (u64::from(most) / BLOCK * BLOCK).clamp(WINDOW_BYTES, client.half());
        }
        Ok(client)
    }

    /// The most bytes that one request has: as many as the disk takes at once, and at least 64 KiB.
    #[allow(dead_code)] // `updater` does not ask
    pub fn most(&self) -> usize {
        self.most as usize
    }

    /// Where the second half of the window begins, which is as long as the first. 0: the window is too small to have one.
    pub fn half(&self) -> u64 {
        if self.pages.saturating_mul(4096).min(self.usable) >= LARGE_WINDOW_PAGES * 4096 {
            LARGE_WINDOW_PAGES / 2 * 4096
        } else {
            0
        }
    }

    #[allow(dead_code)] // for `hand.rs`
    pub fn endpoint(&self) -> Handle {
        self.endpoint.0
    }

    /// Whether a flush is a request to the disk that can go well.
    #[allow(dead_code)] // for `hand.rs`
    pub fn can_call_flush(&self) -> bool {
        self.flags & FLAG_FLUSH != 0 && !self.failed
    }

    /// A request that did not go through [`Self::call`] got this error.
    #[allow(dead_code)] // for `hand.rs`
    pub fn refused(&mut self, code: u32, block: u64, count: u64) -> IoError {
        self.failed |= code == blockproto::ERR_IO;
        io_error(code, block, count)
    }

    pub fn read_only(&self) -> bool {
        self.flags & FLAG_READ_ONLY != 0
    }

    /// The driver says this is a virtual test disk that may be formatted when blank
    /// (`FLAG_AUTO_FORMAT`). Real disks never are.
    pub fn auto_format(&self) -> bool {
        self.flags & blockproto::FLAG_AUTO_FORMAT != 0
    }

    /// One request: `op` with `payload` (and `cap`), the reply payload into `out`. `Err` is
    /// the driver's error code, or `ERR_IO` when the call itself failed.
    fn call(
        &mut self,
        op: u32,
        payload: &[u8],
        cap: Option<Handle>,
        out: &mut [u8],
    ) -> Result<usize, u32> {
        if self.failed {
            return Err(blockproto::ERR_IO);
        }
        let result = call(&self.endpoint, op, payload, cap, out);
        if result == Err(blockproto::ERR_IO) {
            // A device error, a dead driver or a timeout: never trust the disk again in this
            // run. TFS's last committed state stays on the disk.
            self.failed = true;
        }
        result
    }

    /// A request with neither payload nor reply (`BEGIN`, `OFFER`).
    #[allow(dead_code)] // only `updater` has these
    pub fn request(&mut self, op: u32) -> Result<(), u32> {
        self.call(op, &[], None, &mut []).map(|_| ())
    }

    /// The number of the start partition, from the slot endpoint.
    #[allow(dead_code)] // only `updater` asks
    pub fn start_partition(&mut self) -> Result<u8, u32> {
        let mut reply = [0u8; 4];
        let len = self.call(blockproto::START, &[], None, &mut reply)?;
        u32_at(&reply[..len], 0)
            .and_then(|number| u8::try_from(number).ok())
            .ok_or(blockproto::ERR_MALFORMED)
    }

    fn transfer(&mut self, op: u32, block: u64, count: u64) -> Result<(), IoError> {
        let mut payload = [0u8; 16];
        payload[..8].copy_from_slice(&block.to_le_bytes());
        payload[8..12].copy_from_slice(&(count as u32).to_le_bytes());
        self.call(op, &payload, None, &mut [])
            .map(|_| ())
            .map_err(|code| io_error(code, block, count))
    }
}

/// The byte of the window at `offset`, which is mapped while there is a client.
pub fn place(offset: u64) -> *mut u8 {
    libtoren::window(WINDOW_VA + offset) as *mut u8
}

/// One request to the driver: `op` with `payload` (and `cap`), the reply payload into `out`.
/// `Err` is the driver's error code, or `ERR_IO` when the call itself failed.
pub fn call(
    endpoint: &Endpoint,
    op: u32,
    payload: &[u8],
    cap: Option<Handle>,
    out: &mut [u8],
) -> Result<usize, u32> {
    let mut buffer = [0u8; MAX_MESSAGE];
    let len = blockproto::encode(&mut buffer, op, payload.len())
        .map_err(|_| blockproto::ERR_MALFORMED)?;
    buffer[HEADER_SIZE..len].copy_from_slice(payload);
    let mut message = Message::new(&mut buffer).map_err(|_| blockproto::ERR_IO)?;
    message.set_len(len).map_err(|_| blockproto::ERR_IO)?;
    if let Some(cap) = cap {
        message.push_cap(cap).map_err(|_| blockproto::ERR_IO)?;
    }
    let deadline = clock_get()
        .ok()
        .and_then(|now| now.checked_add(REQUEST_TIMEOUT_NS))
        .map_or(Deadline::Never, Deadline::At);
    // Without a window to pass on a request can be sent again.
    let sent = match cap {
        None => when_there_is_memory(|| endpoint.call(&mut message, deadline)),
        Some(_) => endpoint.call(&mut message, deadline),
    };
    sent.map_err(|_| blockproto::ERR_IO).and_then(|()| {
        for handle in message.caps() {
            let _ = handle.close();
        }
        let packet = blockproto::decode(message.bytes()).map_err(|_| blockproto::ERR_IO)?;
        match packet.op {
            OK if packet.payload.len() <= out.len() => {
                out[..packet.payload.len()].copy_from_slice(packet.payload);
                Ok(packet.payload.len())
            }
            FAILURE => Err(u32_at(packet.payload, 0).unwrap_or(blockproto::ERR_IO)),
            _ => Err(blockproto::ERR_IO),
        }
    })
}

/// `DESCRIBE` (the disk and its partitions from the `from`th on) for `lsblk`: the driver's
/// reply payload into `out`. Works whether or not the disk was opened.
pub fn describe(endpoint: Handle, from: u32, out: &mut [u8]) -> Result<usize, u32> {
    call(
        &Endpoint(endpoint),
        blockproto::DESCRIBE,
        &from.to_le_bytes(),
        None,
        out,
    )
}

/// Tell the partition server that the pool on the disk is mounted (one of the two signs that a new
/// version of the system works, ADR-0058). Nothing depends on the answer.
pub fn mounted(endpoint: Handle) {
    let _ = call(&Endpoint(endpoint), blockproto::MOUNTED, &[], None, &mut []);
}

fn io_error(code: u32, block: u64, count: u64) -> IoError {
    match code {
        blockproto::ERR_RANGE => IoError::OutOfRange { block, count },
        _ => IoError::Medium { block },
    }
}

impl Drop for BlockClient {
    /// Unmap the window, so another client (the installer opens the disk once per partition)
    /// can map its own at the same address.
    fn drop(&mut self) {
        // SAFETY: `open` mapped exactly this range for the window; nothing uses it after this.
        let _ = unsafe { libtoren::mem_unmap(libtoren::window(WINDOW_VA), self.pages * 4096) };
    }
}

impl BlockDevice for BlockClient {
    fn block_count(&self) -> u64 {
        self.blocks
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        check_range(self.blocks, block, buf.len())?;
        for (i, part) in buf.chunks_mut(self.most as usize).enumerate() {
            let at = block + i as u64 * (self.most / BLOCK);
            self.transfer(READ, at, (part.len() as u64) / BLOCK)?;
            // SAFETY: the window is mapped and `part` fits in it; the driver has finished
            // writing it (the reply came after its copy).
            unsafe { core::ptr::copy_nonoverlapping(place(0), part.as_mut_ptr(), part.len()) };
        }
        Ok(())
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        check_range(self.blocks, block, buf.len())?;
        if self.read_only() {
            return Err(IoError::Medium { block });
        }
        for (i, part) in buf.chunks(self.most as usize).enumerate() {
            let at = block + i as u64 * (self.most / BLOCK);
            // SAFETY: as in `read`; the driver reads the window only during a request.
            unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), place(0), part.len()) };
            self.transfer(WRITE, at, (part.len() as u64) / BLOCK)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        if self.flags & FLAG_FLUSH == 0 {
            // No volatile cache to flush: virtio-blk without VIRTIO_BLK_F_FLUSH completes a
            // write only once it is durable. A failed earlier request still fails here.
            return if self.failed {
                Err(IoError::Medium { block: 0 })
            } else {
                Ok(())
            };
        }
        self.call(FLUSH, &[], None, &mut [])
            .map(|_| ())
            .map_err(|_| IoError::Medium { block: 0 })
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        check_blocks(self.blocks, block, count)?;
        let mut payload = [0u8; 16];
        payload[..8].copy_from_slice(&block.to_le_bytes());
        payload[8..].copy_from_slice(&count.to_le_bytes());
        self.call(DISCARD, &payload, None, &mut [])
            .map(|_| ())
            .map_err(|code| io_error(code, block, count))
    }
}
