// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]

mod ipc;
pub mod startup;
mod sys;
pub mod sysinfo;
pub mod wire;

pub use ipc::{Endpoint, Message, Notification, ReplyToken};
pub use sys::{
    display_info, enter, mem_map, mem_map_object, mem_unmap, thread_create, thread_exit,
    thread_set_base,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    InvalidHandle = 1,
    CapDenied = 2,
    CapRevoked = 3,
    NoMemory = 4,
    InvalidArgument = 5,
    WouldBlock = 6,
    TimedOut = 7,
    PeerDead = 8,
    NotSupported = 9,
    WxViolation = 10,
    Unknown(u32),
}

impl Error {
    pub fn from_status(status: u64, value: u64) -> Result<u64, Self> {
        Err(match status {
            0 => return Ok(value),
            1 => Self::InvalidHandle,
            2 => Self::CapDenied,
            3 => Self::CapRevoked,
            4 => Self::NoMemory,
            5 => Self::InvalidArgument,
            6 => Self::WouldBlock,
            7 => Self::TimedOut,
            8 => Self::PeerDead,
            9 => Self::NotSupported,
            10 => Self::WxViolation,
            _ => Self::Unknown(u32::try_from(status).unwrap_or(u32::MAX)),
        })
    }
}

pub mod rights {
    pub const READ: u32 = 1;
    pub const WRITE: u32 = 2;
    pub const EXECUTE: u32 = 4;
    pub const MAP: u32 = 8;
    pub const GRANT: u32 = 16;
    pub const REVOKE: u32 = 32;
    pub const SEND: u32 = 64;
    pub const RECEIVE: u32 = 128;
}

pub mod flags {
    pub const TRANSFERABLE: u32 = 1;
    pub const ONCE: u32 = 2;
}

/// Number of handle slots in a process capability table (ABI.md).
pub const CAPABILITY_SLOTS: usize = 255;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handle(u32);

impl Handle {
    pub fn from_raw(value: u32) -> Result<Self, Error> {
        if (1..=CAPABILITY_SLOTS as u32).contains(&(value & 0xffff)) {
            Ok(Self(value))
        } else {
            Err(Error::InvalidHandle)
        }
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub fn derive(self, rights: u32, flags: u32) -> Result<OwnedHandle, Error> {
        OwnedHandle::from_result(call(
            10,
            [self.0.into(), rights.into(), flags.into(), 0, 0, 0],
        ))
    }

    pub fn revoke(self) -> Result<u64, Error> {
        call(11, [self.0.into(), 0, 0, 0, 0, 0])
    }

    pub fn close(self) -> Result<(), Error> {
        call(12, [self.0.into(), 0, 0, 0, 0, 0]).map(|_| ())
    }

    pub fn info(self) -> Result<CapabilityInfo, Error> {
        let value = call(13, [self.0.into(), 0, 0, 0, 0, 0])?;
        Ok(CapabilityInfo {
            rights: value as u32,
            flags: (value >> 32) as u8,
            kind: (value >> 40) as u8,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapabilityInfo {
    pub rights: u32,
    pub flags: u8,
    pub kind: u8,
}

/// Closes this handle on drop. A successful IPC move invalidates the old
/// generation, so cleanup of a donated handle cannot close a replacement.
pub struct OwnedHandle(Handle);

impl OwnedHandle {
    pub fn from_result(result: Result<u64, Error>) -> Result<Self, Error> {
        let value = u32::try_from(result?).map_err(|_| Error::InvalidHandle)?;
        Ok(Self(Handle::from_raw(value)?))
    }

    /// Take ownership of a capability received by IPC.
    pub fn from_received(handle: Handle) -> Self {
        Self(handle)
    }

    pub const fn handle(&self) -> Handle {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Deadline {
    Now,
    Never,
    At(u64),
}

impl Deadline {
    fn encode(self) -> Result<u64, Error> {
        match self {
            Self::Now => Ok(0),
            Self::Never => Ok(u64::MAX),
            Self::At(value) if value != 0 && value != u64::MAX => Ok(value),
            Self::At(_) => Err(Error::InvalidArgument),
        }
    }
}

fn call(number: u64, args: [u64; 6]) -> Result<u64, Error> {
    sys::invoke(number, args)
}

pub fn abi_version() -> Result<u64, Error> {
    call(0, [0; 6])
}

pub fn exit(code: u32) -> ! {
    let _ = call(1, [code.into(), 0, 0, 0, 0, 0]);
    loop {
        core::hint::spin_loop();
    }
}

pub fn yield_now() -> Result<(), Error> {
    call(2, [0; 6]).map(|_| ())
}

pub fn debug_write(text: &str) -> Result<u64, Error> {
    call(3, [text.as_ptr() as u64, text.len() as u64, 0, 0, 0, 0])
}

pub fn clock_get() -> Result<u64, Error> {
    call(7, [0; 6])
}

/// Seconds since midnight in the platform RTC (ABI 0.21), with no time-zone conversion.
pub fn wall_clock_get() -> Result<u64, Error> {
    call(34, [0; 6])
}

/// How the kernel's random generator was seeded ([`random_fill`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RandomQuality {
    /// Only CPU timing jitter: fine for salts and identifiers, not for keys.
    JitterOnly,
    /// A hardware seed source (RDSEED/RDRAND) plus jitter.
    Hardware,
}

/// Fill `buf` (1 to 256 bytes) from the kernel's random generator (ABI 0.25).
/// Callers that make key material must refuse [`RandomQuality::JitterOnly`].
pub fn random_fill(buf: &mut [u8]) -> Result<RandomQuality, Error> {
    let quality = call(36, [buf.as_mut_ptr() as u64, buf.len() as u64, 0, 0, 0, 0])?;
    Ok(if quality == 1 {
        RandomQuality::Hardware
    } else {
        RandomQuality::JitterOnly
    })
}

/// What [`power`] asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerAction {
    PowerOff = 1,
    Restart = 2,
}

/// Power off or restart the machine (ABI 0.24). Needs the `power`
/// capability, which the kernel gives only to the desktop compositor. The
/// kernel saves the files and stops the drivers first; this returns at once
/// and the program keeps running until the power goes.
pub fn power(handle: Handle, action: PowerAction) -> Result<(), Error> {
    call(35, [handle.raw().into(), action as u64, 0, 0, 0, 0]).map(|_| ())
}

/// Allocate a shared memory object backed by zeroed pages.
pub fn mem_create(pages: u64) -> Result<OwnedHandle, Error> {
    OwnedHandle::from_result(call(21, [pages, 0, 0, 0, 0, 0]))
}

/// Read an aligned dword from a PCI device assigned by the launcher.
pub fn pci_config_read(device: Handle, offset: u16) -> Result<u32, Error> {
    call(27, [device.raw().into(), offset.into(), 0, 0, 0, 0]).map(|value| value as u32)
}

/// The PCI calls report contention on the kernel's shared PCI access window
/// (another driver being set up at the same time) as `WouldBlock`, with
/// nothing changed. Retry those for up to 2 s, yielding in between.
fn pci_call(number: u64, args: [u64; 6]) -> Result<u64, Error> {
    let mut deadline = None;
    loop {
        match call(number, args) {
            Err(Error::WouldBlock) => {
                let now = clock_get()?;
                if now >= *deadline.get_or_insert(now + 2_000_000_000) {
                    return Err(Error::WouldBlock);
                }
                let _ = yield_now();
            }
            result => return result,
        }
    }
}

/// Map a writable, non-executable PCI BAR slice (ABI 0.14).
///
/// # Safety
/// Reserve the virtual range for MMIO and access it only with device-safe
/// operations. The assignment can revoke the mapping.
pub unsafe fn pci_map_mmio(
    device: Handle,
    bar: u64,
    offset: u64,
    address: u64,
    length: u64,
) -> Result<u64, Error> {
    pci_call(28, [device.raw().into(), bar, offset, address, length, 1])
}

/// Map pinned direct DMA backing and return its device address (ABI 0.16).
///
/// # Safety
/// Reserve the virtual range for DMA. Synchronize device and CPU access and
/// account for revocation. Never create Rust references to device-written data.
pub unsafe fn pci_dma_alloc_map(device: Handle, address: u64, length: u64) -> Result<u64, Error> {
    pci_call(29, [device.raw().into(), address, length, 0, 0, 0])
}

pub fn pci_enable_bus_master(device: Handle) -> Result<(), Error> {
    pci_call(30, [device.raw().into(), 0, 0, 0, 0, 0]).map(|_| ())
}

pub fn pci_irq_bind(device: Handle, notification: Notification, bits: u64) -> Result<(), Error> {
    pci_call(
        31,
        [
            device.raw().into(),
            notification.0.raw().into(),
            bits,
            0,
            0,
            0,
        ],
    )
    .map(|_| ())
}

/// Bind the input stream to a notification bitmask (ABI 0.10).
/// Passing None clears its binding.
pub fn input_bind(handle: Handle, binding: Option<(Notification, u64)>) -> Result<(), Error> {
    let (notify, bits) = binding.map_or((0, 0), |(notify, bits)| (notify.0.raw().into(), bits));
    call(25, [handle.raw().into(), notify, bits, 0, 0, 0]).map(|_| ())
}

/// Add whole keys to the keyboard input (`key-source` capability, ABI 0.19):
/// bits 0-6 set-1 code, bit 7 released, bit 8 the `0xE0` prefix. All or none;
/// `WouldBlock` when the kernel queue lacks room.
pub fn input_push(handle: Handle, keys: &[u16]) -> Result<(), Error> {
    if keys.is_empty() || keys.len() > 32 {
        return Err(Error::InvalidArgument);
    }
    let mut bytes = [0u8; 64];
    for (pair, key) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(keys) {
        *pair = key.to_le_bytes();
    }
    call(
        32,
        [
            handle.raw().into(),
            bytes.as_ptr() as u64,
            keys.len() as u64,
            0,
            0,
            0,
        ],
    )
    .map(|_| ())
}

/// Pointer motion (x right, y down), wheel (positive up) and button changes
/// (`changed` bits 0-2 left, right, middle; `down` their new state) for the
/// screen owner (`input-source` capability, ABI 0.20).
pub fn pointer_push(
    handle: Handle,
    dx: i32,
    dy: i32,
    wheel: i32,
    changed: u8,
    down: u8,
) -> Result<(), Error> {
    let buttons = u64::from(changed & 7) | (u64::from(down & changed & 7) << 8);
    call(
        33,
        [
            handle.raw().into(),
            dx as i64 as u64,
            dy as i64 as u64,
            wheel as i64 as u64,
            buttons,
            0,
        ],
    )
    .map(|_| ())
}

/// Read fixed-size input records into a batch without blocking.
pub fn input_read(handle: Handle, events: &mut [[u8; 16]; 32]) -> Result<usize, Error> {
    let count = call(
        24,
        [
            handle.raw().into(),
            events.as_mut_ptr() as u64,
            events.len() as u64,
            0,
            0,
            0,
        ],
    )?;
    if count > events.len() as u64 {
        return Err(Error::InvalidArgument);
    }
    Ok(count as usize)
}

/// Keys from [`console_read`] (ABI 0.27): a character is its Unicode scalar
/// value; editing keys are these codes, all above U+10FFFF.
pub mod keys {
    pub const BASE: u32 = 0x11_0000;
    pub const ENTER: u32 = BASE + 1;
    pub const BACKSPACE: u32 = BASE + 2;
    pub const TAB: u32 = BASE + 3;
    pub const CTRL_C: u32 = BASE + 4;
    pub const CTRL_L: u32 = BASE + 5;
    pub const UP: u32 = BASE + 6;
    pub const DOWN: u32 = BASE + 7;
    pub const LEFT: u32 = BASE + 8;
    pub const RIGHT: u32 = BASE + 9;
}

/// Take up to 32 console keys without blocking (`console` capability with
/// `READ`, ABI 0.27). Returns how many were written to `keys`.
pub fn console_read(handle: Handle, keys: &mut [u32; 32]) -> Result<usize, Error> {
    let mut bytes = [0u8; 128];
    let n = call(
        39,
        [
            handle.raw().into(),
            bytes.as_mut_ptr() as u64,
            keys.len() as u64,
            0,
            0,
            0,
        ],
    )?;
    let n = usize::try_from(n)
        .ok()
        .filter(|&n| n <= keys.len())
        .ok_or(Error::InvalidArgument)?;
    for (key, b) in keys.iter_mut().zip(bytes.as_chunks::<4>().0).take(n) {
        *key = u32::from_le_bytes(*b);
    }
    Ok(n)
}

/// Raise `bits` in a notification when console keys arrive; `None` removes
/// the binding (ABI 0.27).
pub fn console_bind(handle: Handle, binding: Option<(Notification, u64)>) -> Result<(), Error> {
    let (notify, bits) = binding.map_or((0, 0), |(notify, bits)| (notify.0.raw().into(), bits));
    call(40, [handle.raw().into(), notify, bits, 0, 0, 0]).map(|_| ())
}

/// Write UTF-8 text (at most 4096 bytes) on the console (`console`
/// capability with `WRITE`, ABI 0.27). SGR colour codes and `ESC [ 2 J`
/// are honoured; other escapes and control characters are dropped.
pub fn console_write(handle: Handle, text: &str) -> Result<(), Error> {
    call(
        41,
        [
            handle.raw().into(),
            text.as_ptr() as u64,
            text.len() as u64,
            0,
            0,
            0,
        ],
    )
    .map(|_| ())
}

/// Read system information of `kind` (`sysinfo::kind`) into `buf`
/// (`system-info` capability with `READ`, ABI 0.28). `arg` is a pid for
/// `CAPS` (0 = every process) and 0 otherwise. The kernel writes the whole
/// records that fit; the value is the size the full answer needs, so an
/// answer larger than `buf` is cut (`Ok(n)` with `n > buf.len()`). Read it
/// with `sysinfo::Records`.
pub fn sys_info(handle: Handle, kind: u64, buf: &mut [u8], arg: u64) -> Result<usize, Error> {
    let n = call(
        42,
        [
            handle.raw().into(),
            kind,
            buf.as_mut_ptr() as u64,
            buf.len() as u64,
            arg,
            0,
        ],
    )?;
    usize::try_from(n).map_err(|_| Error::InvalidArgument)
}

/// One capability passed to a spawned child (ADR-0030): its name in the
/// child's startup block, the caller's handle, and the subset of rights and
/// flags the child's copy gets.
pub struct SpawnGrant<'a> {
    pub name: &'a str,
    pub handle: Handle,
    pub rights: u32,
    pub flags: u32,
}

/// Spawn flag: end the child when the last capability to its process handle
/// closes.
pub const KILL_ON_CLOSE: u32 = 1;

/// Start a native program from an ELF image in a memory object (`spawner`
/// capability with `SEND`, ABI 0.26). Returns the child's `process`
/// capability. At most 16 grants; names are at most 24 bytes.
pub fn process_spawn(
    spawner: Handle,
    image: Handle,
    image_len: u64,
    flags: u32,
    grants: &[SpawnGrant<'_>],
    args: &str,
) -> Result<OwnedHandle, Error> {
    if grants.len() > 16 {
        return Err(Error::InvalidArgument);
    }
    let mut table = [[0u8; 40]; 16];
    for (entry, g) in table.iter_mut().zip(grants) {
        let name = g.name.as_bytes();
        if name.is_empty() || name.len() > 24 {
            return Err(Error::InvalidArgument);
        }
        entry[..name.len()].copy_from_slice(name);
        entry[24..28].copy_from_slice(&g.handle.raw().to_le_bytes());
        entry[28..32].copy_from_slice(&g.rights.to_le_bytes());
        entry[32..36].copy_from_slice(&g.flags.to_le_bytes());
    }
    let mut request = [0u8; 48];
    request[0..4].copy_from_slice(&image.raw().to_le_bytes());
    request[4..8].copy_from_slice(&flags.to_le_bytes());
    request[8..16].copy_from_slice(&image_len.to_le_bytes());
    request[20..24].copy_from_slice(&(grants.len() as u32).to_le_bytes());
    request[24..32].copy_from_slice(&(table.as_ptr() as u64).to_le_bytes());
    request[32..40].copy_from_slice(&(args.as_ptr() as u64).to_le_bytes());
    request[40..48].copy_from_slice(&(args.len() as u64).to_le_bytes());
    OwnedHandle::from_result(call(
        37,
        [
            spawner.raw().into(),
            request.as_ptr() as u64,
            request.len() as u64,
            0,
            0,
            0,
        ],
    ))
}

/// How a spawned child ended ([`process_status`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitStatus {
    Exited(u32),
    Faulted(u8),
    BadReturnAddress,
    Killed,
    Unknown(u64),
}

/// The child's status: `None` while it runs (ABI 0.26, `process_ctl` 1).
pub fn process_status(process: Handle) -> Result<Option<ExitStatus>, Error> {
    let v = call(38, [process.raw().into(), 1, 0, 0, 0, 0])?;
    Ok(match v >> 32 {
        0 if v == 0 => None,
        1 => Some(ExitStatus::Exited(v as u32)),
        2 => Some(ExitStatus::Faulted(v as u8)),
        3 => Some(ExitStatus::BadReturnAddress),
        4 => Some(ExitStatus::Killed),
        _ => Some(ExitStatus::Unknown(v)),
    })
}

/// End the child (`process_ctl` 2, needs `WRITE`).
pub fn process_kill(process: Handle) -> Result<(), Error> {
    call(38, [process.raw().into(), 2, 0, 0, 0, 0]).map(|_| ())
}

/// Raise `bits` in a notification once the child has fully ended
/// (`process_ctl` 3); `None` removes the binding.
pub fn process_bind(process: Handle, binding: Option<(Notification, u64)>) -> Result<(), Error> {
    let (notify, bits) = binding.map_or((0, 0), |(notify, bits)| (notify.0.raw().into(), bits));
    call(38, [process.raw().into(), 3, notify, bits, 0, 0]).map(|_| ())
}
