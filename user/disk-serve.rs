// SPDX-License-Identifier: MIT OR Apache-2.0
//! The raw disk service (`serve` mode), shared by the block drivers (included with `#[path]`):
//! one client for each disk, a partition server (`part-server`), requests over the `disk` endpoint
//! in disk sectors (`disk-protocol.rs`), data through the windows the client attaches. A driver
//! with several disks (AHCI) serves them on the same endpoint: the badge on the client's
//! capability, which only the kernel can give, says which disk it reaches. The driver never
//! interprets what it reads or writes: the partition table is parsed in the partition server,
//! which holds no DMA grant (DOS-180, docs/STORAGE_DRIVERS.md "Partition layer").
//!
//! The partition table is protected from the partition server in normal use: outside install
//! mode (`table_writes`), and unless the disk is a virtual test disk, every write to the GPT
//! metadata zones (`touches_table`) is refused with `ERR_DENIED`. Only the kernel decides the
//! mode (the driver's `install` argument, given only in the "Install Toren OS" boot), so a
//! compromised partition server can write inside partitions but cannot rewrite the table.
//!
//! Fails closed: after one device error every later transfer to that disk gets `ERR_IO`, and the
//! driver never touches it again until it is restarted. Only a sector that the disk says it cannot read is no such error
//! (`ERR_UNREADABLE`, [`Disk::goes_on`]), until too many follow each other.

use crate::disk_protocol::{
    self as protocol, ATTACH, ERR_BUSY, ERR_DENIED, ERR_IO, ERR_MALFORMED, ERR_READ_ONLY,
    ERR_UNREADABLE, FAILURE, FLAG_AUTO_FORMAT, FLAG_FAILED, FLAG_FLUSH, FLAG_READ_ONLY,
    FLAG_TABLE_WRITES, FLUSH, INFO, INFO_BYTES, INFO_MOST, LARGE_WINDOW_PAGES, MODEL, NAME, OK,
    PROOF, PROOF_BYTES, READ, SLOT_SCRATCH, SLOTS, TABLE_KEY, WINDOW_PAGES, WRITE, touches_table,
};
use crate::target::report;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, mem_map_object_part, mem_unmap,
    when_there_is_memory,
};

/// What a driver's disk offers the disk service.
pub trait Disk {
    /// Logical sector size in bytes: 512 or 4096.
    fn sector_size(&self) -> u64;
    fn sectors(&self) -> u64;
    fn is_read_only(&self) -> bool;
    fn can_flush(&self) -> bool;
    /// Only a virtual test disk (virtio-blk) may get a partition table, and its Toren
    /// partition a file system, without the installer. Real disks never do
    /// (docs/STORAGE_DRIVERS.md).
    fn auto_format(&self) -> bool;
    /// The bytes that the device gets at once.
    fn most(&self) -> u64;
    /// The disk's model, or "" when the device does not report one.
    fn model(&self) -> &str;
    /// Read `count` sectors from `sector` into raw memory at `to`.
    ///
    /// # Safety
    /// `to..to + count * sector_size` must be mapped and writable.
    unsafe fn read_raw(&mut self, sector: u64, count: u64, to: *mut u8)
    -> Result<(), &'static str>;
    /// Write `count` sectors from raw memory at `from`.
    ///
    /// # Safety
    /// `from..from + count * sector_size` must be mapped and readable.
    unsafe fn write_raw(
        &mut self,
        sector: u64,
        count: u64,
        from: *const u8,
    ) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
    /// Asked after a read that failed: whether the disk only said that it cannot read some of the sectors, and is ready for the next
    /// request.
    fn goes_on(&mut self) -> bool {
        false
    }
    /// Stop the device for good after an error.
    fn fail(&self);
}

/// So many reads in a row that fail are not some bad sectors but a bad disk.
const UNREADABLE_MAX: u32 = 32;

/// The disks that one driver serves at most.
pub const DISKS_MAX: usize = 8;

/// The windows' addresses: slot `n` of disk `d` at `WINDOW_VA + (d * SLOTS + n) * WINDOW_STRIDE`.
/// Nothing else is mapped there in this process, so a wrongly sized object maps there harmlessly
/// and is unmapped again.
const WINDOW_VA: u64 = 0x5000_0000;
const WINDOW_STRIDE: u64 = 0x10_0000;
const _: () = assert!(LARGE_WINDOW_PAGES * 4096 <= WINDOW_STRIDE);

/// The request and reply buffers. Not on the stack: the driver's stack is 16 KiB.
struct Buffers(
    core::cell::UnsafeCell<[[u8; MAX_MESSAGE]; 2]>,
    core::sync::atomic::AtomicBool,
);
// SAFETY: handed out at most once (`take_buffers`), to the one serving thread.
unsafe impl Sync for Buffers {}
static BUFFERS: Buffers = Buffers(
    core::cell::UnsafeCell::new([[0; MAX_MESSAGE]; 2]),
    core::sync::atomic::AtomicBool::new(false),
);

/// The buffers, at most once per process.
fn take_buffers() -> Option<&'static mut [[u8; MAX_MESSAGE]; 2]> {
    let taken = BUFFERS.1.swap(true, core::sync::atomic::Ordering::AcqRel);
    // SAFETY: the flag gives out the buffers only once.
    (!taken).then(|| unsafe { &mut *BUFFERS.0.get() })
}

#[derive(Clone, Copy)]
struct State {
    /// The disk's number in this driver.
    disk: usize,
    /// How many pages are mapped in each slot. 0: it has no window.
    attached: [u64; SLOTS as usize],
    failed: bool,
    /// How many reads in a row could not be done (`ERR_UNREADABLE`).
    unreadable: u32,
    /// Writes to the GPT metadata zones are allowed (install mode, or a virtual test disk).
    table_writes: bool,
    /// The disk is read-only, or the boot serves it as one (`Access::ReadOnly`).
    read_only: bool,
}

/// What the kernel's boot lets the partition server do with the disk: the driver's argument.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// `serve`: a normal boot.
    Serve,
    /// `install`: the kernel's install boot, where the partition table may be written (see
    /// the module documentation).
    Install,
    /// `readonly`: the hardware test boot (docs/HWTEST.md). The disk is served as a
    /// read-only one: `INFO` sets `FLAG_READ_ONLY` and every `WRITE` fails.
    ReadOnly,
}

impl Access {
    /// The driver argument's access; `None` for the other modes (`selftest`, ...).
    #[allow(dead_code)] // xhci-driver takes no access argument
    pub fn from_arg(arg: &str) -> Option<Self> {
        match arg {
            "serve" => Some(Self::Serve),
            "install" => Some(Self::Install),
            "readonly" => Some(Self::ReadOnly),
            _ => None,
        }
    }
}

/// Serve until every client is gone (`Ok`) or the endpoint fails. `name` prefixes console lines
/// and is the driver's name in `INFO`. At most [`DISKS_MAX`] disks; a call with badge `n` is for
/// the `n`th of them, and one without a badge for the first.
pub fn serve<D: Disk>(
    disks: &mut [D],
    endpoint: Endpoint,
    name: &str,
    access: Access,
) -> Result<(), &'static str> {
    let mut states = [State {
        disk: 0,
        attached: [0; SLOTS as usize],
        failed: false,
        unreadable: 0,
        table_writes: false,
        read_only: true,
    }; DISKS_MAX];
    if disks.is_empty() || disks.len() > DISKS_MAX {
        return Err("no disk, or too many");
    }
    for (index, (state, disk)) in states.iter_mut().zip(disks.iter()).enumerate() {
        let sector = disk.sector_size();
        if sector == 0 || sector > 4096 || !4096u64.is_multiple_of(sector) {
            return Err("sector size does not divide 4 KiB");
        }
        state.disk = index;
        state.table_writes = access == Access::Install || disk.auto_format();
        state.read_only = access == Access::ReadOnly || disk.is_read_only();
    }
    let [request, reply] = take_buffers().ok_or("serve buffers in use")?;
    loop {
        let mut message = Message::new(request).map_err(|_| "message buffer")?;
        let mut token = match when_there_is_memory(|| endpoint.recv(&mut message, Deadline::Never))
        {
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
        // Every request payload is at most 20 bytes.
        let decoded = match protocol::decode(message.bytes()) {
            Ok(packet) if packet.payload.len() <= 20 => {
                let mut payload = [0u8; 20];
                payload[..packet.payload.len()].copy_from_slice(packet.payload);
                Some((packet.op, payload, packet.payload.len()))
            }
            _ => None,
        };
        // 1 is the first disk; 0, no badge, is the first too.
        let badge = token.badge().ok();
        let has_key = badge.is_some_and(|badge| badge & TABLE_KEY != 0);
        let index =
            badge.and_then(|badge| usize::try_from((badge & !TABLE_KEY).saturating_sub(1)).ok());
        let chosen = index.and_then(|index| Some((disks.get_mut(index)?, states.get_mut(index)?)));
        let capacity = token.capacity().max(HEADER_SIZE);
        let out = &mut reply[HEADER_SIZE..capacity];
        let result = match (chosen, decoded) {
            (Some((_, state)), Some((ATTACH, payload, len))) if !extra => {
                attach(state, window.take(), &payload[..len], out)
            }
            (Some((disk, state)), Some((INFO, _, 0))) if window.is_none() => {
                info(disk, state, has_key, out, name)
            }
            (Some((disk, state)), Some((op @ (READ | WRITE), payload, 20))) if window.is_none() => {
                transfer(disk, state, op, &payload, has_key, name)
            }
            (Some((_, state)), Some((PROOF, _, 0))) if window.is_none() && has_key => {
                proof(state, out)
            }
            (Some((disk, state)), Some((FLUSH, _, 0))) if window.is_none() => {
                if state.failed {
                    Err(ERR_IO)
                } else if !disk.can_flush() {
                    Ok(0)
                } else {
                    let done = disk.flush();
                    device(disk, state, done, name)
                }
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
        let mut answer = Message::new(reply).map_err(|_| "message buffer")?;
        if HEADER_SIZE + len <= token.capacity() {
            let size =
                protocol::encode(answer.buffer_mut(), op, len).map_err(|_| "reply encoding")?;
            answer.set_len(size).map_err(|_| "reply length")?;
        }
        match token.reply_in_time(answer) {
            Ok(()) | Err(Error::PeerDead) => {}
            Err(_) => return Err("reply failed"),
        }
    }
}

/// `INFO`: the disk's size, sector size, flags, model and the driver's name.
fn info(
    disk: &impl Disk,
    state: &State,
    has_key: bool,
    out: &mut [u8],
    name: &str,
) -> Result<usize, u32> {
    if out.len() < INFO_BYTES {
        return Err(ERR_MALFORMED);
    }
    let mut flags = 0;
    if state.read_only {
        flags |= FLAG_READ_ONLY;
    }
    if disk.can_flush() {
        flags |= FLAG_FLUSH;
    }
    if disk.auto_format() {
        flags |= FLAG_AUTO_FORMAT;
    }
    if state.failed {
        flags |= FLAG_FAILED;
    }
    if state.table_writes || has_key {
        flags |= FLAG_TABLE_WRITES;
    }
    let out = &mut out[..INFO_BYTES];
    out.fill(0);
    out[..8].copy_from_slice(&disk.sectors().to_le_bytes());
    out[8..12].copy_from_slice(&(disk.sector_size() as u32).to_le_bytes());
    out[12..16].copy_from_slice(&flags.to_le_bytes());
    let text = |to: &mut [u8], text: &str| {
        for (d, s) in to.iter_mut().zip(text.bytes().filter(u8::is_ascii)) {
            *d = s;
        }
    };
    text(&mut out[16..16 + MODEL], disk.model());
    text(&mut out[16 + MODEL..16 + MODEL + NAME], name);
    out[INFO_MOST..].copy_from_slice(&(disk.most() as u32).to_le_bytes());
    Ok(INFO_BYTES)
}

fn window_address(state: &State, slot: u64) -> u64 {
    libtoren::window(WINDOW_VA) + (state.disk as u64 * u64::from(SLOTS) + slot) * WINDOW_STRIDE
}

/// `ATTACH(window, u32 slot)`: map the window (writable) into the slot, replacing the window there.
fn attach(
    state: &mut State,
    window: Option<Handle>,
    payload: &[u8],
    out: &mut [u8],
) -> Result<usize, u32> {
    let window = window.ok_or(ERR_MALFORMED)?;
    let slot = match (u32_at(payload, 0), payload.len()) {
        (Some(slot), 4) if slot < SLOTS => slot as usize,
        _ => {
            let _ = window.close();
            return Err(ERR_MALFORMED);
        }
    };
    let va = window_address(state, slot as u64);
    let before = core::mem::take(&mut state.attached[slot]);
    if before != 0 {
        // SAFETY: the window this slot mapped before.
        let _ = unsafe { mem_unmap(va, before * 4096) };
    }
    // SAFETY: `va..` is reserved for this slot and only accessed through raw pointers. No more than its room is
    // mapped, however large the client's object is.
    let map = |pages: u64| unsafe { mem_map_object_part(window, va, true, 0, pages as u32) };
    let pages = [LARGE_WINDOW_PAGES, WINDOW_PAGES]
        .into_iter()
        .find(|pages| map(*pages).is_ok());
    let _ = window.close();
    state.attached[slot] = pages.ok_or(ERR_MALFORMED)?;
    let bytes = (state.attached[slot] * 4096) as u32;
    out.get_mut(..4)
        .ok_or(ERR_MALFORMED)?
        .copy_from_slice(&bytes.to_le_bytes());
    Ok(4)
}

/// `PROOF`: the start of the partition server's own window.
fn proof(state: &State, out: &mut [u8]) -> Result<usize, u32> {
    let out = out.get_mut(..PROOF_BYTES).ok_or(ERR_MALFORMED)?;
    if state.attached[SLOT_SCRATCH as usize] == 0 {
        return Err(ERR_BUSY);
    }
    let from = window_address(state, SLOT_SCRATCH.into()) as *const u8;
    // SAFETY: the slot's window is mapped (`attached`) and larger. Its owner can write in it meanwhile, which only spoils
    // its own proof.
    unsafe { core::ptr::copy_nonoverlapping(from, out.as_mut_ptr(), PROOF_BYTES) };
    Ok(PROOF_BYTES)
}

/// `READ` and `WRITE`: `u64 sector`, `u32 count`, `u32 slot`, `u32 window_offset`.
fn transfer(
    disk: &mut impl Disk,
    state: &mut State,
    op: u32,
    payload: &[u8; 20],
    has_key: bool,
    name: &str,
) -> Result<usize, u32> {
    let (Some(sector), Some(count), Some(slot), Some(offset)) = (
        u64_at(payload, 0),
        u32_at(payload, 8),
        u32_at(payload, 12),
        u32_at(payload, 16),
    ) else {
        return Err(ERR_MALFORMED);
    };
    let size = disk.sector_size();
    let pages = match state.attached.get(slot as usize) {
        Some(0) => return Err(ERR_BUSY),
        Some(pages) => *pages,
        None => return Err(ERR_MALFORMED),
    };
    protocol::check(disk.sectors(), size, sector, count, pages * 4096, offset)?;
    if op == WRITE && state.read_only {
        return Err(ERR_READ_ONLY);
    }
    if op == WRITE
        && !state.table_writes
        && !has_key
        && touches_table(size, disk.sectors(), sector, u64::from(count))
    {
        report(format_args!(
            "{name}: WARNING write to sector {sector} ({count} sectors) refused: the \
             partition table areas are written only with their key, or from the install boot\n"
        ));
        return Err(ERR_DENIED);
    }
    if state.failed {
        return Err(ERR_IO);
    }
    let at = window_address(state, u64::from(slot)) + u64::from(offset);
    let count = u64::from(count);
    // SAFETY: `check` keeps the range inside the slot's mapped window.
    let done = unsafe {
        if op == READ {
            disk.read_raw(sector, count, at as *mut u8)
        } else {
            disk.write_raw(sector, count, at as *const u8)
        }
    };
    if op == READ {
        match done {
            Ok(()) => state.unreadable = 0,
            Err(error) if state.unreadable < UNREADABLE_MAX && disk.goes_on() => {
                state.unreadable += 1;
                report(format_args!(
                    "{name}: WARNING {error}: {count} sectors from {sector}\n"
                ));
                return Err(ERR_UNREADABLE);
            }
            Err(_) => {}
        }
    }
    device(disk, state, done, name)
}

/// A device result: the first error stops the device for good.
fn device(
    disk: &impl Disk,
    state: &mut State,
    done: Result<(), &'static str>,
    name: &str,
) -> Result<usize, u32> {
    match done {
        Ok(()) => Ok(0),
        Err(error) => {
            state.failed = true;
            disk.fail();
            report(format_args!(
                "{name}: FAIL {error}; refusing further requests\n"
            ));
            Err(ERR_IO)
        }
    }
}
