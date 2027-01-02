// SPDX-License-Identifier: MIT OR Apache-2.0
#![no_std]

pub mod dma;
pub mod hwlog;
mod ipc;
#[cfg(all(any(toren, target_os = "none", test), target_arch = "x86_64"))]
mod mem;
pub mod startup;
mod sys;
pub mod sysinfo;
pub mod vm;
pub mod wire;

use core::sync::atomic::AtomicU32;
pub use ipc::{Endpoint, MAX_CAPS, Message, Notification, ReplyToken};
#[cfg(any(target_os = "none", toren))]
pub use sys::relocate;
pub use sys::{
    Access, INTERRUPTED, MAP_FOR_APPS, PANIC_EXIT_CODE, PANIC_TEXT_MAX, WINDOW_SPAN, display_info,
    end_with_fault, enter, give_up_syscalls, mem_make_code, mem_map, mem_map_filled, mem_map_lent,
    mem_map_object, mem_map_object_part, mem_map_to_lend, mem_map_to_lend_until_told, mem_protect,
    mem_read_only, mem_unmap, panic_exit, panic_text, syscall_redirect, thread_create, thread_exit,
    thread_interrupt, thread_set_base, thread_upcall, window,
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

/// The most capabilities that an ordinary program can have (ABI.md).
pub const CAPABILITY_SLOTS: usize = 4095;
/// The same for a system service, which is all that a handle can name.
pub const CAPABILITY_SLOTS_TRUSTED: usize = 0xffff;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handle(u32);

impl Handle {
    pub fn from_raw(value: u32) -> Result<Self, Error> {
        // Every number but 0 can be one: how many there are is the kernel's to say.
        if value & 0xffff != 0 {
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
    end([code.into(), 0, 0, 0, 0, 0])
}

/// End with [`PANIC_EXIT_CODE`] and tell the kernel's logs where in the source it was (ABI 0.54).
/// The panic's message is never passed on: it can quote the user's data (ADR-0046).
pub(crate) fn panicked(path: &str, line: u32) -> ! {
    end([
        PANIC_EXIT_CODE.into(),
        path.as_ptr() as u64,
        path.len() as u64,
        line.into(),
        0,
        0,
    ])
}

fn end(args: [u64; 6]) -> ! {
    let _ = call(1, args);
    loop {
        core::hint::spin_loop();
    }
}

pub fn yield_now() -> Result<(), Error> {
    call(2, [0; 6]).map(|_| ())
}

/// The most `debug_write` (syscall 3) takes in one call (docs/ABI.md).
pub const DEBUG_WRITE_MAX: usize = 4096;

/// Write `text` to the console (or the terminal window, or the parent that
/// captures it). The kernel refuses a single call over [`DEBUG_WRITE_MAX`]
/// bytes whole, so longer text goes in pieces cut at character boundaries
/// (DOS-221). Returns the bytes written; on an error, the pieces before it
/// were written.
pub fn debug_write(text: &str) -> Result<u64, Error> {
    let mut rest = text;
    let mut written = 0;
    while !rest.is_empty() {
        let mut cut = rest.len().min(DEBUG_WRITE_MAX);
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let (piece, tail) = rest.split_at(cut);
        written += call(3, [piece.as_ptr() as u64, piece.len() as u64, 0, 0, 0, 0])?;
        rest = tail;
    }
    Ok(written)
}

/// What `make` gives. If the kernel has no memory for it just then, it is tried again for up to 10 seconds: programs can use more memory than the
/// computer has, and then free memory can be short for a moment. For programs that others, or the disk, depend on. `make` changes nothing
/// when it fails that way.
pub fn when_there_is_memory<T>(mut make: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    const AT_MOST_NS: u64 = 10_000_000_000;
    let mut until = None;
    loop {
        let made = make();
        if !matches!(made, Err(Error::NoMemory)) {
            return made;
        }
        let now = clock_get()?;
        if now >= *until.get_or_insert(now.saturating_add(AT_MOST_NS)) {
            return made;
        }
        yield_now()?;
    }
}

/// Monotonic time in nanoseconds since boot (syscall 7): it never goes
/// back within a boot, and `Deadline::At` takes the same clock. It has no
/// failure today; treat an error as "no clock" (for example fall back to
/// `Deadline::Now`) rather than panicking. Toolkit apps do not call it:
/// their timers come from `toren_gui::app::App::timers`.
pub fn clock_get() -> Result<u64, Error> {
    call(7, [0; 6])
}

/// Seconds since midnight in the platform RTC (ABI 0.21), with no time-zone conversion.
pub fn wall_clock_get() -> Result<u64, Error> {
    call(34, [0; 6])
}

/// The processor's counter: its value when [`clock_get`] was 0, and how much it counts in a second (ABI 0.70). With them
/// a program can compute `clock_get` from the counter (`rdtsc` on x86-64) without a system call. They never change while the
/// system runs. `NotSupported` where that would not give the same time.
pub fn processor_counter() -> Result<[u64; 2], Error> {
    let rate = call(34, [2, 0, 0, 0, 0, 0])?;
    Ok([call(34, [3, 0, 0, 0, 0, 0])?, rate])
}

/// Nanoseconds since 1970-01-01 00:00 UTC (ABI 0.37, DOS-214): `wall_clock_get` kind 1. The
/// kernel reads the RTC once and counts on from it with the monotonic clock. The RTC is taken
/// as UTC. `WouldBlock` while no valid RTC reading exists yet; `NotSupported` without an RTC.
/// For file times; deadlines and intervals use [`clock_get`].
pub fn unix_time_ns() -> Result<u64, Error> {
    call(34, [1, 0, 0, 0, 0, 0])
}

/// Sets the wall clock (ABI 0.63): at the monotonic time `at` ([`clock_get`]) it was `unix_ns`.
/// `clock` is the capability of that name, which only the network service has. `InvalidArgument`
/// for a time before this version of Toren or after 2099, or an `at` that has not been yet.
pub fn wall_clock_set(clock: Handle, unix_ns: u64, at: u64) -> Result<(), Error> {
    call(58, [clock.0.into(), unix_ns, at, 0, 0, 0]).map(|_| ())
}

/// The choices of [`protection_set`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// One thread of each core works.
    OneThread,
    /// Two programs never share a core.
    ProgramsApart,
    /// Programs that have locked themselves in, and virtual machines, share a core with nothing.
    Guard,
    /// Anything may share a core.
    Shared,
    /// The barrier between programs (IBPB).
    Barrier(bool),
    /// The kernel against Spectre v2, where the processor needs it at each entry: from all programs, only from Linux and
    /// Windows programs and virtual machines, or from none.
    KernelFromAll,
    KernelFromGuarded,
    KernelOpen,
    /// Only network cards that are fully shielded are used (`true`), or all. The network may restart for it, which is not waited for.
    ShieldedCards(bool),
}

/// Changes what programs are protected from, now (ABI `protection-set`, ADR-0075). When it returns, that holds on every core.
/// `protection` is the capability of that name, which only the settings service has. `NotSupported` if the processor does not have
/// it or does not say which threads share a core. `sys_info` shows what holds.
pub fn protection_set(protection: Handle, choice: Protection) -> Result<(), Error> {
    let (which, value) = match choice {
        Protection::OneThread => (1, 1),
        Protection::ProgramsApart => (1, 2),
        Protection::Guard => (1, 3),
        Protection::Shared => (1, 4),
        Protection::Barrier(on) => (2, if on { 1 } else { 2 }),
        Protection::ShieldedCards(only) => (3, if only { 1 } else { 2 }),
        Protection::KernelFromAll => (4, 1),
        Protection::KernelFromGuarded => (4, 2),
        Protection::KernelOpen => (4, 3),
    };
    call(65, [protection.0.into(), which, value, 0, 0, 0]).map(|_| ())
}

/// What [`swap`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swap {
    /// There is a disk with room for so many pages.
    Attach(u64),
    /// What was written last is on the disk. Wait for the next pages to write, which are at this address then.
    Write(u64),
    /// The page that was to be read last is at this address. Wait for the next one.
    Read(u64),
    /// The disk does not work.
    Failed,
}

/// Keeps memory that programs do not use on a disk (ABI `swap`, ADR-0039). `swap` is the capability of that name, which only
/// `swap-service` has. The answer is the first page on the disk and how many. `PeerDead`: it is over, because the disk has failed.
pub fn swap(swap: Handle, what: Swap) -> Result<(u64, u64), Error> {
    let (operation, value) = match what {
        Swap::Attach(pages) => (1, pages),
        Swap::Write(address) => (2, address),
        Swap::Read(address) => (3, address),
        Swap::Failed => (4, 0),
    };
    let work = call(66, [swap.0.into(), operation, value, 0, 0, 0])?;
    Ok((work & 0xffff_ffff, work >> 32))
}

/// What the kernel says about a driver package.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageState {
    /// No device here needs it.
    NotNeeded,
    CanStart,
    Starts,
    Runs,
    /// Its guest has ended too often. Only the user starts it again.
    Failed,
}

/// What the system lists about the driver package `index` is written to `text`, and how long that is (ABI `driver-packages`).
/// `packages` is the capability `driver-packages`. `None`: there is no such package, but there can be a later one.
/// `InvalidArgument`: `text` is too short.
pub fn driver_package(
    packages: Handle,
    index: u64,
    text: &mut [u8],
) -> Result<Option<(PackageState, usize)>, Error> {
    let to = [text.as_mut_ptr() as u64, text.len() as u64];
    let answer = match sys::invoke_explained(67, [packages.0.into(), 1, index, to[0], to[1], 0]) {
        Ok(answer) => answer,
        Err((Error::InvalidArgument, 0)) => return Ok(None),
        Err((error, _)) => return Err(error),
    };
    let state = match answer & 0xffff_ffff {
        1 => PackageState::NotNeeded,
        2 => PackageState::CanStart,
        3 => PackageState::Starts,
        4 => PackageState::Runs,
        5 => PackageState::Failed,
        _ => return Err(Error::NotSupported),
    };
    Ok(Some((state, (answer >> 32) as usize)))
}

/// Starts the driver package `index` from `files`, which the kernel copies and checks. `InvalidArgument`: they are not what the
/// system lists. `NotSupported`: the device cannot be lent now. `WouldBlock`: another one starts, or runs for the same kind of device.
pub fn driver_package_start(packages: Handle, index: u64, files: [Handle; 2]) -> Result<(), Error> {
    let raw = files.map(Handle::raw);
    let from = [raw.as_ptr() as u64, raw.len() as u64];
    call(67, [packages.0.into(), 2, index, from[0], from[1], 0]).map(|_| ())
}

/// The time to stamp on files: [`unix_time_ns`], tried a few times while the RTC is busy, or 0
/// (1970-01-01, "unknown") without one. Never the time since boot (DOS-214).
pub fn file_time_ns() -> u64 {
    for _ in 0..4 {
        match unix_time_ns() {
            Ok(ns) => return ns,
            Err(Error::WouldBlock) => {}
            Err(_) => break,
        }
    }
    0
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
/// capability, which the kernel gives only to the desktop compositor, the shell and the installer behind its window. The
/// kernel saves the files and stops the drivers first; this returns at once
/// and the program keeps running until the power goes.
pub fn power(handle: Handle, action: PowerAction) -> Result<(), Error> {
    call(35, [handle.raw().into(), action as u64, 0, 0, 0, 0]).map(|_| ())
}

/// Allocate a shared memory object backed by zeroed pages.
pub fn mem_create(pages: u64) -> Result<OwnedHandle, Error> {
    OwnedHandle::from_result(call(21, [pages, 0, 0, 0, 0, 0]))
}

/// Like [`mem_create`], in memory for ordinary programs and beside this program's budget, for what it keeps for them. Only for a
/// program that Toren itself needs. `NoMemory` when little is left for ordinary programs (ABI `objects-for-programs`).
pub fn mem_create_for_apps(pages: u64) -> Result<OwnedHandle, Error> {
    OwnedHandle::from_result(call(21, [pages, 1, 0, 0, 0, 0]))
}

/// A memory object with `pages` pages of this program's own from `address`, for others to map with [`mem_map_lent`] (ABI 0.83).
/// They are pages from [`mem_map_to_lend`], or in an ordinary program any that it can read, and neither write nor run.
/// Whoever writes to such a page later, this program too, gets one of its own.
pub fn mem_lend(address: u64, pages: u64) -> Result<OwnedHandle, Error> {
    OwnedHandle::from_result(call(21, [pages, address, 0, 0, 0, 0]))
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

/// Write to the real configuration of a card that is lent to a guest (ABI `pci-config-write`). The kernel allows two registers of
/// Broadcom's Wi-Fi cards and nothing else.
pub fn pci_config_write(device: Handle, offset: u16, value: u32) -> Result<(), Error> {
    pci_call(
        62,
        [device.raw().into(), offset.into(), value.into(), 0, 0, 0],
    )
    .map(|_| ())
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

/// `irq_line` (ABI 0.36, syscall 45) op 1: raise `bits` in `notification` when interrupt
/// line `gsi` fires, for a device behind the controller `device` (Intel LPSS I2C). `mode`:
/// [`IRQ_LINE_LEVEL`], [`IRQ_LINE_ACTIVE_LOW`], as firmware (`_CRS`) describes the line.
pub fn irq_line_bind(
    device: Handle,
    notification: Notification,
    bits: u64,
    gsi: u32,
    mode: u64,
) -> Result<(), Error> {
    call(
        45,
        [
            device.raw().into(),
            1,
            notification.0.raw().into(),
            bits,
            gsi.into(),
            mode,
        ],
    )
    .map(|_| ())
}

/// `irq_line` op 2: the device was serviced; a level line that fired is unmasked.
/// `CapDenied` once the kernel shut the line off (an interrupt storm): poll instead.
pub fn irq_line_ack(device: Handle) -> Result<(), Error> {
    call(45, [device.raw().into(), 2, 0, 0, 0, 0]).map(|_| ())
}

/// `irq_line` op 3: mask the line and end the binding.
pub fn irq_line_unbind(device: Handle) -> Result<(), Error> {
    call(45, [device.raw().into(), 3, 0, 0, 0, 0]).map(|_| ())
}

/// `irq_line_bind` mode bits.
pub const IRQ_LINE_LEVEL: u64 = 1 << 0;
pub const IRQ_LINE_ACTIVE_LOW: u64 = 1 << 1;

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
    /// The end of the input (ABI 0.49).
    pub const CTRL_D: u32 = BASE + 10;
    // The rest since ABI 0.52.
    pub const ESCAPE: u32 = BASE + 11;
    pub const HOME: u32 = BASE + 12;
    pub const END: u32 = BASE + 13;
    pub const INSERT: u32 = BASE + 14;
    pub const DELETE: u32 = BASE + 15;
    /// Ctrl with another letter: this plus 1 for A to 26 for Z.
    pub const CTRL: u32 = BASE + 0x100;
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

/// A terminal window's side of a pseudo-console (`console-host`
/// capability, ABI 0.33): type up to 32 key records for the shell, in the
/// format of [`console_read`]. Returns how many were taken; the rest did
/// not fit (`WouldBlock` if none did). `PeerDead` once the shell has ended.
pub fn console_host_input(handle: Handle, keys: &[u32]) -> Result<usize, Error> {
    let mut bytes = [0u8; 128];
    let n = keys.len().min(32);
    for (b, k) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&keys[..n]) {
        *b = k.to_le_bytes();
    }
    let taken = call(
        44,
        [
            handle.raw().into(),
            1,
            bytes.as_ptr() as u64,
            n as u64,
            0,
            0,
        ],
    )?;
    usize::try_from(taken)
        .ok()
        .filter(|&t| t <= n)
        .ok_or(Error::InvalidArgument)
}

/// Move the shell's output (whole UTF-8 characters) into `buf`, at most
/// 4096 bytes; 0 if none waits. `PeerDead` once the shell has ended and
/// its output is drained (ABI 0.33).
pub fn console_host_output(handle: Handle, buf: &mut [u8]) -> Result<usize, Error> {
    let len = buf.len().min(4096);
    let n = call(
        44,
        [
            handle.raw().into(),
            2,
            buf.as_mut_ptr() as u64,
            len as u64,
            0,
            0,
        ],
    )?;
    usize::try_from(n)
        .ok()
        .filter(|&n| n <= len)
        .ok_or(Error::InvalidArgument)
}

/// Tell how many characters fit in the window, at least 1 each way (ABI 0.52).
pub fn console_host_size(handle: Handle, columns: u16, rows: u16) -> Result<(), Error> {
    let args = [handle.raw().into(), 4, columns.into(), rows.into(), 0, 0];
    call(44, args).map(|_| ())
}

/// Columns and rows of the console (`console` capability with `WRITE`, ABI 0.52). `None` if its
/// window has not told yet.
pub fn console_size(handle: Handle) -> Result<Option<(u16, u16)>, Error> {
    let size = call(54, [handle.raw().into(), 0, 0, 0, 0, 0])?;
    let part = |n: u64| u16::try_from(n).ok().filter(|n| *n != 0);
    Ok(part(size >> 32).zip(part(size & 0xFFFF_FFFF)))
}

/// Raise `bits` when the shell writes or has ended; `None` removes the
/// binding (ABI 0.33).
pub fn console_host_bind(
    handle: Handle,
    binding: Option<(Notification, u64)>,
) -> Result<(), Error> {
    let (notify, bits) = binding.map_or((0, 0), |(notify, bits)| (notify.0.raw().into(), bits));
    call(44, [handle.raw().into(), 3, notify, bits, 0, 0]).map(|_| ())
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
#[derive(Clone, Copy)]
pub struct SpawnGrant<'a> {
    pub name: &'a str,
    pub handle: Handle,
    pub rights: u32,
    pub flags: u32,
}

/// Spawn flag: end the child when the last capability to its process handle
/// closes.
pub const KILL_ON_CLOSE: u32 = 1;
/// Spawn flag (ABI 0.30): keep the child's `debug_write` text for
/// [`process_output`] instead of printing it on the console (at most 4096
/// unread bytes; more is dropped and reported).
pub const CAPTURE_OUTPUT: u32 = 1 << 1;

/// Start a native program from an ELF image in a memory object (`spawner`
/// capability with `SEND`, ABI 0.26). Returns the child's `process`
/// capability. At most 24 grants; names are at most 24 bytes.
pub fn process_spawn(
    spawner: Handle,
    image: Handle,
    image_len: u64,
    flags: u32,
    grants: &[SpawnGrant<'_>],
    args: &str,
) -> Result<OwnedHandle, Error> {
    process_spawn_as(NATIVE, spawner, image, image_len, flags, grants, args)
}

/// Personality of a process: only Toren's own system calls.
pub const NATIVE: u32 = 0;
/// Personality of a process: it may use [`syscall_redirect`] (ABI 0.46).
pub const LINUX: u32 = 1;

/// [`process_spawn`] with a personality ([`NATIVE`] or [`LINUX`]).
pub fn process_spawn_as(
    personality: u32,
    spawner: Handle,
    image: Handle,
    image_len: u64,
    flags: u32,
    grants: &[SpawnGrant<'_>],
    args: &str,
) -> Result<OwnedHandle, Error> {
    let table = grant_table(grants)?;
    let mut request = [0u8; 48];
    request[0..4].copy_from_slice(&image.raw().to_le_bytes());
    request[4..8].copy_from_slice(&flags.to_le_bytes());
    request[8..16].copy_from_slice(&image_len.to_le_bytes());
    request[16..20].copy_from_slice(&personality.to_le_bytes());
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

/// The most capabilities that a process can be started with (docs/ABI.md).
pub const MAX_GRANTS: usize = 24;

/// The grants as the kernel reads them. Only as many entries as there are grants mean anything.
fn grant_table(grants: &[SpawnGrant<'_>]) -> Result<[[u8; 40]; MAX_GRANTS], Error> {
    if grants.len() > MAX_GRANTS {
        return Err(Error::InvalidArgument);
    }
    let mut table = [[0u8; 40]; MAX_GRANTS];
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
    Ok(table)
}

/// Where a copy of this process starts ([`process_clone`]).
#[derive(Clone, Copy, Debug)]
pub struct CopyStart {
    pub entry: u64,
    /// The end of its stack, aligned to 16 bytes.
    pub stack: u64,
    /// Its `rdi`.
    pub arg: u64,
}

/// Start a copy of this process, which has the personality [`LINUX`] (ABI 0.58, ADR-0050; `spawner`
/// with `EXECUTE`). Its memory is as this one's at that moment, but for mappings of memory objects, which it
/// does not have. It gets no capabilities but `grants`, whose handles are in *its* copy of `handles`, in
/// the same order. Returns its `process` capability.
///
/// # Safety
/// The code at `entry` must cope with memory that other threads were working on, and with handles that
/// mean nothing any more. Nothing else uses the stack in the copy.
pub unsafe fn process_clone(
    spawner: Handle,
    start: CopyStart,
    flags: u32,
    grants: &[SpawnGrant<'_>],
    handles: &[AtomicU32; MAX_GRANTS],
) -> Result<OwnedHandle, Error> {
    let table = grant_table(grants)?;
    let request = [
        start.entry,
        start.stack,
        start.arg,
        u64::from(flags) | (grants.len() as u64) << 32,
        table.as_ptr() as u64,
        handles.as_ptr() as u64,
    ];
    let length = size_of_val(&request) as u64;
    OwnedHandle::from_result(call(
        57,
        [
            spawner.raw().into(),
            request.as_ptr() as u64,
            length,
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
    Ok((v != 0).then(|| ExitStatus::decode(v)))
}

impl ExitStatus {
    /// A nonzero status as `process_ctl` 1 (and `launch` op 8) encode it.
    fn decode(v: u64) -> ExitStatus {
        match v >> 32 {
            1 => ExitStatus::Exited(v as u32),
            2 => ExitStatus::Faulted(v as u8),
            3 => ExitStatus::BadReturnAddress,
            4 => ExitStatus::Killed,
            _ => ExitStatus::Unknown(v),
        }
    }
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

/// The child's process id, as `ps` and `cap list` show it (`process_ctl` 4,
/// ABI 0.29).
pub fn process_id(process: Handle) -> Result<u64, Error> {
    call(38, [process.raw().into(), 4, 0, 0, 0, 0])
}

/// The longest label of a process ([`process_label`]).
pub const LABEL_MAX: usize = 32;

/// What `ps` and the Performance app call the child (`process_ctl` 6, needs `WRITE`, ABI 0.74): at most
/// [`LABEL_MAX`] printable ASCII characters, without a space first or last. Nothing else uses it. An
/// empty one removes it.
pub fn process_label(process: Handle, label: &str) -> Result<(), Error> {
    label_of(process.raw().into(), label)
}

/// [`process_label`] for this process, which has the personality [`LINUX`].
pub fn own_label(label: &str) -> Result<(), Error> {
    label_of(0, label)
}

fn label_of(process: u64, label: &str) -> Result<(), Error> {
    let (text, len) = (label.as_ptr() as u64, label.len() as u64);
    call(38, [process, 6, text, len, 0, 0]).map(|_| ())
}

/// Take the captured output of a child spawned with [`CAPTURE_OUTPUT`]
/// (`process_ctl` 5, ABI 0.30): at most `buf.len()` bytes, removed from the
/// kernel's copy. Returns the bytes written and whether any output was ever
/// dropped. The text may end inside a UTF-8 character if `buf` was full.
pub fn process_output(process: Handle, buf: &mut [u8]) -> Result<(usize, bool), Error> {
    let v = call(
        38,
        [
            process.raw().into(),
            5,
            buf.as_mut_ptr() as u64,
            buf.len() as u64,
            0,
            0,
        ],
    )?;
    let n = usize::try_from(v & !(1 << 63)).map_err(|_| Error::InvalidArgument)?;
    Ok((n.min(buf.len()), v >> 63 != 0))
}

/// The starts that stay in the kernel (`launcher` capability with `SEND`,
/// syscall 43, ABI 0.29; docs/ABI.md "Launcher").
pub mod launch {
    use super::{Error, Handle, OwnedHandle, call};

    pub const PROGRAMS: u64 = 1;
    pub const IMAGE: u64 = 2;
    pub const DRIVER: u64 = 3;
    pub const REVOKE: u64 = 4;
    pub const DISPLAY: u64 = 5;
    pub const SESSION: u64 = 6;
    pub const KEYMAP: u64 = 7;
    /// ABI 0.30.
    pub const INSTALL: u64 = 8;
    /// ABI 0.35.
    pub const KEYTEST: u64 = 9;
    /// ABI 0.59.
    pub const SAVE_LOG: u64 = 10;
    pub const UPDATE: u64 = 11;
    /// `SESSION` argument bit: a managed desktop session.
    pub const SESSION_MANAGED: u64 = 1;
    /// The largest request this wrapper builds (the kernel takes 4096).
    pub const REQUEST_MAX: usize = 1024;

    /// Operation `op` with `arg` and `strings` (no zero bytes in them);
    /// the kernel writes at most `out.len()` bytes of answer. Returns the
    /// operation's value.
    pub fn raw(
        launcher: Handle,
        op: u64,
        arg: u64,
        strings: &[&str],
        out: &mut [u8],
    ) -> Result<u64, Error> {
        let mut req = [0u8; REQUEST_MAX];
        req[..8].copy_from_slice(&arg.to_le_bytes());
        let mut n: usize = 8;
        for (i, s) in strings.iter().enumerate() {
            if s.as_bytes().contains(&0) {
                return Err(Error::InvalidArgument);
            }
            let sep = usize::from(i > 0);
            let end = n
                .checked_add(sep + s.len())
                .filter(|&e| e <= REQUEST_MAX)
                .ok_or(Error::InvalidArgument)?;
            req[n + sep..end].copy_from_slice(s.as_bytes());
            n = end;
        }
        call(
            43,
            [
                launcher.raw().into(),
                op,
                req.as_ptr() as u64,
                n as u64,
                out.as_mut_ptr() as u64,
                out.len() as u64,
            ],
        )
    }

    /// The names of the boot programs, separated by zero bytes, into
    /// `out`; the value is the size the whole list needs (a longer list is
    /// cut after the last whole name).
    pub fn programs(launcher: Handle, out: &mut [u8]) -> Result<usize, Error> {
        let n = raw(launcher, PROGRAMS, 0, &[], out)?;
        usize::try_from(n).map_err(|_| Error::InvalidArgument)
    }

    /// A private copy of boot program `name` (a memory object) and its
    /// exact length, for `process_spawn`.
    pub fn image(launcher: Handle, name: &str) -> Result<(OwnedHandle, u64), Error> {
        let mut len = [0u8; 8];
        let h = OwnedHandle::from_result(raw(launcher, IMAGE, 0, &[name], &mut len))?;
        Ok((h, u64::from_le_bytes(len)))
    }

    /// Give PCI function `segment:bus:device.function` to driver `module`;
    /// the driver's process id.
    pub fn driver(
        launcher: Handle,
        address: (u16, u8, u8, u8),
        module: &str,
    ) -> Result<u64, Error> {
        let mut pid = [0u8; 8];
        raw(launcher, DRIVER, pci_arg(address), &[module], &mut pid)?;
        Ok(u64::from_le_bytes(pid))
    }

    /// Take a PCI function back from its driver: `false` if none had it.
    pub fn revoke(launcher: Handle, address: (u16, u8, u8, u8)) -> Result<bool, Error> {
        Ok(raw(launcher, REVOKE, pci_arg(address), &[], &mut [])? != 0)
    }

    /// Start `program` with `args` and the screen; its process id.
    pub fn display(launcher: Handle, program: &str, args: &str) -> Result<u64, Error> {
        let mut pid = [0u8; 8];
        let strings: &[&str] = if args.is_empty() {
            &[program]
        } else {
            &[program, args]
        };
        raw(launcher, DISPLAY, 0, strings, &mut pid)?;
        Ok(u64::from_le_bytes(pid))
    }

    /// Start a session (`names[0]` the compositor, then at most 8 clients);
    /// `pids` gets the compositor's id, then each client's. Returns how
    /// many processes started.
    pub fn session(
        launcher: Handle,
        managed: bool,
        names: &[&str],
        pids: &mut [u64; 9],
    ) -> Result<usize, Error> {
        let mut out = [0u8; 72];
        let arg = if managed { SESSION_MANAGED } else { 0 };
        let n = raw(launcher, SESSION, arg, names, &mut out)? as usize;
        for (pid, b) in pids.iter_mut().zip(out.as_chunks::<8>().0).take(n) {
            *pid = u64::from_le_bytes(*b);
        }
        Ok(n.min(pids.len()))
    }

    /// Set the console keyboard layout (`Some(code)`) or only read it;
    /// the current code goes into `out`, its length is returned.
    pub fn keymap(launcher: Handle, set: Option<&str>, out: &mut [u8; 8]) -> Result<usize, Error> {
        let strings: &[&str] = match &set {
            Some(code) => core::slice::from_ref(code),
            None => &[],
        };
        let n = raw(launcher, KEYMAP, 0, strings, out)?;
        Ok((n as usize).min(out.len()))
    }

    /// Let the text console log every key it gets for `seconds` (1-120),
    /// or stop (0): `keytest` (ABI 0.35, DOS-206).
    pub fn keytest(launcher: Handle, seconds: u64) -> Result<(), Error> {
        raw(launcher, KEYTEST, seconds, &[], &mut []).map(|_| ())
    }

    /// The answer of [`save_log`], with the length of its text.
    pub enum SavedLog {
        /// The text is the name of the new file.
        File(usize),
        /// The text says why there is none, in English. So does the number `reason` (ABI 0.62;
        /// docs/ABI.md, "Launcher").
        Nothing { reason: u8, len: usize },
    }

    /// Write the first `len` bytes of memory object `text` as a new file on the USB stick with a
    /// partition named `TOREN-LOGS` (ABI 0.59). USB keyboards and mice are away meanwhile.
    /// `out` gets the file's name, or why there is none.
    pub fn save_log(
        launcher: Handle,
        text: Handle,
        len: u32,
        out: &mut [u8],
    ) -> Result<SavedLog, Error> {
        let arg = u64::from(text.raw()) | u64::from(len) << 32;
        let value = raw(launcher, SAVE_LOG, arg, &[], out)?;
        let len = (value as u32 as usize).min(out.len());
        Ok(if value >> 32 == 0 {
            SavedLog::File(len)
        } else {
            SavedLog::Nothing {
                reason: (value >> 40) as u8,
                len,
            }
        })
    }

    /// Install the update file in the memory object `file`, or without one the file on a USB stick, beside the running system
    /// (ABI 0.68 and `update-from-memory`). `console` is
    /// lent to `updater`, which checks, asks and says everything itself. USB keyboards and mice are
    /// away while the file is read. `Ok(Err(reason))`: no such file was read
    /// (docs/ABI.md, "Launcher"), and `out` has the text of why, `len` bytes.
    pub fn update(
        launcher: Handle,
        console: Handle,
        file: Option<Handle>,
        out: &mut [u8],
    ) -> Result<Result<super::ExitStatus, (u8, usize)>, Error> {
        let file = file.map_or(0, |h| u64::from(h.raw()));
        let arg = file << 32 | u64::from(console.raw());
        let value = raw(launcher, UPDATE, arg, &[], out)?;
        Ok(if value >> 32 & 0xff == 5 {
            Err(((value >> 40) as u8, (value as u32 as usize).min(out.len())))
        } else {
            Ok(super::ExitStatus::decode(value))
        })
    }

    /// Run the installer with the text the user typed ("" lists the disk
    /// and shows the confirmation code); waits for it to end and returns
    /// its status. The installer prints everything itself, and asks its
    /// questions (recovery key, password) on `console`, lent to it until it
    /// ends (ABI 0.31); without one it erases nothing. `lang` is the
    /// caller's language for the installed disk's `toren/boot.conf`
    /// (ABI 0.32; lowercase ASCII, at most 8 bytes).
    pub fn install(
        launcher: Handle,
        typed: &str,
        lang: &str,
        console: Option<Handle>,
    ) -> Result<super::ExitStatus, Error> {
        let arg = console.map_or(0, |h| u64::from(h.raw()));
        let mut buf = [0u8; 13];
        buf[..5].copy_from_slice(b"lang=");
        let n = lang.len().min(8);
        buf[5..5 + n].copy_from_slice(&lang.as_bytes()[..n]);
        let lang = core::str::from_utf8(&buf[..5 + n]).map_err(|_| Error::InvalidArgument)?;
        let v = raw(launcher, INSTALL, arg, &[typed, lang], &mut [])?;
        Ok(super::ExitStatus::decode(v))
    }

    fn pci_arg((segment, bus, device, function): (u16, u8, u8, u8)) -> u64 {
        (u64::from(segment) << 24)
            | (u64::from(bus) << 16)
            | (u64::from(device) << 8)
            | u64::from(function)
    }
}
